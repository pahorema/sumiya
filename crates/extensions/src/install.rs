//! Installing, updating, going back and removing.
//!
//! A package is trusted because the key of its repository signed it, checked by a process
//! that runs none of its code. Then a new process loads it with the reader's own
//! settings; only if that works does it replace the version before, which is kept.
use crate::{
    Extensions,
    repos::{ContentWarning, LIBRARIES, Offer, key_changed},
    sources,
};
use serde::Serialize;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, Event, Notice, NoticeLevel, PackageName, Priority,
    RepoId, Result, SourceId, SourceInfo, Timestamp, ensure,
};
use sumiya_database::{Connection, OptionalExtension, params};
use sumiya_jvm::{Artifact, Candidate, LoadedSource};

const PACKAGE_LIMIT: u64 = 48 << 20;
const VERIFY: Duration = Duration::from_secs(120);

/// How far an installation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Downloading {
        bytes: u64,
        total: Option<u64>,
    },
    Verifying,
    /// Its code runs for the first time.
    Loading,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Previous {
    pub version: i64,
    pub version_name: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Installed {
    pub package: PackageName,
    pub repo: RepoId,
    pub name: String,
    pub version: i64,
    pub version_name: String,
    /// The installed interface, independent of the version now offered.
    pub library: String,
    pub supported: bool,
    pub warning: ContentWarning,
    pub enabled: bool,
    /// Stays at this version.
    pub pinned: bool,
    pub installed: Option<Timestamp>,
    /// Can be gone back to.
    pub previous: Option<Previous>,
    /// A newer, compatible version available for this installation.
    pub update: Option<Previous>,
    pub this_computer: bool,
    pub sources: Vec<SourceInfo>,
    /// Its files, and its settings, cookies and cache.
    pub code_bytes: u64,
    pub data_bytes: u64,
}
/// What happens to the settings and cookies of a removed extension. Titles, chapters
/// saved for offline reading and progress always stay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    KeepSettings,
    Everything,
}

struct Version {
    hash: String,
    classes: String,
    version: i64,
}

enum Intent {
    Install,
    Update,
    /// Do not apply a different update than the one the background check selected.
    Waiting {
        from: i64,
        to: i64,
        automatic: bool,
    },
}

