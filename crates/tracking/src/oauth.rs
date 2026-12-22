//! Signing in through the reader's own browser. The answer comes back either to a
//! listener on this computer or as text the reader pastes.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, Timestamp, bail, ensure};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// Services compare the return address letter by letter with the one registered, so
/// the port cannot be picked at random.
pub const LOOPBACK_PORT: u16 = 47_853;
const MAX_REQUEST: usize = 32 << 10;
/// How long the reader may take to sign in.
const SIGN_IN: Duration = Duration::from_secs(600);

/// What a service gave us to act for the reader. Kept sealed, never logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: Option<String>,
    pub expires: Option<Timestamp>,
}
impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tokens(expires {:?})", self.expires)
    }
}

/// What came back from the browser.
#[derive(Clone, PartialEq, Eq)]
pub enum Grant {
    /// To be exchanged for tokens.
    Code(String),
    Token(Tokens),
}
impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Code(_) => "Code(…)",
            Self::Token(_) => "Token(…)",
        })
    }
}

/// The application the reader registered with a service.
#[derive(Clone)]
pub struct Client {
    pub id: String,
    /// Only for registrations that have one.
    pub secret: Option<String>,
}

/// One attempt to sign in.
#[derive(Clone)]
pub struct Attempt {
    pub client: Client,
    /// Nothing when the reader will paste the answer and the service has a page of its
    /// own for that.
    pub redirect: Option<String>,
    pub state: String,
    pub verifier: String,
}

