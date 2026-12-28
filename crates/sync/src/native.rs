//! Sumiya's own backup: one ZIP file with records as lines of JSON.
//!
//! Lines of JSON rather than a copy of the database, because a backup has to be useful
//! in ways a copy cannot: restored in part, into a profile that already holds something,
//! by a version whose tables look different, and inspected without opening anything. A
//! plain copy is still made automatically before every restore and every upgrade.
use crate::{
    record::{Field, INFO, Kind, Record, Section},
    restore::{Choice, RestoreReport, restore},
    tables::{Name, Scope, Tables, Want, parse_key, reads, within},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use sumiya_core::{
    ChapterId, Context, Ctl, Error, ErrorKind, MangaId, Paths, Result, Timestamp, digest, ensure,
    hex,
};
use sumiya_database::{Connection, Database, params, rusqlite};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

pub const EXTENSION: &str = "sumiya";
const FORMAT: &str = "sumiya-backup";
const VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const EXTENSIONS: &str = "extensions.json";
const MAX_MEMBERS: usize = 2_000_000;
const MAX_MANIFEST: u64 = 512 << 20;
const MAX_RECORDS: u64 = 4 << 30;
const MAX_LINE: u64 = 16 << 20;
const MAX_PICTURE: u64 = 48 << 20;
const MAX_PAGES: u32 = 3000;

/// Progress of long work: steps done and steps in all.
pub type Step = Arc<dyn Fn(u32, u32) + Send + Sync>;

#[derive(Clone)]
pub struct BackupOptions {
    pub sections: BTreeSet<Section>,
    /// Include fetched covers as well as those the reader chose.
    pub covers: bool,
    /// Pages of these saved chapters. They can make the file very large.
    pub chapters: Vec<ChapterId>,
}
impl Default for BackupOptions {
    fn default() -> Self {
        Self {
            sections: Section::ALL.into(),
            covers: false,
            chapters: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Member {
    name: String,
    bytes: u64,
    sha256: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manifest {
    format: String,
    version: u32,
    /// Version of the application that wrote the file.
    app: String,
    created: Timestamp,
    sections: BTreeSet<Section>,
    /// How many records of each kind.
    records: BTreeMap<String, u32>,
    covers: u32,
    chapters: u32,
    // Older readers reject unknown ZIP members but ignore extra manifest fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    library: Option<LibraryData>,
    members: Vec<Member>,
}
/// What a backup holds.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BackupContents {
    pub path: PathBuf,
    pub app: String,
    pub created: Timestamp,
    pub bytes: u64,
    pub sections: BTreeSet<Section>,
    pub titles: u32,
    pub read_chapters: u32,
    pub records: BTreeMap<String, u32>,
    pub covers: u32,
    pub saved_chapters: u32,
    pub extensions: Vec<SavedExtension>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedExtension {
    pub package: String,
    pub name: String,
    pub version: i64,
    pub version_name: String,
    /// The repository it came from, and the key its publisher signs with. Neither is
    /// trusted because a backup says so: the reader confirms them again.
    pub repository: String,
    pub repository_name: String,
    pub fingerprint: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct SourceChoice {
    source: i64,
    favorite: bool,
    enabled: bool,
    position: i64,
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Extensions {
    installed: Vec<SavedExtension>,
    sources: Vec<SourceChoice>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LibraryData {
    roots: Vec<Root>,
    works: Vec<Work>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Root {
    path: String,
    enabled: bool,
    added: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Work {
    title: String,
    fixed: bool,
    anilist: Option<i64>,
    myanimelist: Option<i64>,
    preferred: Option<String>,
    editions: Vec<String>,
}

fn damaged(what: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Integrity, format!("{what} is damaged")).key("error-backup-damaged")
}
fn from_zip(e: zip::result::ZipError) -> Error {
    match e {
        zip::result::ZipError::Io(e) => e.into(),
        zip::result::ZipError::FileNotFound => damaged("a member"),
        e => Error::from_cause(ErrorKind::Corrupt, e).key("error-backup-format"),
    }
}
/// Keys hold addresses with any character; members of the archive need plain names.
fn member_name(folder: &str, key: &str) -> String {
    format!("{folder}/{}", &digest(key.as_bytes())[..32])
}
fn member_limit(name: &str) -> u64 {
    if name == MANIFEST {
        MAX_MANIFEST
    } else if name.starts_with("records/") {
        MAX_RECORDS
    } else if name == EXTENSIONS || name.ends_with("/chapter.json") {
        MAX_LINE
    } else {
        MAX_PICTURE
    }
}

/// Counts and digests what passes through.
struct Measured<W> {
    to: W,
    bytes: u64,
    sha: Sha256,
}
impl<W: Write> Write for Measured<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.to.write(buf)?;
        self.bytes += n as u64;
        self.sha.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}
type Writer<'a> = ZipWriter<BufWriter<&'a mut File>>;
struct Archive<'a> {
    zip: Writer<'a>,
    members: Vec<Member>,
}
impl<'a> Archive<'a> {
    fn add(
        &mut self,
        name: String,
        method: CompressionMethod,
        write: impl FnOnce(&mut Measured<&mut Writer<'a>>) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            self.members.len() < MAX_MEMBERS - 1,
            Unsupported,
            "too many members"
        );
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(method == CompressionMethod::Deflated);
        self.zip
            .start_file(name.as_str(), options)
            .map_err(from_zip)?;
        let mut out = Measured {
            to: &mut self.zip,
            bytes: 0,
            sha: Sha256::new(),
        };
        write(&mut out)?;
        ensure!(
            out.bytes <= member_limit(&name),
            Unsupported,
            "{name} is too large"
        );
        self.members.push(Member {
            name,
            bytes: out.bytes,
            sha256: hex(&out.sha.finalize()),
        });
        Ok(())
    }
}

/// Write a backup. The file appears complete or not at all, and never replaces another.
pub fn create_backup(
    db: &Database,
    paths: &Paths,
    target: &Path,
    options: &BackupOptions,
    ctl: &Ctl,
    step: Option<&Step>,
) -> Result<BackupContents> {
    ctl.check()?;
    let target = std::path::absolute(target)?;
    let exists = || {
        Error::new(ErrorKind::Conflict, "a file with this name exists")
            .key("error-file-exists")
            .arg("path", sumiya_files::shown(&target).display())
    };
    ensure_absent(&target, exists)?;
    let folder = target
        .parent()
        .or_kind(ErrorKind::Invalid, "a backup needs a folder")?;
    let _grant = sumiya_files::hold(folder);
    let provider = sumiya_files::documents(folder);
    let stage = match provider {
        Some(provider) => {
            provider.writable(folder)?;
            provider.scratch()?
        }
        None => {
            fs::create_dir_all(folder)?;
            folder.canonicalize()?
        }
    };
    let mut temp = tempfile::Builder::new()
        .prefix(".sumiya-")
        .suffix(".part")
        .tempfile_in(stage)?;
    let total = 2 + options.chapters.len() as u32;
    let progress = |done: u32| {
        if let Some(step) = step {
            step(done, total);
        }
    };
    let mut archive = Archive {
        zip: ZipWriter::new(BufWriter::with_capacity(1 << 20, temp.as_file_mut())),
        members: Vec::new(),
    };
    let mut counts: BTreeMap<String, u32> = BTreeMap::new();
    let mut covers: Vec<(String, PathBuf)> = Vec::new();
    // One look at the database for everything, so that the parts fit together.
    let library = db.read(|db| {
        let scope = Scope {
            files: true,
            memo: true,
            every_chapter: true,
        };
        let mut tables = Tables::new(db, scope);
        let mut titles: Vec<String> = Vec::new();
        for kind in Kind::ALL {
            if !reads(kind, &options.sections) {
                continue;
            }
            let mut count = 0;
            archive.add(
                format!("records/{kind}.jsonl"),
                CompressionMethod::Deflated,
                |out| {
                    let mut write = |row: crate::tables::Row| -> Result<()> {
                        let fields: BTreeMap<String, Field> = row
                            .fields
                            .into_iter()
                            .filter(|(n, _)| within(kind, n, &options.sections))
                            .chain(row.info.map(|i| (INFO.to_owned(), i)))
                            .map(|(n, value)| {
                                (
                                    n,
                                    Field {
                                        value,
                                        at: row.since,
                                        by: String::new(),
                                    },
                                )
                            })
                            .collect();
                        if fields.is_empty() && kind != Kind::Setting {
                            return Ok(());
                        }
                        count += 1;
                        let record = Record {
                            kind,
                            key: row.key,
                            fields,
                        };
                        let start = out.bytes;
                        serde_json::to_writer(&mut *out, &record)?;
                        out.write_all(b"\n")?;
                        ensure!(
                            out.bytes - start <= MAX_LINE,
                            Unsupported,
                            "a record is too long"
                        );
                        Ok(())
                    };
                    if kind == Kind::Chapter {
                        // Title by title, so that a large library never sits in memory.
                        for key in &titles {
                            ctl.check()?;
                            for row in tables.load(kind, &Want::Title(key))? {
                                write(row)?;
                            }
                        }
                    } else {
                        for row in tables.load(kind, &Want::All)? {
                            ctl.check()?;
                            if kind == Kind::Manga {
                                titles.push(row.key.clone());
                                if options.sections.contains(&Section::Library) {
                                    covers.extend(cover_of(
                                        db,
                                        paths,
                                        &row.key,
                                        row.id,
                                        options.covers,
                                    )?);
                                }
                            }
                            write(row)?;
                        }
                    }
                    Ok(())
                },
            )?;
            counts.insert(kind.as_str().to_owned(), count);
        }
        if options.sections.contains(&Section::Extensions) {
            let list = extensions(db)?;
            archive.add(EXTENSIONS.to_owned(), CompressionMethod::Deflated, |out| {
                Ok(serde_json::to_writer(out, &list)?)
            })?;
        }
        options
            .sections
            .contains(&Section::Library)
            .then(|| library_data(db))
            .transpose()
    })?;
    progress(1);
    let mut cover_count = 0;
    let mut cover = Vec::new();
    for (name, path) in covers {
        ctl.check()?;
        // Finish reading before starting a ZIP member. A bad cover can be
        // skipped, but a write error must still fail the backup.
        if let Err(e) = read_cover(&path, &mut cover) {
            tracing::warn!("skipping cover {name}: {e:#}");
            continue;
        }
        archive.add(name, CompressionMethod::Stored, |out| {
            Ok(out.write_all(&cover)?)
        })?;
        cover_count += 1;
    }
    drop(cover);
    progress(2);
    let mut chapter_count = 0;
    for (n, chapter) in options.chapters.iter().enumerate() {
        ctl.check()?;
        if add_chapter(&mut archive, db, paths, *chapter, ctl)? {
            chapter_count += 1;
        }
        progress(3 + n as u32);
    }
    let manifest = Manifest {
        format: FORMAT.to_owned(),
        version: VERSION,
        app: env!("CARGO_PKG_VERSION").to_owned(),
        created: Timestamp::now(),
        sections: options.sections.clone(),
        records: counts,
        covers: cover_count,
        chapters: chapter_count,
        library,
        members: std::mem::take(&mut archive.members),
    };
    archive.add(MANIFEST.to_owned(), CompressionMethod::Deflated, |out| {
        Ok(serde_json::to_writer(out, &manifest)?)
    })?;
    let Archive { zip, members: _ } = { archive };
    let mut out = zip.finish().map_err(from_zip)?;
    out.flush()?;
    drop(out);
    temp.as_file().sync_all()?;
    let mut contents = verify_backup(temp.path(), ctl)?;
    ctl.check()?;
    if provider.is_some() {
        let upload = sumiya_files::Pending::copy(&target, temp.path())?;
        ctl.check()?;
        upload.create()
    } else {
        temp.persist_noclobber(&target)
            .map(drop)
            .map_err(|e| e.error)
    }
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            exists()
        } else {
            e.into()
        }
    })?;
    contents.path = target;
    Ok(contents)
}
fn ensure_absent(target: &Path, error: impl FnOnce() -> Error) -> Result<()> {
    if sumiya_files::exists(target)? {
        Err(error())
    } else {
        Ok(())
    }
}
fn cover_of(
    db: &Connection,
    paths: &Paths,
    key: &str,
    id: i64,
    fetched: bool,
) -> Result<Option<(String, PathBuf)>> {
    let (custom, revision): (bool, i64) = db
        .prepare_cached("SELECT custom_cover,cover_revision FROM manga WHERE id=?")?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if !custom && !fetched {
        return Ok(None);
    }
    let path = if custom {
        paths.custom_cover(MangaId(id), revision)
    } else {
        paths.cover(MangaId(id), revision)
    };
    let folder = if custom {
        "covers/custom"
    } else {
        "covers/fetched"
    };
    Ok(path.is_file().then(|| (member_name(folder, key), path)))
}
fn library_data(db: &Connection) -> Result<LibraryData> {
    let roots = db
        .prepare("SELECT path,enabled,added FROM library_root ORDER BY id")?
        .query_map([], |r| {
            Ok(Root {
                path: r.get(0)?,
                enabled: r.get(1)?,
                added: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut works: Vec<Work> = Vec::new();
    let mut last = None;
    let mut stmt = db.prepare(
        "SELECT w.id,w.title,w.fixed,w.anilist,w.myanimelist,m.source,m.url,w.preferred IS m.id
         FROM work w JOIN manga m ON m.work=w.id ORDER BY w.id,m.id",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id = row.get::<_, i64>(0)?;
        if last != Some(id) {
            works.push(Work {
                title: row.get(1)?,
                fixed: row.get(2)?,
                anilist: row.get(3)?,
                myanimelist: row.get(4)?,
                preferred: None,
                editions: Vec::new(),
            });
            last = Some(id);
        }
        let work = works.last_mut().expect("a work for each edition");
        let key = crate::tables::manga_key(row.get(5)?, &row.get::<_, String>(6)?);
        if row.get(7)? {
            work.preferred = Some(key.clone());
        }
        work.editions.push(key);
    }
    Ok(LibraryData { roots, works })
}

impl LibraryData {
    fn restore_roots(&self, db: &Connection, choice: &Choice, ctl: &Ctl) -> Result<u32> {
        if choice.titles.is_some() || self.roots.is_empty() {
            return Ok(0);
        }
        let folded = |path: String| {
            PathBuf::from(if cfg!(windows) {
                path.to_lowercase()
            } else {
                path
            })
        };
        let mut known = db
            .prepare("SELECT path FROM library_root")?
            .query_map([], |r| r.get::<_, String>(0).map(folded))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        let mut added = 0;
        for root in &self.roots {
            ctl.check()?;
            let path = folded(root.path.clone());
            if !path.is_absolute()
                || path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                || path.ancestors().any(|p| known.contains(p))
                || known
                    .range::<PathBuf, _>(&path..)
                    .next()
                    .is_some_and(|p| p.starts_with(&path))
            {
                continue;
            }
            // A backup cannot grant permission to watch a folder or network
            // share. Existing choices never change, even on Replace.
            added += db.prepare_cached(
                "INSERT INTO library_root(path,enabled,added) VALUES(?,0,?) ON CONFLICT DO NOTHING",
            )?.execute(params![root.path, root.added])? as u32;
            known.insert(path);
        }
        Ok(added)
    }

    fn restore_works(
        &self,
        tables: &Tables<'_>,
        choice: &Choice,
        titles: &HashSet<String>,
        ctl: &Ctl,
    ) -> Result<()> {
        let db = tables.db;
        if choice.rule == crate::Rule::Replace {
            // Detach only editions mentioned by the backup. A work can
            // still have other editions, and those stay together.
            let mut query =
                db.prepare("SELECT id,source,url,work FROM manga WHERE work IS NOT NULL")?;
            let mut rows = query.query([])?;
            let mut detach = Vec::new();
            while let Some(row) = rows.next()? {
                let key = crate::tables::manga_key(row.get(1)?, &row.get::<_, String>(2)?);
                if titles.contains(&key) {
                    detach.push((row.get::<_, i64>(0)?, row.get::<_, i64>(3)?));
                }
            }
            for (id, work) in detach {
                db.prepare_cached("UPDATE manga SET work=NULL WHERE id=?")?
                    .execute([id])?;
                db.prepare_cached("UPDATE work SET preferred=NULL WHERE id=? AND preferred=?")?
                    .execute(params![work, id])?;
                db.prepare_cached(
                    "DELETE FROM work WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM manga WHERE work=?1)")?
                    .execute([work])?;
            }
        }
        for work in &self.works {
            ctl.check()?;
            let mut ids = Vec::new();
            let mut preferred = None;
            for key in &work.editions {
                if !titles.contains(key) {
                    continue;
                }
                let Some(id) = tables.manga_id(key)? else {
                    continue;
                };
                if choice.rule != crate::Rule::Replace
                    && db
                        .prepare_cached("SELECT 1 FROM manga WHERE id=? AND work IS NOT NULL")?
                        .exists([id])?
                {
                    continue;
                }
                if work.preferred.as_ref() == Some(key) {
                    preferred = Some(id);
                }
                ids.push(id);
            }
            if ids.is_empty() {
                continue;
            }
            let group: i64 = db.prepare_cached(
                "INSERT INTO work(title,preferred,fixed,anilist,myanimelist) VALUES(?,?,?,?,?) RETURNING id")?
                .query_row(params![work.title, preferred, work.fixed, work.anilist, work.myanimelist], |r| r.get(0))?;
            for id in ids {
                db.prepare_cached("UPDATE manga SET work=? WHERE id=?")?
                    .execute(params![group, id])?;
            }
        }
        Ok(())
    }
}

fn extensions(db: &Connection) -> Result<Extensions> {
    Ok(Extensions {
        installed: db
            .prepare(
                "SELECT i.package,i.name,i.version,i.version_name,r.url,r.name,r.fingerprint FROM install i JOIN repo r ON r.id=i.repo ORDER BY i.package",
            )?
            .query_map([], |r| {
                Ok(SavedExtension {
                    package: r.get(0)?,
                    name: r.get(1)?,
                    version: r.get(2)?,
                    version_name: r.get(3)?,
                    repository: r.get(4)?,
                    repository_name: r.get(5)?,
                    fingerprint: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?,
        sources: db
            .prepare("SELECT source,favorite,enabled,position FROM source_state ORDER BY source")?
            .query_map([], |r| {
                Ok(SourceChoice {
                    source: r.get(0)?,
                    favorite: r.get(1)?,
                    enabled: r.get(2)?,
                    position: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?,
    })
}

fn read_cover(path: &Path, buffer: &mut Vec<u8>) -> Result<()> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    ensure!(
        (1..=MAX_PICTURE).contains(&len),
        Corrupt,
        "cover has {len} bytes"
    );
    buffer.clear();
    buffer.reserve(len as usize + 1);
    file.take(len + 1).read_to_end(buffer)?;
    ensure!(
        buffer.len() as u64 == len,
        Corrupt,
        "cover changed during backup"
    );
    Ok(())
}

fn add_picture(archive: &mut Archive<'_>, name: String, file: File) -> Result<()> {
    let len = file.metadata()?.len();
    ensure!(
        (1..=MAX_PICTURE).contains(&len),
        Corrupt,
        "{name} has {len} bytes"
    );
    archive.add(name, CompressionMethod::Stored, |out| {
        let copied = std::io::copy(&mut file.take(len + 1), out)?;
        ensure!(copied == len, Corrupt, "picture changed during backup");
        Ok(())
    })
}

/// Pages of one saved chapter, named by the chapter's key. Chapters kept in a folder of
/// the reader's own are already outside the profile and are left to them.
fn add_chapter(
    archive: &mut Archive<'_>,
    db: &Database,
    paths: &Paths,
    chapter: ChapterId,
    ctl: &Ctl,
) -> Result<bool> {
    let found: Option<(i64, String, String, Option<u32>)> = db.read(|db| {
        use sumiya_database::OptionalExtension;
        Ok(db
            .prepare_cached(
                "SELECT m.source,m.url,c.url,c.pages FROM chapter c JOIN manga m ON m.id=c.manga
                 WHERE c.id=? AND c.offline AND m.source!=0 AND c.location IS NULL",
            )?
            .query_row([chapter.0], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?)
    })?;
    let Some((source, manga, url, Some(pages))) = found else {
        return Ok(false);
    };
    ensure!((1..=MAX_PAGES).contains(&pages), Corrupt, "{pages} pages");
    // Copies of a profile may not include the download folder.
    if !(0..pages).all(|n| paths.page(chapter, n).is_file()) {
        return Ok(false);
    }
    let key = crate::tables::chapter_key(source, &manga, &url);
    let base = member_name("pages", &key);
    archive.add(
        format!("{base}/chapter.json"),
        CompressionMethod::Stored,
        |out| Ok(serde_json::to_writer(out, &(key, pages))?),
    )?;
    for n in 0..pages {
        ctl.check()?;
        let file = File::open(paths.page(chapter, n))?;
        add_picture(archive, format!("{base}/{n}.img"), file)?;
    }
    Ok(true)
}

type Zip = ZipArchive<BufReader<File>>;
fn bytes(input: impl Read, name: &str) -> Result<Vec<u8>> {
    let limit = member_limit(name);
    let mut raw = Vec::new();
    input
        .take(limit + 1)
        .read_to_end(&mut raw)
        .map_err(|_| damaged(name))?;
    if raw.len() as u64 > limit {
        return Err(damaged(name));
    }
    Ok(raw)
}
fn open(path: &Path) -> Result<(Zip, Manifest)> {
    let file = sumiya_files::open_fresh(path)?;
    let mut zip = ZipArchive::new(BufReader::with_capacity(1 << 18, file)).map_err(from_zip)?;
    ensure!(zip.len() <= MAX_MEMBERS, Unsupported, "too many members");
    let manifest: Manifest = {
        let member = zip.by_name(MANIFEST).map_err(|_| {
            Error::new(ErrorKind::Corrupt, "no manifest").key("error-backup-format")
        })?;
        let raw = bytes(member, MANIFEST)?;
        serde_json::from_slice(&raw)
            .map_err(|e| Error::from_cause(ErrorKind::Corrupt, e).key("error-backup-format"))?
    };
    if manifest.format != FORMAT {
        return Err(
            Error::new(ErrorKind::Corrupt, "another kind of file").key("error-backup-format")
        );
    }
    if manifest.version > VERSION {
        return Err(
            Error::new(ErrorKind::Unsupported, "made by a later version").key("error-backup-newer"),
        );
    }
    Ok((zip, manifest))
}
fn small<T: DeserializeOwned>(zip: &mut Zip, name: &str) -> Result<T> {
    let raw = bytes(zip.by_name(name).map_err(from_zip)?, name)?;
    serde_json::from_slice(&raw).map_err(|_| damaged(name))
}

/// What a file holds, without checking its content.
pub fn inspect_backup(path: &Path) -> Result<BackupContents> {
    let (zip, manifest) = open(path)?;
    contents(path, zip, manifest)
}
fn contents(path: &Path, mut zip: Zip, manifest: Manifest) -> Result<BackupContents> {
    let list: Extensions = if zip.index_for_name(EXTENSIONS).is_some() {
        small(&mut zip, EXTENSIONS)?
    } else {
        Extensions::default()
    };
    let count = |kind: Kind| manifest.records.get(kind.as_str()).copied().unwrap_or(0);
    Ok(BackupContents {
        path: path.to_owned(),
        bytes: zip.into_inner().get_ref().metadata()?.len(),
        app: manifest.app,
        created: manifest.created,
        titles: count(Kind::Manga),
        read_chapters: count(Kind::Chapter),
        sections: manifest.sections,
        records: manifest.records,
        covers: manifest.covers,
        saved_chapters: manifest.chapters,
        extensions: list.installed,
    })
}

/// Compare every member with the digest noted when the file was made.
pub fn verify_backup(path: &Path, ctl: &Ctl) -> Result<BackupContents> {
    let (zip, manifest) = verified(path, ctl)?;
    contents(path, zip, manifest)
}

/// Keep this handle for the restore: another file can take its place on disk.
fn verified(path: &Path, ctl: &Ctl) -> Result<(Zip, Manifest)> {
    ctl.check()?;
    let (mut zip, manifest) = open(path)?;
    let mut remaining: HashSet<&str> = manifest.members.iter().map(|m| m.name.as_str()).collect();
    // Every listed name must open below. Nothing else may be in the archive.
    if remaining.len() != manifest.members.len() || zip.len() != remaining.len() + 1 {
        return Err(damaged(MANIFEST));
    }
    for kind in Kind::ALL {
        let expected = reads(kind, &manifest.sections);
        if manifest.records.contains_key(kind.as_str()) != expected
            || remaining.remove(format!("records/{kind}.jsonl").as_str()) != expected
        {
            return Err(damaged(MANIFEST));
        }
    }
    if remaining.remove(EXTENSIONS) != manifest.sections.contains(&Section::Extensions) {
        return Err(damaged(EXTENSIONS));
    }

    let (mut covers, mut chapters) = (0, 0);
    let mut buffer = vec![0; 1 << 18];
    for member in &manifest.members {
        ctl.check()?;
        let name = member.name.as_str();
        let records = name
            .strip_prefix("records/")
            .and_then(|s| s.strip_suffix(".jsonl"));
        if member.bytes > member_limit(name) || (records.is_none() && member.bytes == 0) {
            return Err(damaged(name));
        }
        let mut input = zip.by_name(name).map_err(|_| damaged(name))?;
        let mut sha = Sha256::new();
        let mut size = 0u64;
        let mut digest = |chunk: &[u8]| {
            size += chunk.len() as u64;
            if size > member.bytes {
                return Err(damaged(name));
            }
            sha.update(chunk);
            Ok(())
        };
        if let Some(kind) = records {
            let count = manifest.records.get(kind).ok_or_else(|| damaged(name))?;
            read_records(input, *count, ctl, digest)?;
        } else {
            loop {
                ctl.check()?;
                let n = input.read(&mut buffer).map_err(|_| damaged(name))?;
                if n == 0 {
                    break;
                }
                digest(&buffer[..n])?;
            }
            drop(input);
        }
        if size != member.bytes || hex(&sha.finalize()) != member.sha256 {
            return Err(damaged(name));
        }
        if name.starts_with("covers/custom/") || name.starts_with("covers/fetched/") {
            covers += 1;
            remaining.remove(name);
        } else if let Some(base) = name.strip_suffix("/chapter.json") {
            // A digest cannot tell us a page was omitted altogether.
            let (key, pages): (String, u32) = small(&mut zip, name)?;
            if !(1..=MAX_PAGES).contains(&pages)
                || !matches!(parse_key(&key), Some(Name::Chapter(source, _, _)) if source != 0)
                || member_name("pages", &key) != base
            {
                return Err(damaged(name));
            }
            for n in 0..pages {
                if !remaining.remove(format!("{base}/{n}.img").as_str()) {
                    return Err(damaged(name));
                }
            }
            chapters += 1;
            remaining.remove(name);
        }
    }
    if !remaining.is_empty() || covers != manifest.covers || chapters != manifest.chapters {
        return Err(damaged(MANIFEST));
    }
    Ok((zip, manifest))
}

fn read_records(
    input: impl Read,
    expected: u32,
    ctl: &Ctl,
    mut visit: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut lines = BufReader::with_capacity(1 << 18, input.take(MAX_RECORDS + 1));
    let mut line = Vec::new();
    let mut remaining = expected;
    let mut total = 0u64;
    loop {
        ctl.check()?;
        line.clear();
        let n = lines
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(|_| damaged("records"))? as u64;
        if n == 0 {
            break;
        }
        total += n;
        if n > MAX_LINE || total > MAX_RECORDS || remaining == 0 {
            return Err(damaged("records"));
        }
        remaining -= 1;
        visit(&line)?;
    }
    if remaining != 0 {
        return Err(damaged("records"));
    }
    Ok(())
}

/// What to bring back besides records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RestoreFiles {
    pub covers: bool,
    pub saved_chapters: bool,
    /// Copy the whole database aside first.
    pub safety_copy: bool,
}
impl Default for RestoreFiles {
    fn default() -> Self {
        Self {
            covers: true,
            saved_chapters: true,
            safety_copy: true,
        }
    }
}
const SAFETY: &str = "before-restore-";
const SAFETY_KEPT: usize = 3;

/// Bring a backup back, or part of it. The whole file is verified first. Records are
/// restored together or not at all; pictures follow, one title or chapter at a time.
pub fn restore_backup(
    db: &Database,
    paths: &Paths,
    path: &Path,
    choice: &Choice,
    files: RestoreFiles,
    ctl: &Ctl,
    step: Option<&Step>,
) -> Result<RestoreReport> {
    let mut report = RestoreReport::default();
    restore_into(db, paths, path, choice, files, ctl, step, &mut report)?;
    Ok(report)
}

pub(crate) fn restore_into(
    db: &Database,
    paths: &Paths,
    path: &Path,
    choice: &Choice,
    files: RestoreFiles,
    ctl: &Ctl,
    step: Option<&Step>,
    report: &mut RestoreReport,
) -> Result<()> {
    let (mut zip, manifest) = verified(path, ctl)?;
    let mut selected;
    let choice = if choice.sections.is_subset(&manifest.sections) {
        choice
    } else {
        selected = choice.clone();
        selected
            .sections
            .retain(|section| manifest.sections.contains(section));
        &selected
    };
    if files.safety_copy {
        let folder = paths.backups();
        let copy = crate::backups::next_path(&folder, SAFETY, ".sqlite", Timestamp::now())?;
        db.copy_to(&copy)?;
        crate::backups::keep_newest(&folder, SAFETY, ".sqlite", SAFETY_KEPT, &copy)?;
    }
    let now = Timestamp::now().0 * 1000;
    let scope = Scope {
        files: true,
        memo: true,
        every_chapter: true,
    };
    db.write(|tx| {
        let mut tables = Tables::new(tx, scope.clone());
        let library = manifest.library.as_ref().filter(|_| choice.sections.contains(&Section::Library));
        if let Some(library) = library {
            report.folders = library.restore_roots(tx, choice, ctl)?;
        }
        let replace_items = choice.rule == crate::Rule::Replace
            && choice.sections.contains(&Section::Collections);
        let remember = replace_items || library.is_some_and(|l| !l.works.is_empty() || choice.rule == crate::Rule::Replace);
        let mut titles = HashSet::new();
        for kind in Kind::ALL {
            let name = format!("records/{kind}.jsonl");
            if !reads(kind, &choice.sections) || zip.index_for_name(&name).is_none() {
                continue;
            }
            let member = zip.by_name(&name).map_err(from_zip)?;
            let collection_choice = if kind == Kind::Collection && replace_items {
                Some(Choice {
                    sections: choice.sections.clone(),
                    rule: choice.rule,
                    titles: Some(std::mem::take(&mut titles)),
                })
            } else {
                None
            };
            read_records(member, manifest.records[kind.as_str()], ctl, |line| {
                let record: Record = serde_json::from_slice(line).map_err(|_| damaged(&name))?;
                ensure!(record.kind == kind, Corrupt, "a record in the wrong place");
                restore(&mut tables, &record, collection_choice.as_ref().unwrap_or(choice), now, report)?;
                if kind == Kind::Manga
                    && remember
                    && choice.titles.as_ref().is_none_or(|t| t.contains(&record.key))
                {
                    titles.insert(record.key);
                }
                Ok(())
            })?;
            if let Some(selected) = collection_choice.and_then(|c| c.titles) {
                titles = selected;
            }
        }
        if let Some(library) = library {
            library.restore_works(&tables, choice, &titles, ctl)?;
        }
        if choice.sections.contains(&Section::Extensions)
            && zip.index_for_name(EXTENSIONS).is_some()
        {
            let list: Extensions = small(&mut zip, EXTENSIONS)?;
            for s in list.sources {
                let sql = if choice.rule == crate::Rule::Replace {
                    "INSERT INTO source_state(source,favorite,enabled,position) VALUES(?,?,?,?)
                     ON CONFLICT(source) DO UPDATE SET favorite=excluded.favorite,enabled=excluded.enabled,position=excluded.position"
                } else {
                    "INSERT OR IGNORE INTO source_state(source,favorite,enabled,position) VALUES(?,?,?,?)"
                };
                tx.prepare_cached(sql)?
                    .execute(params![s.source, s.favorite, s.enabled, s.position])?;
            }
        }
        report.without_source = tx.query_row(
            "SELECT count(*) FROM manga WHERE favorite AND package LIKE 'unbound/%'",
            [],
            |r| r.get(0),
        )?;
        ctl.check()
    })?;

    let total = 1 + manifest.chapters;
    let progress = |done: u32| {
        if let Some(step) = step {
            step(done, total);
        }
    };
    progress(1);
    if files.covers && manifest.covers > 0 && choice.sections.contains(&Section::Library) {
        restore_covers(db, paths, &mut zip, choice, ctl, &mut report.covers)?;
    }
    if files.saved_chapters && manifest.chapters > 0 {
        let chapters = manifest
            .members
            .iter()
            .filter_map(|m| m.name.strip_suffix("/chapter.json"));
        for (n, base) in chapters.enumerate() {
            ctl.check()?;
            if restore_chapter(db, paths, &mut zip, base, choice, ctl)? {
                report.saved_chapters += 1;
            }
            progress(2 + n as u32);
        }
    }
    Ok(())
}
fn restore_covers(
    db: &Database,
    paths: &Paths,
    zip: &mut Zip,
    choice: &Choice,
    ctl: &Ctl,
    count: &mut u32,
) -> Result<()> {
    ensure!(
        !paths.covers().is_symlink() && !paths.covers().join("custom").is_symlink(),
        Invalid,
        "cover folder is a link"
    );
    let titles = db.read(|db| {
        Ok(db
            .prepare("SELECT id,source,url,custom_cover,cover_revision FROM manga")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    crate::tables::manga_key(r.get(1)?, &r.get::<_, String>(2)?),
                    r.get::<_, bool>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    })?;
    for (id, key, custom, revision) in titles {
        ctl.check()?;
        if choice.titles.as_ref().is_some_and(|c| !c.contains(&key)) {
            continue;
        }
        // The reader's present choice only gives way when the backup should win.
        if custom && choice.rule != crate::Rule::Replace {
            continue;
        }
        let read = |zip: &mut Zip, folder: &str| -> Result<Option<Vec<u8>>> {
            let name = member_name(folder, &key);
            match zip.by_name(&name) {
                Ok(file) => bytes(file, &name).map(Some),
                Err(zip::result::ZipError::FileNotFound) => Ok(None),
                Err(e) => Err(from_zip(e)),
            }
        };
        if let Some(raw) = read(zip, "covers/custom")? {
            let next = revision + 1;
            let path = paths.custom_cover(MangaId(id), next);
            let staged = stage(&path, &raw)?;
            let changed = db.write(|tx| {
                let changed = tx.execute(
                    "UPDATE manga SET custom_cover=1,cover_revision=?,tint=NULL WHERE id=? AND cover_revision=?",
                    params![next, id, revision],
                )?;
                if changed > 0 {
                    staged.persist(&path).map_err(|e| e.error)?;
                }
                Ok(changed)
            })?;
            *count += changed as u32;
        } else if !custom && let Some(raw) = read(zip, "covers/fetched")? {
            let path = paths.cover(MangaId(id), revision);
            if !path.exists() {
                place(&path, &raw)?;
                *count += 1;
            }
        }
    }
    Ok(())
}
fn stage(path: &Path, raw: &[u8]) -> Result<tempfile::NamedTempFile> {
    let folder = path
        .parent()
        .or_kind(ErrorKind::Internal, "a file needs a folder")?;
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(raw)?;
    Ok(temp)
}
/// Write a file in one step.
fn place(path: &Path, raw: &[u8]) -> Result<()> {
    stage(path, raw)?.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn restore_chapter(
    db: &Database,
    paths: &Paths,
    zip: &mut Zip,
    base: &str,
    choice: &Choice,
    ctl: &Ctl,
) -> Result<bool> {
    let (key, pages): (String, u32) = small(zip, &format!("{base}/chapter.json"))?;
    ensure!((1..=MAX_PAGES).contains(&pages), Corrupt, "{pages} pages");
    let Some(Name::Chapter(source, manga, url)) = parse_key(&key) else {
        return Ok(false);
    };
    if let Some(chosen) = &choice.titles
        && !chosen.contains(&crate::tables::manga_key(source, &manga))
    {
        return Ok(false);
    }
    let target = |db: &Connection| -> Result<Option<i64>> {
        use sumiya_database::OptionalExtension;
        Ok(db
            .prepare_cached(
                "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=? AND m.url=? AND c.url=? AND NOT c.offline
                 AND c.location IS NULL AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=c.id AND d.state='active') LIMIT 1",
            )?
            .query_row(params![source, manga, url], |r| r.get(0))
            .optional()?)
    };
    let Some(id) = db.read(target)? else {
        return Ok(false);
    };
    let folder = paths.chapter(ChapterId(id));
    ensure!(
        !paths.chapters().is_symlink() && !folder.is_symlink(),
        Invalid,
        "chapter folder is a link"
    );
    fs::create_dir_all(paths.chapters())?;
    // Don't overwrite cached pages or a concurrent download as the archive is read.
    let staged = tempfile::tempdir_in(paths.chapters())?;
    let mut bytes = 0i64;
    for n in 0..pages {
        ctl.check()?;
        let name = format!("{base}/{n}.img");
        let mut input = zip.by_name(&name).map_err(from_zip)?.take(MAX_PICTURE + 1);
        let mut page = File::create(staged.path().join(format!("{n}.img")))?;
        let copied = std::io::copy(&mut input, &mut page)?;
        if !(1..=MAX_PICTURE).contains(&copied) {
            return Err(damaged(name));
        }
        bytes += copied as i64;
    }
    db.write(|tx| {
        ctl.check()?;
        if target(tx)? != Some(id) {
            return Ok(false);
        }
        if folder.exists() {
            for n in 0..pages {
                let name = format!("{n}.img");
                fs::rename(staged.path().join(&name), folder.join(&name))?;
            }
        } else {
            fs::rename(staged.path(), &folder)?;
        }
        tx.execute(
            "UPDATE chapter SET offline=1,pages=?,bytes=?,location=NULL WHERE id=?",
            params![pages, bytes, id],
        )?;
        tx.execute(
            "DELETE FROM cache_entry WHERE kind='online' AND key=?",
            [id.to_string()],
        )?;
        tx.execute("DELETE FROM download WHERE chapter=?", [id])?;
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        restore::Rule,
        testing::{fill, number, profile, sql, state, text},
    };
    use sumiya_core::Priority;

    fn ctl() -> Ctl {
        Ctl::new(Priority::Background)
    }
    struct Home {
        dir: tempfile::TempDir,
        db: Database,
        paths: Paths,
    }
    fn home() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::single(dir.path());
        Home {
            db: profile(dir.path()),
            paths,
            dir,
        }
    }
    fn full() -> Home {
        let h = home();
        fill(&h.db);
        sql(
            &h.db,
            "INSERT INTO category(name,position) VALUES('X',3); INSERT INTO tag(name,color) VALUES('T',9);
             UPDATE manga SET favorite=1,added=100,rating=70,custom_cover=1,cover_revision=4,memo='{\"p\":1}' WHERE id=1;
             UPDATE manga SET favorite=1,added=200 WHERE id=2;
             INSERT INTO membership VALUES(1,'X'); INSERT INTO manga_tag VALUES(1,1);
             INSERT INTO manga(id,package,source,url,title,favorite,added) VALUES(9,'local',0,'D:/libri/uno.cbz','Uno',1,5);
             INSERT INTO chapter(id,manga,url,title,position,offline,pages,progress,visited) VALUES(90,9,'D:/libri/uno.cbz','Uno',0,1,8,3,55);
             UPDATE chapter SET progress=5,visited=50 WHERE id=1; UPDATE chapter SET offline=1,pages=2 WHERE id=2;
             INSERT INTO page_mark(chapter,page,note,created) VALUES(1,4,'n',5);
             INSERT INTO collection(name) VALUES('C'); INSERT INTO collection_item VALUES(1,2,0);
             INSERT INTO session(manga,chapter,title,source,started,seconds,pages) VALUES(1,1,'Titolo 0',5,10,20,3);
             INSERT INTO source_state(source,favorite) VALUES(5,1);
             INSERT INTO tracking(manga,service,remote) VALUES(1,'anilist','7');
             INSERT INTO secret VALUES('track/anilist',x'00'); INSERT INTO setting VALUES('reader','{\"rtl\":true}');",
        );
        let mut settings = sumiya_core::Settings {
            language: "en".into(),
            ..Default::default()
        };
        settings.downloads.workers = 4;
        settings.downloads.folder = Some(r"Q:\manga di un altro computer".into());
        h.db.save_settings(&settings).unwrap();
        place(&h.paths.custom_cover(MangaId(1), 4), b"cover").unwrap();
        for n in 0..2 {
            place(&h.paths.page(ChapterId(2), n), &[n as u8 + 1; 50]).unwrap();
        }
        h
    }

    #[test]
    fn a_whole_profile_comes_back() {
        let a = full();
        sql(&a.db, "INSERT INTO work(id,title,preferred,fixed,anilist,myanimelist) VALUES(7,'Serie',2,1,77,88);
            UPDATE manga SET work=7 WHERE id IN (1,2);
            INSERT INTO local_file(path,chapter,size,modified,fingerprint) VALUES('D:/libri/uno.cbz',90,105,4,'book');");
        a.db.write(|tx| {
            tx.execute(
                "INSERT INTO library_root(id,path,enabled,added) VALUES(8,?,1,1)",
                [a.dir.path().to_str().unwrap()],
            )?;
            tx.execute("UPDATE local_file SET root=8", [])?;
            Ok(())
        })
        .unwrap();
        let file = a.dir.path().join("out/uno.sumiya");
        let options = BackupOptions {
            covers: true,
            chapters: vec![ChapterId(2), ChapterId(3)],
            ..BackupOptions::default()
        };
        let made = create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        assert_eq!((made.titles, made.covers, made.saved_chapters), (3, 1, 1));
        assert_eq!(
            made.extensions[0].repository,
            "https://repo.example/index.min.json"
        );
        assert_eq!(
            create_backup(&a.db, &a.paths, &file, &options, &ctl(), None)
                .unwrap_err()
                .kind(),
            ErrorKind::Conflict
        );
        assert_eq!(verify_backup(&file, &ctl()).unwrap(), made);

        let b = home();
        let report = restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(
            (report.titles_added, report.covers, report.saved_chapters),
            (3, 1, 1)
        );
        assert_eq!(state(&a.db), state(&b.db));
        // A folder that does not exist here would only stop downloads.
        let downloads = b.db.settings().unwrap().downloads;
        assert_eq!((downloads.workers, downloads.folder), (4, None));
        // Chapters nobody opened came along, and so did what only backups carry.
        assert_eq!(number(&b.db, "SELECT count(*) FROM chapter"), 7);
        assert_eq!(
            text(&b.db, "SELECT memo FROM manga WHERE url='/a'"),
            "{\"p\":1}"
        );
        assert_eq!(
            number(
                &b.db,
                "SELECT c.progress FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=0"
            ),
            3
        );
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM source_state WHERE favorite"),
            1
        );
        assert_eq!(b.db.settings().unwrap().language, "en");
        assert_eq!(number(&b.db, "SELECT count(*) FROM work w JOIN manga m ON m.work=w.id
                WHERE w.fixed AND w.anilist=77 AND w.myanimelist=88 AND w.preferred=(SELECT id FROM manga WHERE url='/b')"), 2);
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM local_file f JOIN library_root r ON r.id=f.root
                WHERE NOT f.missing AND f.size=105 AND f.fingerprint='book' AND NOT r.enabled"
            ),
            1
        );
        assert_eq!(report.folders, 1);
        assert_eq!(
            Path::new(&text(&b.db, "SELECT path FROM library_root")),
            a.dir.path()
        );
        let (id, revision) = (
            number(&b.db, "SELECT id FROM manga WHERE custom_cover"),
            number(&b.db, "SELECT cover_revision FROM manga WHERE custom_cover"),
        );
        assert_eq!(
            fs::read(b.paths.custom_cover(MangaId(id), revision)).unwrap(),
            b"cover"
        );
        let saved = number(
            &b.db,
            "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE c.offline AND m.source!=0",
        );
        assert_eq!(
            fs::read(b.paths.page(ChapterId(saved), 1)).unwrap(),
            [2; 50]
        );
        // No login ever leaves.
        assert_eq!(number(&b.db, "SELECT count(*) FROM secret"), 0);
        // A second restore changes nothing.
        let again = restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(
            (
                again.titles_added,
                again.titles_changed,
                again.sessions,
                again.saved_chapters
            ),
            (0, 0, 0, 0)
        );
        // Both restores have their own recovery point, even in one second.
        let mut counts = fs::read_dir(b.paths.backups())
            .unwrap()
            .map(|entry| {
                let copy = Connection::open(entry.unwrap().path()).unwrap();
                copy.query_row("SELECT count(*) FROM manga", [], |r| r.get::<_, i64>(0))
                    .unwrap()
            })
            .collect::<Vec<_>>();
        counts.sort_unstable();
        assert_eq!(counts, [0, 3]);
    }

    #[test]
    fn a_book_found_at_another_path_keeps_its_progress() {
        use sumiya_exec::{Exec, ExecConfig};
        use sumiya_library::{Library, LocalBook};

        let a = full();
        sql(
            &a.db,
            "INSERT INTO local_file(path,chapter,size,modified,fingerprint) VALUES('D:/libri/uno.cbz',90,105,4,'book');",
        );
        let file = a.dir.path().join("moved.sumiya");
        let made = create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(made.covers, 1);
        let b = home();
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let library = Library::new(b.db.clone(), exec.clone(), b.paths.clone());
        let path = b.dir.path().join("new.cbz");
        fs::write(&path, [1; 105]).unwrap();
        let opened = library
            .open_book(&LocalBook {
                path,
                size: 105,
                title: "Uno".into(),
                fingerprint: "book".into(),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(library.chapter(opened.chapter).unwrap().progress, 3);
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM manga WHERE source=0"),
            1
        );
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM local_file WHERE missing"),
            0
        );
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn restored_titles_and_chapters_do_not_reuse_deleted_numbers() {
        let a = full();
        let file = a.dir.path().join("new.sumiya");
        create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let b = home();
        fill(&b.db);
        sql(&b.db, "DELETE FROM chapter; DELETE FROM manga;");
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert!(number(&b.db, "SELECT min(id) FROM manga") > 3);
        assert!(number(&b.db, "SELECT min(id) FROM chapter") > 9);
        // This profile had a local chapter but no fingerprint, like older backups.
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM local_file f JOIN chapter c ON c.id=f.chapter
            WHERE f.path='D:/libri/uno.cbz' AND NOT f.missing AND f.fingerprint=''"
            ),
            1
        );
    }

    #[test]
    fn a_restored_folder_never_overlaps_or_changes_an_existing_one() {
        let a = home();
        let b = home();
        let base = a.dir.path();
        for (db, paths) in [
            (
                &a.db,
                vec![
                    ("books", true),
                    ("old/sub", true),
                    ("known", false),
                    ("paused", true),
                    ("new", true),
                ],
            ),
            (
                &b.db,
                vec![
                    ("books/s", true),
                    ("old", true),
                    ("known", true),
                    ("paused", false),
                ],
            ),
        ] {
            db.write(|tx| {
                for (folder, enabled) in &paths {
                    tx.execute(
                        "INSERT INTO library_root(path,enabled) VALUES(?,?)",
                        params![base.join(folder).to_str().unwrap(), enabled],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        }
        let file = base.join("roots.sumiya");
        create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let choice = Choice {
            rule: Rule::Replace,
            ..Choice::default()
        };
        for expected in [1, 0] {
            let report = restore_backup(
                &b.db,
                &b.paths,
                &file,
                &choice,
                RestoreFiles::default(),
                &ctl(),
                None,
            )
            .unwrap();
            assert_eq!(report.folders, expected);
            assert_eq!(number(&b.db, "SELECT count(*) FROM library_root"), 5);
            assert_eq!(
                number(
                    &b.db,
                    "SELECT count(*) FROM library_root WHERE enabled AND (path LIKE '%known' OR path LIKE '%paused' OR path LIKE '%new')"
                ),
                1
            );
            assert_eq!(
                number(
                    &b.db,
                    "SELECT enabled FROM library_root WHERE path LIKE '%known'"
                ),
                1
            );
        }
    }

    #[test]
    fn forgetting_missing_books_does_not_remove_unchecked_books_from_old_or_new_backups() {
        use sumiya_exec::{Exec, ExecConfig};
        use sumiya_library::Library;
        let a = home();
        let path = a.dir.path().join("one.cbz");
        fs::write(&path, b"book").unwrap();
        let plain = path.to_str().unwrap();
        a.db.write(|tx| {
            tx.execute("INSERT INTO manga(id,package,source,url,title,favorite) VALUES(1,'local',0,?,'one',1)", [plain])?;
            tx.execute("INSERT INTO chapter(id,manga,url,position,title,offline,progress) VALUES(1,1,?,0,'one',1,5)", [plain])?;
            Ok(())
        }).unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        for old in [true, false] {
            if !old {
                a.db.write(|tx| {
                    tx.execute("INSERT INTO library_root(id,path) VALUES(1,?)",[a.dir.path().to_str().unwrap()])?;
                    tx.execute("INSERT INTO local_file(path,chapter,root,size,modified,fingerprint) VALUES(?,1,1,4,1,'known')",[plain])?;
                    Ok(())
                }).unwrap();
            }
            let file = a
                .dir
                .path()
                .join(if old { "old.sumiya" } else { "new.sumiya" });
            create_backup(
                &a.db,
                &a.paths,
                &file,
                &BackupOptions::default(),
                &ctl(),
                None,
            )
            .unwrap();
            if old {
                // In 0.3 neither the chapter description nor the manifest knew the file.
                let (mut zip, mut manifest) = open(&file).unwrap();
                manifest.library = None;
                let mut out = ZipWriter::new(File::create(file.with_extension("legacy")).unwrap());
                for m in &manifest.members {
                    out.raw_copy_file(zip.by_name(&m.name).unwrap()).unwrap();
                }
                out.start_file(MANIFEST, SimpleFileOptions::default())
                    .unwrap();
                serde_json::to_writer(&mut out, &manifest).unwrap();
                drop(out.finish().unwrap());
            }
            let b = home();
            let backup = if old {
                file.with_extension("legacy")
            } else {
                file
            };
            restore_backup(
                &b.db,
                &b.paths,
                &backup,
                &Choice::default(),
                RestoreFiles::default(),
                &ctl(),
                None,
            )
            .unwrap();
            let library = Library::new(b.db.clone(), exec.clone(), b.paths.clone());
            assert_eq!(
                library
                    .roots()
                    .unwrap()
                    .iter()
                    .map(|r| r.missing)
                    .sum::<u32>(),
                0
            );
            assert_eq!(library.forget_missing().unwrap(), 0);
            assert_eq!(
                number(&b.db, "SELECT progress FROM chapter WHERE offline"),
                5
            );
            // Also protect a profile restored by a build that assumed files missing.
            sql(&b.db, "UPDATE local_file SET missing=1;");
            assert_eq!(
                library
                    .roots()
                    .unwrap()
                    .iter()
                    .map(|r| r.missing)
                    .sum::<u32>(),
                0
            );
            assert_eq!(library.forget_missing().unwrap(), 0);
            assert_eq!(number(&b.db, "SELECT progress FROM chapter"), 5);
        }
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn an_empty_custom_cover_does_not_prevent_backing_up_the_library() {
        let a = full();
        fs::write(a.paths.custom_cover(MangaId(1), 4), b"").unwrap();
        sql(
            &a.db,
            "UPDATE manga SET custom_cover=1,cover_revision=2 WHERE id=2;",
        );
        place(&a.paths.custom_cover(MangaId(2), 2), b"second").unwrap();
        let file = a.dir.path().join("automatic.sumiya");
        let made = create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!((made.titles, made.covers), (3, 1));
        let b = home();
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(
            text(&b.db, "SELECT url FROM manga WHERE custom_cover"),
            "/b"
        );
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE url='/a'"), 70);
    }

    #[test]
    fn a_settings_backup_restores_reading_presets_without_a_settings_document() {
        use sumiya_core::{ContentKind, Preferences};

        let (a, b) = (home(), home());
        let kind = ContentKind::Manga;
        let mine = Preferences {
            gap: 12,
            ..Preferences::preset(kind)
        };
        let saved = BTreeMap::from([(kind.code(), mine)]);
        a.db.set("presets", &saved).unwrap();
        a.db.set("history:expired", &17).unwrap();
        let file = a.dir.path().join("settings.sumiya");
        let options = BackupOptions {
            sections: [Section::Settings].into(),
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(b.db.get("presets").unwrap(), Some(saved));
        assert_eq!(b.db.get::<i64>("history:expired").unwrap(), None);
    }

    #[test]
    fn the_library_is_announced_once_even_when_a_cover_cannot_be_written() {
        use crate::testing::{Shared, source};
        use sumiya_core::Event;
        use sumiya_exec::{Exec, ExecConfig};

        let a = full();
        let file = a.dir.path().join("with-cover.sumiya");
        let options = BackupOptions {
            covers: true,
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        let b = home();
        fs::write(b.paths.covers(), b"not a directory").unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let backups = crate::Backups::new(
            exec.clone(),
            b.db.clone(),
            b.paths.clone(),
            source(&Shared::default()),
            None,
        );
        let events = exec.bus().subscribe(None);
        let result = exec.block_on(backups.restore(
            file,
            Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            None,
        ));
        assert!(result.is_err());
        assert_eq!(
            number(&b.db, "SELECT favorite FROM manga WHERE url='/a'"),
            1
        );
        assert_eq!(
            events
                .drain()
                .iter()
                .filter(|e| **e == Event::Library)
                .count(),
            1
        );
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn restoring_a_cover_is_announced_even_if_the_next_chapter_fails() {
        use crate::testing::{Shared, source};
        use sumiya_core::Event;
        use sumiya_exec::{Exec, ExecConfig};
        let a = full();
        let file = a.dir.path().join("with-pages.sumiya");
        let options = BackupOptions {
            chapters: vec![ChapterId(2)],
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        let b = home();
        fs::write(b.paths.chapters(), b"not a folder").unwrap();
        let exec = Exec::new(ExecConfig::default()).unwrap();
        let backups = crate::Backups::new(
            exec.clone(),
            b.db.clone(),
            b.paths.clone(),
            source(&Shared::default()),
            None,
        );
        let events = Arc::new(exec.bus().subscribe(None));
        let first = events.clone();
        let result = exec.block_on(backups.restore(
            file,
            Choice::default(),
            RestoreFiles::default(),
            &ctl(),
            Some(Arc::new(move |step, _| {
                // A window can refresh after records, before any pictures arrive.
                if step == 1 {
                    assert!(first.drain().contains(&Event::Library));
                }
            })),
        ));
        assert!(result.is_err());
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM manga WHERE custom_cover"),
            1
        );
        assert!(events.drain().contains(&Event::Library));
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn parts_of_a_backup() {
        let a = full();
        let file = a.dir.path().join("p.sumiya");
        create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let b = home();
        fill(&b.db);
        sql(
            &b.db,
            "UPDATE chapter SET progress=2,visited=99 WHERE id=1; UPDATE manga SET rating=10 WHERE id=1;",
        );
        let only = |sections: &[Section], rule| Choice {
            sections: sections.iter().copied().collect(),
            rule,
            titles: None,
        };
        let files = RestoreFiles {
            safety_copy: false,
            ..RestoreFiles::default()
        };
        let run = |choice: &Choice| {
            restore_backup(&b.db, &b.paths, &file, choice, files, &ctl(), None).unwrap()
        };
        run(&only(&[Section::Progress], Rule::Combine));
        // The furthest page and the latest visit; nothing about the library.
        assert_eq!(
            text(
                &b.db,
                "SELECT progress||' '||visited FROM chapter WHERE id=1"
            ),
            "5 99"
        );
        assert_eq!(
            number(&b.db, "SELECT rating+10*favorite FROM manga WHERE id=1"),
            10
        );
        assert_eq!(
            number(
                &b.db,
                "SELECT (SELECT count(*) FROM category)+(SELECT count(*) FROM session)"
            ),
            0
        );
        run(&only(
            &[Section::Library, Section::Categories],
            Rule::Combine,
        ));
        assert_eq!(
            number(&b.db, "SELECT rating+10*favorite FROM manga WHERE id=1"),
            20
        );
        assert_eq!(number(&b.db, "SELECT count(*) FROM membership"), 1);
        run(&only(&[Section::Library], Rule::Replace));
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 70);
        assert_eq!(b.db.settings().unwrap().language, "");
        // Restored values count as changes made now, so other computers hear of them.
        assert!(number(&b.db, "SELECT modified FROM manga WHERE id=1") > 1_700_000_000_000);

        sql(
            &b.db,
            "UPDATE manga SET rating=50 WHERE id IN (2,3);
            UPDATE chapter SET finished=1,bookmark=1 WHERE id IN (3,7);
            INSERT INTO category(name) VALUES('New');
            INSERT INTO membership VALUES(1,'New');",
        );
        run(&only(&[Section::Library, Section::Progress], Rule::Replace));
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM manga WHERE id=2 AND rating IS NULL"
            ),
            1
        );
        assert_eq!(
            number(&b.db, "SELECT finished+bookmark FROM chapter WHERE id=3"),
            0
        );
        assert_eq!(number(&b.db, "SELECT count(*) FROM membership"), 2);
        run(&only(&[Section::Categories], Rule::Replace));
        assert_eq!(
            text(&b.db, "SELECT group_concat(name) FROM membership"),
            "X"
        );
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=3"), 50);
        assert_eq!(
            number(&b.db, "SELECT finished+bookmark FROM chapter WHERE id=7"),
            2
        );
    }

    #[test]
    fn replacing_editions_and_collection_membership_leaves_other_titles_alone() {
        let a = full();
        sql(
            &a.db,
            "INSERT INTO work(id,title,preferred,fixed) VALUES(1,'Series',2,1);
                    UPDATE manga SET work=1 WHERE id IN (1,2);",
        );
        let file = a.dir.path().join("groups.sumiya");
        create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let b = home();
        fill(&b.db);
        sql(
            &b.db,
            "INSERT INTO work(id,title,preferred,fixed) VALUES(2,'Other',1,1);
                    UPDATE manga SET work=2 WHERE id IN (1,3);
                    INSERT INTO collection(name) VALUES('C');
                    INSERT INTO collection_item VALUES(1,1,1),(1,3,2);",
        );
        let choice = Choice {
            rule: Rule::Replace,
            ..Choice::default()
        };
        for _ in 0..2 {
            restore_backup(
                &b.db,
                &b.paths,
                &file,
                &choice,
                RestoreFiles::default(),
                &ctl(),
                None,
            )
            .unwrap();
        }
        assert_eq!(number(&b.db, "SELECT count(*) FROM work"), 2);
        assert_eq!(
            number(
                &b.db,
                "SELECT count(*) FROM manga WHERE work=(SELECT id FROM work WHERE preferred=2)"
            ),
            2
        );
        assert_eq!(number(&b.db, "SELECT work FROM manga WHERE id=3"), 2);
        assert_eq!(
            number(&b.db, "SELECT preferred IS NULL FROM work WHERE id=2"),
            1
        );
        assert_eq!(
            text(
                &b.db,
                "SELECT group_concat(manga) FROM (SELECT manga FROM collection_item ORDER BY manga)"
            ),
            "2,3"
        );
    }

    #[test]
    fn replacing_progress_from_a_partial_backup_does_not_clear_a_rating() {
        let a = full();
        let file = a.dir.path().join("partial.sumiya");
        let options = BackupOptions {
            sections: [Section::Progress].into(),
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        let b = home();
        fill(&b.db);
        sql(
            &b.db,
            "UPDATE manga SET rating=99 WHERE id=1; UPDATE chapter SET progress=8 WHERE id=1;",
        );
        let choice = Choice {
            rule: Rule::Replace,
            ..Choice::default()
        };
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &choice,
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(number(&b.db, "SELECT rating FROM manga WHERE id=1"), 99);
        assert_eq!(number(&b.db, "SELECT progress FROM chapter WHERE id=1"), 5);
    }

    #[test]
    fn looking_up_one_preference_does_not_read_an_unrelated_damaged_row() {
        let a = home();
        fill(&a.db);
        sql(
            &a.db,
            "INSERT INTO setting(key,value) VALUES
            ('source/5','{\"gap\":8}'),('book/1','{\"gap\":4}'),('chapter/2','{\"gap\":3}'),
            ('book/2',cast('{}' AS BLOB));",
        );
        a.db.read(|db| {
            let mut tables = Tables::new(db, Scope::default());
            for (key, gap) in [
                ("source 5", 8),
                (r#"manga [5,"/a"]"#, 4),
                (r#"chapter [5,"/a","2"]"#, 3),
            ] {
                let row = tables.find(Kind::Preference, key)?.unwrap();
                assert_eq!(row.fields["value"]["gap"], gap);
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn selecting_titles_limits_visits_and_collection_items() {
        let a = full();
        sql(&a.db, "INSERT INTO session(manga,chapter,title,source,started,seconds,pages) VALUES(2,4,'Titolo 1',5,25,30,3);
                    INSERT INTO collection_item VALUES(1,1,1);");
        let file = a.dir.path().join("picked.sumiya");
        create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl(),
            None,
        )
        .unwrap();
        let b = home();
        fill(&b.db);
        let choice = Choice {
            titles: Some([crate::tables::manga_key(5, "/a")].into()),
            ..Choice::default()
        };
        restore_backup(
            &b.db,
            &b.paths,
            &file,
            &choice,
            RestoreFiles::default(),
            &ctl(),
            None,
        )
        .unwrap();
        assert_eq!(text(&b.db, "SELECT group_concat(manga) FROM session"), "1");
        assert_eq!(
            text(&b.db, "SELECT group_concat(manga) FROM collection_item"),
            "1"
        );
    }

    #[test]
    fn cancellation_after_the_last_step_does_not_publish_a_backup() {
        let a = full();
        let file = a.dir.path().join("cancelled.sumiya");
        let ctl = ctl();
        let cancel = ctl.cancel.clone();
        let step: Step = Arc::new(move |done, total| {
            if done == total {
                cancel.cancel();
            }
        });
        let result = create_backup(
            &a.db,
            &a.paths,
            &file,
            &BackupOptions::default(),
            &ctl,
            Some(&step),
        );
        assert!(result.unwrap_err().is_cancelled());
        assert!(!file.exists());
    }

    #[test]
    fn a_bad_write_is_detected_before_the_backup_gets_its_name() {
        use std::io::{Seek, SeekFrom};
        let a = full();
        let file = a.dir.path().join("bad-write.sumiya");
        // Larger than the write buffer so the first page is already on disk.
        fs::write(a.paths.page(ChapterId(2), 0), vec![42; 2 << 20]).unwrap();
        let folder = a.dir.path().to_owned();
        let step: Step = Arc::new(move |done, total| {
            if done == total {
                let temp = fs::read_dir(&folder)
                    .unwrap()
                    .flatten()
                    .find(|e| e.path().extension().is_some_and(|s| s == "part"))
                    .unwrap()
                    .path();
                let mut out = File::options().write(true).open(temp).unwrap();
                out.seek(SeekFrom::Start(1 << 19)).unwrap();
                out.write_all(&[0]).unwrap();
            }
        });
        let options = BackupOptions {
            chapters: vec![ChapterId(2)],
            ..BackupOptions::default()
        };
        let e = create_backup(&a.db, &a.paths, &file, &options, &ctl(), Some(&step)).unwrap_err();
        assert_eq!(e.message_key(), "error-backup-damaged");
        assert!(!file.exists());
    }

    #[test]
    fn a_bad_page_never_becomes_a_verified_prefix() {
        let a = full();
        let file = a.dir.path().join("incomplete.sumiya");
        let options = BackupOptions {
            chapters: vec![ChapterId(2)],
            ..BackupOptions::default()
        };
        for size in [0, MAX_PICTURE + 1] {
            File::create(a.paths.page(ChapterId(2), 1))
                .unwrap()
                .set_len(size)
                .unwrap();
            assert!(create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).is_err());
            assert!(!file.exists());
        }
    }

    #[test]
    fn an_omitted_page_fails_before_records_or_cached_pages_change() {
        let a = full();
        let file = a.dir.path().join("whole.sumiya");
        let options = BackupOptions {
            chapters: vec![ChapterId(2)],
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        // Keep all individual digests correct. Only the chapter's page count
        // reveals that this is not a complete backup.
        let (mut zip, mut manifest) = open(&file).unwrap();
        manifest.members.retain(|m| !m.name.ends_with("/1.img"));
        let bad = a.dir.path().join("missing.sumiya");
        let mut writer = ZipWriter::new(File::create(&bad).unwrap());
        for member in &manifest.members {
            writer
                .start_file(member.name.as_str(), SimpleFileOptions::default())
                .unwrap();
            std::io::copy(&mut zip.by_name(&member.name).unwrap(), &mut writer).unwrap();
        }
        writer
            .start_file(MANIFEST, SimpleFileOptions::default())
            .unwrap();
        serde_json::to_writer(&mut writer, &manifest).unwrap();
        drop(writer.finish().unwrap());

        let b = home();
        fill(&b.db);
        let cached = b.paths.page(ChapterId(2), 0);
        place(&cached, b"still here").unwrap();
        assert_eq!(
            verify_backup(&bad, &ctl()).unwrap_err().message_key(),
            "error-backup-damaged"
        );
        assert!(
            restore_backup(
                &b.db,
                &b.paths,
                &bad,
                &Choice::default(),
                RestoreFiles::default(),
                &ctl(),
                None
            )
            .is_err()
        );
        assert_eq!(
            number(&b.db, "SELECT count(*) FROM manga WHERE favorite"),
            0
        );
        assert_eq!(fs::read(cached).unwrap(), b"still here");
    }

    #[test]
    fn damage_is_noticed_before_anything_changes() {
        let a = full();
        let file = a.dir.path().join("d.sumiya");
        let options = BackupOptions {
            chapters: vec![ChapterId(2)],
            ..BackupOptions::default()
        };
        create_backup(&a.db, &a.paths, &file, &options, &ctl(), None).unwrap();
        let whole = fs::read(&file).unwrap();
        // Bend one byte of a stored page: the archive itself has no idea.
        let at = whole.windows(50).position(|w| w == [2; 50]).unwrap();
        let mut bent = whole.clone();
        bent[at] = 9;
        let bad = a.dir.path().join("bad.sumiya");
        fs::write(&bad, &bent).unwrap();
        assert_eq!(
            verify_backup(&bad, &ctl()).unwrap_err().message_key(),
            "error-backup-damaged"
        );
        let b = home();
        assert!(
            restore_backup(
                &b.db,
                &b.paths,
                &bad,
                &Choice::default(),
                RestoreFiles::default(),
                &ctl(),
                None
            )
            .is_err()
        );
        assert_eq!(number(&b.db, "SELECT count(*) FROM manga"), 0);
        for size in [0, 10, whole.len() / 2, whole.len() - 5] {
            fs::write(&bad, &whole[..size]).unwrap();
            assert!(inspect_backup(&bad).is_err(), "{size}");
        }
    }
}
