//! Installed sources: the reader's choices about them and their own settings.
use crate::{Extensions, lock, missing_source, note, repos::same_language, webview::WebTexts};
use std::{collections::HashMap, path::PathBuf};
use sumiya_core::{
    ContentHash, Context, Ctl, Error, ErrorKind, Field, FieldValue, PackageName, Priority, Result,
    SourceHealth, SourceId, SourceInfo, Timestamp,
};
use sumiya_database::{Connection, OptionalExtension, Row, Transaction, params, rusqlite};
use sumiya_jvm::{Artifact, LoadedSource};

const SOURCE: &str = "SELECT s.id,s.package,s.name,s.language,i.version,s.configurable,s.latest,
    coalesce(t.favorite,0),coalesce(t.enabled,1),coalesce(t.position,0),
    t.last_success,t.last_failure,t.last_error,t.latency_ms,coalesce(t.successes,0),coalesce(t.failures,0)
    FROM source s JOIN install i ON i.package=s.package LEFT JOIN source_state t ON t.source=s.id";
const ORDER: &str = "ORDER BY coalesce(t.favorite,0) DESC,coalesce(t.position,0),s.name COLLATE NOCASE,s.language,s.id";

fn info(r: &Row<'_>) -> rusqlite::Result<SourceInfo> {
    let time = |i| r.get::<_, Option<i64>>(i).map(|t| t.map(Timestamp));
    Ok(SourceInfo {
        id: SourceId(r.get(0)?),
        package: PackageName(r.get(1)?),
        name: r.get(2)?,
        language: r.get(3)?,
        version: r.get(4)?,
        configurable: r.get(5)?,
        latest: r.get(6)?,
        favorite: r.get(7)?,
        enabled: r.get(8)?,
        order: r.get(9)?,
        health: SourceHealth {
            last_success: time(10)?,
            last_failure: time(11)?,
            last_error: r.get(12)?,
            latency_ms: r.get(13)?,
            successes: r.get(14)?,
            failures: r.get(15)?,
        },
    })
}
pub(crate) fn of_package(db: &Connection, package: &str) -> Result<Vec<SourceInfo>> {
    db.prepare_cached(&format!("{SOURCE} WHERE s.package=? {ORDER}"))?
        .query_map([package], info)?
        .map(|r| Ok(r?))
        .collect()
}

/// Make the rows of a package match what its extension offers.
pub(crate) fn store(tx: &Transaction<'_>, package: &str, sources: &[LoadedSource]) -> Result<()> {
    for s in sources {
        let taken: Option<String> = tx
            .prepare_cached("SELECT package FROM source WHERE id=? AND package<>?")?
            .query_row(params![s.id.get(), package], |r| r.get(0))
            .optional()?;
        if let Some(other) = taken {
            return Err(Error::new(
                ErrorKind::Conflict,
                format!("{other} already has the source {}", s.id),
            )
            .key("error-extension-conflict")
            .arg("name", &s.name));
        }
        tx.prepare_cached(
            "INSERT INTO source(id,package,name,language,configurable,latest) VALUES(?,?,?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,language=excluded.language,
                configurable=excluded.configurable,latest=excluded.latest",
        )?
        .execute(params![
            s.id.get(),
            package,
            s.name,
            s.language,
            s.configurable,
            s.latest
        ])?;
        // Titles restored from a backup were waiting for this source.
        tx.prepare_cached("UPDATE OR IGNORE manga SET package=? WHERE source=? AND package=?")?
            .execute(params![
                package,
                s.id.get(),
                PackageName::unbound(s.id).as_str()
            ])?;
    }
    let kept: Vec<i64> = sources.iter().map(|s| s.id.get()).collect();
    tx.prepare_cached(
        "DELETE FROM source WHERE package=? AND id NOT IN (SELECT value FROM json_each(?))",
    )?
    .execute(params![package, serde_json::to_string(&kept)?])?;
    tx.prepare_cached("UPDATE install SET sources=? WHERE package=?")?
        .execute(params![serde_json::to_string(sources)?, package])?;
    Ok(())
}

impl Extensions {
    pub(crate) fn usable_sources(&self) -> Result<Vec<SourceInfo>> {
        self.0.db.read(|db| {
            db.prepare_cached(&format!(
                "{SOURCE} WHERE i.enabled AND coalesce(t.enabled,1) {ORDER}"
            ))?
            .query_map([], info)?
            .map(|r| Ok(r?))
            .collect()
        })
    }
    /// The sources a search over everything should ask: enabled, and in one of the
    /// languages of the settings if there are any.
    pub fn searchable_sources(&self) -> Result<Vec<SourceInfo>> {
        let languages = lock(&self.0.settings).network.languages.clone();
        let mut sources = self.usable_sources()?;
        sources.retain(|s| {
            languages.is_empty()
                || matches!(&*s.language, "all" | "multi" | "other")
                || languages.iter().any(|l| same_language(l, &s.language))
        });
        Ok(sources)
    }
    pub fn source(&self, id: SourceId) -> Result<SourceInfo> {
        self.0.db.read(|db| {
            db.prepare_cached(&format!("{SOURCE} WHERE s.id=?"))?
                .query_row([id.get()], info)
                .optional()?
                .ok_or_else(missing_source)
        })
    }

