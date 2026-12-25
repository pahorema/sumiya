//! The place where devices meet: a folder some other program copies around, or a
//! WebDAV server. Both offer the same few operations.
use percent_encoding::percent_decode_str;
use reqwest::{Method, StatusCode, Url, header};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Result, digest, ensure};
use sumiya_diagnostics::Metric;

pub(crate) const MAX_FILE: u64 = 256 << 20;
const MAX_LISTING: usize = 16 << 20;
const FOLDER: &str = "sumiya-sync";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    /// Changes whenever the content does.
    pub tag: String,
}
/// What a file must look like for a write to go through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expect {
    Absent,
    Tag(String),
}

#[async_trait::async_trait]
pub(crate) trait Remote: Send + Sync {
    async fn list(&self, ctl: &Ctl) -> Result<Vec<Entry>>;
    /// `None` when there is no such file.
    async fn get(&self, name: &str, ctl: &Ctl) -> Result<Option<(Vec<u8>, String)>>;
    /// Fails with [`ErrorKind::Conflict`] when the file is not as expected.
    async fn put(&self, name: &str, data: Vec<u8>, expect: Expect, ctl: &Ctl) -> Result<()>;
    async fn delete(&self, name: &str, tag: Option<&str>, ctl: &Ctl) -> Result<()>;
}

/// Only names we make ourselves.
fn checked(name: &str) -> Result<&str> {
    ensure!(
        !name.is_empty()
            && name.len() <= 100
            && !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')),
        Invalid,
        "file name {name:?}"
    );
    Ok(name)
}
fn conflict(name: &str) -> Error {
    Error::new(
        ErrorKind::Conflict,
        format!("{name} was changed by someone else"),
    )
}

/// Where to synchronise, as the settings say it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Folder(PathBuf),
    WebDav(Url),
}
impl Target {
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        let lower = raw.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            let path = PathBuf::from(raw);
            ensure!(path.is_absolute(), Invalid, "the folder needs a full path");
            return Ok(Self::Folder(path));
        }
        let mut url = Url::parse(raw).map_err(|e| Error::from_cause(ErrorKind::Invalid, e))?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        // The password travels with every request.
        if url.scheme() != "https" && !local {
            return Err(
                Error::new(ErrorKind::Invalid, "the address is not encrypted")
                    .key("error-sync-insecure"),
            );
        }
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            Invalid,
            "the login does not belong in the address"
        );
        url.set_query(None);
        url.set_fragment(None);
        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(Self::WebDav(url))
    }
}

