//! Profiles to play with.
use crate::{
    record::Kind,
    tables::{Scope, Tables, Values, Want},
};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
};
use sumiya_core::{Result, SecretStore, Settings};
use sumiya_database::Database;

pub(crate) struct Flip;
impl SecretStore for Flip {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        Ok(plain.iter().map(|b| !b).collect())
    }
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>> {
        self.seal(sealed)
    }
}

pub(crate) type Shared = Arc<Mutex<Settings>>;
pub(crate) fn source(settings: &Shared) -> crate::SettingsSource {
    let settings = settings.clone();
    Arc::new(move || Arc::new(settings.lock().unwrap().clone()))
}

pub(crate) fn profile(dir: &Path) -> Database {
    let db = Database::open(&dir.join("reader.sqlite")).unwrap();
    sql(
        &db,
        "INSERT INTO repo(id,url,fingerprint,validators,catalog,name) VALUES(1,'https://repo.example/index.min.json','k','{}','{}','Repo');
         INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name) VALUES('ext.a',1,3,'h','c','[]','Fonte A','1.3');
         INSERT INTO source(id,package,name,language) VALUES(5,'ext.a','Fonte A','it');",
    );
    db
}
pub(crate) fn sql(db: &Database, text: &str) {
    db.write(|tx| {
        tx.execute_batch(text)?;
        Ok(())
    })
    .unwrap();
}
pub(crate) fn number(db: &Database, text: &str) -> i64 {
    db.read(|c| Ok(c.query_row(text, [], |r| r.get(0))?))
        .unwrap()
}
pub(crate) fn text(db: &Database, query: &str) -> String {
    db.read(|c| Ok(c.query_row(query, [], |r| r.get(0))?))
        .unwrap()
}

/// Three titles of source 5, `/a` to `/c`, with chapters `1` to `3` each.
pub(crate) fn fill(db: &Database) {
    for (n, url) in ["/a", "/b", "/c"].iter().enumerate() {
        sql(
            db,
            &format!(
                "INSERT INTO manga(package,source,url,title,author,genres,favorite,added) VALUES('ext.a',5,'{url}','Titolo {n}','Autore','[\"Azione\"]',0,NULL);
                 INSERT INTO chapter(manga,url,title,position,number,volume,pages)
                    SELECT id,'1','Primo',2,1,1,20 FROM manga WHERE url='{url}' UNION ALL SELECT id,'2','Secondo',1,2.5,1,20 FROM manga WHERE url='{url}'
                    UNION ALL SELECT id,'3','Terzo',0,3,NULL,20 FROM manga WHERE url='{url}';"
            ),
        );
    }
}

/// Everything the reader owns, in a form that can be compared between profiles.
pub(crate) fn state(db: &Database) -> BTreeMap<(Kind, String), Values> {
    db.read(|c| {
        let mut tables = Tables::new(c, Scope::default());
        let mut out = BTreeMap::new();
        for kind in Kind::ALL {
            for row in tables.load(kind, &Want::All)? {
                if !row.fields.is_empty() {
                    out.insert((kind, row.key), row.fields);
                }
            }
        }
        Ok(out)
    })
    .unwrap()
}
