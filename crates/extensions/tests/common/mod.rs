//! A temporary profile with the real runtime.
#![allow(dead_code, reason = "each test program uses a part")]

use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use sumiya_core::{Ctl, PackageName, Paths, Priority, SourceGateway, SourceId};
use sumiya_database::Database;
use sumiya_exec::{Exec, ExecConfig, Subscription};
use sumiya_extensions::{Extensions, Http};
use sumiya_jvm::{JvmRuntime, Limits, Pool, PoolConfig};

pub const KEY: &str = "9add655a78e96c4ec7a53ef89dccb557cb5d767489fac5e785d671a5a75d4da2";
pub const INDEX: &str = "https://github.com/keiyoushi/extensions/raw/repo/index.pb";
pub const PREFIX: &str = "eu.kanade.tachiyomi.extension.";

pub struct Profile {
    pub exec: Exec,
    pub db: Database,
    pub paths: Paths,
    pub extensions: Extensions,
    pub events: Subscription,
    _dir: tempfile::TempDir,
}
pub fn now() -> Ctl {
    Ctl::new(Priority::Visible).timeout(Duration::from_secs(60))
}
pub fn package(short: &str) -> PackageName {
    PackageName(format!("{PREFIX}{short}"))
}
impl Profile {
    pub fn new() -> Self {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_writer(std::io::stderr)
            .try_init();
        Self::in_folder(tempfile::tempdir().unwrap())
    }
    pub fn in_folder(dir: tempfile::TempDir) -> Self {
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let paths = Paths::single(dir.path());
        let db = Database::open(&paths.database()).unwrap();
        let runtime = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("runtime");
        let pool = Pool::new(
            &exec,
            Some(JvmRuntime::in_folder(&runtime)),
            PoolConfig {
                program: env!("CARGO_BIN_EXE_extension-host").into(),
                args: vec!["--jvm".into()],
                homes: paths.jvm(),
                // Shared, so that classes are prepared once for all tests.
                cache: PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("jvm-tests"),
                limits: Limits::default(),
            },
        );
        let http = Http::new(&exec, &db).unwrap();
        let events = exec.bus().subscribe(None);
        Self {
            extensions: Extensions::new(&exec, &db, &paths, &pool, &http).unwrap(),
            exec,
            db,
            paths,
            events,
            _dir: dir,
        }
    }
    pub async fn install(&self, short: &str) -> Vec<SourceId> {
        let x = &self.extensions;
        let repo = match x.repositories().unwrap().first() {
            Some(repo) => repo.id,
            None => x.add_repository(INDEX, KEY, &now()).await.unwrap().id,
        };
        let one = x
            .install(repo, &package(short), &|_| {}, &now())
            .await
            .unwrap();
        one.sources.iter().map(|s| s.id).collect()
    }
    pub fn source(&self, language: &str) -> SourceId {
        let all = self.extensions.sources().unwrap();
        all.iter().find(|s| s.language == language).unwrap().id
    }
    pub fn end(self) {
        self.exec
            .block_on(self.extensions.pool().forget_containers())
            .unwrap();
        assert!(self.exec.shutdown(Duration::from_secs(12)));
    }
}
