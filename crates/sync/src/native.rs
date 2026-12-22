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
    /// Covers the reader chose, and those already fetched.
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
struct Archive<'a> {
    zip: ZipWriter<BufWriter<&'a mut File>>,
    members: Vec<Member>,
}
impl Archive<'_> {
    fn add(
        &mut self,
        name: String,
        method: CompressionMethod,
        write: impl FnOnce(&mut dyn Write) -> Result<()>,
    ) -> Result<()> {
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
    let target = std::path::absolute(target)?;
    let exists = || {
        Error::new(ErrorKind::Conflict, "a file with this name exists")
            .key("error-file-exists")
            .arg("path", target.display())
    };
    ensure_absent(&target, exists)?;
    let folder = target
        .parent()
        .or_kind(ErrorKind::Invalid, "a backup needs a folder")?;
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".sumiya-")
        .suffix(".part")
        .tempfile_in(folder.canonicalize()?)?;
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
    db.read(|db| {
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
                        if fields.is_empty() {
                            return Ok(());
                        }
                        count += 1;
                        let record = Record {
                            kind,
                            key: row.key,
                            fields,
                        };
                        serde_json::to_writer(&mut *out, &record)?;
                        out.write_all(b"\n")?;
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
                                if options.covers {
                                    covers.extend(cover_of(db, paths, &row.key, row.id)?);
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
        Ok(())
    })?;
    progress(1);
    let mut cover_count = 0;
    for (name, path) in covers {
        ctl.check()?;
        // A cover that left the cache in the meantime can be fetched again.
        let Ok(raw) = fs::read(&path) else { continue };
        archive.add(name, CompressionMethod::Stored, |out| {
            Ok(out.write_all(&raw)?)
        })?;
        cover_count += 1;
    }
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
    temp.persist_noclobber(&target).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            exists()
        } else {
            e.error.into()
        }
    })?;
    inspect_backup(&target)
}
fn ensure_absent(target: &Path, error: impl FnOnce() -> Error) -> Result<()> {
    if target.exists() {
        Err(error())
    } else {
        Ok(())
    }
}
fn custom_cover(paths: &Paths, id: MangaId, revision: i64) -> PathBuf {
    paths
        .covers()
        .join("custom")
        .join(format!("{id}-{revision}.img"))
}
fn cover_of(
    db: &Connection,
    paths: &Paths,
    key: &str,
    id: i64,
) -> Result<Option<(String, PathBuf)>> {
    let (custom, revision): (bool, i64) = db
        .prepare_cached("SELECT custom_cover,cover_revision FROM manga WHERE id=?")?
        .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let path = if custom {
        custom_cover(paths, MangaId(id), revision)
    } else {
        paths.cover(MangaId(id), revision)
    };
    let folder = if custom {
        "covers/custom"
    } else {
        "covers/fetched"
    };
    let small = path.metadata().is_ok_and(|m| m.len() <= MAX_PICTURE);
    Ok(small.then(|| (member_name(folder, key), path)))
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
    let files: Vec<PathBuf> = (0..pages).map(|n| paths.page(chapter, n)).collect();
    // Half a chapter would look like a whole one after the restore.
    if pages == 0 || !files.iter().all(|f| f.is_file()) {
        return Ok(false);
    }
    let key = crate::tables::chapter_key(source, &manga, &url);
    let base = member_name("pages", &key);
    archive.add(
        format!("{base}/chapter.json"),
        CompressionMethod::Stored,
        |out| Ok(serde_json::to_writer(out, &(key, pages))?),
    )?;
    for (n, file) in files.iter().enumerate() {
        ctl.check()?;
        let mut input = File::open(file)?.take(MAX_PICTURE);
        archive.add(
            format!("{base}/{n}.img"),
            CompressionMethod::Stored,
            |out| {
                std::io::copy(&mut input, out)?;
                Ok(())
            },
        )?;
    }
    Ok(true)
}

