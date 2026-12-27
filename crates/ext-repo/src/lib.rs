//! Repositories of extensions: their formats and the client for fetching them, [`http::Http`].
#![forbid(unsafe_code)]

pub mod http;

use prost::Message;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use std::borrow::Cow;

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    #[serde(default, deserialize_with = "or_default")]
    pub badge_label: String,
    #[prost(string, tag = "3")]
    pub signing_key: String,
    #[prost(message, optional, tag = "4")]
    pub contact: Option<Contact>,
    #[prost(string, optional, tag = "5")]
    pub icon_url: Option<String>,
    #[prost(message, optional, tag = "101")]
    pub extension_list: Option<List>,
    #[prost(string, optional, tag = "102")]
    pub extension_list_url: Option<String>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
pub struct Contact {
    #[prost(string, tag = "1")]
    #[serde(default, deserialize_with = "or_default")]
    pub website: String,
    #[prost(string, optional, tag = "2")]
    pub discord: Option<String>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
pub struct List {
    #[prost(message, repeated, tag = "1")]
    pub extensions: Vec<Extension>,
}

impl List {
    /// Also used for JSON catalogues and for catalogues saved by older releases.
    pub fn within_limits(&self) -> bool {
        self.extensions.len() <= MOST_EXTENSIONS
            && self
                .extensions
                .iter()
                .all(|e| e.sources.len() <= MOST_SOURCES)
    }
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Extension {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub package_name: String,
    #[prost(message, optional, tag = "3")]
    pub resources: Option<Resources>,
    #[prost(string, tag = "4")]
    pub extension_lib: String,
    #[prost(int64, tag = "5")]
    #[serde(deserialize_with = "int64")]
    pub version_code: i64,
    #[prost(string, tag = "6")]
    pub version_name: String,
    #[prost(int32, tag = "7")]
    #[serde(default, deserialize_with = "warning")]
    pub content_warning: i32,
    #[prost(message, repeated, tag = "8")]
    #[serde(default, deserialize_with = "or_default")]
    pub sources: Vec<Source>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[prost(string, tag = "1")]
    pub apk_url: String,
    #[prost(string, tag = "2")]
    #[serde(default, deserialize_with = "or_default")]
    pub icon_url: String,
    #[prost(string, optional, tag = "501")]
    pub jar_url: Option<String>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    #[prost(int64, tag = "1")]
    #[serde(deserialize_with = "int64")]
    pub id: i64,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(string, tag = "3")]
    pub language: String,
    #[prost(string, tag = "4")]
    #[serde(default, deserialize_with = "or_default")]
    pub home_url: String,
    #[prost(string, repeated, tag = "5")]
    #[serde(default, deserialize_with = "or_default")]
    pub mirror_urls: Vec<String>,
    #[prost(string, optional, tag = "7")]
    pub message: Option<String>,
}

use http::Http;
use reqwest::{StatusCode, Url, header};
use std::io::Read;
use sumiya_core::Ctl;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HTTP: {0}")]
    Http(#[from] reqwest::Error),
    #[error(transparent)]
    Request(#[from] sumiya_core::Error),
    #[error("compression: {0}")]
    Io(#[from] std::io::Error),
    #[error("protobuf: {0}")]
    Protobuf(#[from] prost::DecodeError),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unusable catalogue: {0}")]
    Invalid(&'static str),
}
type Result<T> = std::result::Result<T, Error>;
impl From<Error> for sumiya_core::Error {
    fn from(e: Error) -> Self {
        use sumiya_core::ErrorKind as Kind;
        match e {
            Error::Http(e) => http::error(e),
            Error::Request(e) => e,
            Error::Io(_) | Error::Protobuf(_) | Error::Json(_) => {
                Self::from_cause(Kind::Corrupt, e).key("error-repository-format")
            }
            Error::Invalid(_) => {
                Self::from_cause(Kind::Unsupported, e).key("error-repository-format")
            }
        }
    }
}
const LIMIT: usize = 16 << 20;
const MOST_EXTENSIONS: usize = 20_000;
const MOST_SOURCES: usize = 500;
/// Even within the per-extension limit, millions of empty sources or mirrors fit.
const MOST_ITEMS: usize = 100_000;

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
pub struct Validators {
    pub etag: Option<String>,
    pub modified: Option<String>,
}
#[derive(Deserialize)]
struct Legacy {
    index_v2: Option<String>,
    meta: Meta,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    name: String,
    short_name: Option<String>,
    website: String,
    signing_key_fingerprint: String,
}
#[derive(Deserialize)]
struct Entry {
    name: String,
    pkg: String,
    version: String,
    #[serde(deserialize_with = "int64")]
    code: i64,
    apk: String,
    nsfw: i32,
    lang: String,
    #[serde(default)]
    sources: Option<Vec<OldSource>>,
}
#[derive(Deserialize)]
struct OldSource {
    #[serde(deserialize_with = "int64")]
    id: i64,
    name: String,
    lang: String,
    #[serde(rename = "baseUrl", default)]
    base_url: String,
}

fn unpack(bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    if bytes.len() > LIMIT {
        return Err(Error::Invalid("file too large"));
    }
    if !bytes.starts_with(&[31, 139]) {
        return Ok(Cow::Borrowed(bytes));
    }
    let mut plain = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut plain)?;
    if plain.len() > LIMIT {
        return Err(Error::Invalid("unpacked file too large"));
    }
    Ok(Cow::Owned(plain))
}

// ProtoJSON permits unset fields to be omitted or null, int64s as decimal
// strings, and enums by name or number. Decode fields in place: in particular,
// an ill-typed extension or source must be a parse error, not an indexing panic.
fn or_default<'de, D, T>(d: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Scalar<'a, N> {
    Number(N),
    Text(#[serde(borrow)] Cow<'a, str>),
}

fn int64<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    match Scalar::deserialize(d)? {
        Scalar::Number(n) => Ok(n),
        Scalar::Text(s) => s.parse().map_err(serde::de::Error::custom),
    }
}

fn warning<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<i32, D::Error> {
    match Option::<Scalar<'_, i32>>::deserialize(d)? {
        None => Ok(0),
        Some(Scalar::Number(n)) => Ok(n),
        Some(Scalar::Text(s)) => match &*s {
            "CONTENT_WARNING_UNSPECIFIED" => Ok(0),
            "CONTENT_WARNING_SAFE" => Ok(1),
            "CONTENT_WARNING_MIXED" => Ok(2),
            "CONTENT_WARNING_NSFW" => Ok(3),
            _ => Err(serde::de::Error::custom("contentWarning")),
        },
    }
}

// A repeated message can take just two bytes on the wire. Count those fields before
// prost allocates their vectors, including across fragments of the same list.
#[derive(Default)]
struct Counts {
    extensions: usize,
    items: usize,
}

impl Counts {
    fn check(&mut self, mut data: &[u8], field: u32) -> Result<()> {
        use prost::encoding::{DecodeContext, WireType, decode_key, decode_varint, skip_field};
        let mut sources = 0;
        while !data.is_empty() {
            let (tag, wire) = decode_key(&mut data)?;
            if tag != field || wire != WireType::LengthDelimited {
                skip_field(wire, tag, &mut data, DecodeContext::default())?;
                continue;
            }
            let length = usize::try_from(decode_varint(&mut data)?)
                .map_err(|_| Error::Invalid("field length"))?;
            let entry = data
                .split_off(..length)
                .ok_or(Error::Invalid("short field"))?;
            self.items += 1;
            if self.items > MOST_ITEMS {
                return Err(Error::Invalid("too many catalogue items"));
            }
            match field {
                101 => self.check(entry, 1)?, // Store.extension_list
                1 => {
                    self.extensions += 1;
                    if self.extensions > MOST_EXTENSIONS {
                        return Err(Error::Invalid("too many extensions"));
                    }
                    self.check(entry, 8)?;
                }
                8 => {
                    sources += 1;
                    if sources > MOST_SOURCES {
                        return Err(Error::Invalid("too many sources"));
                    }
                    self.check(entry, 5)?;
                }
                _ => {} // Source.mirror_urls
            }
        }
        Ok(())
    }
}

fn message<T: Message + Default + DeserializeOwned>(data: &[u8], field: u32) -> Result<T> {
    if data.trim_ascii_start().starts_with(b"{") {
        Ok(serde_json::from_slice(data)?)
    } else {
        Counts::default().check(data, field)?;
        Ok(T::decode(data)?)
    }
}

pub fn decode(bytes: &[u8]) -> Result<Store> {
    let store = message(&unpack(bytes)?, 101)?;
    validate(&store)?;
    Ok(store)
}
fn validate(store: &Store) -> Result<()> {
    if store.name.is_empty()
        || store.signing_key.len() != 64
        || !store.signing_key.bytes().all(|b| b.is_ascii_hexdigit())
        || store.extension_list.is_none() == store.extension_list_url.is_none()
        || store
            .extension_list
            .as_ref()
            .is_some_and(|list| !list.within_limits())
    {
        return Err(Error::Invalid("name, key or list"));
    }
    Ok(())
}
fn allowed(url: &Url, insecure: bool) -> bool {
    (url.scheme() == "https" || insecure && url.scheme() == "http")
        && url.username().is_empty()
        && url.password().is_none()
}
pub fn https(raw: &str) -> Result<Url> {
    Url::parse(raw)
        .ok()
        .filter(|u| allowed(u, false))
        .ok_or(Error::Invalid("an HTTPS address is needed"))
}
async fn request(
    http: &Http,
    url: Url,
    headers: &Validators,
    ctl: &Ctl,
) -> Result<Option<(Vec<u8>, Validators)>> {
    let insecure = url.scheme() == "http";
    let mut req = http.client().get(url);
    if let Some(v) = &headers.etag {
        req = req.header(header::IF_NONE_MATCH, v)
    }
    if let Some(v) = &headers.modified {
        req = req.header(header::IF_MODIFIED_SINCE, v)
    }
    let (res, bytes) = http
        .send_and(req.build()?, ctl, |mut res| async move {
            if !allowed(res.url(), insecure) {
                return Err(Error::Invalid("unsafe redirect").into());
            }
            let bytes = if res.status() == StatusCode::OK {
                http::collect(&mut res, LIMIT, ctl).await?
            } else {
                Vec::new()
            };
            Ok((res, bytes))
        })
        .await?;
    let res = res.error_for_status()?;
    if res.status() == StatusCode::NOT_MODIFIED
        && (headers.etag.is_some() || headers.modified.is_some())
    {
        return Ok(None);
    }
    if res.status() != StatusCode::OK {
        return Err(Error::Invalid("unexpected HTTP answer"));
    }
    let field = |k| {
        res.headers()
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
    };
    let validators = Validators {
        etag: field(header::ETAG),
        modified: field(header::LAST_MODIFIED),
    };
    Ok(Some((bytes, validators)))
}
async fn download(http: &Http, url: &str, ctl: &Ctl) -> Result<Vec<u8>> {
    request(http, https(url)?, &Validators::default(), ctl)
        .await?
        .map(|v| v.0)
        .ok_or(Error::Invalid("empty answer"))
}
fn sibling(url: &str, file: &str) -> Result<String> {
    Ok(https(url)?
        .join(file)
        .map_err(|_| Error::Invalid("relative address"))?
        .into())
}
// Some stores retired both legacy files when they moved to v2. Prefer
// repo.json when it still exists: its fingerprint must match the v2 index.
// Never fall through a bad index or send its validators to another URL.
async fn first_index(
    http: &Http,
    path: &Url,
    headers: &Validators,
    ctl: &Ctl,
) -> Result<Option<(Vec<u8>, Validators)>> {
    let alternatives: &[&str] = match path.path().rsplit('/').next() {
        Some("index.min.json") => &["repo.json", "index.pb", "index.json"],
        Some("index.pb") => &["repo.json", "index.json"],
        Some("index.json") => &["repo.json", "index.pb"],
        Some("repo.json") => &["index.pb", "index.json"],
        _ => &[],
    };
    let mut result = request(http, path.clone(), headers, ctl).await;
    for name in alternatives {
        if !matches!(&result, Err(Error::Http(e)) if e.status() == Some(StatusCode::NOT_FOUND)) {
            break;
        }
        let other = path
            .join(name)
            .map_err(|_| Error::Invalid("relative address"))?;
        result = request(http, other, &Validators::default(), ctl).await;
        if let Ok(Some((_, validators))) = &mut result {
            *validators = Validators::default();
        }
    }
    result
}

pub async fn fetch(
    http: &Http,
    url: &str,
    headers: &Validators,
    ctl: &Ctl,
) -> Result<Option<(Store, Validators)>> {
    let Some((bytes, mut validators)) = first_index(http, &https(url)?, headers, ctl).await? else {
        return Ok(None);
    };
    let plain = unpack(&bytes)?;
    let legacy = if plain.trim_ascii_start().starts_with(b"[") {
        let metadata = download(http, &sibling(url, "repo.json")?, ctl).await?;
        Some(serde_json::from_slice::<Legacy>(&unpack(&metadata)?)?)
    } else if plain.trim_ascii_start().starts_with(b"{") {
        serde_json::from_slice::<Legacy>(&plain).ok()
    } else {
        None
    };
    let mut store = if let Some(Legacy { index_v2, meta }) = legacy {
        validators = Validators::default();
        if let Some(v2) = index_v2 {
            let s = decode(&download(http, &v2, ctl).await?)?;
            if !s
                .signing_key
                .eq_ignore_ascii_case(&meta.signing_key_fingerprint)
            {
                return Err(Error::Invalid("the second index has another key"));
            }
            s
        } else {
            let downloaded;
            let data = if plain.trim_ascii_start().starts_with(b"[") {
                plain
            } else {
                downloaded = download(http, &sibling(url, "index.min.json")?, ctl).await?;
                unpack(&downloaded)?
            };
            let mut list = List::default();
            for entry in serde_json::from_slice::<Vec<Entry>>(&data)? {
                let mut sources = vec![];
                for s in entry.sources.unwrap_or_default() {
                    sources.push(Source {
                        id: s.id,
                        name: s.name,
                        language: s.lang,
                        home_url: s.base_url,
                        ..Source::default()
                    });
                }
                if sources.is_empty() {
                    sources.push(Source {
                        name: entry.name.clone(),
                        language: entry.lang,
                        ..Source::default()
                    })
                }
                list.extensions.push(Extension {
                    name: entry.name,
                    package_name: entry.pkg,
                    version_code: entry.code,
                    extension_lib: entry
                        .version
                        .rsplit_once('.')
                        .map(|v| v.0)
                        .unwrap_or_default()
                        .into(),
                    version_name: entry.version,
                    content_warning: if entry.nsfw == 1 { 3 } else { 1 },
                    sources,
                    resources: Some(Resources {
                        apk_url: sibling(url, &format!("apk/{}", entry.apk))?,
                        ..Resources::default()
                    }),
                })
            }
            Store {
                name: meta.name,
                badge_label: meta.short_name.unwrap_or_default(),
                signing_key: meta.signing_key_fingerprint,
                contact: Some(Contact {
                    website: meta.website,
                    discord: None,
                }),
                extension_list: Some(list),
                ..Store::default()
            }
        }
    } else {
        message(&plain, 101)?
    };
    validate(&store)?;
    if let Some(link) = store.extension_list_url.take() {
        validators = Validators::default();
        let data = download(http, &link, ctl).await?;
        let list: List = message(&unpack(&data)?, 1)?;
        if !list.within_limits() {
            return Err(Error::Invalid("too many extensions or sources"));
        }
        store.extension_list = Some(list);
    }
    Ok(Some((store, validators)))
}

#[cfg(test)]
mod tests {
    use super::*;
    const PB: &[u8] = include_bytes!("../fixtures/index.pb");
    #[test]
    fn empty_protobuf_records_cannot_expand_into_unbounded_lists() {
        let list = [10, 0].repeat(MOST_EXTENSIONS + 1);
        let err: sumiya_core::Error = message::<List>(&list, 1).unwrap_err().into();
        assert_eq!(err.message_key(), "error-repository-format");
        let wrap = |field, bytes: &[u8]| {
            use prost::encoding::{WireType, encode_key, encode_varint};
            let mut out = Vec::new();
            encode_key(field, WireType::LengthDelimited, &mut out);
            encode_varint(bytes.len() as u64, &mut out);
            out.extend_from_slice(bytes);
            out
        };
        let mut store = wrap(101, &list[..2]);
        store.extend(wrap(101, &list[2..]));
        assert!(matches!(
            message::<Store>(&store, 101),
            Err(Error::Invalid(_))
        ));
        let sources = [66, 0].repeat(MOST_SOURCES + 1);
        assert!(matches!(
            message::<List>(&wrap(1, &sources), 1),
            Err(Error::Invalid(_))
        ));
        let mirrors = [42, 0].repeat(MOST_ITEMS);
        assert!(matches!(
            message::<List>(&wrap(1, &wrap(8, &mirrors)), 1),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn snapshot() {
        use sha2::{Digest, Sha256};
        assert_eq!(
            Sha256::digest(PB)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>(),
            "00658c7cc53bb527e25175e07af6f08ce77d071ec51fe340578bcc0123394896"
        );
        let store = decode(PB).unwrap();
        let meta: Legacy = serde_json::from_slice(include_bytes!("../fixtures/repo.json")).unwrap();
        assert_eq!(meta.meta.signing_key_fingerprint, store.signing_key);
        assert!(meta.index_v2.unwrap().ends_with("/index.pb"));
        let exts = store.extension_list.unwrap().extensions;
        assert_eq!(exts.len(), 1734);
        assert_eq!(exts.iter().map(|e| e.sources.len()).sum::<usize>(), 2827);
        assert_eq!(exts[0].sources[0].id, 9124545289113350724);
        assert!(
            exts[0]
                .resources
                .as_ref()
                .unwrap()
                .jar_url
                .as_ref()
                .unwrap()
                .ends_with(".jar")
        );
    }
    fn catalogue(extension: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "name": "Store",
            "signingKey": "a".repeat(64),
            "extensionList": {"extensions": [extension]}
        }))
        .unwrap()
    }

    #[test]
    fn protojson_preserves_ids_and_omitted_defaults() {
        let mut extension = serde_json::json!({
            "name": "Comics", "packageName": "org.example.comics",
            "resources": {"apkUrl": "https://example.org/comics.apk"},
            "extensionLib": "1.6", "versionCode": "42", "versionName": "1.6.42",
            "sources": [
                {"id": "9124545289113350724", "name": "Comics", "language": "en", "mirrorUrls": null},
                {"id": -9124545289113350724i64, "name": "Comics", "language": "it"}
            ]
        });
        let store = decode(&catalogue(extension.clone())).unwrap();
        let list = store.extension_list.unwrap();
        let e = &list.extensions[0];
        assert_eq!((e.version_code, e.content_warning), (42, 0));
        assert_eq!(e.sources[0].id, 9124545289113350724);
        assert_eq!(e.sources[1].id, -9124545289113350724);
        extension["contentWarning"] = "CONTENT_WARNING_NSFW".into();
        let store = decode(&catalogue(extension.clone())).unwrap();
        assert_eq!(
            store.extension_list.unwrap().extensions[0].content_warning,
            3
        );
        extension["sources"][0]["id"] = "9223372036854775808".into();
        assert!(decode(&catalogue(extension)).is_err());
    }

    #[test]
    fn malformed_catalogue_rows_are_rejected() {
        for bad in [serde_json::json!(17), serde_json::json!("not a source")] {
            assert!(decode(&catalogue(bad.clone())).is_err());
            assert!(decode(&catalogue(serde_json::json!({"sources": [bad]}))).is_err());
        }
    }

    #[test]
    fn gzip_members_are_one_catalogue() {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;
        let store = Store {
            name: "Test store".into(),
            signing_key: "a".repeat(64),
            extension_list: Some(List::default()),
            ..Store::default()
        };
        let plain = store.encode_to_vec();
        let mut both = Vec::new();
        for part in plain.chunks(plain.len().div_ceil(2)) {
            let mut writer = GzEncoder::new(&mut both, Compression::fast());
            writer.write_all(part).unwrap();
            writer.finish().unwrap();
        }
        assert_eq!(decode(&both).unwrap(), store);
        both.pop();
        assert!(decode(&both).is_err());
    }

    #[test]
    fn truncated_or_invalid() {
        for data in [&PB[..40], b"", b"{}"] {
            assert!(decode(data).is_err())
        }
        assert!(https("http://insecure").is_err());
    }
}
