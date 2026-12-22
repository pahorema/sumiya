//! Repositories of extensions: their formats, and [`http::Http`], the client for every
//! request Sumiya makes itself.
#![forbid(unsafe_code)]

pub mod http;

use prost::Message;
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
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
    pub website: String,
    #[prost(string, optional, tag = "2")]
    pub discord: Option<String>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
pub struct List {
    #[prost(message, repeated, tag = "1")]
    pub extensions: Vec<Extension>,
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
    pub version_code: i64,
    #[prost(string, tag = "6")]
    pub version_name: String,
    #[prost(int32, tag = "7")]
    pub content_warning: i32,
    #[prost(message, repeated, tag = "8")]
    pub sources: Vec<Source>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resources {
    #[prost(string, tag = "1")]
    pub apk_url: String,
    #[prost(string, tag = "2")]
    pub icon_url: String,
    #[prost(string, optional, tag = "501")]
    pub jar_url: Option<String>,
}

#[derive(Clone, PartialEq, Message, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    #[prost(int64, tag = "1")]
    pub id: i64,
    #[prost(string, tag = "2")]
    pub name: String,
    #[prost(string, tag = "3")]
    pub language: String,
    #[prost(string, tag = "4")]
    #[serde(default)]
    pub home_url: String,
    #[prost(string, repeated, tag = "5")]
    #[serde(default)]
    pub mirror_urls: Vec<String>,
    #[prost(string, optional, tag = "7")]
    pub message: Option<String>,
}

use reqwest::{Client, StatusCode, Url, header};
use std::io::Read;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("HTTP: {0}")]
    Http(#[from] reqwest::Error),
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
    code: i64,
    apk: String,
    nsfw: i32,
    lang: String,
    #[serde(default)]
    sources: Option<Vec<OldSource>>,
}
#[derive(Deserialize)]
struct OldSource {
    id: serde_json::Value,
    name: String,
    lang: String,
    #[serde(rename = "baseUrl", default)]
    base_url: String,
}

fn unpack(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > LIMIT {
        return Err(Error::Invalid("file too large"));
    }
    if !bytes.starts_with(&[31, 139]) {
        return Ok(bytes.to_vec());
    }
    let mut plain = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut plain)?;
    if plain.len() > LIMIT {
        return Err(Error::Invalid("unpacked file too large"));
    }
    Ok(plain)
}

