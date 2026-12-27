//! What the application and a worker say to each other.
//!
//! Frames go over two private pipes. Each is two little-endian lengths, a JSON head and
//! a raw body, so pictures are never encoded as text. Requests carry an identifier;
//! answers and progress come back with it, in any order.
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;
use std::{
    io::{self, Read, Write},
    path::PathBuf,
};
use sumiya_core::{
    Context, Error, ErrorKind, Field, FieldValue, Result, SourceChapter, SourceId, SourceManga,
};

/// The largest head and body the application accepts from a worker. An extension could
/// send anything.
pub(crate) const HEAD_LIMIT: usize = 32 << 20;
pub(crate) const BODY_LIMIT: usize = 12 << 20;
/// The largest request.
pub(crate) const REQUEST_LIMIT: usize = 8 << 20;

pub(crate) fn write_frame(out: &mut impl Write, head: &[u8], body: &[u8]) -> io::Result<()> {
    let size = |n: usize| u32::try_from(n).map_err(|_| io::Error::other("frame too long"));
    let mut frame = Vec::with_capacity(8 + head.len() + body.len());
    frame.extend(size(head.len())?.to_le_bytes());
    frame.extend(size(body.len())?.to_le_bytes());
    frame.extend(head);
    frame.extend(body);
    out.write_all(&frame)
}

/// The next frame, or nothing if the other side closed the pipe between two of them.
pub(crate) fn read_frame(
    input: &mut impl Read,
    head_limit: usize,
    body_limit: usize,
) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let mut sizes = [0; 8];
    let mut got = 0;
    while got < sizes.len() {
        match input.read(&mut sizes[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            // How Windows reports a pipe whose other end is gone.
            Err(e) if got == 0 && e.kind() == io::ErrorKind::BrokenPipe => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let [a, b, c, d, e, f, g, h] = sizes;
    let head = u32::from_le_bytes([a, b, c, d]) as usize;
    let body = u32::from_le_bytes([e, f, g, h]) as usize;
    if head > head_limit || body > body_limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {head} and {body} bytes"),
        ));
    }
    let mut head = vec![0; head];
    let mut body = vec![0; body];
    input.read_exact(&mut head)?;
    input.read_exact(&mut body)?;
    Ok(Some((head, body)))
}

/// The first frame a worker gets: how to start its JVM.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Setup {
    pub jvm_dll: PathBuf,
    pub options: Vec<String>,
    pub home: PathBuf,
    pub fence: crate::os::Fence,
}

#[derive(Debug, Serialize)]
pub(crate) struct Request<'a> {
    pub id: u64,
    #[serde(flatten)]
    pub op: &'a Op,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub(crate) enum Op {
    Ping,
    /// Stop the request with the same identifier.
    Cancel,
    /// Save everything and leave.
    Quit,
    /// Give unused memory back to the system.
    Trim,
    #[cfg(not(target_os = "android"))]
    Verify {
        apk: PathBuf,
        jar: Option<PathBuf>,
        key: String,
        package: String,
        version: i64,
    },
    /// Make a JAR from the Android code of a verified package.
    #[cfg(not(target_os = "android"))]
    Convert {
        apk: PathBuf,
        out: PathBuf,
    },
    Load {
        jar: PathBuf,
        classes: String,
        package: String,
    },
    List {
        source: SourceId,
        feed: &'static str,
        page: u32,
        query: String,
        filters: Vec<(String, FieldValue)>,
    },
    Details {
        source: SourceId,
        manga: SourceManga,
    },
    Pages {
        source: SourceId,
        chapter: SourceChapter,
        first: u32,
        limit: u32,
        parallel: u32,
    },
    Cover {
        source: SourceId,
        url: String,
    },
    Filters {
        source: SourceId,
    },
    Preferences {
        source: SourceId,
        edits: Vec<(String, FieldValue)>,
    },
    Origin {
        source: SourceId,
        /// The address a challenge was met at.
        page: Option<String>,
    },
    Cookies {
        source: SourceId,
        url: String,
        agent: String,
        cookies: Vec<WebCookie>,
    },
}
impl Op {
    /// Whether asking twice does no harm.
    pub fn repeatable(&self) -> bool {
        match self {
            Self::Preferences { edits, .. } => edits.is_empty(),
            Self::Cookies { .. } => false,
            #[cfg(not(target_os = "android"))]
            Self::Convert { .. } => false,
            _ => true,
        }
    }
}