    pub fn set_favorite(&self, source: SourceId, favorite: bool) -> Result<()> {
        self.choose(source, "favorite", favorite)
    }
    pub fn set_source_enabled(&self, source: SourceId, enabled: bool) -> Result<()> {
        self.choose(source, "enabled", enabled)
    }
    fn choose(&self, source: SourceId, column: &'static str, value: bool) -> Result<()> {
        self.0.db.write(|tx| {
            tx.execute(
                &format!(
                    "INSERT INTO source_state(source,{column}) VALUES(?,?)
                     ON CONFLICT(source) DO UPDATE SET {column}=excluded.{column}"
                ),
                params![source.get(), value],
            )?;
            Ok(())
        })?;
        self.changed();
        Ok(())
    }
    /// Put sources in this order. Those not named come before all of them.
    pub fn set_order(&self, order: &[SourceId]) -> Result<()> {
        self.0.db.write(|tx| {
            for (position, source) in (1i64..).zip(order) {
                tx.prepare_cached(
                    "INSERT INTO source_state(source,position) VALUES(?,?)
                     ON CONFLICT(source) DO UPDATE SET position=excluded.position",
                )?
                .execute(params![source.get(), position])?;
            }
            Ok(())
        })?;
        self.changed();
        Ok(())
    }

    /// Let the extension of a source reach servers on this computer, such as a library
    /// server the reader runs. Its process is then confined less: it can read the user's
    /// files, though not change them. Off unless the reader asks for it.
    pub async fn allow_this_computer(
        &self,
        package: &PackageName,
        allow: bool,
        ctl: &Ctl,
    ) -> Result<()> {
        let _open = self.exclusive(package, ctl).await?;
        let name = package.clone();
        self.disk(ctl, move |this| {
            let key = note("this-computer", &name);
            if allow {
                this.0.db.set(&key, &true)
            } else {
                this.0.db.forget(&key)
            }
        })
        .await?;
        self.0.pool.retire(package).await;
        self.forget_answers(None);
        self.changed();
        Ok(())
    }
    pub fn is_allowed_this_computer(&self, package: &PackageName) -> Result<bool> {
        Ok(self
            .0
            .db
            .get(&note("this-computer", package))?
            .unwrap_or(false))
    }