impl Extensions {
    pub(crate) async fn exclusive(
        &self,
        package: &PackageName,
        ctl: &Ctl,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>> {
        tokio::select! {
            biased;
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
            open = self.door(package).write_owned() => Ok(open),
        }
    }

    async fn for_update(
        &self,
        package: &PackageName,
        automatic: bool,
        ctl: &Ctl,
    ) -> Result<tokio::sync::OwnedRwLockWriteGuard<()>> {
        if !automatic {
            return self.exclusive(package, ctl).await;
        }
        // A waiting writer would put a visible page behind the whole download batch.
        ctl.check()?;
        self.door(package)
            .try_write_owned()
            .map_err(|_| Error::new(ErrorKind::Busy, "the extension is in use"))
    }

    /// Install an extension or bring it to the version its repository offers.
    pub async fn install(
        &self,
        repo: RepoId,
        package: &PackageName,
        progress: &(dyn Fn(Phase) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Installed> {
        self.install_version(repo, package, Intent::Install, progress, ctl)
            .await
    }

    /// Update an installed extension, but do not reinstall it if it was removed
    /// while waiting its turn.
    pub async fn update(
        &self,
        repo: RepoId,
        package: &PackageName,
        progress: &(dyn Fn(Phase) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Installed> {
        self.install_version(repo, package, Intent::Update, progress, ctl)
            .await
    }

    async fn install_version(
        &self,
        repo: RepoId,
        package: &PackageName,
        intent: Intent,
        progress: &(dyn Fn(Phase) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Installed> {
        let automatic = matches!(
            intent,
            Intent::Waiting {
                automatic: true,
                ..
            }
        );
        let _alone = tokio::select! {
            alone = self.0.installing.lock() => alone,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        let name = package.clone();
        let (offer, previous) = self
            .disk(ctl, move |this| {
                let offer = this.offer(repo, &name)?;
                let previous = this.0.db.read(|db| acceptable(db, repo, &offer))?;
                match intent {
                    Intent::Install => {}
                    Intent::Update => {
                        let from = previous.or_kind(ErrorKind::NotFound, "not installed")?;
                        ensure!(from < offer.version, Conflict, "already up to date");
                    }
                    Intent::Waiting { from, to, .. } => {
                        ensure!(
                            previous == Some(from) && offer.version == to,
                            Conflict,
                            "the update is no longer current"
                        );
                    }
                }
                Ok((offer, previous))
            })
            .await?;
        let stage = self
            .disk(ctl, |this| {
                fs::create_dir_all(this.0.paths.extensions())?;
                this.0.pool.staging()
            })
            .await?;
        progress(Phase::Downloading {
            bytes: 0,
            total: None,
        });
        let apk = stage.path().join("source.apk");
        // Android runs the package itself.
        let jar = offer.jar.as_ref().filter(|_| !cfg!(target_os = "android"));
        let jar = jar.map(|_| stage.path().join("source.jar"));
        // Two files, one count.
        let before = AtomicU64::new(0);
        let tell = |bytes: u64, total: Option<u64>| {
            let before = before.load(Ordering::Relaxed);
            progress(Phase::Downloading {
                bytes: before + bytes,
                total: total.map(|t| before + t),
            });
        };
        let http = &self.0.http;
        http.download(&offer.apk, &apk, None, PACKAGE_LIMIT, &tell, ctl)
            .await?;
        before.store(fs::metadata(&apk)?.len(), Ordering::Relaxed);
        let mut published = None;
        if let (Some(url), Some(jar)) = (&offer.jar, &jar) {
            published = Some(
                http.download(url, jar, None, PACKAGE_LIMIT, &tell, ctl)
                    .await?,
            );
        }
        progress(Phase::Verifying);
        let candidate = Candidate {
            package: offer.package.clone(),
            version: offer.version,
            key: offer.key.clone(),
            apk,
            jar,
        };
        let verified = self
            .0
            .pool
            .verify(&candidate, &ctl.clone().timeout(VERIFY))
            .await?;
        // Kept under its digest before it is used. What was verified and what is copied is
        // the same: the digest of a published file was taken while it came in.
        // Nobody asks the extension anything while one version replaces another.
        let _open = self.for_update(package, automatic, ctl).await?;
        let (offer, at, pending) = self
            .disk(ctl, move |this| {
                // Checks made before downloading may no longer hold, including the
                // identity of the repository. Check before running any code.
                let current = this.0.db.read(|db| acceptable(db, repo, &offer))?;
                ensure!(current == previous, Conflict, "the installation changed");
                let (hash, pending) = this.keep_jar(&verified.jar, published)?;
                // A fresh installation cannot use a permission left by an earlier publisher.
                let at = Artifact {
                    package: offer.package.clone(),
                    jar: this.jar(hash),
                    hash,
                    classes: verified.classes,
                    this_computer: current.is_some()
                        && this.is_allowed_this_computer(&offer.package)?,
                };
                Ok((offer, at, pending))
            })
            .await?;
        progress(Phase::Loading);
        let loaded = self.0.pool.open(&at, ctl).await;
        let result = match loaded.and_then(|sources| ctl.check().map(|()| sources)) {
            Ok(sources) => {
                // Once the commit starts, the job owns the file until it finishes.
                self.disk(&Ctl::new(ctl.priority()), move |this| {
                    let _pending = pending;
                    this.activate(repo, &offer, previous, at.hash, &at.classes, &sources)
                })
                .await
            }
            Err(e) => {
                drop(pending);
                Err(e)
            }
        };
        if result.is_err() {
            // The version before, if any, is started again by the next request.
            self.0.pool.retire(package).await;
        }
        self.forget_answers(None);
        let name = package.clone();
        let done = self
            .disk(&Ctl::new(Priority::Visible), move |this| {
                this.reclaim();
                result?;
                this.installed_one(&name)
            })
            .await?;
        self.changed();
        Ok(done)
    }

    /// In another window a different package may be removed (and unused JARs
    /// reclaimed) while we are still trying out a version not yet in `install`.
    fn jar_lock(&self) -> Result<fs::File> {
        Ok(fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.paths.root().join("extensions.lock"))?)
    }

    /// Copy a verified JAR to its place. Keep the shared lock until activation.
    fn keep_jar(
        &self,
        from: &Path,
        expected: Option<ContentHash>,
    ) -> Result<(ContentHash, fs::File)> {
        let mut bytes = Vec::new();
        fs::File::open(from)?
            .take(2 * PACKAGE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= 2 * PACKAGE_LIMIT,
            Unsupported,
            "the package is too large"
        );
        let hash = ContentHash::of(&bytes);
        ensure!(
            expected.is_none_or(|e| e == hash),
            Integrity,
            "the package changed while it was verified"
        );
        let pending = self.jar_lock()?;
        pending.lock_shared()?;
        // Known to the cleaner before it exists: if the rest fails it goes away again.
        self.0.db.write(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO managed_jar VALUES(?)",
                [hash.to_string()],
            )?;
            Ok(())
        })?;
        let to = self.jar(hash);
        if !same_jar(&to, &bytes).unwrap_or(false) {
            let mut file = tempfile::NamedTempFile::new_in(self.0.paths.extensions())?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(&to).map_err(|e| Error::from(e.error))?;
        }
        Ok((hash, pending))
    }

    fn activate(
        &self,
        repo: RepoId,
        offer: &Offer,
        previous: Option<i64>,
        hash: ContentHash,
        classes: &str,
        loaded: &[LoadedSource],
    ) -> Result<()> {
        let package = offer.package.as_str();
        self.0.db.write(|tx| {
            ensure!(
                acceptable(tx, repo, offer)? == previous,
                Conflict,
                "the installation changed while trying the new version"
            );
            let row = params![
                package,
                repo.get(),
                offer.version,
                hash.to_string(),
                classes,
                offer.name,
                offer.version_name,
                offer.library,
                offer.warning
            ];
            // A trigger keeps the row this replaces as the version to go back to. Two
            // statements: `ON CONFLICT DO UPDATE` would also rule inside the triggers, where
            // a file that is already known would become an error.
            if previous.is_some() {
                tx.execute(
                    "UPDATE install SET version=?3,hash=?4,classes=?5,name=?6,version_name=?7,lib=?8,
                        warning=?9,installed=unixepoch() WHERE package=?1 AND repo=?2",
                    row,
                )?;
            } else {
                tx.execute(
                    "DELETE FROM setting WHERE key=?",
                    [crate::note("this-computer", &offer.package)],
                )?;
                tx.execute(
                    "INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name,lib,warning,installed)
                     VALUES(?1,?2,?3,?4,?5,'[]',?6,?7,?8,?9,unixepoch())",
                    row,
                )?;
            }
            sources::store(tx, package, loaded)?;
            tx.execute("DELETE FROM setting WHERE key IN (?,?)", [skipped(&offer.package), crashes(&offer.package)])?;
            Ok(())
        })
    }

    /// Bring every extension that is not pinned up to date. Goes on after a failure and
    /// returns what happened to each.
    pub async fn update_all(&self, ctl: &Ctl) -> Result<Vec<(PackageName, Result<Installed>)>> {
        self.update_waiting(false, ctl).await
    }
    /// Refresh stale catalogues. Only install updates if the reader chose to.
    pub async fn update_automatically(&self, ctl: &Ctl) -> Result<()> {
        self.refresh_old(ctl).await?;
        if !crate::lock(&self.0.settings).updates.extensions || !self.0.pool.is_available() {
            return Ok(());
        }
        let done = self.update_waiting(true, ctl).await?;
        let count = done.iter().filter(|(_, r)| r.is_ok()).count();
        if count > 0 {
            let notice =
                Notice::new(NoticeLevel::Info, "notice-extensions-updated").arg("count", count);
            self.0.exec.emit(Event::Notice(notice));
        }
        Ok(())
    }
    async fn update_waiting(
        &self,
        automatic: bool,
        ctl: &Ctl,
    ) -> Result<Vec<(PackageName, Result<Installed>)>> {
        let waiting: Vec<(i64, String, i64, i64)> = self
            .disk(ctl, |this| {
                this.0.db.read(|db| {
                    db.prepare_cached(
                        "SELECT i.repo,i.package,i.version,c.version FROM install i
                         JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package
                         WHERE c.version>i.version AND NOT i.pinned AND c.lib IN (?1,?2,?3)
                         ORDER BY i.name",
                    )?
                    .query_map(LIBRARIES, |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                    })?
                    .map(|r| Ok(r?))
                    .collect()
                })
            })
            .await?;
        let mut out = Vec::new();
        for (repo, package, from, version) in waiting {
            ctl.check()?;
            let package = PackageName(package);
            if automatic {
                let key = skipped(&package);
                let skip: Option<i64> = self.disk(ctl, move |this| this.0.db.get(&key)).await?;
                if skip == Some(version) || self.door(&package).try_write().is_err() {
                    continue;
                }
            }
            let result = self
                .install_version(
                    RepoId(repo),
                    &package,
                    Intent::Waiting {
                        from,
                        to: version,
                        automatic,
                    },
                    &|_| {},
                    ctl,
                )
                .await;
            if let Err(e) = &result {
                if e.is_cancelled() {
                    return Err(e.clone());
                }
                tracing::warn!(%package, "not updated: {e:#}");
                if automatic && e.kind() == ErrorKind::Busy {
                    continue;
                }
                let (name, error) = (package.clone(), e.clone());
                self.disk(ctl, move |this| this.failed_update(&name, version, &error))
                    .await?;
            }
            out.push((package, result));
        }
        Ok(out)
    }

    /// A broken package can be tried by hand. A changed installation, missing component
    /// or full disk says nothing about whether that version will work.
    fn failed_update(&self, package: &PackageName, version: i64, error: &Error) -> Result<()> {
        let db = &self.0.db;
        match error.kind() {
            ErrorKind::Load
            | ErrorKind::Integrity
            | ErrorKind::Unsupported
            | ErrorKind::Corrupt
            | ErrorKind::Invalid
            | ErrorKind::NotFound => {}
            ErrorKind::Conflict if error.message_key() == "error-extension-conflict" => {}
            ErrorKind::Worker => {
                let mut repeated = false;
                db.change_setting(&crashes(package), |seen: &mut (i64, u8)| {
                    *seen = (
                        version,
                        if seen.0 == version {
                            seen.1.saturating_add(1)
                        } else {
                            1
                        },
                    );
                    repeated = seen.1 >= 3;
                    true
                })?;
                if !repeated {
                    return Ok(());
                }
            }
            _ => return Ok(()),
        }
        db.set(&skipped(package), &version)
    }

    fn version(&self, package: &str, previous: bool) -> Result<Option<Version>> {
        let table = if previous { "predecessor" } else { "install" };
        self.0.db.read(|db| {
            Ok(db
                .prepare_cached(&format!(
                    "SELECT hash,classes,version FROM {table} WHERE package=?"
                ))?
                .query_row([package], |r| {
                    Ok(Version {
                        hash: r.get(0)?,
                        classes: r.get(1)?,
                        version: r.get(2)?,
                    })
                })
                .optional()?)
        })
    }

    /// Go back to the version before the last update.
    pub async fn roll_back(&self, package: &PackageName, ctl: &Ctl) -> Result<Installed> {
        let _open = self.exclusive(package, ctl).await?;
        self.swap(package, None, None, ctl).await?;
        self.changed();
        let name = package.clone();
        self.disk(&Ctl::new(ctl.priority()), move |this| {
            this.installed_one(&name)
        })
        .await
    }

    /// The installed version cannot be loaded: put the one before it in its place, if
    /// that one can be. None of the code of the broken one has run, so nothing is lost.
    pub(crate) async fn restore_previous(
        &self,
        broken: &Artifact,
        source: SourceId,
        ctl: &Ctl,
    ) -> bool {
        let Ok(_open) = self.exclusive(&broken.package, ctl).await else {
            return false;
        };
        // Another failing request may already have put a working version back.
        let Ok(current) = self.disk(ctl, move |this| this.artifact(source)).await else {
            return false;
        };
        if current != *broken {
            return current.package == broken.package;
        }
        let done = self
            .swap(&broken.package, Some(broken.hash), Some(source), ctl)
            .await;
        match done {
            Ok(name) => {
                let notice = Notice::new(NoticeLevel::Warning, "notice-extension-restored")
                    .arg("name", name);
                self.0.exec.emit(Event::Notice(notice));
                self.changed();
                true
            }
            Err(e) => {
                tracing::warn!(package = %broken.package, "no version to go back to: {e:#}");
                false
            }
        }
    }

    /// Replace the installed version by the one before. `failed` guards against undoing
    /// what another window installed meanwhile, `needed` against losing a source.
    async fn swap(
        &self,
        package: &PackageName,
        failed: Option<ContentHash>,
        needed: Option<SourceId>,
        ctl: &Ctl,
    ) -> Result<String> {
        let name = package.clone();
        let (now, before, at) = self
            .disk(ctl, move |this| {
                let now = this
                    .version(name.as_str(), false)?
                    .or_kind(ErrorKind::NotFound, "not installed")?;
                let before = this
                    .version(name.as_str(), true)?
                    .or_kind(ErrorKind::NotFound, "no version before this one")?;
                let at = this.artifact_of(name, &before.hash, before.classes.clone())?;
                Ok((now, before, at))
            })
            .await?;
        ensure!(
            failed.is_none_or(|f| f.to_string() == now.hash),
            Conflict,
            "another version was installed meanwhile"
        );
        let loaded = self.0.pool.open(&at, ctl).await?;
        ensure!(
            needed.is_none_or(|id| loaded.iter().any(|s| s.id == id)),
            NotFound,
            "the version before did not have this source"
        );
        ctl.check()?;
        let key = package.clone();
        let title = self.disk(&Ctl::new(ctl.priority()), move |this| {
            let title = this.restore(&key, &now, &before, &loaded)?;
            tracing::warn!(package = %key, from = now.version, to = before.version, "went back to the version before");
            this.reclaim();
            Ok(title)
        })
        .await?;
        self.forget_answers(None);
        Ok(title)
    }

    fn restore(
        &self,
        key: &PackageName,
        now: &Version,
        before: &Version,
        loaded: &[LoadedSource],
    ) -> Result<String> {
        self.0.db.write(|tx| {
                let changed = tx.execute(
                    "UPDATE install AS i SET (version,hash,classes,version_name,name,lib,warning,installed)=
                        (SELECT p.version,p.hash,p.classes,p.version_name,coalesce(p.name,i.name),
                            coalesce(p.lib,i.lib),coalesce(p.warning,i.warning),unixepoch()
                         FROM predecessor p WHERE p.package=i.package)
                     WHERE i.package=?1 AND i.hash=?2 AND i.version=?3 AND EXISTS(SELECT 1 FROM predecessor p
                        WHERE p.package=i.package AND p.repo=i.repo AND p.hash=?4 AND p.version=?5 AND p.version<i.version)",
                    params![key.as_str(), now.hash, now.version, before.hash, before.version],
                )?;
                ensure!(changed == 1, Conflict, "another version was installed meanwhile");
                tx.execute("DELETE FROM predecessor WHERE package=?", [key.as_str()])?;
                sources::store(tx, key.as_str(), loaded)?;
                // Not again by itself. A later version is welcome.
                tx.execute(
                    "INSERT INTO setting(key,value) VALUES(?,?)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![skipped(key), now.version.to_string()],
                )?;
                Ok(tx.query_row(
                    "SELECT iif(name='',package,name) FROM install WHERE package=?",
                    [key.as_str()],
                    |r| r.get::<_, String>(0),
                )?)
        })
    }

    /// Remove an extension. Titles and chapters from its sources stay in the library and
    /// find it again if it is installed later.
    pub async fn uninstall(
        &self,
        package: &PackageName,
        removal: Removal,
        ctl: &Ctl,
    ) -> Result<()> {
        let _open = self.exclusive(package, ctl).await?;
        self.0.pool.retire(package).await;
        ctl.check()?;
        // Do not honour cancellation between deleting the reader's settings and
        // removing the installation that used them.
        if removal == Removal::Everything {
            self.0.pool.forget(package).await?;
        }
        let name = package.clone();
        self.disk(&Ctl::new(ctl.priority()), move |this| {
            this.0.db.write(|tx| {
                tx.execute("DELETE FROM install WHERE package=?", [name.as_str()])?;
                // Permission belongs to this installation, not to the package name.
                tx.execute(
                    "DELETE FROM setting WHERE key IN (?,?,?)",
                    [
                        skipped(&name),
                        crashes(&name),
                        crate::note("this-computer", &name),
                    ],
                )?;
                Ok(())
            })?;
            this.reclaim();
            Ok(())
        })
        .await?;
        self.forget_answers(None);
        self.changed();
        Ok(())
    }

    /// Turn all sources of an extension off or on, without removing anything.
    pub async fn set_enabled(&self, package: &PackageName, enabled: bool, ctl: &Ctl) -> Result<()> {
        let _open = self.exclusive(package, ctl).await?;
        self.set_flag(package, "enabled", enabled, ctl).await?;
        if !enabled {
            self.forget_answers(None);
            self.0.pool.retire(package).await;
        }
        self.changed();
        Ok(())
    }
    /// Keep an extension at its version, or let it be updated again.
    pub async fn set_pinned(&self, package: &PackageName, pinned: bool, ctl: &Ctl) -> Result<()> {
        self.set_flag(package, "pinned", pinned, ctl).await?;
        self.changed();
        Ok(())
    }
    async fn set_flag(
        &self,
        package: &PackageName,
        column: &'static str,
        value: bool,
        ctl: &Ctl,
    ) -> Result<()> {
        let name = package.clone();
        self.disk(ctl, move |this| {
            this.0.db.write(|tx| {
                let changed = tx.execute(
                    &format!("UPDATE install SET {column}=? WHERE package=?"),
                    params![value, name.as_str()],
                )?;
                ensure!(changed == 1, NotFound, "not installed");
                Ok(())
            })
        })
        .await
    }

    /// Every installed extension, by name.
    pub fn installed(&self) -> Result<Vec<Installed>> {
        self.read_installed(None, true)
    }
    /// For lists: the same rows without measuring the files of each installation.
    pub fn installed_brief(&self) -> Result<Vec<Installed>> {
        self.read_installed(None, false)
    }
    /// One extension, including the space it occupies.
    pub fn installed_one(&self, package: &PackageName) -> Result<Installed> {
        self.read_installed(Some(package), true)?
            .pop()
            .or_kind(ErrorKind::NotFound, "not installed")
    }
    fn read_installed(&self, only: Option<&PackageName>, measure: bool) -> Result<Vec<Installed>> {
        let mut found = self.0.db.read(|db| {
            let mut all = db
                .prepare_cached(
                    "SELECT i.package,i.repo,iif(i.name='',coalesce(c.name,i.package),i.name),i.version,
                        iif(i.version_name='',CAST(i.version AS TEXT),i.version_name),
                        iif(i.name='',coalesce(c.warning,0),i.warning),i.enabled,i.pinned,i.installed,
                        p.version,p.version_name,c.version,c.version_name,i.hash,p.hash,
                        EXISTS(SELECT 1 FROM setting WHERE key='extension/this-computer/'||i.package),
                        i.lib,c.lib
                     FROM install i LEFT JOIN predecessor p ON p.package=i.package
                     LEFT JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package
                     WHERE ?1 IS NULL OR i.package=?1 ORDER BY 3 COLLATE NOCASE,1",
                )?
                .query_map([only.map(PackageName::as_str)], |r| {
                    let version = r.get(3)?;
                    let other = |v, name| -> sumiya_database::rusqlite::Result<Option<Previous>> {
                        let Some(version) = r.get::<_, Option<i64>>(v)? else {
                            return Ok(None);
                        };
                        let named = r.get::<_, Option<String>>(name)?;
                        Ok(Some(Previous {
                            version,
                            version_name: named
                                .filter(|n| !n.is_empty())
                                .unwrap_or_else(|| version.to_string()),
                        }))
                    };
                    let hashes: [Option<String>; 2] = if measure {
                        [r.get(13)?, r.get(14)?]
                    } else {
                        [None, None]
                    };
                    let library: String = r.get(16)?;
                    let offered: Option<String> = r.get(17)?;
                    let pinned: bool = r.get(7)?;
                    let update = other(11, 12)?.filter(|u| {
                        !pinned && u.version > version
                            && offered.as_deref().is_some_and(|lib| LIBRARIES.contains(&lib))
                    });
                    Ok((
                        Installed {
                            package: PackageName(r.get(0)?),
                            repo: RepoId(r.get(1)?),
                            name: r.get(2)?,
                            version,
                            version_name: r.get(4)?,
                            supported: LIBRARIES.contains(&library.as_str()),
                            library,
                            warning: ContentWarning::from_code(r.get(5)?),
                            enabled: r.get(6)?,
                            pinned,
                            installed: r.get::<_, Option<i64>>(8)?.map(Timestamp),
                            previous: other(9, 10)?,
                            update,
                            this_computer: r.get(15)?,
                            sources: Vec::new(),
                            code_bytes: 0,
                            data_bytes: 0,
                        },
                        hashes,
                    ))
                })?
                .map(|r| Ok(r?))
                .collect::<Result<Vec<_>>>()?;
            sources::group(db, only, all.iter_mut()
                .map(|(one, _)| (one.package.as_str(), &mut one.sources))
                .collect())?;
            Ok(all)
        })?;
        if measure {
            for (one, hashes) in &mut found {
                for hash in hashes.iter().flatten() {
                    if let Ok(hash) = hash.parse() {
                        one.code_bytes += fs::metadata(self.jar(hash)).map_or(0, |m| m.len());
                    }
                }
                one.data_bytes = weigh(&self.0.pool.data_folder(&one.package), 0);
            }
        }
        Ok(found.into_iter().map(|(one, _)| one).collect())
    }

    /// Delete the JARs no installed or previous version needs. One still in use by
    /// another window waits for the next time.
    pub(crate) fn reclaim(&self) {
        let result = self.0.db.write(|tx| {
            let lock = self.jar_lock()?;
            match lock.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => return Ok(()),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
            let stale = tx
                .prepare_cached(
                    "SELECT hash FROM managed_jar EXCEPT SELECT hash FROM install
                     EXCEPT SELECT hash FROM predecessor",
                )?
                .query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for text in stale {
                if let Ok(hash) = text.parse()
                    && let Err(e) = fs::remove_file(self.jar(hash))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::debug!(hash = text, "still in use: {e}");
                    continue;
                }
                tx.execute("DELETE FROM managed_jar WHERE hash=?", [text])?;
            }
            Ok(())
        });
        if let Err(e) = result {
            tracing::warn!("old extension files kept: {e:#}");
        }
    }
}

fn acceptable(db: &Connection, repo: RepoId, offer: &Offer) -> Result<Option<i64>> {
    if !LIBRARIES.contains(&&*offer.library) {
        return Err(Error::new(
            ErrorKind::Unsupported,
            format!("extension interface {}", offer.library),
        )
        .key("error-extension-library")
        .arg("version", &offer.library));
    }
    let accepted: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM repo WHERE id=? AND fingerprint=? COLLATE NOCASE)",
        params![repo.get(), offer.key],
        |r| r.get(0),
    )?;
    if !accepted {
        return Err(key_changed());
    }
    let known: Option<(i64, i64, bool)> = db
        .query_row(
            "SELECT repo,version,pinned FROM install WHERE package=?",
            [offer.package.as_str()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((owner, version, pinned)) = known else {
        return Ok(None);
    };
    if owner != repo.get() {
        return Err(
            Error::new(ErrorKind::Conflict, "installed from another repository")
                .key("error-extension-owner"),
        );
    }
    ensure!(
        offer.version >= version,
        Conflict,
        "a newer version is installed"
    );
    ensure!(
        !pinned || offer.version == version,
        Conflict,
        "the installed version is pinned"
    );
    Ok(Some(version))
}

/// A damaged local file may be arbitrarily large. Compare only the verified length.
fn same_jar(path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != bytes.len() as u64 {
        return Ok(false);
    }
    let mut buffer = [0; 8192];
    for part in bytes.chunks(buffer.len()) {
        let read = &mut buffer[..part.len()];
        file.read_exact(read)?;
        if read != part {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The version of a package automatic updates leave alone.
fn skipped(package: &PackageName) -> String {
    crate::note("skip", package)
}
fn crashes(package: &PackageName) -> String {
    crate::note("crashes", package)
}
fn weigh(folder: &Path, depth: u8) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() && depth < 8 => weigh(&e.path(), depth + 1),
            Ok(m) if m.is_file() => m.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CatalogQuery, with_profile};

    fn offer(version: i64) -> Offer {
        Offer {
            package: "org.example.one".into(),
            name: "One".into(),
            version,
            version_name: format!("1.4.{version}"),
            library: "1.4".into(),
            warning: 1,
            apk: String::new(),
            jar: None,
            key: "f".into(),
        }
    }

    fn repositories(x: &Extensions) {
        x.0.db.write(|tx| {
            for id in [1, 2] {
                tx.execute(
                    "INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(?1,'https://example.org/'||?1,'f','{}','{}')",
                    [id],
                )?;
            }
            Ok(())
        })
        .unwrap();
    }

    fn source() -> LoadedSource {
        LoadedSource {
            id: SourceId(7),
            name: "One".into(),
            language: "en".into(),
            configurable: false,
            latest: true,
        }
    }

    #[test]
    fn a_replaced_worker_repeats_a_read_once_but_not_a_change() {
        use crate::gateway::Access;
        use std::sync::atomic::AtomicUsize;
        with_profile(|x| {
            repositories(x);
            let one = offer(1);
            x.activate(
                RepoId(1),
                &one,
                None,
                ContentHash::of(b"one"),
                "one.One",
                &[source()],
            )
            .unwrap();
            let ctl = Ctl::new(Priority::Visible);
            let calls = AtomicUsize::new(0);
            let ask = |_, _, _| {
                let n = calls.fetch_add(1, Ordering::Relaxed);
                async move {
                    if n == 0 {
                        Err(Error::cancelled())
                    } else {
                        Ok(n)
                    }
                }
            };
            let run = |access| x.0.exec.block_on(x.with(source().id, &ctl, access, ask));
            assert_eq!(run(Access::Read).unwrap(), 1);
            calls.store(0, Ordering::Relaxed);
            assert_eq!(run(Access::Change).unwrap_err().kind(), ErrorKind::Worker);
            assert_eq!(calls.load(Ordering::Relaxed), 1);
            ctl.cancel.cancel();
            assert!(run(Access::Read).unwrap_err().is_cancelled());
            assert_eq!(calls.load(Ordering::Relaxed), 1);
        });
    }

    #[test]
    fn an_automatic_update_never_queues_behind_a_download() {
        with_profile(|x| {
            let package = offer(1).package;
            let door = x.door(&package);
            let download = door.try_read().unwrap();
            let ctl = Ctl::new(Priority::Background);
            let result = x.0.exec.block_on(async {
                tokio::time::timeout(Duration::from_secs(1), x.for_update(&package, true, &ctl))
                    .await
                    .unwrap()
            });
            assert_eq!(result.unwrap_err().kind(), ErrorKind::Busy);
            assert!(door.try_read().is_ok());
            drop(download);
            assert!(
                x.0.exec
                    .block_on(x.for_update(&package, true, &ctl))
                    .is_ok()
            );
        });
    }

    #[test]
    fn automatic_updates_skip_only_broken_versions() {
        with_profile(|x| {
            let package = offer(1).package;
            let skipped = || x.0.db.get::<i64>(&skipped(&package)).unwrap();
            let fail = |version, kind| {
                x.failed_update(&package, version, &Error::new(kind, "test"))
                    .unwrap()
            };
            fail(2, ErrorKind::Network);
            fail(2, ErrorKind::Busy);
            assert_eq!(skipped(), None);
            fail(2, ErrorKind::Unsupported);
            assert_eq!(skipped(), Some(2));
            fail(3, ErrorKind::Worker);
            fail(4, ErrorKind::Worker);
            fail(4, ErrorKind::Worker);
            assert_eq!(skipped(), Some(2));
            fail(4, ErrorKind::Worker);
            assert_eq!(skipped(), Some(4));
        });
    }

    #[test]
    fn the_list_groups_sources_by_package_and_only_details_measure_files() {
        with_profile(|x| {
            repositories(x);
            for (name, id) in [("org.second", 9), ("org.first", 2)] {
                let one = Offer {
                    package: name.into(),
                    ..offer(1)
                };
                let home = x.pool().data_folder(&one.package);
                fs::create_dir_all(&home).unwrap();
                fs::write(home.join("saved"), b"cache").unwrap();
                let source = LoadedSource {
                    id: SourceId(id),
                    ..source()
                };
                x.activate(
                    RepoId(1),
                    &one,
                    None,
                    ContentHash::of(b"one"),
                    "one.One",
                    &[source],
                )
                .unwrap();
            }
            let list = x.installed_brief().unwrap();
            assert_eq!(list.len(), 2);
            for (row, id) in list.iter().zip([2, 9]) {
                assert_eq!(row.sources[0].id, SourceId(id));
                assert_eq!(row.data_bytes, 0);
                assert_eq!(x.installed_one(&row.package).unwrap().data_bytes, 5);
            }
        });
    }

    /// Everything of an installation that happens after the package was checked.
    #[test]
    fn a_new_version_takes_the_place_of_the_one_before() {
        with_profile(|x| {
            repositories(x);
            let install = |repo: i64, version: i64| {
                let from = x.0.paths.root().join("classes.jar");
                fs::write(&from, format!("version {version}")).unwrap();
                let (hash, _pending) = x.keep_jar(&from, None).unwrap();
                let previous = x.installed().unwrap().first().map(|one| one.version);
                let mut offered = offer(version);
                if version == 2 {
                    offered.name = "Two".into();
                    offered.library = "1.5".into();
                    offered.warning = 2;
                }
                x.activate(
                    RepoId(repo),
                    &offered,
                    previous,
                    hash,
                    "one.One",
                    &[source()],
                )
            };
            let now = || {
                let one = x.installed().unwrap().remove(0);
                (one.version, one.previous.map(|p| p.version))
            };
            install(1, 1).unwrap();
            assert_eq!(now(), (1, None));
            install(1, 2).unwrap();
            assert_eq!(now(), (2, Some(1)));
            // Again, as after a repair, and once more with a version to go back to.
            install(1, 2).unwrap();
            assert_eq!(now(), (2, Some(1)));
            install(1, 3).unwrap();
            assert_eq!(now(), (3, Some(2)));
            for (repo, version) in [(1, 2), (2, 4)] {
                let e = install(repo, version).unwrap_err();
                assert_eq!(e.kind(), ErrorKind::Conflict, "{e:#}");
            }
            assert_eq!(now(), (3, Some(2)));

            let package = offer(1).package;
            let current = x.version(package.as_str(), false).unwrap().unwrap();
            let before = x.version(package.as_str(), true).unwrap().unwrap();
            let mut old = source();
            old.name = "Previous source".into();
            x.restore(&package, &current, &before, &[old]).unwrap();
            assert_eq!(now(), (2, None));
            let restored = x.installed_one(&package).unwrap();
            assert_eq!(restored.name, "Two");
            assert_eq!(restored.library, "1.5");
            assert_eq!(restored.warning, ContentWarning::Mixed);
            assert_eq!(x.source(SourceId(7)).unwrap().name, "Previous source");
            assert_eq!(x.0.db.get::<i64>(&skipped(&package)).unwrap(), Some(3));
        });
    }

    #[test]
    fn a_legacy_predecessor_without_metadata_can_still_be_restored() {
        with_profile(|x| {
            repositories(x);
            let one = offer(2);
            x.activate(
                RepoId(1),
                &one,
                None,
                ContentHash::of(b"two"),
                "two.Two",
                &[source()],
            )
            .unwrap();
            x.0.db
                .write(|tx| {
                    tx.execute(
                        "INSERT INTO predecessor(package,repo,version,hash,classes,sources)
                     SELECT package,repo,1,?,'one.One',sources FROM install",
                        [ContentHash::of(b"one").to_string()],
                    )?;
                    Ok(())
                })
                .unwrap();
            let current = x.version(one.package.as_str(), false).unwrap().unwrap();
            let before = x.version(one.package.as_str(), true).unwrap().unwrap();
            x.restore(&one.package, &current, &before, &[source()])
                .unwrap();
            let restored = x.installed_one(&one.package).unwrap();
            assert_eq!(restored.version, 1);
            assert_eq!(restored.name, one.name);
            assert_eq!(restored.library, one.library);
            assert_eq!(restored.warning, ContentWarning::Safe);
        });
    }

    #[test]
    fn cleanup_preserves_a_jar_until_the_installation_finishes() {
        with_profile(|x| {
            let from = x.0.paths.root().join("classes.jar");
            fs::write(&from, b"waiting").unwrap();
            let (hash, pending) = x.keep_jar(&from, None).unwrap();
            x.reclaim();
            assert_eq!(fs::read(x.jar(hash)).unwrap(), b"waiting");
            drop(pending);
            x.reclaim();
            assert!(!x.jar(hash).exists());
        });
    }

    #[test]
    fn keeping_settings_does_not_give_another_publisher_access_to_this_computer() {
        with_profile(|x| {
            repositories(x);
            let one = offer(1);
            let install = |repo, offer: &Offer| {
                x.activate(
                    RepoId(repo),
                    offer,
                    None,
                    ContentHash::of(offer.key.as_bytes()),
                    "one.One",
                    &[source()],
                )
                .unwrap();
            };
            install(1, &one);
            let home = x.pool().data_folder(&one.package);
            fs::create_dir_all(&home).unwrap();
            let login = home.join("login");
            fs::write(&login, b"saved").unwrap();
            let ctl = Ctl::new(Priority::Visible);
            x.0.exec
                .block_on(x.allow_this_computer(&one.package, true, &ctl))
                .unwrap();
            assert!(x.artifact(source().id).unwrap().this_computer);
            x.0.exec
                .block_on(x.uninstall(&one.package, Removal::KeepSettings, &ctl))
                .unwrap();
            assert!(!x.is_allowed_this_computer(&one.package).unwrap());
            // A profile may still have the grant from an older installation.
            x.0.db
                .set(&crate::note("this-computer", &one.package), &true)
                .unwrap();
            x.0.db
                .write(|tx| {
                    tx.execute("UPDATE repo SET fingerprint='other' WHERE id=2", [])?;
                    Ok(())
                })
                .unwrap();
            install(
                2,
                &Offer {
                    key: "other".into(),
                    ..one
                },
            );
            assert_eq!(fs::read(login).unwrap(), b"saved");
            assert!(!x.artifact(source().id).unwrap().this_computer);
        });
    }

    #[test]
    fn a_cancelled_removal_keeps_the_logins_and_the_installation() {
        with_profile(|x| {
            repositories(x);
            let one = offer(1);
            x.activate(
                RepoId(1),
                &one,
                None,
                ContentHash::of(b"one"),
                "one.One",
                &[source()],
            )
            .unwrap();
            let home = x.pool().data_folder(&one.package);
            fs::create_dir_all(&home).unwrap();
            let login = home.join("login");
            fs::write(&login, b"saved").unwrap();
            let ctl = Ctl::new(Priority::Visible);
            ctl.cancel.cancel();
            let result =
                x.0.exec
                    .block_on(x.uninstall(&one.package, Removal::Everything, &ctl));
            assert!(result.unwrap_err().is_cancelled());
            assert_eq!(fs::read(login).unwrap(), b"saved");
            assert_eq!(x.installed().unwrap()[0].package, one.package);
        });
    }

    #[test]
    fn an_update_cannot_override_a_new_pin_removal_or_change_of_signer() {
        with_profile(|x| {
            repositories(x);
            let one = offer(1);
            let repo = RepoId(1);
            let ctl = Ctl::new(Priority::Visible);
            x.activate(
                repo,
                &one,
                None,
                ContentHash::of(b"one"),
                "one.One",
                &[source()],
            )
            .unwrap();
            let update = || {
                x.activate(
                    repo,
                    &offer(2),
                    Some(1),
                    ContentHash::of(b"two"),
                    "two.Two",
                    &[source()],
                )
            };
            x.0.exec
                .block_on(x.set_pinned(&one.package, true, &ctl))
                .unwrap();
            assert_eq!(update().unwrap_err().kind(), ErrorKind::Conflict);
            assert_eq!(x.installed().unwrap()[0].version, 1);
            x.0.exec
                .block_on(x.uninstall(&one.package, Removal::KeepSettings, &ctl))
                .unwrap();
            assert_eq!(update().unwrap_err().kind(), ErrorKind::Conflict);
            assert!(x.installed().unwrap().is_empty());
            x.0.db.write(|tx| {
                tx.execute("DELETE FROM repo WHERE id=1", [])?;
                tx.execute("INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(1,'https://other.example/','other','{}','{}')", [])?;
                Ok(())
            }).unwrap();
            let err = x
                .activate(
                    repo,
                    &one,
                    None,
                    ContentHash::of(b"one"),
                    "one.One",
                    &[source()],
                )
                .unwrap_err();
            assert_eq!(err.message_key(), "error-repository-key");
            assert!(x.installed().unwrap().is_empty());
        });
    }

    #[test]
    fn only_compatible_unpinned_versions_are_updates() {
        with_profile(|x| {
            repositories(x);
            let one = offer(1);
            x.activate(
                RepoId(1),
                &one,
                None,
                ContentHash::of(b"one"),
                "one.One",
                &[source()],
            )
            .unwrap();
            x.0.db.write(|tx| {
                tx.execute(
                    "INSERT INTO catalog_entry(repo,package,name,version,version_name,lib,apk_url,sources)
                     VALUES(1,?,'One',2,'1.7.2','1.7','',?)",
                    params![one.package.as_str(), serde_json::to_string(&[source()])?],
                )?;
                Ok(())
            }).unwrap();
            let counts = || {
                let query = CatalogQuery {
                    only_updates: true,
                    ..Default::default()
                };
                (
                    x.updates().unwrap(),
                    x.repositories().unwrap()[0].updates,
                    x.available(&query).unwrap().len(),
                )
            };
            let ctl = Ctl::new(Priority::Visible);
            assert_eq!(counts(), (0, 0, 0));
            let installed = x.installed_one(&one.package).unwrap();
            assert!(installed.supported && installed.update.is_none());
            assert_eq!(installed.library, "1.4");
            assert!(x.0.exec.block_on(x.update_all(&ctl)).unwrap().is_empty());
            x.0.db
                .write(|tx| {
                    tx.execute(
                        "UPDATE catalog_entry SET lib='1.6',version_name='1.6.2'",
                        [],
                    )?;
                    tx.execute("UPDATE repo SET refreshed=1 WHERE id=1", [])?;
                    Ok(())
                })
                .unwrap();
            assert_eq!(counts(), (1, 1, 1));
            assert_eq!(
                x.installed_one(&one.package)
                    .unwrap()
                    .update
                    .unwrap()
                    .version,
                2
            );
            x.0.exec
                .block_on(x.set_pinned(&one.package, true, &ctl))
                .unwrap();
            assert_eq!(counts(), (0, 0, 0));
            assert!(x.installed_one(&one.package).unwrap().update.is_none());
            let queued = || {
                x.0.exec
                    .block_on(x.update(
                        RepoId(1),
                        &one.package,
                        &|_| panic!("unexpected download"),
                        &ctl,
                    ))
                    .unwrap_err()
            };
            assert_eq!(queued().kind(), ErrorKind::Conflict);
            x.0.exec
                .block_on(x.uninstall(&one.package, Removal::KeepSettings, &ctl))
                .unwrap();
            assert_eq!(queued().kind(), ErrorKind::NotFound);
            assert!(x.installed().unwrap().is_empty());
        });
    }
}
