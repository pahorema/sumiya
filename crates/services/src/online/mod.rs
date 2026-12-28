//! Everything that comes from the network: extensions and what their sources offer, the
//! public catalogue, and the parts that have to be installed before any of it works.
mod art;
mod browse;
mod discover;
#[cfg(feature = "fake-sources")]
pub mod fake;
mod install;
mod probe;
mod search;

pub use browse::{Extension, FilterSet, Footing, Known, Listing, Peek, SourcesView, takes};
pub use discover::{DiscoverChoice, Mixed, Related, Row, genres_in};
pub use install::Installing;
pub use probe::{Probe, Step};
pub use search::{Answer, FoundAs, Offer, Wanted, Work, progress};
pub use sumiya_jvm::{Isolation, WorkerState};

use crate::App;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_components::{Components, PackageSource, PublicKey, Trust};
use sumiya_core::{
    ComponentPhase, Ctl, Event, PackageName, Paths, Priority, Result, SourceGateway,
};
use sumiya_database::Database;
use sumiya_exec::Exec;
use sumiya_extensions::{Extensions, Http};
use sumiya_jvm::{JvmRuntime, Limits, Pool, PoolConfig};
use sumiya_library::Library;
use sumiya_metadata::{AniList, Enricher, GlobalSearch};

/// The packages made by the releases of Sumiya itself, with their signed list.
const PACKAGES: &str = "https://github.com/pahorema/sumiya/releases/download/components-1";
/// The component to ask for: it brings the other two with it.
pub const ONLINE_PART: &str = "bridge";
/// Everything extensions need to run.
const JAVA_PARTS: [&str; 3] = ["java", "suwayomi", ONLINE_PART];

