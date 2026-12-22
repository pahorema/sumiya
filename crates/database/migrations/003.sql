-- Retain only the most recent signed predecessor, tied to the same installation.
CREATE TABLE predecessor (
    package TEXT PRIMARY KEY NOT NULL REFERENCES install(package) ON DELETE CASCADE,
    repo INTEGER NOT NULL REFERENCES repo(id),
    version INTEGER NOT NULL,
    hash TEXT NOT NULL,
    classes TEXT NOT NULL,
    sources TEXT NOT NULL CHECK(json_valid(sources))
);
CREATE TABLE managed_jar (hash TEXT PRIMARY KEY NOT NULL);
INSERT OR IGNORE INTO managed_jar SELECT hash FROM install;
CREATE TRIGGER manage_jar_after_insert AFTER INSERT ON install
BEGIN
    INSERT OR IGNORE INTO managed_jar VALUES(NEW.hash);
END;
CREATE TRIGGER manage_jar_after_update AFTER UPDATE OF hash ON install
WHEN OLD.hash != NEW.hash
BEGIN
    INSERT OR IGNORE INTO managed_jar VALUES(NEW.hash);
END;
CREATE TRIGGER save_predecessor BEFORE UPDATE OF version ON install
WHEN NEW.version > OLD.version AND OLD.repo=NEW.repo AND NEW.hash!=OLD.hash
BEGIN
    INSERT INTO predecessor VALUES(OLD.package,OLD.repo,OLD.version,OLD.hash,OLD.classes,OLD.sources)
      ON CONFLICT(package) DO UPDATE SET repo=excluded.repo,version=excluded.version,
        hash=excluded.hash,classes=excluded.classes,sources=excluded.sources;
END;
CREATE INDEX IF NOT EXISTS chapter_order ON chapter(manga,position);
PRAGMA user_version=3;
