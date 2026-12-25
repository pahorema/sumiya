//! Small values kept by name, and the documents built on them.
use crate::Database;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};
use sumiya_core::{PreferenceScope, Preferences, Result, Settings};

const SETTINGS: &str = "settings";

fn raw(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .prepare_cached("SELECT value FROM setting WHERE key=?")?
        .query_row([key], |r| r.get(0))
        .optional()?)
}
pub(crate) fn get<T: DeserializeOwned>(db: &Connection, key: &str) -> Result<Option<T>> {
    Ok(raw(db, key)?
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?)
}
pub(crate) fn set<T: Serialize + ?Sized>(db: &Connection, key: &str, value: &T) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO setting(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )?
    .execute(params![key, serde_json::to_string(value)?])?;
    Ok(())
}

impl Database {
    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.read(|db| get(db, key))
    }
    pub fn set<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.write(|tx| set(tx, key, value))
    }
    /// Edit the current value under the write lock. Missing or incompatible
    /// documents start at the default; return false to leave storage untouched.
    pub fn change_setting<T: DeserializeOwned + Serialize + Default>(
        &self,
        key: &str,
        edit: impl FnOnce(&mut T) -> bool,
    ) -> Result<()> {
        self.write(|tx| {
            let mut value = raw(tx, key)?
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            if edit(&mut value) {
                set(tx, key, &value)?;
            }
            Ok(())
        })
    }
    pub fn forget(&self, key: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM setting WHERE key=?", [key])?;
            Ok(())
        })
    }

    pub fn settings(&self) -> Result<Settings> {
        Ok(self
            .get::<serde_json::Value>(SETTINGS)?
            .map(|raw| Settings::from_saved(&raw))
            .unwrap_or_default())
    }
    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        self.set(SETTINGS, settings)
    }

    /// The most specific preferences saved among `scopes`, which go from general to
    /// specific. Also says where they came from.
    pub fn preferences(
        &self,
        scopes: &[PreferenceScope],
    ) -> Result<(Preferences, Option<PreferenceScope>)> {
        self.read(|db| {
            for scope in scopes.iter().rev() {
                if let Some(found) = get::<Preferences>(db, &scope.key())? {
                    return Ok((found.checked(), Some(*scope)));
                }
            }
            Ok((Preferences::default(), None))
        })
    }
    pub fn save_preferences(&self, scope: PreferenceScope, value: &Preferences) -> Result<()> {
        self.set(&scope.key(), value)
    }
    pub fn forget_preferences(&self, scope: PreferenceScope) -> Result<()> {
        self.forget(&scope.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{MangaId, Mode, SourceId};

    #[test]
    fn concurrent_edits_keep_both_windows_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reader.sqlite");
        let a = Database::open(&path).unwrap();
        let b = Database::open(&path).unwrap();
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for (slot, db) in [&a, &b].into_iter().enumerate() {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..10 {
                        db.change_setting("view", |values: &mut [u32; 2]| {
                            values[slot] += 1;
                            true
                        })
                        .unwrap();
                    }
                });
            }
        });
        assert_eq!(a.get::<[u32; 2]>("view").unwrap(), Some([10, 10]));
    }

    #[test]
    fn incompatible_settings_are_only_replaced_by_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.set("view", "old").unwrap();
        db.change_setting("view", |_: &mut Vec<u32>| false).unwrap();
        assert_eq!(db.get::<String>("view").unwrap().as_deref(), Some("old"));
        db.change_setting("view", |v: &mut Vec<u32>| {
            v.push(42);
            true
        })
        .unwrap();
        assert_eq!(db.get::<Vec<u32>>("view").unwrap(), Some(vec![42]));
        db.write(|tx| Ok(tx.execute("DROP TABLE setting", [])?))
            .unwrap();
        assert!(db.change_setting("view", |_: &mut Vec<u32>| false).is_err());
    }

    #[test]
    fn the_most_specific_preferences_win() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let scopes = [
            PreferenceScope::Global,
            PreferenceScope::Source(SourceId(5)),
            PreferenceScope::Manga(MangaId(9)),
        ];
        assert_eq!(
            db.preferences(&scopes).unwrap(),
            (Preferences::default(), None)
        );
        let strip = Preferences {
            layout: Mode::Strip,
            ..Preferences::default()
        };
        db.save_preferences(scopes[1], &strip).unwrap();
        assert_eq!(db.preferences(&scopes).unwrap(), (strip, Some(scopes[1])));
        let double = Preferences {
            layout: Mode::Double,
            ..Preferences::default()
        };
        db.save_preferences(scopes[2], &double).unwrap();
        assert_eq!(db.preferences(&scopes).unwrap().0.layout, Mode::Double);
        db.forget_preferences(scopes[2]).unwrap();
        assert_eq!(db.preferences(&scopes).unwrap().0.layout, Mode::Strip);
        let mut settings = db.settings().unwrap();
        settings.appearance.cover_width = 200;
        db.save_settings(&settings).unwrap();
        assert_eq!(db.settings().unwrap(), settings);
    }
}