pub(crate) struct Online {
    extensions: Extensions,
    components: Components,
    catalogue: AniList,
    search: Arc<GlobalSearch>,
    enricher: Enricher,
    gateway: Arc<dyn SourceGateway>,
    installs: Mutex<BTreeMap<PackageName, install::Running>>,
    /// What each part was doing when last heard of.
    phases: Mutex<HashMap<String, ComponentPhase>>,
    #[cfg(feature = "fake-sources")]
    fake: Option<Arc<fake::Fake>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
/// What extensions run on, if the parts for it are installed.
#[cfg(not(target_os = "android"))]
fn runtime(components: &Components) -> Option<JvmRuntime> {
    let parts = components.java()?;
    Some(JvmRuntime::new(
        &parts.home,
        vec![parts.shim, parts.apksig_jar, parts.compat_jar],
    ))
}
/// Android has it, and the application brings the rest.
#[cfg(target_os = "android")]
fn runtime(_: &Components) -> Option<JvmRuntime> {
    Some(JvmRuntime)
}

impl Online {
    pub fn open(
        exec: &Exec,
        db: &Database,
        paths: &Paths,
        library: &Library,
        settings: &sumiya_tracking::SettingsSource,
        anilist: &Arc<Mutex<Option<std::time::Instant>>>,
    ) -> Result<Self> {
        let program = std::env::current_exe()?;
        // A portable copy may have another name. After an aborted update on Linux,
        // however, the running inode can already have been unlinked.
        let program = if program.exists() {
            program
        } else {
            crate::program()?
        };
        let bundled = program
            .parent()
            .map(|folder: &std::path::Path| folder.join("runtime"));
        let key = PublicKey::built_in();
        let trust = Trust {
            packages: key
                .is_some()
                .then(|| PackageSource::Url(PACKAGES.to_owned())),
            key,
        };
        let current = settings.clone();
        let components = Components::new(
            exec.clone(),
            paths,
            bundled,
            trust,
            sumiya_ai::components()?,
            sumiya_components::Fetcher::new()?.with_offline(move || current().network.offline),
        )?;
        let config = PoolConfig {
            program,
            args: vec!["--jvm".into()],
            homes: paths.jvm(),
            cache: paths.cache(),
            limits: Limits::default(),
        };
        let java = runtime(&components);
        // Extensions that do not exist have nothing to run.
        #[cfg(feature = "fake-sources")]
        let java = java.filter(|_| fake::Mood::wanted().is_none());
        let pool = Pool::new(exec, java, config);
        let http = Http::new(exec, db)?;
        let extensions = Extensions::new(exec, db, paths, &pool, &http)?;
        let gateway: Arc<dyn SourceGateway> = Arc::new(extensions.clone());
        let catalogue = AniList::new(db.clone(), exec.clone(), settings.clone(), anilist.clone())?;
        #[cfg(feature = "fake-sources")]
        let (fake, gateway, catalogue) = match fake::Mood::wanted() {
            Some(mood) => {
                let own = library
                    .summaries(&Default::default())?
                    .into_iter()
                    .take(400)
                    .collect();
                let fake = Arc::new(fake::Fake::new(extensions.clone(), own, mood));
                let catalogue = AniList::at(
                    &fake::catalogue(exec)?,
                    db.clone(),
                    exec.clone(),
                    settings.clone(),
                    anilist.clone(),
                )?;
                (
                    Some(fake.clone()),
                    fake as Arc<dyn SourceGateway>,
                    catalogue,
                )
            }
            None => (None, gateway, catalogue),
        };
        Ok(Self {
            search: Arc::new(GlobalSearch::new(gateway.clone())),
            enricher: Enricher::new(library.clone(), catalogue.clone()),
            installs: Mutex::default(),
            phases: Mutex::default(),
            extensions,
            components,
            catalogue,
            gateway,
            #[cfg(feature = "fake-sources")]
            fake,
        })
    }
    pub fn gateway(&self) -> Arc<dyn SourceGateway> {
        self.gateway.clone()
    }
    pub fn components(&self) -> &Components {
        &self.components
    }
}

impl App {
    /// Repositories, installed extensions and their sources.
    pub fn extensions(&self) -> &Extensions {
        &self.0.online.extensions
    }
    /// Parts that are installed only when wanted.
    pub fn components(&self) -> &Components {
        &self.0.online.components
    }
    /// The public catalogue. Everyone shares this one, so that all keep to its limits.
    pub fn catalogue(&self) -> &AniList {
        &self.0.online.catalogue
    }
    pub fn global_search(&self) -> &Arc<GlobalSearch> {
        &self.0.online.search
    }
    pub fn enricher(&self) -> &Enricher {
        &self.0.online.enricher
    }
    /// Whether extensions can run at all: their component is installed. Cheap.
    pub fn is_online_ready(&self) -> bool {
        #[cfg(feature = "fake-sources")]
        if let Some(fake) = self.fake() {
            return fake.is_ready();
        }
        self.extensions().pool().is_available()
    }
    /// What a part is doing, if it was heard of since the start. Cheap.
    pub fn component_phase(&self, id: &str) -> Option<ComponentPhase> {
        lock(&self.0.online.phases).get(id).cloned()
    }
    /// Install a part and whatever it needs. Progress comes as [`Event::Component`].
    pub async fn install_component(&self, id: &str) -> Result<()> {
        if !self.components().local_package(id) {
            self.components().fetcher().online()?;
        }
        let ctl = Ctl::new(Priority::Visible).cancel_with(self.exec().stopping().child_token());
        // Shown from the press on: the first news comes only after a look at the disk.
        self.phase(id, Some(ComponentPhase::Downloading { bytes: 0, total: 0 }));
        let result = self.components().install(id, &ctl).await;
        if let Err(e) = &result {
            self.phase(
                id,
                (!e.is_cancelled()).then(|| ComponentPhase::Failed(e.clone())),
            );
        }
        result
    }
    fn phase(&self, id: &str, phase: Option<ComponentPhase>) {
        let mut phases = lock(&self.0.online.phases);
        match phase {
            Some(phase) => phases.insert(id.to_owned(), phase),
            None => phases.remove(id),
        };
        drop(phases);
        self.exec().emit(Event::Task);
    }
    /// What the installation of the online parts is doing, if one is running. Cheap.
    pub fn online_install(&self) -> Option<ComponentPhase> {
        let phases = lock(&self.0.online.phases);
        let running = |p: &&ComponentPhase| {
            matches!(
                p,
                ComponentPhase::Downloading { .. }
                    | ComponentPhase::Verifying
                    | ComponentPhase::Installing
            )
        };
        // The part being fetched says more than the one waiting for it.
        let waiting =
            |p: &ComponentPhase| matches!(p, ComponentPhase::Downloading { total: 0, .. });
        JAVA_PARTS
            .iter()
            .filter_map(|id| phases.get(*id))
            .filter(running)
            .min_by_key(|p| waiting(p))
            .cloned()
    }
    /// Whether extensions need this part.
    pub fn is_online_part(&self, id: &str) -> bool {
        JAVA_PARTS.contains(&id)
    }
    /// Bytes on disk the online parts take.
    pub fn online_size(&self) -> u64 {
        let catalogue = self.components().catalogue();
        JAVA_PARTS
            .iter()
            .filter_map(|id| catalogue.part(id))
            .map(|p| p.size)
            .sum()
    }
    /// Remove a part. Extensions stop first when it is one of theirs: Windows does not
    /// delete files in use.
    pub async fn remove_component(&self, id: &str) -> Result<()> {
        let ctl = Ctl::new(Priority::Visible);
        if JAVA_PARTS.contains(&id) {
            if self.extensions().pool().set_runtime(None).await {
                self.exec().emit(Event::Extensions);
            }
        } else if let Some(gpu) = self.gpu() {
            // Networks and libraries that are open cannot be deleted.
            gpu.engine.release(&ctl).await?;
        }
        let result = self.components().remove(id, &ctl).await;
        if JAVA_PARTS.contains(&id) {
            self.find_runtime().await;
        }
        result
    }
    async fn find_runtime(&self) {
        let components = self.components().clone();
        let found = self
            .exec()
            .disk(&Ctl::new(Priority::Visible), move || {
                Ok(runtime(&components))
            })
            .await;
        if let Ok(runtime) = found
            && self.extensions().pool().set_runtime(runtime).await
        {
            self.exec().emit(Event::Extensions);
        }
    }