/// A cookie handed to the extension after a manual check.
#[derive(Clone, Serialize, Deserialize)]
pub struct WebCookie {
    pub name: String,
    pub value: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Milliseconds since the epoch; `None` for a session cookie.
    pub expires: Option<i64>,
}
impl std::fmt::Debug for WebCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebCookie")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// Anything a worker sends.
#[derive(Debug, Deserialize)]
pub(crate) struct Message {
    pub id: u64,
    pub ok: Option<Box<RawValue>>,
    pub error: Option<Fault>,
    pub event: Option<Happening>,
    #[serde(default)]
    pub count: u32,
    #[serde(default)]
    pub page: u32,
    /// Where a piece of a picture goes.
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub bytes: u64,
    pub log: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Happening {
    Count,
    Chunk,
    Page,
}

pub(crate) fn parse<T: DeserializeOwned>(raw: &RawValue) -> Result<T> {
    serde_json::from_str(raw.get()).or_kind(ErrorKind::Worker, "unreadable answer of a worker")
}

#[derive(Debug, Deserialize)]
pub(crate) struct Fields {
    pub fields: Vec<Field>,
}
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Vitals {
    pub used: u64,
    pub heap: u64,
    pub tasks: u32,
    pub stuck: u32,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Count {
    pub count: u32,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Imported {
    pub imported: u32,
}
#[derive(Debug, Deserialize)]
pub(crate) struct Loaded {
    pub sources: Vec<LoadedSource>,
}
#[cfg(not(target_os = "android"))]
#[derive(Debug, Deserialize)]
pub(crate) struct Checked {
    pub classes: String,
}
/// A source as the loaded extension describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadedSource {
    pub id: SourceId,
    pub name: String,
    pub language: String,
    pub configurable: bool,
    pub latest: bool,
}
/// Where the manual check of a source takes place, and the browser name it uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    pub url: String,
    pub agent: String,
}

/// An error on the Java side.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Fault {
    pub stage: String,
    pub class: String,
    pub message: String,
    pub status: Option<u16>,
    pub url: Option<String>,
    pub retry_after: Option<u64>,
    /// The process cannot be trusted to work any more.
    pub restart: bool,
}
impl From<Fault> for Error {
    fn from(f: Fault) -> Self {
        let detail = match (&*f.class, &*f.message) {
            ("", m) => m.to_owned(),
            (c, "") => c.to_owned(),
            (c, m) => format!("{c}: {m}"),
        };
        let error = |kind| Error::new(kind, detail.clone());
        match &*f.stage {
            "cancelled" => Error::cancelled(),
            "challenge" => {
                let e = error(ErrorKind::Challenge);
                match f.url {
                    Some(url) => e.arg("url", url),
                    None => e,
                }
            }
            "browser" => error(ErrorKind::Unsupported).key("error-source-browser"),
            "http" => http(f.status.unwrap_or_default(), f.retry_after, error),
            "timeout" => error(ErrorKind::Timeout),
            "network" => error(ErrorKind::Network),
            "nearby" => error(ErrorKind::Permission).key("error-source-this-computer"),
            "integrity" => error(ErrorKind::Integrity).key("error-extension-signature"),
            "load" => error(ErrorKind::Load),
            "missing" => error(ErrorKind::NotFound).key("error-source-missing"),
            "empty" => error(ErrorKind::NotFound).key("error-chapter-empty"),
            "incompatible" => error(ErrorKind::Unsupported).key("error-source-incompatible"),
            "unsupported" => error(ErrorKind::Unsupported),
            "invalid" => error(ErrorKind::Invalid),
            // The extension wrote this text for the reader.
            "message" => error(ErrorKind::Unsupported)
                .key("error-source-message")
                .arg("message", f.message),
            _ => error(ErrorKind::Corrupt).key("error-source-answer"),
        }
    }
}

fn http(status: u16, retry_after: Option<u64>, error: impl Fn(ErrorKind) -> Error) -> Error {
    match status {
        401 => error(ErrorKind::Auth).key("error-source-login"),
        403 | 451 => error(ErrorKind::Auth)
            .key("error-source-refused")
            .arg("status", status),
        404 | 410 => error(ErrorKind::NotFound).key("error-source-gone"),
        429 => {
            let e = error(ErrorKind::RateLimited);
            match retry_after {
                Some(seconds) => e.key("error-rate-limited-for").arg(SECONDS, seconds),
                None => e,
            }
        }
        408 | 425 | 500.. => error(ErrorKind::Network)
            .key("error-source-down")
            .arg("status", status),
        _ => error(ErrorKind::Unsupported)
            .key("error-source-status")
            .arg("status", status),
    }
}