pub(crate) struct Folder(PathBuf);
impl Folder {
    pub fn open(target: &Path) -> Result<Self> {
        // A drive that is not plugged in must not be mistaken for an empty one.
        if !target.is_dir() {
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("{} is not there", target.display()),
            )
            .key("error-sync-folder")
            .arg("path", target.display()));
        }
        let dir = target.join(FOLDER);
        fs::create_dir_all(&dir)?;
        Ok(Self(dir.canonicalize()?))
    }
    fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let file = match fs::File::open(self.0.join(checked(name)?)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut raw = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut raw)?;
        ensure!(raw.len() as u64 <= MAX_FILE, Corrupt, "{name} is too large");
        Ok(Some(raw))
    }
    fn matches(&self, name: &str, tag: &str) -> Result<()> {
        if self.read(name)?.is_none_or(|raw| digest(&raw) != tag) {
            return Err(conflict(name));
        }
        Ok(())
    }
    fn write(&self, name: &str, data: &[u8], expect: &Expect) -> Result<()> {
        let path = self.0.join(checked(name)?);
        let mut temp = tempfile::Builder::new()
            .prefix(".part-")
            .tempfile_in(&self.0)?;
        temp.write_all(data)?;
        temp.as_file().sync_all()?;
        match expect {
            Expect::Absent => {
                temp.persist_noclobber(path).map_err(|e| {
                    if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                        conflict(name)
                    } else {
                        e.error.into()
                    }
                })?;
            }
            Expect::Tag(tag) => {
                self.matches(name, tag)?;
                temp.persist(path).map_err(|e| e.error)?;
            }
        }
        Ok(())
    }
}
/// Folders are quick, but may sit on a network drive.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .or_kind(ErrorKind::Internal, "file access")?
}
#[async_trait::async_trait]
impl Remote for Folder {
    async fn list(&self, ctl: &Ctl) -> Result<Vec<Entry>> {
        ctl.check()?;
        let dir = self.0.clone();
        blocking(move || {
            let mut out = Vec::new();
            for item in fs::read_dir(dir)? {
                let item = item?;
                let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if checked(&name).is_err() {
                    continue;
                }
                let meta = match item.metadata() {
                    // Another device may already have folded this log into a snapshot.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    other => other?,
                };
                if meta.is_file() {
                    let time = meta
                        .modified()?
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default();
                    out.push(Entry {
                        name,
                        tag: format!("{}-{}", meta.len(), time.as_nanos()),
                    });
                }
            }
            Ok(out)
        })
        .await
    }
    async fn get(&self, name: &str, ctl: &Ctl) -> Result<Option<(Vec<u8>, String)>> {
        ctl.check()?;
        let (me, name) = (Self(self.0.clone()), name.to_owned());
        blocking(move || {
            Ok(me.read(&name)?.map(|raw| {
                let tag = digest(&raw);
                (raw, tag)
            }))
        })
        .await
    }
    async fn put(&self, name: &str, data: Vec<u8>, expect: Expect, ctl: &Ctl) -> Result<()> {
        ctl.check()?;
        let (me, name) = (Self(self.0.clone()), name.to_owned());
        blocking(move || me.write(&name, &data, &expect)).await
    }
    async fn delete(&self, name: &str, tag: Option<&str>, ctl: &Ctl) -> Result<()> {
        ctl.check()?;
        let (me, name, tag) = (
            Self(self.0.clone()),
            checked(name)?.to_owned(),
            tag.map(str::to_owned),
        );
        blocking(move || {
            if let Some(tag) = tag {
                me.matches(&name, &tag)?;
            }
            match fs::remove_file(me.0.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            }
        })
        .await
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct DavLogin {
    /// An older login without an endpoint must not travel to an unknown server.
    #[serde(default)]
    pub endpoint: String,
    pub user: String,
    pub password: String,
}
pub(crate) struct WebDav {
    client: reqwest::Client,
    base: Url,
    login: Option<DavLogin>,
}
impl WebDav {
    pub async fn open(base: &Url, login: Option<DavLogin>, ctl: &Ctl) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Sumiya/", env!("CARGO_PKG_VERSION")))
            // Following one would send the password to another server.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|e| Error::from_cause(ErrorKind::Internal, e))?;
        let me = Self {
            client,
            base: base
                .join(&format!("{FOLDER}/"))
                .map_err(|e| Error::from_cause(ErrorKind::Invalid, e))?,
            login: login.filter(|l| l.endpoint == base.as_str()),
        };
        // 405 says that the folder exists already.
        let (status, ..) = me.send(me.request("MKCOL", me.base.clone())?, ctl).await?;
        match status {
            StatusCode::CREATED | StatusCode::OK | StatusCode::METHOD_NOT_ALLOWED => Ok(me),
            StatusCode::CONFLICT => Err(Error::new(
                ErrorKind::NotFound,
                "no such folder on the server",
            )
            .key("error-sync-folder")
            .arg("path", base)),
            // Some servers refuse to make a folder that exists with other answers.
            status => {
                refuse(status, "MKCOL").or_else(|e| match e.kind() {
                    ErrorKind::Auth | ErrorKind::RateLimited => Err(e),
                    _ => Ok(()),
                })?;
                Ok(me)
            }
        }
    }
    fn request(&self, method: &str, url: Url) -> Result<reqwest::RequestBuilder> {
        let method =
            Method::from_bytes(method.as_bytes()).or_kind(ErrorKind::Internal, "HTTP method")?;
        let request = self.client.request(method, url);
        Ok(match &self.login {
            Some(l) => request.basic_auth(&l.user, Some(&l.password)),
            None => request,
        })
    }
    fn at(&self, name: &str) -> Result<Url> {
        self.base
            .join(checked(name)?)
            .map_err(|e| Error::from_cause(ErrorKind::Invalid, e))
    }
    async fn matching(
        &self,
        request: reqwest::RequestBuilder,
        name: &str,
        tag: &str,
        ctl: &Ctl,
    ) -> Result<reqwest::RequestBuilder> {
        if tag.starts_with('"') {
            return Ok(request.header("If-Match", tag));
        }
        // Without a strong ETag the best we can do is compare immediately before writing.
        if self
            .get(name, ctl)
            .await?
            .is_none_or(|(raw, _)| digest(&raw) != tag)
        {
            return Err(conflict(name));
        }
        Ok(request)
    }
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        ctl: &Ctl,
    ) -> Result<(StatusCode, header::HeaderMap, Vec<u8>)> {
        ctl.check()?;
        let _timer = Metric::Http.timer();
        let network = |e: reqwest::Error| {
            let kind = if e.is_timeout() {
                ErrorKind::Timeout
            } else if e.is_connect() {
                ErrorKind::Offline
            } else {
                ErrorKind::Network
            };
            Error::from_cause(kind, e.without_url())
        };
        let work = async {
            let mut response = request.send().await.map_err(network)?;
            let mut body = Vec::new();
            while let Some(part) = response.chunk().await.map_err(network)? {
                ensure!(
                    (body.len() + part.len()) as u64 <= MAX_FILE,
                    Corrupt,
                    "the answer is too large"
                );
                body.extend_from_slice(&part);
            }
            Ok((response.status(), response.headers().clone(), body))
        };
        tokio::select! {
            answer = work => answer,
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }
}
fn refuse(status: StatusCode, what: &str) -> Result<()> {
    let kind = match status.as_u16() {
        200..=299 => return Ok(()),
        401 | 403 => {
            return Err(
                Error::new(ErrorKind::Auth, format!("{what}: status {status}"))
                    .key("error-sync-login"),
            );
        }
        404 | 409 | 410 => ErrorKind::NotFound,
        412 => ErrorKind::Conflict,
        429 => ErrorKind::RateLimited,
        507 => ErrorKind::Storage,
        300..=399 => ErrorKind::Invalid,
        _ => ErrorKind::Network,
    };
    Err(Error::new(kind, format!("{what}: status {status}")))
}
/// A strong ETag, or a digest of our own when the server gives none that can be used to
/// protect a write. Strong ones start with a quotation mark, digests never do.
fn tag(headers: &header::HeaderMap, body: &[u8]) -> String {
    headers
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .filter(|t| t.starts_with('"'))
        .map_or_else(|| digest(body), str::to_owned)
}

/// Names and tags out of a `207 Multi-Status`.
fn listing(raw: &[u8]) -> Result<Vec<Entry>> {
    ensure!(
        raw.len() <= MAX_LISTING,
        Corrupt,
        "the listing is too large"
    );
    let text = std::str::from_utf8(raw).or_kind(ErrorKind::Corrupt, "listing")?;
    let document =
        roxmltree::Document::parse(text).or_kind(ErrorKind::Corrupt, "listing of the folder")?;
    let mut out = Vec::new();
    for response in document
        .descendants()
        .filter(|n| n.tag_name().name() == "response")
    {
        let find = |name: &'static str| {
            response
                .descendants()
                .find(|n| n.tag_name().name() == name && n.is_element())
        };
        if find("collection").is_some() {
            continue;
        }
        let Some(href) = find("href").and_then(|n| n.text()) else {
            continue;
        };
        let last = href.trim().rsplit('/').next().unwrap_or_default();
        let name = percent_decode_str(last).decode_utf8_lossy().into_owned();
        if checked(&name).is_err() {
            continue;
        }
        let part = |n: &'static str| {
            find(n)
                .and_then(|n| n.text())
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let etag = part("getetag");
        out.push(Entry {
            name,
            tag: if etag.is_empty() {
                format!("{}-{}", part("getlastmodified"), part("getcontentlength"))
            } else {
                etag
            },
        });
    }
    Ok(out)
}

