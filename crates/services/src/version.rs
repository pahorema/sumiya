//! Newer versions of the application itself.
use crate::App;
use std::{
    path::PathBuf,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};
use sumiya_components::{Applied, Available, Installation, PublicKey};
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

/// A rollback changes the program for every profile. Never replace the reader's
/// current library with a copy made before the upgrade.
fn can_return(base: &std::path::Path, previous: &Installation) -> Result<()> {
    use sumiya_database::{Connection, rusqlite::OpenFlags};
    if (previous.version.major, previous.version.minor) >= (0, 4) {
        return Ok(());
    }
    let profiles = sumiya_sync::Profiles::new(base);
    for profile in profiles.list()? {
        let path = profiles.paths(&profile)?.database();
        if path.try_exists()? {
            let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let schema: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if schema > 9 {
                return Err(Error::new(
                    ErrorKind::Unsupported,
                    format!("{} cannot open schema {schema}", previous.version),
                )
                .key("error-update-profile"));
            }
        }
    }
    Ok(())
}

/// The first thing at every start: put a downloaded update in place, or take back one
/// that does not work. If it says something, start again and leave.
pub fn swap_pending(
    base: &std::path::Path,
    report: impl FnOnce(&Error),
) -> Result<Option<Applied>> {
    // A build without a key has never downloaded anything.
    match PublicKey::built_in() {
        Some(key) => sumiya_components::swap_pending(
            &installation()?,
            Some(&key),
            |previous| can_return(base, previous),
            report,
        ),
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
        self.components().fetcher().online()?;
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
                    self.components().fetcher(),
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
        self.components().fetcher().online()?;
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
                    self.components().fetcher(),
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
        let base = self.paths().base().to_owned();
        self.exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                sumiya_components::rollback(&installation()?.folder, |previous| {
                    can_return(&base, previous)
                })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_version_must_be_able_to_open_every_profile() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let profiles = sumiya_sync::Profiles::new(base);
        let another = profiles.create("Second").unwrap();
        let path = profiles.paths(&another).unwrap().database();
        let db = sumiya_database::Connection::open(&path).unwrap();
        db.pragma_update(None, "user_version", 9).unwrap();
        let mut previous = Installation {
            folder: base.into(),
            version: "0.3.4".parse().unwrap(),
        };
        can_return(base, &previous).unwrap();
        db.pragma_update(None, "user_version", 10).unwrap();
        assert_eq!(
            can_return(base, &previous).unwrap_err().message_key(),
            "error-update-profile"
        );
        previous.version = "0.4.0".parse().unwrap();
        can_return(base, &previous).unwrap();
    }

    #[test]
    fn offline_mode_blocks_update_checks_downloads_and_installing_parts() {
        let b = crate::testing::Bench::new(0);
        b.app.change_settings(|s| s.network.offline = true);
        for result in [
            b.run(b.app.check_update()),
            b.run(b.app.download_update()),
            b.run(b.app.install_component("bridge")),
        ] {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::Offline);
        }
        assert!(matches!(b.app.update(), Update::Unknown));
    }
}
