//! Newer versions of the application itself.
use crate::App;
use std::{
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};
use sumiya_components::{Applied, Available, Fetcher, Installation, PublicKey};
use sumiya_core::{Context, Ctl, Error, ErrorKind, Event, Priority, Result};

/// Where releases are published.
pub const RELEASES: &str = "https://github.com/pahorema/sumiya/releases";

/// How far an update of the application is.
#[derive(Clone, Debug, Default)]
pub enum Update {
    /// Nobody asked yet.
    #[default]
    Unknown,
    Checking,
    /// This is the newest version.
    Newest,
    Available(Box<Available>),
    /// Bytes done and in all.
    Downloading(u64, u64),
    /// In place at the next start.
    Ready(String),
    Failed(Error),
}
#[derive(Default)]
pub(crate) struct Updates(Mutex<Update>);
impl Updates {
    fn lock(&self) -> MutexGuard<'_, Update> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Where new versions are prepared: beside the executable, to take its place.
#[cfg(not(target_os = "android"))]
fn folder() -> Result<PathBuf> {
    let program = std::env::current_exe()?;
    Ok(program
        .parent()
        .or_kind(ErrorKind::Internal, "folder of the program")?
        .to_owned())
}
/// The system keeps the application where nobody else writes: a new version only waits here
/// to be handed over.
#[cfg(target_os = "android")]
fn folder() -> Result<PathBuf> {
    Ok(sumiya_platform::activity::cache_folder()?.join("update"))
}
/// This copy of the application: its folder and its version.
pub(crate) fn installation() -> Result<Installation> {
    Ok(Installation {
        folder: folder()?,
        version: env!("CARGO_PKG_VERSION")
            .parse()
            .or_kind(ErrorKind::Internal, "own version")?,
    })
}
/// The first thing at every start: put a downloaded update in place, or take back one
/// that does not work. If it says something, start again and leave.
pub fn swap_pending() -> Result<Option<Applied>> {
    // A build without a key has never downloaded anything.
    match PublicKey::built_in() {
        Some(key) => sumiya_components::swap_pending(&installation()?, Some(&key)),
        None => Ok(None),
    }
}

impl App {
    /// Whether this copy can update itself at all. One that a package of the distribution
    /// put in place belongs to the administrator, and is updated with everything else.
    pub fn can_update(&self) -> bool {
        static OURS: LazyLock<bool> = LazyLock::new(|| {
            cfg!(any(windows, target_os = "android"))
                || installation().is_ok_and(|copy| tempfile::tempfile_in(copy.folder).is_ok())
        });
        PublicKey::built_in().is_some() && *OURS
    }
    pub fn update(&self) -> Update {
        self.0.updates.lock().clone()
    }
    fn say_update(&self, update: Update) {
        *self.0.updates.lock() = update;
        self.exec().emit(Event::Task);
    }
    fn feed(&self) -> String {
        let own = self.settings().updates.feed.clone();
        if own.trim().is_empty() {
            format!("{RELEASES}/latest/download")
        } else {
            own
        }
    }
    /// Ask whether there is a newer version. Nothing is downloaded.
    pub async fn check_update(&self) -> Result<()> {
        if matches!(self.update(), Update::Downloading(..) | Update::Ready(_)) {
            return Ok(());
        }
        self.say_update(Update::Checking);
        let work = async {
            let ctl = Ctl::new(Priority::Background);
            let key = PublicKey::built_in();
            let found = installation()?
                .check(
                    &self.feed(),
                    key.as_ref(),
                    self.exec(),
                    &Fetcher::new()?,
                    &ctl,
                )
                .await?;
            Ok::<_, Error>(found)
        };
        match work.await {
            Ok(Some(found)) => self.say_update(Update::Available(Box::new(found))),
            Ok(None) => self.say_update(Update::Newest),
            Err(e) => {
                self.say_update(Update::Failed(e.clone()));
                return Err(e);
            }
        }
        Ok(())
    }
    /// Download what changed. The swap happens at the next start.
    pub async fn download_update(&self) -> Result<()> {
        let Update::Available(found) = self.update() else {
            return Ok(());
        };
        self.say_update(Update::Downloading(0, found.size));
        let app = self.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.exec().stopping().child_token());
        let work = async {
            installation()?
                .download(
                    &found,
                    self.exec(),
                    &Fetcher::new()?,
                    &ctl,
                    move |done, total| {
                        app.say_update(Update::Downloading(done, total));
                    },
                )
                .await
        };
        match work.await {
            Ok(()) => {
                self.say_update(Update::Ready(found.manifest.version.to_string()));
                Ok(())
            }
            Err(e) => {
                self.say_update(Update::Failed(e.clone()));
                Err(e)
            }
        }
    }
    /// Hand the downloaded version over to the system, which asks the person first. When
    /// they agree it ends this process: what comes back is a refusal, or a change of mind.
    #[cfg(target_os = "android")]
    pub async fn install_update(&self) -> Result<()> {
        let package = self
            .exec()
            .disk(&Ctl::new(Priority::Visible), || {
                installation()?.package(PublicKey::built_in().as_ref())
            })
            .await
            // The system may have emptied the cache meanwhile: it can be downloaded again.
            .inspect_err(|e| self.say_update(Update::Failed(e.clone())))?;
        self.save_reading_places();
        let (say, hear) = tokio::sync::oneshot::channel();
        sumiya_platform::activity::install(&package, move |refused| {
            let _ = say.send(refused);
        })?;
        match hear.await {
            Ok(Some(why)) => Err(Error::new(ErrorKind::Unsupported, why).key("error-update-swap")),
            _ => Ok(()),
        }
    }
    /// Go back to the version before the last update, at the next start.
    pub async fn return_to_previous(&self) -> Result<Applied> {
        self.exec()
            .disk(&Ctl::new(Priority::Visible), || {
                sumiya_components::rollback(&installation()?.folder)
            })
            .await
    }
    /// The window is up, so this version works.
    pub fn confirm_version(&self) {
        let exec = self.exec().clone();
        self.exec().spawn(async move {
            let done = exec
                .disk(&Ctl::new(Priority::Background), || {
                    let here = installation()?;
                    if cfg!(target_os = "android") {
                        here.tidy()
                    } else {
                        sumiya_components::confirm(&here.folder)
                    }
                })
                .await;
            if let Err(e) = done {
                tracing::warn!("confirming the version: {e:#}");
            }
        });
    }
}