#[async_trait::async_trait]
impl Remote for WebDav {
    async fn list(&self, ctl: &Ctl) -> Result<Vec<Entry>> {
        let request = self
            .request("PROPFIND", self.base.clone())?
            .header("Depth", "1")
            .header("Content-Type", "application/xml; charset=utf-8")
            .body(
                "<?xml version=\"1.0\"?><propfind xmlns=\"DAV:\"><prop><getetag/><getlastmodified/>\
                 <getcontentlength/><resourcetype/></prop></propfind>",
            );
        let (status, _, body) = self.send(request, ctl).await?;
        refuse(status, "PROPFIND")?;
        listing(&body)
    }
    async fn get(&self, name: &str, ctl: &Ctl) -> Result<Option<(Vec<u8>, String)>> {
        let request = self.request("GET", self.at(name)?)?;
        let (status, headers, body) = self.send(request, ctl).await?;
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Ok(None);
        }
        refuse(status, "GET")?;
        let tag = tag(&headers, &body);
        Ok(Some((body, tag)))
    }
    async fn put(&self, name: &str, data: Vec<u8>, expect: Expect, ctl: &Ctl) -> Result<()> {
        let request = self
            .request("PUT", self.at(name)?)?
            .header("Content-Type", "application/octet-stream");
        let request = match &expect {
            Expect::Absent => request.header("If-None-Match", "*"),
            Expect::Tag(tag) => self.matching(request, name, tag, ctl).await?,
        };
        let (status, ..) = self.send(request.body(data), ctl).await?;
        refuse(status, "PUT")
    }
    async fn delete(&self, name: &str, tag: Option<&str>, ctl: &Ctl) -> Result<()> {
        let mut request = self.request("DELETE", self.at(name)?)?;
        if let Some(tag) = tag {
            request = self.matching(request, name, tag, ctl).await?;
        }
        let (status, ..) = self.send(request, ctl).await?;
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Ok(());
        }
        refuse(status, "DELETE")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets() {
        assert!(matches!(
            Target::parse(if cfg!(windows) {
                r"C:\Users\x\OneDrive"
            } else {
                "/home/x/Nextcloud"
            }),
            Ok(Target::Folder(_))
        ));
        let Target::WebDav(url) = Target::parse("https://cloud.example/dav/me?x#y").unwrap() else {
            panic!()
        };
        assert_eq!(url.as_str(), "https://cloud.example/dav/me/");
        assert_eq!(
            Target::parse("http://cloud.example/")
                .unwrap_err()
                .message_key(),
            "error-sync-insecure"
        );
        assert!(Target::parse("https://me:secret@cloud.example/").is_err());
        assert!(Target::parse("relative/folder").is_err());
        for name in ["../x", "a/b", ".hidden", "", "a b"] {
            assert!(checked(name).is_err(), "{name}");
        }
    }
    #[test]
    fn listings_of_different_servers() {
        let raw = br#"<?xml version="1.0"?>
            <d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">
            <d:response><d:href>/dav/sumiya-sync/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
            <d:response><d:href>/dav/sumiya-sync/ab%2Dcd.head</d:href><d:propstat><d:prop><d:getetag>"x1"</d:getetag><d:resourcetype/></d:prop></d:propstat></d:response>
            <d:response><d:href>http://h/dav/sumiya-sync/12.log</d:href><d:propstat><d:prop><d:getcontentlength>5</d:getcontentlength><d:getlastmodified>Mon</d:getlastmodified></d:prop></d:propstat></d:response>
            <d:response><d:href>/dav/sumiya-sync/..%2F..%2Fevil</d:href></d:response></d:multistatus>"#;
        let found = listing(raw).unwrap();
        assert_eq!(
            found,
            [
                Entry {
                    name: "ab-cd.head".into(),
                    tag: "\"x1\"".into()
                },
                Entry {
                    name: "12.log".into(),
                    tag: "Mon-5".into()
                }
            ]
        );
        assert!(listing(b"<html>").is_err());
    }
}
