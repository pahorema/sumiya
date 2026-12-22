//! Tokens and passwords, kept sealed in the `secret` table.
use crate::Database;
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use sumiya_core::{Context, ErrorKind, Result, SecretStore};

#[derive(Clone)]
pub struct Secrets {
    db: Database,
    store: Arc<dyn SecretStore>,
}
impl Secrets {
    pub fn new(db: Database, store: Arc<dyn SecretStore>) -> Self {
        Self { db, store }
    }
    pub fn get(&self, name: &str) -> Result<Option<String>> {
        let sealed: Option<Vec<u8>> = self.db.read(|db| {
            Ok(db
                .prepare_cached("SELECT value FROM secret WHERE name=?")?
                .query_row([name], |r| r.get(0))
                .optional()?)
        })?;
        sealed
            .map(|raw| {
                String::from_utf8(self.store.open(&raw)?)
                    .or_kind(ErrorKind::Corrupt, "a secret is not text")
            })
            .transpose()
    }
    pub fn put(&self, name: &str, value: &str) -> Result<()> {
        let sealed = self.store.seal(value.as_bytes())?;
        self.db.write(|tx| {
            tx.prepare_cached(
                "INSERT INTO secret(name,value) VALUES(?,?)
                 ON CONFLICT(name) DO UPDATE SET value=excluded.value",
            )?
            .execute(params![name, sealed])?;
            Ok(())
        })
    }
    pub fn remove(&self, name: &str) -> Result<()> {
        self.db.write(|tx| {
            tx.execute("DELETE FROM secret WHERE name=?", [name])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Flip;
    impl SecretStore for Flip {
        fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
            Ok(plain.iter().map(|b| !b).collect())
        }
        fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
            self.seal(sealed)
        }
    }
    #[test]
    fn only_sealed_values_reach_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        let secrets = Secrets::new(db.clone(), Arc::new(Flip));
        assert_eq!(secrets.get("a").unwrap(), None);
        secrets.put("a", "first").unwrap();
        secrets.put("a", "second").unwrap();
        assert_eq!(secrets.get("a").unwrap().as_deref(), Some("second"));
        let raw: Vec<u8> = db
            .read(|c| Ok(c.query_row("SELECT value FROM secret", [], |r| r.get(0))?))
            .unwrap();
        assert_ne!(raw, b"second");
        secrets.remove("a").unwrap();
        assert_eq!(secrets.get("a").unwrap(), None);
    }
}