fn list_json(mut json: serde_json::Value) -> Result<List> {
    // ProtoJSON represents int64 as decimal strings.
    if let Some(exts) = json["extensions"].as_array_mut() {
        for e in exts {
            normalize(&mut e["versionCode"])?;
            if let Some(sources) = e["sources"].as_array_mut() {
                for s in sources {
                    normalize(&mut s["id"])?
                }
            }
            if let Some(s) = e["contentWarning"].as_str() {
                e["contentWarning"] = match s {
                    "CONTENT_WARNING_UNSPECIFIED" => 0,
                    "CONTENT_WARNING_SAFE" => 1,
                    "CONTENT_WARNING_MIXED" => 2,
                    "CONTENT_WARNING_NSFW" => 3,
                    _ => return Err(Error::Invalid("contentWarning")),
                }
                .into()
            }
        }
    }
    Ok(serde_json::from_value(json)?)
}
fn normalize(v: &mut serde_json::Value) -> Result<()> {
    if let Some(s) = v.as_str() {
        *v = s
            .parse::<i64>()
            .map_err(|_| Error::Invalid("int64"))?
            .into()
    }
    Ok(())
}
pub fn decode(bytes: &[u8]) -> Result<Store> {
    let data = unpack(bytes)?;
    let store = if data.trim_ascii_start().starts_with(b"{") {
        let mut v: serde_json::Value = serde_json::from_slice(&data)?;
        let list = v.get_mut("extensionList").map(serde_json::Value::take);
        let mut store: Store = serde_json::from_value(v)?;
        if let Some(list) = list.filter(|v| !v.is_null()) {
            store.extension_list = Some(list_json(list)?)
        }
        store
    } else {
        Store::decode(&*data)?
    };
    validate(&store)?;
    Ok(store)
}
fn validate(store: &Store) -> Result<()> {
    if store.name.is_empty()
        || store.signing_key.len() != 64
        || !store.signing_key.bytes().all(|b| b.is_ascii_hexdigit())
        || store.extension_list.is_none() == store.extension_list_url.is_none()
    {
        return Err(Error::Invalid("name, key or list"));
    }
    Ok(())
}
pub fn https(raw: &str) -> Result<Url> {
    Url::parse(raw)
        .ok()
        .filter(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none())
        .ok_or(Error::Invalid("an HTTPS address is needed"))
}
pub async fn get(
    client: &Client,
    url: &str,
    max: usize,
    headers: &Validators,
) -> Result<Option<(Vec<u8>, Validators)>> {
    let mut req = client.get(https(url)?);
    if let Some(v) = &headers.etag {
        req = req.header(header::IF_NONE_MATCH, v)
    }
    if let Some(v) = &headers.modified {
        req = req.header(header::IF_MODIFIED_SINCE, v)
    }
    let mut res = req.send().await?.error_for_status()?;
    if res.status() == StatusCode::NOT_MODIFIED {
        return Ok(None);
    }
    if !res.status().is_success() || res.url().scheme() != "https" {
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
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if chunk.len() > max - bytes.len() {
            return Err(Error::Invalid("download too large"));
        }
        bytes.extend_from_slice(&chunk)
    }
    Ok(Some((bytes, validators)))
}
pub async fn download(client: &Client, url: &str, max: usize) -> Result<Vec<u8>> {
    get(client, url, max, &Validators::default())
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
pub async fn fetch(
    client: &Client,
    url: &str,
    headers: &Validators,
) -> Result<Option<(Store, Validators)>> {
    let path = https(url)?;
    let fallback = path.path().ends_with("/index.pb");
    let requested = match get(client, url, LIMIT, headers).await {
        Err(Error::Http(e)) if fallback && e.status() == Some(StatusCode::NOT_FOUND) => {
            get(
                client,
                &sibling(url, "repo.json")?,
                LIMIT,
                &Validators::default(),
            )
            .await?
        }
        res => res?,
    };
    let Some((bytes, mut validators)) = requested else {
        return Ok(None);
    };
    let plain = unpack(&bytes)?;
    let legacy = if plain.trim_ascii_start().starts_with(b"[") {
        Some(serde_json::from_slice::<Legacy>(
            &download(client, &sibling(url, "repo.json")?, LIMIT).await?,
        )?)
    } else if plain.trim_ascii_start().starts_with(b"{") {
        serde_json::from_slice::<Legacy>(&plain).ok()
    } else {
        None
    };
    let mut store = if let Some(Legacy { index_v2, meta }) = legacy {
        validators = Validators::default();
        if let Some(v2) = index_v2 {
            let s = decode(&download(client, &v2, LIMIT).await?)?;
            if !s
                .signing_key
                .eq_ignore_ascii_case(&meta.signing_key_fingerprint)
            {
                return Err(Error::Invalid("the second index has another key"));
            }
            s
        } else {
            let data = if plain.trim_ascii_start().starts_with(b"[") {
                plain
            } else {
                unpack(&download(client, &sibling(url, "index.min.json")?, LIMIT).await?)?
            };
            let mut list = List::default();
            for entry in serde_json::from_slice::<Vec<Entry>>(&data)? {
                let mut sources = vec![];
                for mut s in entry.sources.unwrap_or_default() {
                    normalize(&mut s.id)?;
                    sources.push(Source {
                        id: s.id.as_i64().ok_or(Error::Invalid("id"))?,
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
        decode(&plain)?
    };
    validate(&store)?;
    if let Some(link) = store.extension_list_url.take() {
        validators = Validators::default();
        let data = unpack(&download(client, &link, LIMIT).await?)?;
        store.extension_list = Some(if data.trim_ascii_start().starts_with(b"{") {
            list_json(serde_json::from_slice(&data)?)?
        } else {
            List::decode(&*data)?
        });
    }
    Ok(Some((store, validators)))
}

#[cfg(test)]
mod tests {
    use super::*;
    const PB: &[u8] = include_bytes!("../fixtures/index.pb");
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
    #[test]
    fn truncated_or_invalid() {
        for data in [&PB[..40], b"", b"{}"] {
            assert!(decode(data).is_err())
        }
        assert!(https("http://insecure").is_err());
    }
}
