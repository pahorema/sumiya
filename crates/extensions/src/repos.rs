//! Repositories and what they offer.
use crate::{Extensions, lock, number, old};
use ext_repo::{Extension, Store, Validators};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use sumiya_core::{
    Context, Ctl, Error, ErrorKind, PackageName, RepoId, Repository, Result, SourceId, Timestamp,
    text,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params};

/// Versions of the extension interface the host implements. Only 1.6 has been tried with
/// real extensions; the older two are what Suwayomi says it accepts.
pub(crate) const LIBRARIES: [&str; 3] = ["1.4", "1.5", "1.6"];

/// What a repository says of itself, for the reader to compare before trusting it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoPreview {
    pub url: String,
    pub name: String,
    /// SHA-256 of the certificate its extensions are signed with. The reader should
    /// compare it with the one published elsewhere.
    pub fingerprint: String,
    pub website: Option<String>,
    pub extensions: u32,
    pub sources: u32,
    /// It has already been added.
    pub known: Option<RepoId>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentWarning {
    #[default]
    Unknown,
    Safe,
    /// Some of it is for adults.
    Mixed,
    Adult,
}
impl ContentWarning {
    pub(crate) fn from_code(code: i64) -> Self {
        match code {
            1 => Self::Safe,
            2 => Self::Mixed,
            3 => Self::Adult,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogSource {
    pub id: SourceId,
    pub name: String,
    pub language: String,
    #[serde(default)]
    pub url: String,
}
/// An extension a repository offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Available {
    pub repo: RepoId,
    pub package: PackageName,
    pub name: String,
    pub version: i64,
    pub version_name: String,
    /// The extension interface it was made for.
    pub library: String,
    pub supported: bool,
    pub warning: ContentWarning,
    pub icon: Option<String>,
    pub sources: Vec<CatalogSource>,
    /// The version installed from this repository.
    pub installed: Option<i64>,
    pub update: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogQuery {
    /// Words of the name of the extension or of one of its sources, or of its address.
    pub text: String,
    /// Language codes; empty means all. Extensions for all languages always match.
    pub languages: Vec<String>,
    pub repo: Option<RepoId>,
    pub hide_adult: bool,
    pub only_updates: bool,
}

/// The catalogue as last read, and the state of the repositories it belongs to.
pub(crate) struct Snapshot {
    stamp: Vec<(i64, Option<i64>)>,
    rows: Arc<Vec<Row>>,
}
struct Row {
    entry: Available,
    /// Folded names and addresses, for searching.
    words: String,
}

/// Everything needed to fetch one version.
pub(crate) struct Offer {
    pub package: PackageName,
    pub name: String,
    pub version: i64,
    pub version_name: String,
    pub library: String,
    pub warning: i64,
    pub apk: String,
    pub jar: Option<String>,
    pub key: String,
}

impl Extensions {
    /// Read a repository without adding it.
    pub async fn preview(&self, url: &str, ctl: &Ctl) -> Result<RepoPreview> {
        let url = url.trim().to_owned();
        let (store, _) = ext_repo::fetch(&self.0.http, &url, &Validators::default(), ctl)
            .await?
            .or_kind(ErrorKind::Network, "an unexpected answer")?;
        let list = store.extension_list.as_ref();
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let preview = RepoPreview {
            name: store.name.clone(),
            fingerprint: store.signing_key.to_lowercase(),
            website: store
                .contact
                .as_ref()
                .map(|c| c.website.clone())
                .filter(|w| ext_repo::https(w).is_ok()),
            extensions: count(list.map_or(0, |l| l.extensions.len())),
            sources: count(list.map_or(0, |l| {
                l.extensions.iter().map(|e| e.sources.len()).sum::<usize>()
            })),
            known: None,
            url: url.clone(),
        };
        *lock(&self.0.preview) = Some((url.clone(), store));
        let known = self
            .disk(ctl, move |this| {
                this.0.db.read(|db| {
                    Ok(db
                        .query_row("SELECT id FROM repo WHERE url=?", [url], |r| r.get(0))
                        .optional()?)
                })
            })
            .await?;
        Ok(RepoPreview {
            known: known.map(RepoId),
            ..preview
        })
    }

    /// Add a repository after the reader has seen its fingerprint and accepted it.
    pub async fn add_repository(
        &self,
        url: &str,
        fingerprint: &str,
        ctl: &Ctl,
    ) -> Result<Repository> {
        let url = url.trim().to_owned();
        let seen = lock(&self.0.preview).take_if(|(at, _)| *at == url);
        let (store, validators) = match seen {
            Some((_, store)) => (store, Validators::default()),
            None => ext_repo::fetch(&self.0.http, &url, &Validators::default(), ctl)
                .await?
                .or_kind(ErrorKind::Network, "an unexpected answer")?,
        };
        if !store.signing_key.eq_ignore_ascii_case(fingerprint.trim()) {
            return Err(key_changed());
        }
        self.disk(ctl, move |this| {
            let id = this.0.db.write(|tx| {
                let id = tx
                    .query_row(
                        "INSERT INTO repo(url,fingerprint,validators,catalog,name,refreshed)
                         VALUES(?1,?2,?3,'{}',?4,unixepoch())
                         ON CONFLICT(url) DO UPDATE SET validators=excluded.validators,
                            name=excluded.name,refreshed=excluded.refreshed
                         WHERE lower(fingerprint)=excluded.fingerprint RETURNING id",
                        params![
                            url,
                            store.signing_key.to_lowercase(),
                            serde_json::to_string(&validators)?,
                            store.name
                        ],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(key_changed)?;
                fill(tx, id, &store)?;
                Ok(RepoId(id))
            })?;
            this.catalog_changed();
            this.repository(id)
        })
        .await
    }

    /// Ask a repository for news. Costs next to nothing if there are none.
    pub async fn refresh(&self, id: RepoId, ctl: &Ctl) -> Result<Repository> {
        let (url, key, saved): (String, String, String) = self
            .disk(ctl, move |this| {
                this.0.db.read(|db| {
                    Ok(db.query_row(
                        "SELECT url,fingerprint,validators FROM repo WHERE id=?",
                        [id.get()],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?)
                })
            })
            .await?;
        let validators = serde_json::from_str(&saved).unwrap_or_default();
        let news = ext_repo::fetch(&self.0.http, &url, &validators, ctl).await?;
        if let Some((store, _)) = &news
            && !store.signing_key.eq_ignore_ascii_case(&key)
        {
            return Err(key_changed());
        }
        self.disk(ctl, move |this| {
            this.0.db.write(|tx| {
                // SQLite may have reused the id after this repository was removed
                // while we were waiting for the network.
                let same: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM repo WHERE id=? AND url=? AND fingerprint=?)",
                    params![id.get(), url, key],
                    |r| r.get(0),
                )?;
                if !same {
                    return Err(key_changed());
                }
                if let Some((store, validators)) = &news {
                    tx.execute(
                        "UPDATE repo SET validators=?,name=?,refreshed=unixepoch() WHERE id=?",
                        params![serde_json::to_string(validators)?, store.name, id.get()],
                    )?;
                    fill(tx, id.get(), store)?;
                } else {
                    tx.execute(
                        "UPDATE repo SET refreshed=unixepoch() WHERE id=?",
                        [id.get()],
                    )?;
                }
                Ok(())
            })?;
            if news.is_some() {
                this.catalog_changed();
            }
            this.repository(id)
        })
        .await
    }
    /// Refresh every repository. One that fails does not stop the others.
    pub async fn refresh_all(&self, ctl: &Ctl) -> Vec<(RepoId, Result<Repository>)> {
        let all = self.disk(ctl, |this| this.repositories()).await;
        let mut out = Vec::new();
        for repo in all.unwrap_or_default() {
            out.push((repo.id, self.refresh(repo.id, ctl).await));
        }
        out
    }
    pub(crate) async fn refresh_old(&self, ctl: &Ctl) -> Result<()> {
        for repo in self.disk(ctl, |this| this.repositories()).await? {
            if old(repo.refreshed, crate::CATALOG_AGE)
                && let Err(e) = self.refresh(repo.id, ctl).await
            {
                if e.is_cancelled() {
                    return Err(e);
                }
                tracing::warn!(repository = repo.name, "not refreshed: {e:#}");
            }
        }
        Ok(())
    }

    /// The added repositories, oldest first.
    pub fn repositories(&self) -> Result<Vec<Repository>> {
        self.0.db.read(|db| {
            db.prepare_cached(&format!("{REPOSITORY} ORDER BY r.id"))?
                .query_map(LIBRARIES, repository)?
                .map(|r| Ok(r?))
                .collect()
        })
    }
    fn repository(&self, id: RepoId) -> Result<Repository> {
        self.0.db.read(|db| {
            let [first, second, third] = LIBRARIES;
            Ok(db.query_row(
                &format!("{REPOSITORY} WHERE r.id=?4"),
                params![first, second, third, id.get()],
                repository,
            )?)
        })
    }
    /// Remove a repository. Fails with [`ErrorKind::Conflict`] while extensions from it
    /// are installed: without it they could not be updated.
    pub fn remove_repository(&self, id: RepoId) -> Result<()> {
        self.0.db.write(|tx| {
            let used: i64 = tx.query_row(
                "SELECT count(*) FROM install WHERE repo=?",
                [id.get()],
                |r| r.get(0),
            )?;
            if used > 0 {
                return Err(Error::new(
                    ErrorKind::Conflict,
                    format!("{used} extensions come from this repository"),
                )
                .key("error-repository-used")
                .arg("count", used));
            }
            tx.execute("DELETE FROM repo WHERE id=?", [id.get()])?;
            Ok(())
        })?;
        self.catalog_changed();
        Ok(())
    }

    fn catalog_changed(&self) {
        // The persisted timestamp has only second precision. Even the repository
        // id can be the same after removing and adding a different repository.
        *lock(&self.0.catalog) = None;
        self.changed();
    }

    /// What the repositories offer, by name.
    pub fn available(&self, query: &CatalogQuery) -> Result<Vec<Available>> {
        let (rows, installed) = self.0.db.read(|db| {
            let stamp = db
                .prepare_cached("SELECT id,refreshed FROM repo ORDER BY id")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<(i64, Option<i64>)>, _>>()?;
            let known = lock(&self.0.catalog)
                .as_ref()
                .filter(|s| s.stamp == stamp)
                .map(|s| s.rows.clone());
            let rows = match known {
                Some(rows) => rows,
                None => {
                    let rows = Arc::new(read(db)?);
                    *lock(&self.0.catalog) = Some(Snapshot {
                        stamp,
                        rows: rows.clone(),
                    });
                    rows
                }
            };
            let installed = db
                .prepare_cached("SELECT package,repo,version,pinned FROM install")?
                .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?
                .collect::<Result<std::collections::HashMap<String, (i64, i64, bool)>, _>>()?;
            Ok((rows, installed))
        })?;
        let words: Vec<String> = text::title_key(&query.text)
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let speaks = |s: &CatalogSource| {
            query.languages.is_empty()
                || matches!(&*s.language, "all" | "multi" | "other")
                || query
                    .languages
                    .iter()
                    .any(|l| same_language(l, &s.language))
        };
        Ok(rows
            .iter()
            .filter(|row| {
                query.repo.is_none_or(|r| r == row.entry.repo)
                    && !(query.hide_adult && row.entry.warning == ContentWarning::Adult)
                    && words.iter().all(|w| row.words.contains(w.as_str()))
                    && row.entry.sources.iter().any(speaks)
            })
            .map(|row| {
                let installed = installed
                    .get(row.entry.package.as_str())
                    .filter(|(repo, _, _)| *repo == row.entry.repo.get());
                Available {
                    installed: installed.map(|(_, version, _)| *version),
                    update: installed.is_some_and(|(_, version, pinned)| {
                        !pinned && *version < row.entry.version && row.entry.supported
                    }),
                    ..row.entry.clone()
                }
            })
            .filter(|e| !query.only_updates || e.update)
            .collect())
    }

    pub(crate) fn offer(&self, repo: RepoId, package: &PackageName) -> Result<Offer> {
        self.0.db.read(|db| {
            db.query_row(
                "SELECT c.package,c.name,c.version,c.version_name,c.lib,c.warning,c.apk_url,c.jar_url,r.fingerprint
                 FROM catalog_entry c JOIN repo r ON r.id=c.repo WHERE c.repo=? AND c.package=?",
                params![repo.get(), package.as_str()],
                |r| {
                    Ok(Offer {
                        package: PackageName(r.get(0)?),
                        name: r.get(1)?,
                        version: r.get(2)?,
                        version_name: r.get(3)?,
                        library: r.get(4)?,
                        warning: r.get(5)?,
                        apk: r.get(6)?,
                        jar: r.get(7)?,
                        key: r.get(8)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| {
                Error::new(ErrorKind::NotFound, "the repository has no such extension")
                    .key("error-extension-missing")
            })
        })
    }

    /// Version 0.2 kept whole catalogues as text. Turn them into rows, so that they can be
    /// searched before the first refresh.
    pub(crate) fn adopt_catalogs(&self) -> Result<()> {
        let old: Vec<(i64, String)> = self.0.db.read(|db| {
            db.prepare(
                "SELECT id,catalog FROM repo WHERE length(catalog)>2
                 AND NOT EXISTS(SELECT 1 FROM catalog_entry WHERE repo=repo.id)",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .map(|r| Ok(r?))
            .collect()
        })?;
        for (id, catalog) in old {
            let store = serde_json::from_str::<Store>(&catalog).ok().filter(|s| {
                s.extension_list
                    .as_ref()
                    .is_some_and(ext_repo::List::within_limits)
            });
            self.0.db.write(|tx| {
                if let Some(store) = &store {
                    fill(tx, id, store)?;
                }
                // Otherwise the whole catalogue comes again: forget what was known of it.
                tx.execute(
                    "UPDATE repo SET catalog='{}',validators=iif(?1,validators,'{}') WHERE id=?2",
                    params![store.is_some(), id],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }
}

const REPOSITORY: &str = "SELECT r.id,r.name,r.url,r.fingerprint,r.refreshed,
    (SELECT count(*) FROM catalog_entry WHERE repo=r.id),
    (SELECT count(*) FROM install i JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package
     WHERE i.repo=r.id AND c.version>i.version AND NOT i.pinned AND c.lib IN (?1,?2,?3)) FROM repo r";

fn repository(r: &sumiya_database::Row<'_>) -> sumiya_database::rusqlite::Result<Repository> {
    Ok(Repository {
        id: RepoId(r.get(0)?),
        name: r.get(1)?,
        url: r.get(2)?,
        fingerprint: r.get(3)?,
        refreshed: r.get::<_, Option<i64>>(4)?.map(Timestamp),
        extensions: r.get(5)?,
        updates: r.get(6)?,
    })
}
pub(crate) fn key_changed() -> Error {
    Error::new(
        ErrorKind::Integrity,
        "the repository signs with another key than the one accepted",
    )
    .key("error-repository-key")
}
/// `pt` covers `pt-BR`; the other way round only the exact tag matches.
pub(crate) fn same_language(wanted: &str, offered: &str) -> bool {
    let offered = offered.replace('_', "-");
    offered.eq_ignore_ascii_case(wanted)
        || offered
            .split('-')
            .next()
            .is_some_and(|base| base.eq_ignore_ascii_case(wanted))
}

fn fill(tx: &Transaction<'_>, repo: i64, store: &Store) -> Result<()> {
    tx.execute("DELETE FROM catalog_entry WHERE repo=?", [repo])?;
    let mut insert = tx.prepare_cached(
        "INSERT OR REPLACE INTO catalog_entry(repo,package,name,version,version_name,lib,warning,apk_url,jar_url,icon_url,sources)
         VALUES(?,?,?,?,?,?,?,?,?,?,?)",
    )?;
    let list = store.extension_list.as_ref();
    for e in list.iter().flat_map(|l| &l.extensions) {
        let Some(row) = entry(e) else {
            tracing::debug!(package = e.package_name, "catalogue entry left out");
            continue;
        };
        let assets = e.resources.as_ref();
        insert.execute(params![
            repo,
            e.package_name,
            e.name,
            e.version_code,
            e.version_name,
            e.extension_lib,
            e.content_warning,
            assets.map(|a| &a.apk_url),
            assets
                .and_then(|a| a.jar_url.as_ref())
                .filter(|u| !u.is_empty()),
            assets.map(|a| &a.icon_url).filter(|u| !u.is_empty()),
            serde_json::to_string(&row)?,
        ])?;
    }
    Ok(())
}
/// The sources of an entry, if the entry makes sense.
fn entry(e: &Extension) -> Option<Vec<CatalogSource>> {
    let assets = e.resources.as_ref()?;
    let addresses = [Some(&assets.apk_url), assets.jar_url.as_ref()];
    let sane = !e.package_name.is_empty()
        && e.package_name.len() <= 200
        && e.package_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))
        && e.version_code > 0
        && i32::try_from(e.version_code).is_ok()
        && addresses
            .into_iter()
            .flatten()
            .filter(|u| !u.is_empty())
            .all(|u| ext_repo::https(u).is_ok());
    sane.then(|| {
        e.sources
            .iter()
            .map(|s| CatalogSource {
                id: SourceId(s.id),
                name: s.name.clone(),
                language: s.language.clone(),
                url: s.home_url.clone(),
            })
            .collect()
    })
}
fn read(db: &Connection) -> Result<Vec<Row>> {
    let mut rows = db
        .prepare(
            "SELECT repo,package,name,version,version_name,lib,warning,icon_url,sources FROM catalog_entry",
        )?
        .query_map([], |r| {
            let sources: String = r.get(8)?;
            let library: String = r.get(5)?;
            Ok(Available {
                repo: RepoId(r.get(0)?),
                package: PackageName(r.get(1)?),
                name: r.get(2)?,
                version: r.get(3)?,
                version_name: r.get(4)?,
                supported: LIBRARIES.contains(&&*library),
                library,
                warning: ContentWarning::from_code(r.get(6)?),
                icon: r.get(7)?,
                sources: serde_json::from_str(&sources).unwrap_or_default(),
                installed: None,
                update: false,
            })
        })?
        .map(|entry| {
            let entry = entry?;
            let mut words = text::title_key(&entry.name);
            for s in &entry.sources {
                words.push(' ');
                words.push_str(&text::title_key(&s.name));
                words.push(' ');
                words.push_str(&s.url);
            }
            Ok(Row { entry, words })
        })
        .collect::<Result<Vec<_>>>()?;
    rows.sort_by_cached_key(|r| (text::title_key(&r.entry.name), r.entry.package.clone()));
    Ok(rows)
}
impl Extensions {
    /// How many installed extensions have a newer version waiting.
    pub fn updates(&self) -> Result<u32> {
        let found = self.0.db.read(|db| {
            Ok(db.query_row(
                "SELECT count(*) FROM install i JOIN catalog_entry c ON c.repo=i.repo AND c.package=i.package
                 WHERE c.version>i.version AND NOT i.pinned AND c.lib IN (?1,?2,?3)",
                LIBRARIES,
                |r| r.get::<_, i64>(0),
            )?)
        })?;
        number(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{Context as TaskContext, Waker};
    use sumiya_core::{Event, Priority};

    #[test]
    fn old_catalogues_are_checked_even_when_installing_updates_is_off() {
        crate::with_profile(|x| {
            let mut settings = x.0.db.settings().unwrap();
            settings.updates.extensions = false;
            x.configure(&settings);
            x.0.exec.block_on(async {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let url = format!("https://{}/catalogue", listener.local_addr().unwrap());
                x.0.db.write(|db| {
                    db.execute("INSERT INTO repo(url,fingerprint,validators,catalog,refreshed)
                        VALUES(?,'f','{}','{}',0)", [url])?;
                    Ok(())
                }).unwrap();
                // The start of a connection is enough; no certificate or outside site.
                let ctl = Ctl::new(Priority::Background);
                tokio::select! {
                    accepted = listener.accept() => { accepted.unwrap(); }
                    result = x.update_automatically(&ctl) => panic!("no refresh: {result:?}"),
                    () = tokio::time::sleep(std::time::Duration::from_secs(5)) => panic!("no connection"),
                }
                ctl.cancel.cancel();
            });
        });
    }

    #[test]
    fn a_repository_is_announced_even_if_nobody_collects_the_answer() {
        crate::with_profile(|x| {
            let url = "https://example.org/index.pb";
            let key = "a".repeat(64);
            let store = Store {
                name: "Books".into(),
                signing_key: key.clone(),
                extension_list: Some(ext_repo::List::default()),
                ..Store::default()
            };
            *lock(&x.0.preview) = Some((url.into(), store));
            let ctl = Ctl::new(Priority::Visible);
            let events = x.0.exec.bus().subscribe(None);
            let mut add = std::pin::pin!(x.add_repository(url, &key, &ctl));
            // Queue the write while the writer is busy, then never poll the caller again.
            x.0.db
                .write(|_| {
                    let mut cx = TaskContext::from_waker(Waker::noop());
                    assert!(add.as_mut().poll(&mut cx).is_pending());
                    Ok(())
                })
                .unwrap();
            // The profile has one disk thread, so this read follows the write.
            let rows =
                x.0.exec
                    .block_on(x.disk(&ctl, Extensions::repositories))
                    .unwrap();
            assert_eq!(rows[0].url, url);
            assert_eq!(events.drain(), [Event::Extensions]);
        });
    }
}