    /// What a worker needs to run the extension of a source.
    pub(crate) fn artifact(&self, source: SourceId) -> Result<Artifact> {
        let found = self.0.db.read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT i.package,i.hash,i.classes,i.enabled FROM source s
                     JOIN install i ON i.package=s.package WHERE s.id=?",
                )?
                .query_row([source.get()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ))
                })
                .optional()?)
        })?;
        let (package, hash, classes, enabled) = found.ok_or_else(missing_source)?;
        if !enabled {
            return Err(
                Error::new(ErrorKind::NotFound, "the extension is turned off")
                    .key("error-extension-disabled"),
            );
        }
        self.artifact_of(PackageName(package), &hash, classes)
    }
    pub(crate) fn artifact_of(
        &self,
        package: PackageName,
        hash: &str,
        classes: String,
    ) -> Result<Artifact> {
        let hash: ContentHash = hash.parse().or_kind(ErrorKind::Corrupt, "digest")?;
        Ok(Artifact {
            jar: self.jar(hash),
            this_computer: self.is_allowed_this_computer(&package)?,
            package,
            hash,
            classes,
        })
    }
    pub(crate) fn jar(&self, hash: ContentHash) -> PathBuf {
        self.0.paths.extensions().join(format!("{hash}.jar"))
    }
    /// The extension that answered last, if it did so in the last three days.
    pub(crate) fn last_used(&self) -> Result<Option<Artifact>> {
        let since = Timestamp::now().get() - 3 * 86_400;
        let source = self.0.db.read(|db| {
            Ok(db
                .query_row(
                    "SELECT s.id FROM source s JOIN install i ON i.package=s.package
                     JOIN source_state t ON t.source=s.id
                     WHERE i.enabled AND t.enabled AND t.last_success>? ORDER BY t.last_success DESC LIMIT 1",
                    [since],
                    |r| r.get(0),
                )
                .optional()?)
        })?;
        source.map(|id| self.artifact(SourceId(id))).transpose()
    }
    /// The reader is looking at this source and will probably open it.
    pub async fn prepare(&self, source: SourceId) {
        let ctl = Ctl::new(Priority::Background);
        if let Ok(at) = self.disk(&ctl, move |this| this.artifact(source)).await {
            self.0.pool.warm(&at);
        }
    }

    /// The settings of a source. The text of [`sumiya_core::FieldControl::Text`] is never
    /// included, only whether there is one.
    pub async fn preferences(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        self.with(source, ctl, |pool, at, ctl| async move {
            pool.preferences(&at, source, Vec::new(), &ctl).await
        })
        .await
    }
    /// Change settings of a source. Returns all of them as they are afterwards: the
    /// extension may have turned a value down.
    pub async fn set_preferences(
        &self,
        source: SourceId,
        edits: Vec<(String, FieldValue)>,
        ctl: &Ctl,
    ) -> Result<Vec<Field>> {
        let fields = self
            .with(source, ctl, |pool, at, ctl| {
                let edits = edits.clone();
                async move { pool.preferences(&at, source, edits, &ctl).await }
            })
            .await?;
        self.start_over(source).await;
        Ok(fields)
    }
    /// Many extensions read their settings once. A new process sees the new ones, and may
    /// even offer other sources.
    async fn start_over(&self, source: SourceId) {
        let ctl = Ctl::new(Priority::Adjacent);
        let Ok(at) = self.disk(&ctl, move |this| this.artifact(source)).await else {
            return;
        };
        self.0.pool.retire(&at.package).await;
        self.forget_answers(None);
        lock(&self.0.compared).remove(&at.hash);
        self.compare_later(source, &at);
    }
    /// An extension can offer other sources than when it was installed: some have one for
    /// each server the reader sets up. Looked at once for each version and start.
    pub(crate) fn compare_later(&self, source: SourceId, at: &Artifact) {
        if !lock(&self.0.compared).insert(at.hash) {
            return;
        }
        let (this, at) = (self.clone(), at.clone());
        self.0.exec.spawn(async move {
            let ctl = Ctl::new(Priority::Adjacent);
            let result = async {
                // Never restart a retired worker from a delayed comparison after an
                // update, removal or change of permissions.
                let door = this.door(&at.package);
                let _open = door.read().await;
                let current = this.disk(&ctl, move |this| this.artifact(source)).await?;
                if current != at {
                    return Ok(());
                }
                let sources = this.0.pool.open(&at, &ctl).await?;
                let changed = this
                    .disk(&ctl, move |this| this.adopt(&at, &sources))
                    .await?;
                if changed {
                    this.changed();
                }
                Ok::<_, Error>(())
            };
            if let Err(e) = result.await {
                tracing::debug!("sources not compared: {e:#}");
            }
        });
    }
    /// Keep the sources a loaded extension offers. Returns whether they are others.
    fn adopt(&self, at: &Artifact, sources: &[LoadedSource]) -> Result<bool> {
        let package = &at.package;
        self.0.db.write(|tx| {
            let hash: Option<String> = tx
                .prepare_cached("SELECT hash FROM install WHERE package=?")?
                .query_row([package.as_str()], |r| r.get(0))
                .optional()?;
            if hash != Some(at.hash.to_string()) {
                // Replaced or removed meanwhile.
                return Ok(false);
            }
            let known: HashMap<i64, LoadedSource> = tx
                .prepare_cached(
                    "SELECT id,name,language,configurable,latest FROM source WHERE package=?",
                )?
                .query_map([package.as_str()], |r| {
                    let id = r.get(0)?;
                    let source = LoadedSource {
                        id: SourceId(id),
                        name: r.get(1)?,
                        language: r.get(2)?,
                        configurable: r.get(3)?,
                        latest: r.get(4)?,
                    };
                    Ok((id, source))
                })?
                .collect::<Result<_, _>>()?;
            let same = known.len() == sources.len()
                && sources.iter().all(|s| known.get(&s.id.get()) == Some(s));
            if !same {
                store(tx, package.as_str(), sources)?;
            }
            Ok(!same)
        })
    }

    /// Open the site of a source in a window of its own, for a check only a person can
    /// pass. `page` is the address the challenge was met at, if known. Cookies reach the
    /// extension only if the reader agrees when closing the window. Returns how many.
    pub async fn web_check(
        &self,
        source: SourceId,
        page: Option<&str>,
        texts: &WebTexts,
        ctl: &Ctl,
    ) -> Result<u32> {
        let page = page.map(str::to_owned);
        let origin = self
            .with(source, ctl, |pool, at, ctl| {
                let page = page.clone();
                async move { pool.origin(&at, source, page, &ctl).await }
            })
            .await?;
        let command = lock(&self.0.browser).clone();
        let cookies = crate::webview::ask(command, &origin, texts, ctl).await?;
        let count = self
            .with(source, ctl, |pool, at, ctl| {
                let (origin, cookies) = (origin.clone(), cookies.clone());
                async move {
                    pool.import_cookies(&at, source, &origin, cookies, &ctl)
                        .await
                }
            })
            .await?;
        self.forget_answers(Some(source));
        Ok(count)
    }
}