const SECONDS: &str = "seconds";
/// How long a site asked to be left alone, if this error says so.
pub fn retry_after(e: &Error) -> Option<std::time::Duration> {
    if e.kind() != ErrorKind::RateLimited {
        return None;
    }
    let (_, seconds) = e.args().iter().find(|(name, _)| *name == SECONDS)?;
    seconds.parse().ok().map(std::time::Duration::from_secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::FieldControl;

    #[test]
    fn frames_travel_whole_or_not_at_all() {
        let mut pipe = Vec::new();
        write_frame(&mut pipe, b"{}", b"picture").unwrap();
        write_frame(&mut pipe, b"{\"id\":1}", b"").unwrap();
        let mut input = &pipe[..];
        let (head, body) = read_frame(&mut input, 100, 100).unwrap().unwrap();
        assert_eq!((&head[..], &body[..]), (&b"{}"[..], &b"picture"[..]));
        assert!(read_frame(&mut input, 100, 100).unwrap().is_some());
        assert!(read_frame(&mut input, 100, 100).unwrap().is_none());
        assert!(read_frame(&mut &pipe[..5], 100, 100).is_err());
        assert!(read_frame(&mut &pipe[..12], 100, 100).is_err());
        assert!(read_frame(&mut &pipe[..], 100, 3).is_err());
    }

    #[test]
    fn requests_look_as_the_host_expects() {
        let op = Op::List {
            source: SourceId(7),
            feed: "search",
            page: 2,
            query: "à".into(),
            filters: vec![("1.2:Action".into(), FieldValue::Select(1))],
        };
        assert_eq!(
            serde_json::to_string(&Request { id: 3, op: &op }).unwrap(),
            r#"{"id":3,"op":"list","source":7,"feed":"search","page":2,"query":"à","filters":[["1.2:Action",1]]}"#
        );
        let ping = Request {
            id: 1,
            op: &Op::Ping,
        };
        assert_eq!(
            serde_json::to_string(&ping).unwrap(),
            r#"{"id":1,"op":"ping"}"#
        );
    }

    #[test]
    fn answers_become_types_and_errors_become_kinds() {
        let raw = r#"{"id":4,"ok":{"fields":[
            {"key":"0:","title":"","type":"label"},
            {"key":"1.0:Action","title":"Genre / Action","type":"tri","value":2},
            {"key":"p","title":"Password","type":"text","value":"","secret":true,"saved":true,"summary":"…"}]}}"#;
        let message: Message = serde_json::from_str(raw).unwrap();
        let fields = parse::<Fields>(&message.ok.unwrap()).unwrap().fields;
        assert_eq!(fields[0].control, FieldControl::Label);
        assert_eq!(fields[1].control, FieldControl::Tri { value: 2 });
        assert!(matches!(
            fields[2].control,
            FieldControl::Text {
                secret: true,
                saved: true,
                ..
            }
        ));
        let error = |raw: &str| Error::from(serde_json::from_str::<Fault>(raw).unwrap());
        let e =
            error(r#"{"stage":"http","status":429,"retry_after":30,"class":"H","message":"m"}"#);
        assert_eq!(e.kind(), ErrorKind::RateLimited);
        assert_eq!(retry_after(&e), Some(std::time::Duration::from_secs(30)));
        assert_eq!(e.detail(), "H: m");
        let e = error(r#"{"stage":"challenge","url":"https://a.test/"}"#);
        assert_eq!(e.kind(), ErrorKind::Challenge);
        assert_eq!(e.args(), [("url", "https://a.test/".to_owned())]);
        for (raw, kind) in [
            (r#"{"stage":"http","status":404}"#, ErrorKind::NotFound),
            (r#"{"stage":"http","status":502}"#, ErrorKind::Network),
            (r#"{"stage":"http","status":403}"#, ErrorKind::Auth),
            (r#"{"stage":"load"}"#, ErrorKind::Load),
            (r#"{"stage":"browser"}"#, ErrorKind::Unsupported),
            (r#"{"stage":"nearby"}"#, ErrorKind::Permission),
            (r#"{"stage":"something new"}"#, ErrorKind::Corrupt),
        ] {
            assert_eq!(error(raw).kind(), kind, "{raw}");
        }
    }
}