    pub(crate) fn start_online(&self) {
        self.extensions().start();
        let app = self.clone();
        self.exec().service("components", move |stop| async move {
            let bell = Arc::new(tokio::sync::Notify::new());
            let ring = bell.clone();
            let events = app
                .exec()
                .bus()
                .subscribe_to(Some(Arc::new(move || ring.notify_one())), |event| {
                    matches!(event, Event::Component { .. })
                });
            loop {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = bell.notified() => {}
                }
                let (mut changed, mut others) = (false, false);
                for event in events.drain() {
                    if let Event::Component { id, phase } = event {
                        let settled =
                            matches!(phase, ComponentPhase::Ready | ComponentPhase::Removed);
                        changed |= settled && JAVA_PARTS.contains(&id.as_str());
                        others |= settled && !JAVA_PARTS.contains(&id.as_str());
                        lock(&app.0.online.phases).insert(id, phase);
                    }
                }
                if changed {
                    app.find_runtime().await;
                }
                if others {
                    app.look_at_parts().await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_exec::ExecConfig;

    /// What the components leave on the disk is where the extension host looks for it, on
    /// the system this runs on.
    #[test]
    fn the_host_finds_the_java_of_the_components() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("runtime");
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let paths = Paths::single(dir.path());
        let components = Components::new(
            exec,
            &paths,
            Some(folder.clone()),
            Trust::default(),
            Vec::new(),
            sumiya_components::Fetcher::new().unwrap(),
        )
        .unwrap();
        for id in JAVA_PARTS {
            for file in components.catalogue().part(id).unwrap().proof() {
                let file = folder.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, "x").unwrap();
            }
        }
        let found = runtime(&components).unwrap();
        assert!(found.jvm_dll.starts_with(&folder), "{found:?}");
        assert!(found.is_present(), "{found:?}");
        assert!(found.dll_dirs.iter().all(|d| d.is_dir()), "{found:?}");
    }
}
