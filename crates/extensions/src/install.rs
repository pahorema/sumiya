//! Installing, updating, going back and removing.
//!
//! A package is trusted because the key of its repository signed it, checked by a process
//! that runs none of its code. Then a new process loads it with the reader's own
//! settings; only if that works does it replace the version before, which is kept.
use crate::{
    Extensions,
    repos::{ContentWarning, LIBRARIES, Offer},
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
use sumiya_database::{OptionalExtension, params};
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
    pub warning: ContentWarning,
    pub enabled: bool,
    /// Stays at this version.
    pub pinned: bool,
    pub installed: Option<Timestamp>,
    /// Can be gone back to.
    pub previous: Option<Previous>,
    /// The newer version the repository offers.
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

impl Extensions {
    /// Install an extension or bring it to the version its repository offers.
    pub async fn install(
        &self,
        repo: RepoId,
        package: &PackageName,
        progress: &(dyn Fn(Phase) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<Installed> {
        let _alone = tokio::select! {
            alone = self.0.installing.lock() => alone,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        let name = package.clone();
        let offer = self
            .disk(ctl, move |this| {
                let offer = this.offer(repo, &name)?;
                this.acceptable(repo, &offer)?;
                Ok(offer)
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
        let jar = offer.jar.as_ref().map(|_| stage.path().join("source.jar"));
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
        let from = verified.jar;
        let hash = self
            .disk(ctl, move |this| this.keep_jar(&from, published))
            .await?;
        progress(Phase::Loading);
        let classes = verified.classes;
        let name = package.clone();
        let at = self
            .disk(ctl, {
                let classes = classes.clone();
                move |this| this.artifact_of(name, &hash.to_string(), classes)
            })
            .await?;
        // Nobody asks the extension anything while one version replaces another.
        let door = self.door(package);
        let _open = door.write().await;
        let loaded = self.0.pool.open(&at, ctl).await;
        let result = match loaded {
            Ok(sources) => {
                self.disk(ctl, move |this| {
                    this.activate(repo, &offer, hash, &classes, &sources)
                })
                .await
            }
            Err(e) => Err(e),
        };
        if result.is_err() {
            // The version before, if any, is started again by the next request.
            self.0.pool.retire(package).await;
        }
        self.0.answers.clear();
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

    fn acceptable(&self, repo: RepoId, offer: &Offer) -> Result<()> {
        if !LIBRARIES.contains(&&*offer.library) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                format!("extension interface {}", offer.library),
            )
            .key("error-extension-library")
            .arg("version", &offer.library));
        }
        let known = self.0.db.read(|db| {
            Ok(db
                .query_row(
                    "SELECT repo,version FROM install WHERE package=?",
                    [offer.package.as_str()],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?)
        })?;
        if let Some((owner, version)) = known {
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
        }
        Ok(())
    }

    /// Copy a verified JAR to its place, named after its digest.
    fn keep_jar(&self, from: &Path, expected: Option<ContentHash>) -> Result<ContentHash> {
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
        // Known to the cleaner before it exists: if the rest fails it goes away again.
        self.0.db.write(|tx| {
            tx.execute(
                "INSERT OR IGNORE INTO managed_jar VALUES(?)",
                [hash.to_string()],
            )?;
            Ok(())
        })?;
        let to = self.jar(hash);
        let whole = fs::read(&to).is_ok_and(|old| ContentHash::of(&old) == hash);
        if !whole {
            let mut file = tempfile::NamedTempFile::new_in(self.0.paths.extensions())?;
            file.write_all(&bytes)?;
            file.as_file().sync_all()?;
            file.persist(&to).map_err(|e| Error::from(e.error))?;
        }
        Ok(hash)
    }

    fn activate(
        &self,
        repo: RepoId,
        offer: &Offer,
        hash: ContentHash,
        classes: &str,
        loaded: &[LoadedSource],
    ) -> Result<()> {
        let package = offer.package.as_str();
        self.0.db.write(|tx| {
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
            let mut changed = tx.execute(
                "UPDATE install SET version=?3,hash=?4,classes=?5,name=?6,version_name=?7,lib=?8,
                    warning=?9,installed=unixepoch()
                 WHERE package=?1 AND repo=?2 AND version<=?3",
                row,
            )?;
            if changed == 0 {
                changed = tx.execute(
                    "INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name,lib,warning,installed)
                     SELECT ?1,?2,?3,?4,?5,'[]',?6,?7,?8,?9,unixepoch()
                     WHERE NOT EXISTS(SELECT 1 FROM install WHERE package=?1)",
                    row,
                )?;
            }
            ensure!(changed == 1, Conflict, "another window installed something else");
            sources::store(tx, package, loaded)?;
            tx.execute("DELETE FROM setting WHERE key=?", [skipped(&offer.package)])?;
            Ok(())
        })
    }

    /// Bring every extension that is not pinned up to date. Goes on after a failure and
    /// returns what happened to each.
    pub async fn update_all(&self, ctl: &Ctl) -> Result<Vec<(PackageName, Result<Installed>)>> {
        self.update_waiting(false, ctl).await
    }
    /// What [`Extensions::start`] does now and then if the settings allow it: catalogues
    /// first, then the extensions, but not to a version that has already failed or that the
    /// reader went back from.
    pub async fn update_automatically(&self, ctl: &Ctl) -> Result<()> {
        self.refresh_old(ctl).await?;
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
        let waiting: Vec<(i64, String, i64)> = self
            .disk(ctl, |this| {
                this.0.db.read(|db| {
                    db.prepare_cached(
                        "SELECT i.repo,i.package,c.version FROM install i
                         JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package
                         WHERE c.version>i.version AND NOT i.pinned ORDER BY i.name",
                    )?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .map(|r| Ok(r?))
                    .collect()
                })
            })
            .await?;
        let mut out = Vec::new();
        for (repo, package, version) in waiting {
            ctl.check()?;
            let package = PackageName(package);
            let key = skipped(&package);
            let skip: Option<i64> = self.disk(ctl, move |this| this.0.db.get(&key)).await?;
            if automatic && skip == Some(version) {
                continue;
            }
            let result = self.install(RepoId(repo), &package, &|_| {}, ctl).await;
            if let Err(e) = &result {
                if e.is_cancelled() {
                    return Err(e.clone());
                }
                tracing::warn!(%package, "not updated: {e:#}");
                if matches!(e.kind(), ErrorKind::Load | ErrorKind::Integrity) {
                    let key = skipped(&package);
                    self.disk(ctl, move |this| this.0.db.set(&key, &version))
                        .await?;
                }
            }
            out.push((package, result));
        }
        Ok(out)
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
        let door = self.door(package);
        let _open = door.write().await;
        self.swap(package, None, None, ctl).await?;
        self.changed();
        let name = package.clone();
        self.disk(ctl, move |this| this.installed_one(&name)).await
    }

    /// The installed version cannot be loaded: put the one before it in its place, if
    /// that one can be. None of the code of the broken one has run, so nothing is lost.
    pub(crate) async fn restore_previous(
        &self,
        broken: &Artifact,
        source: SourceId,
        ctl: &Ctl,
    ) -> bool {
        let door = self.door(&broken.package);
        let _open = door.write().await;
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
        self.0.answers.clear();
        let key = package.clone();
        self.disk(ctl, move |this| {
            let title = this.0.db.write(|tx| {
                let changed = tx.execute(
                    "UPDATE install AS i SET (version,hash,classes,version_name,installed)=
                        (SELECT version,hash,classes,version_name,unixepoch() FROM predecessor WHERE package=i.package)
                     WHERE i.package=?1 AND i.hash=?2 AND EXISTS(SELECT 1 FROM predecessor p
                        WHERE p.package=i.package AND p.repo=i.repo AND p.hash=?3 AND p.version<i.version)",
                    params![key.as_str(), now.hash, before.hash],
                )?;
                ensure!(changed == 1, Conflict, "another version was installed meanwhile");
                tx.execute("DELETE FROM predecessor WHERE package=?", [key.as_str()])?;
                sources::store(tx, key.as_str(), &loaded)?;
                // Not again by itself. A later version is welcome.
                tx.execute(
                    "INSERT INTO setting(key,value) VALUES(?,?)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![skipped(&key), now.version.to_string()],
                )?;
                Ok(tx.query_row(
                    "SELECT iif(name='',package,name) FROM install WHERE package=?",
                    [key.as_str()],
                    |r| r.get::<_, String>(0),
                )?)
            })?;
            tracing::warn!(package = %key, from = now.version, to = before.version, "went back to the version before");
            this.reclaim();
            Ok(title)
        })
        .await
    }

    /// Remove an extension. Titles and chapters from its sources stay in the library and
    /// find it again if it is installed later.
    pub async fn uninstall(
        &self,
        package: &PackageName,
        removal: Removal,
        ctl: &Ctl,
    ) -> Result<()> {
        let door = self.door(package);
        let _open = door.write().await;
        self.0.pool.retire(package).await;
        if removal == Removal::Everything {
            self.0.pool.forget(package).await?;
        }
        self.0.answers.clear();
        let name = package.clone();
        self.disk(ctl, move |this| {
            this.0.db.write(|tx| {
                tx.execute("DELETE FROM install WHERE package=?", [name.as_str()])?;
                tx.execute("DELETE FROM setting WHERE key=?", [skipped(&name)])?;
                if removal == Removal::Everything {
                    tx.execute(
                        "DELETE FROM setting WHERE key=?",
                        [crate::note("this-computer", &name)],
                    )?;
                }
                Ok(())
            })?;
            this.reclaim();
            Ok(())
        })
        .await?;
        self.changed();
        Ok(())
    }

    /// Turn all sources of an extension off or on, without removing anything.
    pub async fn set_enabled(&self, package: &PackageName, enabled: bool, ctl: &Ctl) -> Result<()> {
        self.set_flag(package, "enabled", enabled, ctl).await?;
        if !enabled {
            self.0.pool.retire(package).await;
        }
        Ok(())
    }
    /// Keep an extension at its version, or let it be updated again.
    pub async fn set_pinned(&self, package: &PackageName, pinned: bool, ctl: &Ctl) -> Result<()> {
        self.set_flag(package, "pinned", pinned, ctl).await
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
        .await?;
        self.changed();
        Ok(())
    }

    /// Every installed extension, by name.
    pub fn installed(&self) -> Result<Vec<Installed>> {
        self.read_installed(None)
    }
    fn installed_one(&self, package: &PackageName) -> Result<Installed> {
        self.read_installed(Some(package))?
            .pop()
            .or_kind(ErrorKind::NotFound, "not installed")
    }
    fn read_installed(&self, only: Option<&PackageName>) -> Result<Vec<Installed>> {
        let mut found = self.0.db.read(|db| {
            let mut all = db
                .prepare_cached(
                    "SELECT i.package,i.repo,iif(i.name='',coalesce(c.name,i.package),i.name),i.version,
                        iif(i.version_name='',CAST(i.version AS TEXT),i.version_name),
                        iif(i.name='',coalesce(c.warning,0),i.warning),i.enabled,i.pinned,i.installed,
                        p.version,p.version_name,c.version,c.version_name,i.hash,p.hash,
                        EXISTS(SELECT 1 FROM setting WHERE key='extension/this-computer/'||i.package)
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
                    let hashes: [Option<String>; 2] = [r.get(13)?, r.get(14)?];
                    Ok((
                        Installed {
                            package: PackageName(r.get(0)?),
                            repo: RepoId(r.get(1)?),
                            name: r.get(2)?,
                            version,
                            version_name: r.get(4)?,
                            warning: ContentWarning::from_code(r.get(5)?),
                            enabled: r.get(6)?,
                            pinned: r.get(7)?,
                            installed: r.get::<_, Option<i64>>(8)?.map(Timestamp),
                            previous: other(9, 10)?,
                            update: other(11, 12)?.filter(|u| u.version > version),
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
            for (one, _) in &mut all {
                one.sources = sources::of_package(db, one.package.as_str())?;
            }
            Ok(all)
        })?;
        for (one, hashes) in &mut found {
            for hash in hashes.iter().flatten() {
                if let Ok(hash) = hash.parse() {
                    one.code_bytes += fs::metadata(self.jar(hash)).map_or(0, |m| m.len());
                }
            }
            one.data_bytes = weigh(&self.0.pool.data_folder(&one.package), 0);
        }
        Ok(found.into_iter().map(|(one, _)| one).collect())
    }

    /// Delete the JARs no installed or previous version needs. One still in use by
    /// another window waits for the next time.
    pub(crate) fn reclaim(&self) {
        let result = self.0.db.write(|tx| {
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

/// The version of a package automatic updates leave alone.
fn skipped(package: &PackageName) -> String {
    crate::note("skip", package)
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
    use crate::Http;
    use sumiya_core::Paths;
    use sumiya_database::Database;
    use sumiya_exec::{Exec, ExecConfig};
    use sumiya_jvm::{Limits, Pool, PoolConfig};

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
            key: String::new(),
        }
    }

    /// Everything of an installation that happens after the package was checked.
    #[test]
    fn a_new_version_takes_the_place_of_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let paths = Paths::single(dir.path());
        fs::create_dir_all(paths.extensions()).unwrap();
        let db = Database::open(&paths.database()).unwrap();
        db.write(|tx| {
            for id in [1, 2] {
                tx.execute(
                    "INSERT INTO repo(id,url,fingerprint,validators,catalog) VALUES(?1,'https://example.org/'||?1,'f','{}','{}')",
                    [id],
                )?;
            }
            Ok(())
        })
        .unwrap();
        let config = PoolConfig {
            program: "none".into(),
            args: Vec::new(),
            homes: paths.jvm(),
            cache: paths.cache(),
            limits: Limits::default(),
        };
        let pool = Pool::new(&exec, None, config);
        let http = Http::new(&exec, &db).unwrap();
        let x = Extensions::new(&exec, &db, &paths, &pool, &http).unwrap();
        let sources = [LoadedSource {
            id: SourceId(7),
            name: "One".into(),
            language: "en".into(),
            configurable: false,
            latest: true,
        }];
        let install = |repo: i64, version: i64| {
            let from = dir.path().join("classes.jar");
            fs::write(&from, format!("version {version}")).unwrap();
            let hash = x.keep_jar(&from, None).unwrap();
            x.activate(RepoId(repo), &offer(version), hash, "one.One", &sources)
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
    }
}