/// 256 bits nobody can guess, in 43 characters fit for an address.
pub(crate) fn random_text() -> Result<String> {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw)
        .map_err(|e| Error::new(ErrorKind::Internal, format!("no randomness: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(raw))
}

/// The end of life written inside a JSON web token.
fn token_end(token: &str) -> Option<Timestamp> {
    #[derive(Deserialize)]
    struct Claims {
        exp: f64,
    }
    let payload = token.split('.').nth(1)?;
    let raw = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Claims = serde_json::from_slice(&raw).ok()?;
    Some(Timestamp(claims.exp as i64))
}
pub(crate) fn token(access: String, seconds: Option<i64>, now: Timestamp) -> Tokens {
    let expires = seconds
        .filter(|s| *s > 0)
        .map(|s| Timestamp(now.0 + s))
        .or_else(|| token_end(&access));
    Tokens {
        access,
        refresh: None,
        expires,
    }
}

/// Read the parameters a service sent back, from a query or from a fragment.
fn answer(params: &str, state: &str, strict: bool, now: Timestamp) -> Result<Option<Grant>> {
    let mut url = Url::parse("http://answer.invalid/").unwrap_or_else(|_| unreachable!());
    url.set_query(Some(params));
    let (mut code, mut access, mut seconds, mut given, mut error) = (None, None, None, None, None);
    for (key, value) in url.query_pairs() {
        match &*key {
            "code" => code = Some(value.into_owned()),
            "access_token" => access = Some(value.into_owned()),
            "expires_in" => seconds = value.parse().ok(),
            "state" => given = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            _ => {}
        }
    }
    if code.is_none() && access.is_none() && error.is_none() {
        return Ok(None);
    }
    // Anyone can make a browser open an address on this computer. Only the page we
    // opened ourselves knows the state.
    let known = match &given {
        Some(given) => given == state,
        None => !strict,
    };
    if !known {
        return Err(
            Error::new(ErrorKind::Auth, "the answer does not carry our state")
                .key("error-tracking-state"),
        );
    }
    if let Some(error) = error {
        let error: String = error.chars().take(80).collect();
        return Err(Error::new(ErrorKind::Auth, error).key("error-tracking-refused"));
    }
    Ok(match (access, code) {
        (Some(access), _) => Some(Grant::Token(token(access, seconds, now))),
        (None, Some(code)) => Some(Grant::Code(code)),
        _ => None,
    })
}

/// Make sense of what the reader pasted: the whole address the browser ended on, a
/// token, or a code.
pub(crate) fn pasted(text: &str, state: &str, now: Timestamp) -> Result<Grant> {
    let text = text.trim();
    ensure!(
        (8..=8192).contains(&text.len()) && !text.contains(char::is_whitespace),
        Invalid,
        "that is not a code"
    );
    if let Ok(url) = Url::parse(text)
        && matches!(url.scheme(), "http" | "https")
    {
        for part in [url.fragment(), url.query()].into_iter().flatten() {
            if let Some(grant) = answer(part, state, false, now)? {
                return Ok(grant);
            }
        }
        bail!(Invalid, "the address holds no code");
    }
    if text.contains("access_token=") || text.contains("code=") {
        return answer(text.trim_start_matches(['#', '?']), state, false, now)?
            .or_kind(ErrorKind::Invalid, "the text holds no code");
    }
    // Three pieces separated by dots are a token, anything else is a code.
    if text.split('.').count() == 3 && text.starts_with("ey") {
        return Ok(Grant::Token(token(text.to_owned(), None, now)));
    }
    Ok(Grant::Code(text.to_owned()))
}

/// Words for the page the browser shows at the end, in the reader's language.
#[derive(Clone, Debug)]
pub struct PageTexts {
    pub title: String,
    pub done: String,
    pub failed: String,
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Waits on this computer for the browser to come back.
pub(crate) struct Loopback {
    listener: TcpListener,
    host: String,
    path: String,
}
impl Loopback {
    /// `port` zero lets the system choose, which only tests can use.
    pub async fn open(port: u16, name: &str) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| {
            Error::from(e)
                .with_kind(ErrorKind::Busy)
                .key("error-tracking-port")
                .arg("port", port)
        })?;
        let port = listener.local_addr()?.port();
        Ok(Self {
            listener,
            host: format!("127.0.0.1:{port}"),
            path: format!("/{name}"),
        })
    }
    pub fn address(&self) -> String {
        format!("http://{}{}", self.host, self.path)
    }

    pub async fn wait(&self, state: &str, texts: &PageTexts, ctl: &Ctl) -> Result<Grant> {
        let serve = async {
            loop {
                let (stream, peer) = self.listener.accept().await?;
                if !peer.ip().is_loopback() {
                    continue;
                }
                // One slow or broken visitor must not stop the real answer.
                let turn =
                    tokio::time::timeout(Duration::from_secs(5), self.visit(stream, state, texts));
                match turn.await {
                    Ok(Ok(Some(grant))) => return Ok(grant),
                    Ok(Err(e)) if e.message_key() == "error-tracking-refused" => return Err(e),
                    Ok(Err(e)) => tracing::debug!("sign-in listener: {e}"),
                    Ok(Ok(None)) | Err(_) => {}
                }
            }
        };
        tokio::select! {
            grant = serve => grant,
            () = tokio::time::sleep(SIGN_IN) => bail!(Timeout, "nobody signed in"),
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }

    async fn visit(
        &self,
        mut stream: TcpStream,
        state: &str,
        texts: &PageTexts,
    ) -> Result<Option<Grant>> {
        let request = read_request(&mut stream).await?;
        // A name that resolves to this computer is not enough: the address has to be ours.
        if request.header("host") != Some(self.host.as_str()) {
            respond(&mut stream, "403 Forbidden", "", "").await?;
            return Ok(None);
        }
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((&request.target, ""));
        if path != self.path {
            respond(&mut stream, "404 Not Found", "", "").await?;
            return Ok(None);
        }
        let now = Timestamp::now();
        let found = match request.method.as_str() {
            "GET" => answer(query, state, true, now),
            // The fragment of an address never leaves the browser by itself: the page
            // below reads it and sends it here.
            "POST" if request.header("origin") == Some(&format!("http://{}", self.host)) => {
                answer(&request.body, state, true, now)
            }
            _ => {
                respond(&mut stream, "405 Method Not Allowed", "", "").await?;
                return Ok(None);
            }
        };
        let nonce = random_text()?;
        let text = match (&found, request.method.as_str()) {
            (Ok(Some(_)), "POST") => {
                respond(&mut stream, "204 No Content", "", "").await?;
                return found;
            }
            (Err(_), "POST") => {
                respond(&mut stream, "400 Bad Request", "", "").await?;
                return found;
            }
            (Ok(Some(_)), _) => page(texts, &texts.done, &nonce, false),
            (Ok(None), _) => page(texts, &texts.failed, &nonce, true),
            (Err(_), _) => page(texts, &texts.failed, &nonce, false),
        };
        respond(&mut stream, "200 OK", &nonce, &text).await?;
        found
    }
}

/// The closing page. With `relay` it passes the fragment on before saying how it went.
fn page(texts: &PageTexts, message: &str, nonce: &str, relay: bool) -> String {
    let script = if relay {
        format!(
            "<script nonce=\"{nonce}\">const t=location.hash.slice(1);history.replaceState(null,'',location.pathname);\
             if(t){{const p=document.querySelector('p'),f=p.textContent;p.textContent='…';\
             fetch(location.pathname,{{method:'POST',body:t}}).then(r=>{{p.textContent=r.ok?p.dataset.done:f}},()=>{{p.textContent=f}})}}</script>"
        )
    } else {
        format!(
            "<script nonce=\"{nonce}\">history.replaceState(null,'',location.pathname)</script>"
        )
    };
    format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>{title}</title>\
         <style nonce=\"{nonce}\">body{{font:18px system-ui;display:grid;place-content:center;min-height:90vh;\
         text-align:center;color-scheme:light dark}}</style><h1>{title}</h1><p data-done=\"{done}\">{message}</p>{script}",
        title = escape(&texts.title),
        done = escape(&texts.done),
        message = escape(message),
    )
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: String,
}
impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}
async fn read_request(stream: &mut TcpStream) -> Result<Request> {
    let mut raw = Vec::new();
    let mut part = [0u8; 4096];
    let head = loop {
        if let Some(at) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        ensure!(raw.len() < MAX_REQUEST, Invalid, "request too long");
        let n = stream.read(&mut part).await?;
        ensure!(n > 0, Invalid, "request cut short");
        raw.extend_from_slice(&part[..n]);
    };
    let text = String::from_utf8_lossy(&raw[..head]).into_owned();
    let mut lines = text.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (
        first.next().unwrap_or_default().to_owned(),
        first.next().unwrap_or_default().to_owned(),
    );
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            let (n, v) = l.split_once(':')?;
            Some((n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        })
        .collect();
    let length = headers
        .iter()
        .find(|(n, _)| n == "content-length")
        .map_or(Ok(0), |(_, v)| v.parse::<usize>())
        .or_kind(ErrorKind::Invalid, "length of the request")?;
    ensure!(length <= MAX_REQUEST, Invalid, "request too long");
    let mut body = raw.split_off(head + 4);
    while body.len() < length {
        let n = stream.read(&mut part).await?;
        ensure!(n > 0, Invalid, "request cut short");
        body.extend_from_slice(&part[..n]);
    }
    body.truncate(length);
    Ok(Request {
        method,
        target,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}
async fn respond(stream: &mut TcpStream, status: &str, nonce: &str, body: &str) -> Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
         connect-src 'self'; frame-ancestors 'none'\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.shutdown().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::sync::Arc;
    use sumiya_core::Priority;

    fn texts() -> PageTexts {
        PageTexts {
            title: "Sumiya".into(),
            done: "Fatto <ok>".into(),
            failed: "No".into(),
        }
    }
    async fn raw(address: &str, request: String) -> String {
        let host = address
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap();
        let mut s = TcpStream::connect(host).await.unwrap();
        s.write_all(request.as_bytes()).await.unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).await.unwrap();
        out
    }

    #[test]
    fn a_verifier_is_long_enough_and_never_the_same() {
        let (a, b) = (random_text().unwrap(), random_text().unwrap());
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
    }

    #[test]
    fn whatever_the_reader_pastes() {
        let now = Timestamp(1000);
        let code = |g: Result<Grant>| match g.unwrap() {
            Grant::Code(c) => c,
            Grant::Token(_) => panic!("token"),
        };
        assert_eq!(code(pasted(" abcdefgh12 ", "s", now)), "abcdefgh12");
        assert_eq!(
            code(pasted(
                "http://127.0.0.1:1/x?code=abc%2Bd&state=s",
                "s",
                now
            )),
            "abc+d"
        );
        assert!(pasted("http://127.0.0.1:1/x?code=abcd&state=other", "s", now).is_err());
        assert!(pasted("http://127.0.0.1:1/x", "s", now).is_err());
        assert!(pasted("due parole insieme", "s", now).is_err());
        let Grant::Token(t) = pasted(
            "https://h/#access_token=eyA.b.c&token_type=Bearer&expires_in=60",
            "s",
            now,
        )
        .unwrap() else {
            panic!("code")
        };
        assert_eq!(
            (t.access.as_str(), t.expires),
            ("eyA.b.c", Some(Timestamp(1060)))
        );
        let jwt = format!(
            "eyJhIjoxfQ.{}.sig",
            URL_SAFE_NO_PAD.encode(r#"{"exp":1893456000.5}"#)
        );
        let Grant::Token(t) = pasted(&jwt, "s", now).unwrap() else {
            panic!("code")
        };
        assert_eq!(t.expires, Some(Timestamp(1_893_456_000)));
        assert!(!format!("{t:?}").contains("eyJ"));
    }

    #[tokio::test]
    async fn the_listener_only_believes_its_own_state() {
        let server = Arc::new(Loopback::open(0, "anilist").await.unwrap());
        let address = server.address();
        let host = address
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap()
            .to_owned();
        let waiting = {
            let server = server.clone();
            tokio::spawn(async move {
                server
                    .wait("right", &texts(), &Ctl::new(Priority::Visible))
                    .await
            })
        };
        let get = |path: &str, host: &str| format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n");
        let no = raw(&address, get("/anilist?code=evil&state=wrong", &host)).await;
        assert!(no.contains(">No</p>"), "{no}");
        let no = raw(&address, get("/anilist?code=evil", &host)).await;
        assert!(no.contains(">No</p>"));
        assert!(
            raw(
                &address,
                get("/anilist?code=evil&state=right", "evil.example:80")
            )
            .await
            .starts_with("HTTP/1.1 403")
        );
        assert!(
            raw(&address, get("/other", &host))
                .await
                .starts_with("HTTP/1.1 404")
        );
        // A page of another site cannot post an answer either.
        let post = |origin: &str, body: &str| {
            format!(
                "POST /anilist HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let body = "access_token=tok&expires_in=100&state=right";
        assert!(
            raw(&address, post("https://evil.example", body))
                .await
                .starts_with("HTTP/1.1 405")
        );
        assert!(!waiting.is_finished());
        // The page that relays the fragment, then the relay itself.
        let relay = raw(&address, get("/anilist", &host)).await;
        assert!(relay.contains("location.hash") && relay.contains("Fatto &lt;ok&gt;"));
        assert!(
            raw(&address, post(&format!("http://{host}"), body))
                .await
                .starts_with("HTTP/1.1 204")
        );
        let Grant::Token(t) = waiting.await.unwrap().unwrap() else {
            panic!("code")
        };
        assert_eq!(t.access, "tok");
    }

    #[tokio::test]
    async fn a_refusal_ends_the_wait() {
        let server = Loopback::open(0, "x").await.unwrap();
        let address = server.address();
        let host = address
            .trim_start_matches("http://")
            .split('/')
            .next()
            .unwrap()
            .to_owned();
        let texts = texts();
        let ctl = Ctl::new(Priority::Visible);
        let (result, _) = tokio::join!(
            server.wait("s", &texts, &ctl),
            raw(
                &address,
                format!("GET /x?error=access_denied&state=s HTTP/1.1\r\nHost: {host}\r\n\r\n")
            )
        );
        assert_eq!(result.unwrap_err().message_key(), "error-tracking-refused");
    }
    proptest! {
        #[test]
        fn pasted_text_never_panics(s in "\\PC{0,80}") {
            let _ = pasted(&s, "state", Timestamp(0));
        }
    }
}
