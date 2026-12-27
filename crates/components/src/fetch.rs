//! Downloads that continue where they stopped and are worth nothing until their digest
//! matches.
use reqwest::{Client, StatusCode, Url, header, redirect::Policy};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use sumiya_core::{ContentHash, Context, Ctl, Error, ErrorKind, Result, bail, ensure};
use sumiya_exec::Exec;
use tokio::io::AsyncWriteExt;

/// A server that sends nothing for this long is gone.
const SILENCE: Duration = Duration::from_secs(45);
const ATTEMPTS: u32 = 4;

/// Talks to the servers parts and updates come from. Only over HTTPS.
#[derive(Clone)]
pub struct Fetcher {
    client: Client,
    offline: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// Tests run their own server on this computer, without certificates.
    loopback: bool,
}
impl Fetcher {
    pub fn new() -> Result<Self> {
        Self::build(false)
    }
    /// Also accepts `http://127.0.0.1`. For tests.
    pub fn with_loopback() -> Result<Self> {
        Self::build(true)
    }
    fn build(loopback: bool) -> Result<Self> {
        let client = Client::builder()
            .user_agent(concat!("Sumiya/", env!("CARGO_PKG_VERSION")))
            .https_only(!loopback)
            .redirect(Policy::limited(5))
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(SILENCE)
            .build()
            .or_kind(ErrorKind::Internal, "HTTP client")?;
        Ok(Self {
            client,
            loopback,
            offline: None,
        })
    }

    /// Check the live setting before every request, including retries.
    #[must_use]
    pub fn with_offline(mut self, offline: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        self.offline = Some(Arc::new(offline));
        self
    }

    pub fn online(&self) -> Result<()> {
        ensure!(
            !self.offline.as_ref().is_some_and(|offline| offline()),
            Offline,
            "offline mode is on"
        );
        Ok(())
    }
    fn url(&self, text: &str) -> Result<Url> {
        let url = Url::parse(text).or_kind(ErrorKind::Invalid, "address of a download")?;
        let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost"));
        ensure!(
            url.scheme() == "https" || (self.loopback && local && url.scheme() == "http"),
            Invalid,
            "only HTTPS downloads are allowed"
        );
        Ok(url)
    }