type Zip = ZipArchive<BufReader<File>>;
fn open(path: &Path) -> Result<(Zip, Manifest)> {
    let file = File::open(path)?;
    let mut zip = ZipArchive::new(BufReader::with_capacity(1 << 18, file)).map_err(from_zip)?;
    ensure!(zip.len() <= MAX_MEMBERS, Unsupported, "too many members");
    let manifest: Manifest = {
        let member = zip.by_name(MANIFEST).map_err(|_| {
            Error::new(ErrorKind::Corrupt, "no manifest").key("error-backup-format")
        })?;
        let mut raw = Vec::new();
        member.take(MAX_MANIFEST).read_to_end(&mut raw)?;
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
    let mut raw = Vec::new();
    zip.by_name(name)
        .map_err(from_zip)?
        .take(MAX_LINE)
        .read_to_end(&mut raw)?;
    Ok(serde_json::from_slice(&raw)?)
}

/// What a file holds, without checking its content.
pub fn inspect_backup(path: &Path) -> Result<BackupContents> {
    let (mut zip, manifest) = open(path)?;
    let list: Extensions = if zip.index_for_name(EXTENSIONS).is_some() {
        small(&mut zip, EXTENSIONS)?
    } else {
        Extensions::default()
    };
    let count = |kind: Kind| manifest.records.get(kind.as_str()).copied().unwrap_or(0);
    Ok(BackupContents {
        path: path.to_owned(),
        bytes: path.metadata()?.len(),
        app: manifest.app.clone(),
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
    let (mut zip, manifest) = open(path)?;
    let known: HashSet<&str> = manifest.members.iter().map(|m| m.name.as_str()).collect();
    ensure!(
        known.len() == manifest.members.len(),
        Corrupt,
        "a member is listed twice"
    );
    // Nothing may hide beside what the manifest lists.
    for name in zip.file_names() {
        let name = name.map_err(from_zip)?;
        if name != MANIFEST && !known.contains(&*name) {
            return Err(damaged(name));
        }
    }
    let mut buffer = vec![0; 1 << 18];
    for member in &manifest.members {
        let mut input = zip
            .by_name(&member.name)
            .map_err(|_| damaged(&member.name))?;
        let mut sha = Sha256::new();
        let mut size = 0u64;
        loop {
            ctl.check()?;
            let n = input.read(&mut buffer).map_err(|_| damaged(&member.name))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > member.bytes {
                return Err(damaged(&member.name));
            }
            sha.update(&buffer[..n]);
        }
        if size != member.bytes || hex(&sha.finalize()) != member.sha256 {
            return Err(damaged(&member.name));
        }
    }
    drop(zip);
    inspect_backup(path)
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
    verify_backup(path, ctl)?;
    let (mut zip, manifest) = open(path)?;
    if files.safety_copy {
        let name = format!("{SAFETY}{}.sqlite", crate::backups::stamp(Timestamp::now()));
        let copy = paths.backups().join(name);
        if !copy.exists() {
            db.copy_to(&copy)?;
        }
        crate::backups::keep_newest(&paths.backups(), SAFETY, ".sqlite", SAFETY_KEPT)?;
    }
    let now = Timestamp::now().0 * 1000;
    let scope = Scope {
        files: true,
        memo: true,
        every_chapter: true,
    };
    let mut report = RestoreReport::default();
    db.write(|tx| {
        let mut tables = Tables::new(tx, scope.clone());
        for kind in Kind::ALL {
            let name = format!("records/{kind}.jsonl");
            if !reads(kind, &choice.sections) || zip.index_for_name(&name).is_none() {
                continue;
            }
            let member = zip.by_name(&name).map_err(from_zip)?;
            let mut lines = BufReader::with_capacity(1 << 18, member.take(MAX_RECORDS));
            let mut line = Vec::new();
            loop {
                ctl.check()?;
                line.clear();
                let n = lines
                    .by_ref()
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line)?;
                if n == 0 {
                    break;
                }
                ensure!(n as u64 <= MAX_LINE, Corrupt, "a record is too long");
                let record: Record = serde_json::from_slice(&line)?;
                ensure!(record.kind == kind, Corrupt, "a record in the wrong place");
                restore(&mut tables, &record, choice, now, &mut report)?;
            }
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
        Ok(())
    })?;

    let total = 1 + manifest.chapters;
    let progress = |done: u32| {
        if let Some(step) = step {
            step(done, total);
        }
    };
    progress(1);
    if files.covers && manifest.covers > 0 && choice.sections.contains(&Section::Library) {
        report.covers = restore_covers(db, paths, &mut zip, choice, ctl)?;
    }
    if files.saved_chapters && manifest.chapters > 0 {
        let chapters: Vec<String> = manifest
            .members
            .iter()
            .filter_map(|m| {
                let base = m.name.strip_suffix("/chapter.json")?;
                base.starts_with("pages/").then(|| base.to_owned())
            })
            .collect();
        for (n, base) in chapters.iter().enumerate() {
            ctl.check()?;
            if restore_chapter(db, paths, &mut zip, base, choice)? {
                report.saved_chapters += 1;
            }
            progress(2 + n as u32);
        }
    }
    Ok(report)
}
fn restore_covers(
    db: &Database,
    paths: &Paths,
    zip: &mut Zip,
    choice: &Choice,
    ctl: &Ctl,
) -> Result<u32> {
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
    let mut count = 0;
    for (id, key, custom, revision) in titles {
        ctl.check()?;
        if choice.titles.as_ref().is_some_and(|c| !c.contains(&key)) {
            continue;
        }
        let read = |zip: &mut Zip, folder: &str| -> Option<Vec<u8>> {
            let mut raw = Vec::new();
            zip.by_name(&member_name(folder, &key))
                .ok()?
                .take(MAX_PICTURE)
                .read_to_end(&mut raw)
                .ok()?;
            (!raw.is_empty()).then_some(raw)
        };
        if let Some(raw) = read(zip, "covers/custom") {
            // The reader's present choice only gives way when the backup should win.
            if custom && choice.rule != crate::Rule::Replace {
                continue;
            }
            let next = revision + 1;
            place(&custom_cover(paths, MangaId(id), next), &raw)?;
            db.write(|tx| {
                tx.execute(
                    "UPDATE manga SET custom_cover=1,cover_revision=?,tint=NULL WHERE id=?",
                    params![next, id],
                )?;
                Ok(())
            })?;
            count += 1;
        } else if !custom && let Some(raw) = read(zip, "covers/fetched") {
            let path = paths.cover(MangaId(id), revision);
            if !path.exists() {
                place(&path, &raw)?;
                count += 1;
            }
        }
    }
    Ok(count)
}
/// Write a file in one step.
fn place(path: &Path, raw: &[u8]) -> Result<()> {
    let folder = path
        .parent()
        .or_kind(ErrorKind::Internal, "a file needs a folder")?;
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(raw)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
fn restore_chapter(
    db: &Database,
    paths: &Paths,
    zip: &mut Zip,
    base: &str,
    choice: &Choice,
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
    let found: Option<i64> = db.read(|db| {
        use sumiya_database::OptionalExtension;
        Ok(db
            .prepare_cached(
                "SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=? AND m.url=? AND c.url=? AND NOT c.offline
                 AND NOT EXISTS(SELECT 1 FROM download d WHERE d.chapter=c.id AND d.state='active') LIMIT 1",
            )?
            .query_row(params![source, manga, url], |r| r.get(0))
            .optional()?)
    })?;
    // Not restored, or saved already.
    let Some(id) = found else { return Ok(false) };
    let folder = paths.chapter(ChapterId(id));
    fs::create_dir_all(&folder)?;
    let mut bytes = 0;
    for n in 0..pages {
        let mut raw = Vec::new();
        zip.by_name(&format!("{base}/{n}.img"))
            .map_err(from_zip)?
            .take(MAX_PICTURE)
            .read_to_end(&mut raw)?;
        bytes += raw.len() as i64;
        place(&folder.join(format!("{n}.img")), &raw)?;
    }
    db.write(|tx| {
        tx.execute(
            "UPDATE chapter SET offline=1,pages=?,bytes=?,location=NULL WHERE id=?",
            params![pages, bytes, id],
        )?;
        tx.execute(
            "DELETE FROM cache_entry WHERE kind='online' AND key=?",
            [id.to_string()],
        )?;
        tx.execute("DELETE FROM download WHERE chapter=?", [id])?;
        Ok(())
    })?;
    Ok(true)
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
        place(&custom_cover(&h.paths, MangaId(1), 4), b"cover").unwrap();
        for n in 0..2 {
            place(&h.paths.page(ChapterId(2), n), &[n as u8 + 1; 50]).unwrap();
        }
        h
    }

    #[test]
    fn a_whole_profile_comes_back() {
        let a = full();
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
        let (id, revision) = (
            number(&b.db, "SELECT id FROM manga WHERE custom_cover"),
            number(&b.db, "SELECT cover_revision FROM manga WHERE custom_cover"),
        );
        assert_eq!(
            fs::read(custom_cover(&b.paths, MangaId(id), revision)).unwrap(),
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
        assert!(fs::read_dir(b.paths.backups()).unwrap().count() >= 1);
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
