-- Local paths are absolute. Keep Windows paths unique without regard to case, even
-- in a profile opened on Linux. A Unix path starts with / and keeps its spelling.
ALTER TABLE library_root RENAME TO library_root_8;
ALTER TABLE local_file RENAME TO local_file_8;
CREATE TABLE library_root (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1,
    added INTEGER NOT NULL DEFAULT (unixepoch()),
    scanned INTEGER
);
CREATE UNIQUE INDEX root_windows ON library_root(path COLLATE NOCASE) WHERE path NOT GLOB '/*';
INSERT INTO library_root SELECT * FROM library_root_8;

CREATE TABLE local_file (
    path TEXT NOT NULL PRIMARY KEY,
    chapter INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    root INTEGER REFERENCES library_root(id) ON DELETE SET NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    fingerprint TEXT NOT NULL,
    missing INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE UNIQUE INDEX local_windows ON local_file(path COLLATE NOCASE) WHERE path NOT GLOB '/*';
-- A case-only rename or collision updated the chapter and the fingerprint, but
-- left the first spelling in local_file. Keep the chapter the reader last saw.
INSERT INTO local_file
    SELECT iif(f.path=c.url COLLATE NOCASE,c.url,f.path),f.chapter,f.root,f.size,f.modified,f.fingerprint,f.missing
    FROM local_file_8 f JOIN chapter c ON c.id=f.chapter;
DROP TABLE local_file_8;
DROP TABLE library_root_8;
CREATE INDEX local_chapter ON local_file(chapter);
CREATE INDEX local_fingerprint ON local_file(fingerprint);

-- Archive indexes are keyed like the open books. A Unix index could belong to
-- either spelling, even with matching size and time. Rebuild those on demand.
ALTER TABLE archive_index RENAME TO archive_index_8;
CREATE TABLE archive_index (
    path TEXT NOT NULL PRIMARY KEY,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    version INTEGER NOT NULL,
    data TEXT NOT NULL,
    used INTEGER NOT NULL
) WITHOUT ROWID;
INSERT INTO archive_index
    SELECT replace(lower(path),'/','\'),size,modified,version,data,used FROM archive_index_8
    WHERE path GLOB '[A-Za-z]:[\/]*' OR path GLOB '\\*'
    ON CONFLICT(path) DO UPDATE SET size=excluded.size,modified=excluded.modified,
        version=excluded.version,data=excluded.data,used=excluded.used WHERE excluded.used>used;
DROP TABLE archive_index_8;

-- A rollback restores the name, library version and warning of the old extension.
-- For versions saved before this step those values are unknown.
ALTER TABLE predecessor ADD COLUMN name TEXT;
ALTER TABLE predecessor ADD COLUMN lib TEXT;
ALTER TABLE predecessor ADD COLUMN warning INTEGER;
DROP TRIGGER save_predecessor;
CREATE TRIGGER save_predecessor BEFORE UPDATE OF version ON install
WHEN NEW.version>OLD.version AND OLD.repo=NEW.repo AND NEW.hash!=OLD.hash
BEGIN
    INSERT INTO predecessor(package,repo,version,hash,classes,sources,version_name,name,lib,warning)
        VALUES(OLD.package,OLD.repo,OLD.version,OLD.hash,OLD.classes,OLD.sources,OLD.version_name,OLD.name,OLD.lib,OLD.warning)
        ON CONFLICT(package) DO UPDATE SET repo=excluded.repo,version=excluded.version,hash=excluded.hash,
            classes=excluded.classes,sources=excluded.sources,version_name=excluded.version_name,
            name=excluded.name,lib=excluded.lib,warning=excluded.warning;
END;

-- Facets and rules only need visible (group, title) pairs. Keep both in
-- index order without having to visit each chapter to check its visibility.
DROP INDEX chapter_scanlator;
CREATE INDEX chapter_scanlator ON chapter(scanlator COLLATE NOCASE,manga)
    WHERE scanlator IS NOT NULL AND NOT hidden;

PRAGMA user_version=9;