    /// A small document, in memory.
    pub async fn document(&self, address: &str, limit: usize, ctl: &Ctl) -> Result<Vec<u8>> {
        let url = self.url(address)?;
        let work = async {
            self.online()?;
            let mut response = self.client.get(url).send().await.map_err(network)?;
            status(response.status())?;
            let mut out = Vec::new();
            while let Some(piece) = response.chunk().await.map_err(network)? {
                self.online()?;
                ensure!(
                    out.len() + piece.len() <= limit,
                    Corrupt,
                    "the answer is too long"
                );
                out.extend_from_slice(&piece);
            }
            Ok(out)
        };
        tokio::select! {
            result = work => result,
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }

    /// Download into `folder`, named after the digest. A partial file from an earlier
    /// attempt is continued. `progress` receives the bytes that are there so far.
    pub async fn file(
        &self,
        exec: &Exec,
        address: &str,
        sha256: ContentHash,
        size: u64,
        folder: &Path,
        ctl: &Ctl,
        progress: impl Fn(u64),
    ) -> Result<PathBuf> {
        let url = self.url(address)?;
        let done = folder.join(sha256.to_string());
        let part = done.with_extension("part");
        let (ready, target) = (done.clone(), folder.to_owned());
        let present = exec
            .disk(ctl, move || {
                if !crate::unpack::directory(&target)? {
                    std::fs::create_dir_all(target)?;
                }
                Ok(ready.is_file())
            })
            .await?;
        // A complete file was verified when it got its name, but time has passed.
        if present {
            match self.verify(exec, &done, sha256, ctl).await {
                Ok(()) => {
                    progress(size);
                    return Ok(done);
                }
                Err(e) if e.kind() == ErrorKind::Integrity => {
                    tokio::fs::remove_file(&done).await?;
                }
                Err(e) => return Err(e),
            }
        }
        let mut attempt = 0;
        loop {
            attempt += 1;
            let resumed = tokio::fs::metadata(&part).await.map_or(0, |m| m.len());
            let result = async {
                tokio::select! {
                    result = self.receive(&url, &part, size, &progress) => result?,
                    () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                }
                self.verify(exec, &part, sha256, ctl).await
            }
            .await;
            match result {
                Ok(()) => {
                    tokio::fs::rename(&part, &done).await?;
                    return Ok(done);
                }
                Err(e) if e.kind() == ErrorKind::Integrity => {
                    tokio::fs::remove_file(&part).await?;
                    // The first half may come from an older file at the same address.
                    if resumed == 0 || attempt >= ATTEMPTS {
                        return Err(e.key("error-download-damaged"));
                    }
                }
                Err(e)
                    if e.kind() != ErrorKind::Offline
                        && e.kind().is_transient()
                        && attempt < ATTEMPTS =>
                {
                    tracing::debug!("download interrupted, trying again: {e:#}");
                    let pause = Duration::from_millis(400 << attempt);
                    tokio::select! {
                        () = tokio::time::sleep(pause) => {}
                        () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn receive(
        &self,
        url: &Url,
        part: &Path,
        size: u64,
        progress: &impl Fn(u64),
    ) -> Result<()> {
        let mut have = match tokio::fs::symlink_metadata(part).await {
            Ok(meta) => {
                ensure!(
                    meta.is_file(),
                    Integrity,
                    "{} is not a file",
                    part.display()
                );
                meta.len()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
        if have > size {
            tokio::fs::remove_file(part).await?;
            have = 0;
        }
        progress(have);
        if have == size {
            // An empty release file still needs a file to verify and publish.
            if size == 0 {
                tokio::fs::write(part, []).await?;
            }
            return Ok(());
        }
        let mut request = self.client.get(url.clone());
        if have > 0 {
            request = request.header(header::RANGE, format!("bytes={have}-"));
        }
        self.online()?;
        let mut response = request.send().await.map_err(network)?;
        status(response.status())?;
        let continues = response.status() == StatusCode::PARTIAL_CONTENT
            && response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with(&format!("bytes {have}-")));
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create(true);
        if have > 0 && continues {
            options.append(true);
        } else {
            // The server starts over, so do we.
            options.truncate(true);
            have = 0;
        }
        let mut file = tokio::io::BufWriter::with_capacity(1 << 20, options.open(part).await?);
        let result = async {
            while let Some(piece) = response.chunk().await.map_err(network)? {
                self.online()?;
                have += piece.len() as u64;
                ensure!(have <= size, Integrity, "longer than it should be");
                file.write_all(&piece).await?;
                progress(have);
            }
            Ok(())
        }
        .await;
        // What arrived is kept, whatever happened after it.
        file.flush().await?;
        file.get_ref().sync_all().await?;
        result?;
        if have < size {
            bail!(Network, "the connection ended early");
        }
        Ok(())
    }

    async fn verify(&self, exec: &Exec, path: &Path, sha256: ContentHash, ctl: &Ctl) -> Result<()> {
        let (path, inner) = (path.to_owned(), ctl.clone());
        exec.disk(ctl, move || {
            ensure!(
                std::fs::symlink_metadata(&path)?.is_file(),
                Integrity,
                "{} is not a file",
                path.display()
            );
            let (found, _) = crate::unpack::digest_file(&path, &inner)?;
            ensure!(
                found == sha256,
                Integrity,
                "SHA-256 is {found}, expected {sha256}"
            );
            Ok(())
        })
        .await
    }
}
fn network(e: reqwest::Error) -> Error {
    let kind = if e.is_timeout() {
        ErrorKind::Timeout
    } else {
        ErrorKind::Network
    };
    // Addresses can carry tokens after a redirect, and errors end up in the log.
    Error::from_cause(kind, e.without_url())
}
fn status(status: StatusCode) -> Result<()> {
    match status.as_u16() {
        200..=299 => Ok(()),
        404 | 410 => bail!(NotFound, "the server no longer has the file"),
        429 => bail!(RateLimited, "the server asks to slow down"),
        500..=599 => bail!(Network, "the server answered {status}"),
        _ => bail!(Unsupported, "the server answered {status}"),
    }
}
