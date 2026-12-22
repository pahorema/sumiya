//! Installations under way. They belong to the application: the page that started one can
//! close and find it again later.
use super::lock;
use crate::App;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sumiya_core::{
    CancellationToken, Ctl, Error, ErrorKind, Event, PackageName, Priority, RepoId, Result,
};
use sumiya_extensions::{Installed, Phase, Removal, RepoPreview};

/// Hears of every step of an installation.
pub(super) type Step = dyn Fn(Phase) + Send + Sync;

/// How far an installation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installing {
    /// Others come first: one at a time.
    Waiting,
    Downloading {
        bytes: u64,
        total: Option<u64>,
    },
    /// The signature is being compared with the key of the repository.
    Verifying,
    /// Its code runs for the first time.
    Loading,
}
impl From<Phase> for Installing {
    fn from(p: Phase) -> Self {
        match p {
            Phase::Downloading { bytes, total } => Self::Downloading { bytes, total },
            Phase::Verifying => Self::Verifying,
            Phase::Loading => Self::Loading,
        }
    }
}
pub(crate) struct Running {
    now: Installing,
    cancel: CancellationToken,
    told: Instant,
}

/// Takes the installation off the list however it ends.
struct Ticket(App, PackageName);
impl Drop for Ticket {
    fn drop(&mut self) {
        lock(&self.0.0.online.installs).remove(&self.1);
        self.0.exec().emit(Event::Task);
    }
}

impl App {
    /// What is being installed right now. Cheap: views call it.
    pub fn installing(&self, package: &PackageName) -> Option<Installing> {
        lock(&self.0.online.installs).get(package).map(|r| r.now)
    }
    pub fn is_installing(&self) -> bool {
        !lock(&self.0.online.installs).is_empty()
    }
    pub fn stop_install(&self, package: &PackageName) {
        if let Some(running) = lock(&self.0.online.installs).get(package) {
            running.cancel.cancel();
        }
    }
    fn reserve(&self, package: &PackageName) -> Result<(Ticket, CancellationToken)> {
        let cancel = self.exec().stopping().child_token();
        let mut list = lock(&self.0.online.installs);
        if list.contains_key(package) {
            return Err(Error::new(
                ErrorKind::Busy,
                format!("{package} is already being installed"),
            ));
        }
        let running = Running {
            now: Installing::Waiting,
            cancel: cancel.clone(),
            told: Instant::now(),
        };
        list.insert(package.clone(), running);
        drop(list);
        self.exec().emit(Event::Task);
        Ok((Ticket(self.clone(), package.clone()), cancel))
    }
    /// Install an extension, or bring it to the version its repository offers. Every step
    /// is announced with [`Event::Task`].
    pub async fn install_extension(
        &self,
        repo: RepoId,
        package: &PackageName,
    ) -> Result<Installed> {
        let (ticket, cancel) = self.reserve(package)?;
        self.install_booked(repo, &ticket, cancel).await
    }
    async fn install_booked(
        &self,
        repo: RepoId,
        ticket: &Ticket,
        cancel: CancellationToken,
    ) -> Result<Installed> {
        let (app, package) = (self.clone(), ticket.1.clone());
        let tell = move |phase: Phase| {
            let mut due = false;
            if let Some(running) = lock(&app.0.online.installs).get_mut(&package) {
                let next = Installing::from(phase);
                // A new step at once, bytes ten times a second.
                due = std::mem::discriminant(&running.now) != std::mem::discriminant(&next)
                    || running.told.elapsed() >= Duration::from_millis(100);
                running.now = next;
                if due {
                    running.told = Instant::now();
                }
            }
            if due {
                app.exec().emit(Event::Task);
            }
        };
        let ctl = Ctl::new(Priority::Visible).cancel_with(cancel);
        self.run_install(repo, &ticket.1, &tell, &ctl).await
    }
    async fn run_install(
        &self,
        repo: RepoId,
        package: &PackageName,
        tell: &Step,
        ctl: &Ctl,
    ) -> Result<Installed> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            fake.install(self.database(), repo, package, tell, ctl)
                .await?;
            self.exec().emit(Event::Extensions);
            let all = self.extensions().installed()?;
            return all
                .into_iter()
                .find(|i| i.package == *package)
                .ok_or_else(|| Error::new(ErrorKind::NotFound, "made up"));
        }
        self.extensions().install(repo, package, tell, ctl).await
    }

    /// Read a repository without trusting it yet.
    pub async fn preview_repository(&self, url: &str, ctl: &Ctl) -> Result<RepoPreview> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            return fake.preview(url, ctl).await;
        }
        self.extensions().preview(url, ctl).await
    }
    /// Trust a repository, by the fingerprint the reader has seen.
    pub async fn add_repository(&self, preview: &RepoPreview, ctl: &Ctl) -> Result<()> {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            fake.add(self.database(), preview).await?;
            self.exec().emit(Event::Extensions);
            return Ok(());
        }
        self.extensions()
            .add_repository(&preview.url, &preview.fingerprint, ctl)
            .await
            .map(drop)
    }
    /// Remove a repository together with the extensions that came from it. Their settings
    /// stay, so that installing them again finds everything as it was.
    pub async fn remove_repository(&self, repo: RepoId) -> Result<()> {
        let ctl = Ctl::new(Priority::Visible);
        let extensions = self.extensions().clone();
        let own: Vec<PackageName> = self
            .exec()
            .disk(&ctl, move || {
                Ok(extensions
                    .installed()?
                    .into_iter()
                    .filter(|i| i.repo == repo)
                    .map(|i| i.package)
                    .collect())
            })
            .await?;
        for package in own {
            self.extensions()
                .uninstall(&package, Removal::KeepSettings, &ctl)
                .await?;
        }
        let extensions = self.extensions().clone();
        self.exec()
            .disk(&ctl, move || extensions.remove_repository(repo))
            .await
    }
    /// Bring several extensions up to date, one after the other. A failure does not stop
    /// the rest.
    pub async fn update_extensions(
        &self,
        list: Vec<(RepoId, PackageName)>,
    ) -> Vec<(PackageName, Result<Installed>)> {
        let booked: Vec<_> = list
            .into_iter()
            .filter_map(|(repo, package)| {
                self.reserve(&package)
                    .ok()
                    .map(|(ticket, cancel)| (repo, Arc::new(ticket), cancel))
            })
            .collect();
        let mut out = Vec::new();
        for (repo, ticket, cancel) in booked {
            let result = self.install_booked(repo, &ticket, cancel).await;
            out.push((ticket.1.clone(), result));
        }
        out
    }
}
