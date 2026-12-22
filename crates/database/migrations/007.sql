-- Version 0.3: titles and chapters in columns instead of JSON, local books in the same
-- tables as online ones, and room for everything the library learned to do.

-- ── Works ─────────────────────────────────────────────────────────────────────────
-- Editions of the same work across sources and languages.
CREATE TABLE work (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    preferred INTEGER REFERENCES manga(id) ON DELETE SET NULL,
    -- The reader confirmed or corrected this grouping; matching leaves it alone.
    fixed INTEGER NOT NULL DEFAULT 0,
    anilist INTEGER,
    myanimelist INTEGER
);

-- ── Titles ────────────────────────────────────────────────────────────────────────
ALTER TABLE manga ADD COLUMN title TEXT NOT NULL DEFAULT '';
ALTER TABLE manga ADD COLUMN sort_key TEXT NOT NULL DEFAULT '';
ALTER TABLE manga ADD COLUMN author TEXT;
ALTER TABLE manga ADD COLUMN artist TEXT;
-- JSON array, for display. manga_genre answers questions about genres.
ALTER TABLE manga ADD COLUMN genres TEXT NOT NULL DEFAULT '[]';
ALTER TABLE manga ADD COLUMN publication INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN kind INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN language TEXT;
ALTER TABLE manga ADD COLUMN year INTEGER;
ALTER TABLE manga ADD COLUMN state INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN rating INTEGER CHECK(rating BETWEEN 1 AND 100);
ALTER TABLE manga ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN work INTEGER REFERENCES work(id) ON DELETE SET NULL;
ALTER TABLE manga ADD COLUMN added INTEGER;
ALTER TABLE manga ADD COLUMN refreshed INTEGER;
ALTER TABLE manga ADD COLUMN cover_revision INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN custom_cover INTEGER NOT NULL DEFAULT 0;
ALTER TABLE manga ADD COLUMN tint INTEGER;
-- Milliseconds. Decides which side wins when two computers are synchronised.
ALTER TABLE manga ADD COLUMN modified INTEGER NOT NULL DEFAULT 0;
-- Long values come last: a list that does not ask for them never reads past them.
ALTER TABLE manga ADD COLUMN publisher TEXT;
ALTER TABLE manga ADD COLUMN cover_url TEXT;
ALTER TABLE manga ADD COLUMN notes TEXT NOT NULL DEFAULT '';
ALTER TABLE manga ADD COLUMN memo TEXT;
ALTER TABLE manga ADD COLUMN description TEXT;

UPDATE manga SET data='{}' WHERE NOT json_valid(data);
UPDATE manga SET
    title=coalesce(json_extract(data,'$.title'),''),
    author=nullif(trim(coalesce(json_extract(data,'$.author'),'')),''),
    artist=nullif(trim(coalesce(json_extract(data,'$.artist'),'')),''),
    description=nullif(trim(coalesce(json_extract(data,'$.description'),'')),''),
    genres=CASE json_type(data,'$.genres')
        WHEN 'array' THEN json_extract(data,'$.genres')
        WHEN 'text' THEN json_array(json_extract(data,'$.genres'))
        ELSE '[]' END,
    publication=CASE WHEN json_extract(data,'$.status') BETWEEN 0 AND 6 THEN json_extract(data,'$.status') ELSE 0 END,
    cover_url=json_extract(data,'$.cover'),
    memo=json_extract(data,'$.memo'),
    language=json_extract(data,'$.language'),
    added=CASE WHEN favorite THEN unixepoch() END;
ALTER TABLE manga DROP COLUMN data;

-- ── Chapters ──────────────────────────────────────────────────────────────────────
ALTER TABLE chapter ADD COLUMN title TEXT NOT NULL DEFAULT '';
ALTER TABLE chapter ADD COLUMN number REAL;
ALTER TABLE chapter ADD COLUMN volume REAL;
ALTER TABLE chapter ADD COLUMN scanlator TEXT;
ALTER TABLE chapter ADD COLUMN language TEXT;
ALTER TABLE chapter ADD COLUMN uploaded INTEGER;
ALTER TABLE chapter ADD COLUMN fetched INTEGER;
-- How far into the page `progress` the reader got, 0 to 1.
ALTER TABLE chapter ADD COLUMN offset REAL NOT NULL DEFAULT 0;
ALTER TABLE chapter ADD COLUMN bytes INTEGER NOT NULL DEFAULT 0;
-- Set when the pages are kept outside the profile: a folder or a CBZ.
ALTER TABLE chapter ADD COLUMN location TEXT;
ALTER TABLE chapter ADD COLUMN modified INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chapter ADD COLUMN memo TEXT;

UPDATE chapter SET data='{}' WHERE NOT json_valid(data);
UPDATE chapter SET
    title=coalesce(json_extract(data,'$.title'),''),
    number=CASE WHEN json_extract(data,'$.number')>=0 THEN json_extract(data,'$.number') END,
    scanlator=nullif(trim(coalesce(json_extract(data,'$.scanlator'),'')),''),
    language=json_extract(data,'$.language'),
    uploaded=CASE WHEN json_extract(data,'$.uploaded')>0 THEN CAST(json_extract(data,'$.uploaded')/1000 AS INTEGER) END,
    memo=json_extract(data,'$.memo');
ALTER TABLE chapter DROP COLUMN data;

-- ── Local books become titles with one chapter ────────────────────────────────────
INSERT OR IGNORE INTO manga(package,source,url,title,favorite,added)
    SELECT 'local',0,path,title,favorite,CASE WHEN favorite THEN coalesce(nullif(visited,0),unixepoch()) END
    FROM local_history;
INSERT OR IGNORE INTO chapter(manga,url,title,position,pages,offline,progress,visited,finished)
    SELECT m.id,l.path,l.title,0,l.pages,1,iif(l.visited=0,0,l.progress),nullif(l.visited,0),l.visited>0 AND l.progress>=l.pages
    FROM local_history l JOIN manga m ON m.package='local' AND m.source=0 AND m.url=l.path;
INSERT OR IGNORE INTO artwork(manga,url,thumbnail)
    SELECT m.id,l.path,l.thumbnail FROM local_history l
    JOIN manga m ON m.package='local' AND m.source=0 AND m.url=l.path WHERE l.thumbnail IS NOT NULL;
DROP TABLE local_history;

-- ── Facts about titles ────────────────────────────────────────────────────────────
CREATE TABLE manga_alias (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    title TEXT NOT NULL COLLATE NOCASE,
    language TEXT,
    PRIMARY KEY(manga,title)
) WITHOUT ROWID;
CREATE TABLE manga_genre (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    genre TEXT NOT NULL COLLATE NOCASE,
    PRIMARY KEY(manga,genre)
) WITHOUT ROWID;
CREATE INDEX genre_manga ON manga_genre(genre,manga);
-- One row per person; role 0 writes, role 1 draws.
CREATE TABLE manga_person (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    name TEXT NOT NULL COLLATE NOCASE,
    role INTEGER NOT NULL,
    PRIMARY KEY(manga,role,name)
) WITHOUT ROWID;
CREATE INDEX person_manga ON manga_person(name,role,manga);
-- Fields the reader edited by hand. A refresh from the source does not touch them.
CREATE TABLE manga_override (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    field TEXT NOT NULL,
    -- JSON of what the source says, kept fresh, so that undoing an edit is immediate.
    original TEXT NOT NULL DEFAULT 'null',
    PRIMARY KEY(manga,field)
) WITHOUT ROWID;
CREATE TABLE tag (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    color INTEGER
);
CREATE TABLE manga_tag (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    tag INTEGER NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
    PRIMARY KEY(manga,tag)
) WITHOUT ROWID;
CREATE INDEX tag_manga ON manga_tag(tag,manga);
ALTER TABLE category ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
-- Order and display of the category in Mihon, kept for a backup that goes back there.
ALTER TABLE category ADD COLUMN flags INTEGER NOT NULL DEFAULT 0;
CREATE TABLE collection (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE UNIQUE,
    description TEXT NOT NULL DEFAULT '',
    -- A smart collection has a rule and no rows in collection_item.
    rule TEXT CHECK(rule IS NULL OR json_valid(rule)),
    position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE collection_item (
    collection INTEGER NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(collection,manga)
) WITHOUT ROWID;
CREATE INDEX collected ON collection_item(manga);

-- ── Counters, so that no list ever counts chapters ────────────────────────────────
CREATE TABLE manga_stat (
    manga INTEGER PRIMARY KEY REFERENCES manga(id) ON DELETE CASCADE,
    total INTEGER NOT NULL DEFAULT 0,
    unread INTEGER NOT NULL DEFAULT 0,
    saved INTEGER NOT NULL DEFAULT 0,
    bookmarks INTEGER NOT NULL DEFAULT 0,
    visited INTEGER,
    latest INTEGER
);
INSERT INTO manga_stat
    SELECT m.id,count(c.id),coalesce(sum(NOT c.finished),0),coalesce(sum(c.offline),0),coalesce(sum(c.bookmark),0),
        max(c.visited),max(coalesce(c.fetched,c.uploaded))
    FROM manga m LEFT JOIN chapter c ON c.manga=m.id GROUP BY m.id;
CREATE TRIGGER stat_new_manga AFTER INSERT ON manga BEGIN
    INSERT OR IGNORE INTO manga_stat(manga) VALUES(NEW.id);
END;
CREATE TRIGGER stat_chapter_insert AFTER INSERT ON chapter BEGIN
    UPDATE manga_stat SET total=total+1,unread=unread+(NOT NEW.finished),saved=saved+(NEW.offline!=0),
        bookmarks=bookmarks+(NEW.bookmark!=0),
        visited=CASE WHEN NEW.visited IS NULL THEN visited ELSE max(coalesce(visited,0),NEW.visited) END,
        latest=CASE WHEN coalesce(NEW.fetched,NEW.uploaded) IS NULL THEN latest
            ELSE max(coalesce(latest,0),coalesce(NEW.fetched,NEW.uploaded)) END
    WHERE manga=NEW.manga;
END;
CREATE TRIGGER stat_chapter_update AFTER UPDATE OF finished,offline,bookmark,visited ON chapter BEGIN
    UPDATE manga_stat SET unread=unread+(OLD.finished!=0)-(NEW.finished!=0),
        saved=saved+(NEW.offline!=0)-(OLD.offline!=0),bookmarks=bookmarks+(NEW.bookmark!=0)-(OLD.bookmark!=0)
    WHERE manga=NEW.manga;
    UPDATE manga_stat SET visited=CASE
        WHEN NEW.visited IS NOT NULL AND NEW.visited>=coalesce(visited,0) THEN NEW.visited
        ELSE (SELECT max(visited) FROM chapter WHERE manga=NEW.manga AND visited IS NOT NULL) END
    WHERE manga=NEW.manga AND OLD.visited IS NOT NEW.visited;
END;
CREATE TRIGGER stat_chapter_delete AFTER DELETE ON chapter BEGIN
    UPDATE manga_stat SET total=total-1,unread=unread-(NOT OLD.finished),saved=saved-(OLD.offline!=0),
        bookmarks=bookmarks-(OLD.bookmark!=0) WHERE manga=OLD.manga;
END;

-- ── When things changed ───────────────────────────────────────────────────────────
-- A statement that sets `modified` itself (synchronisation) keeps its own value.
CREATE TRIGGER manga_modified AFTER UPDATE OF favorite,state,rating,pinned,notes,title,author,artist,description,genres,
    publication,kind,language,year,publisher,custom_cover ON manga
WHEN NEW.modified=OLD.modified BEGIN
    UPDATE manga SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=NEW.id;
END;
CREATE TRIGGER chapter_modified AFTER UPDATE OF progress,offset,finished,bookmark,visited ON chapter
WHEN NEW.modified=OLD.modified BEGIN
    UPDATE chapter SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=NEW.id;
END;
CREATE TABLE tombstone (
    kind TEXT NOT NULL,
    key TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY(kind,key)
) WITHOUT ROWID;

-- ── Reading ───────────────────────────────────────────────────────────────────────
CREATE TABLE page_mark (
    id INTEGER PRIMARY KEY,
    chapter INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    page INTEGER NOT NULL,
    kind INTEGER NOT NULL DEFAULT 0,
    note TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    UNIQUE(chapter,page,kind)
);
-- One uninterrupted stretch of reading. Names are copied, so statistics survive the
-- removal of a title.
CREATE TABLE session (
    id INTEGER PRIMARY KEY,
    manga INTEGER REFERENCES manga(id) ON DELETE SET NULL,
    chapter INTEGER REFERENCES chapter(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    source INTEGER NOT NULL,
    language TEXT,
    started INTEGER NOT NULL,
    seconds INTEGER NOT NULL,
    pages INTEGER NOT NULL,
    -- The chapter was read to its end during this stretch.
    completed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX session_time ON session(started);
CREATE INDEX session_manga ON session(manga,started);
CREATE INDEX session_chapter ON session(chapter);
CREATE TABLE release (
    chapter INTEGER PRIMARY KEY REFERENCES chapter(id) ON DELETE CASCADE,
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    detected INTEGER NOT NULL,
    seen INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX release_time ON release(detected DESC);
CREATE INDEX release_manga ON release(manga);
CREATE TABLE search_history (
    query TEXT PRIMARY KEY NOT NULL COLLATE NOCASE,
    used INTEGER NOT NULL,
    times INTEGER NOT NULL DEFAULT 1
) WITHOUT ROWID;

-- ── Folders of the reader's own books ─────────────────────────────────────────────
CREATE TABLE library_root (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL COLLATE NOCASE UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1,
    added INTEGER NOT NULL DEFAULT (unixepoch()),
    scanned INTEGER
);
CREATE TABLE local_file (
    path TEXT NOT NULL COLLATE NOCASE PRIMARY KEY,
    chapter INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    root INTEGER REFERENCES library_root(id) ON DELETE SET NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    -- Digest of the size and of both ends of the file: recognises a moved archive.
    fingerprint TEXT NOT NULL,
    missing INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE INDEX local_chapter ON local_file(chapter);
CREATE INDEX local_fingerprint ON local_file(fingerprint);
-- What is inside an archive or a folder, valid while size and time stay the same.
CREATE TABLE archive_index (
    path TEXT NOT NULL COLLATE NOCASE PRIMARY KEY,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    version INTEGER NOT NULL,
    data TEXT NOT NULL,
    used INTEGER NOT NULL
) WITHOUT ROWID;

-- Groups whose chapters the reader does not want to see in a title.
CREATE TABLE excluded_scanlator (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    PRIMARY KEY(manga,name)
) WITHOUT ROWID;

-- ── Extensions and sources ────────────────────────────────────────────────────────
ALTER TABLE repo ADD COLUMN name TEXT NOT NULL DEFAULT '';
ALTER TABLE repo ADD COLUMN refreshed INTEGER;
UPDATE repo SET name=coalesce(json_extract(catalog,'$.name'),'') WHERE json_valid(catalog);
CREATE TABLE catalog_entry (
    repo INTEGER NOT NULL REFERENCES repo(id) ON DELETE CASCADE,
    package TEXT NOT NULL,
    name TEXT NOT NULL,
    version INTEGER NOT NULL,
    version_name TEXT NOT NULL,
    lib TEXT NOT NULL,
    warning INTEGER NOT NULL DEFAULT 0,
    apk_url TEXT NOT NULL,
    jar_url TEXT,
    icon_url TEXT,
    -- JSON array of {id,name,language,url}.
    sources TEXT NOT NULL,
    PRIMARY KEY(repo,package)
) WITHOUT ROWID;
ALTER TABLE install ADD COLUMN name TEXT NOT NULL DEFAULT '';
ALTER TABLE install ADD COLUMN version_name TEXT NOT NULL DEFAULT '';
ALTER TABLE install ADD COLUMN lib TEXT NOT NULL DEFAULT '1.6';
ALTER TABLE install ADD COLUMN warning INTEGER NOT NULL DEFAULT 0;
ALTER TABLE install ADD COLUMN enabled INTEGER NOT NULL DEFAULT 1;
ALTER TABLE install ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
ALTER TABLE install ADD COLUMN installed INTEGER;
ALTER TABLE predecessor ADD COLUMN version_name TEXT NOT NULL DEFAULT '';
DROP TRIGGER save_predecessor;
CREATE TRIGGER save_predecessor BEFORE UPDATE OF version ON install
WHEN NEW.version>OLD.version AND OLD.repo=NEW.repo AND NEW.hash!=OLD.hash
BEGIN
    INSERT INTO predecessor(package,repo,version,hash,classes,sources,version_name)
        VALUES(OLD.package,OLD.repo,OLD.version,OLD.hash,OLD.classes,OLD.sources,OLD.version_name)
        ON CONFLICT(package) DO UPDATE SET repo=excluded.repo,version=excluded.version,hash=excluded.hash,
            classes=excluded.classes,sources=excluded.sources,version_name=excluded.version_name;
END;
-- One row per source of every installed extension.
CREATE TABLE source (
    id INTEGER PRIMARY KEY,
    package TEXT NOT NULL REFERENCES install(package) ON DELETE CASCADE,
    name TEXT NOT NULL,
    language TEXT NOT NULL,
    configurable INTEGER NOT NULL DEFAULT 0,
    latest INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX source_package ON source(package);
INSERT OR IGNORE INTO source(id,package,name,language,configurable)
    SELECT json_extract(s.value,'$.id'),package,coalesce(json_extract(s.value,'$.name'),''),
        coalesce(json_extract(s.value,'$.language'),''),coalesce(json_extract(s.value,'$.configurable'),0)
    FROM install,json_each(install.sources) s WHERE json_extract(s.value,'$.id') IS NOT NULL;
-- Kept when the extension goes away, so a reinstall finds the reader's choices.
CREATE TABLE source_state (
    source INTEGER PRIMARY KEY,
    favorite INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    position INTEGER NOT NULL DEFAULT 0,
    last_success INTEGER,
    last_failure INTEGER,
    last_error TEXT,
    latency_ms INTEGER,
    successes INTEGER NOT NULL DEFAULT 0,
    failures INTEGER NOT NULL DEFAULT 0
);

-- ── Downloads ─────────────────────────────────────────────────────────────────────
ALTER TABLE download ADD COLUMN bytes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE download ADD COLUMN added INTEGER;
ALTER TABLE download ADD COLUMN finished INTEGER;

-- ── Tracking ──────────────────────────────────────────────────────────────────────
ALTER TABLE tracking ADD COLUMN title TEXT NOT NULL DEFAULT '';
ALTER TABLE tracking ADD COLUMN url TEXT NOT NULL DEFAULT '';
ALTER TABLE tracking ADD COLUMN total INTEGER;
ALTER TABLE tracking ADD COLUMN state INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tracking ADD COLUMN score INTEGER;
ALTER TABLE tracking ADD COLUMN started INTEGER;
ALTER TABLE tracking ADD COLUMN completed INTEGER;
ALTER TABLE tracking ADD COLUMN synced INTEGER;
-- The library entry on the service, when it differs from the id of the work.
ALTER TABLE tracking ADD COLUMN entry TEXT;
ALTER TABLE tracking ADD COLUMN volumes INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tracking ADD COLUMN private INTEGER NOT NULL DEFAULT 0;
-- Changes on both sides that only the reader can settle: JSON array.
ALTER TABLE tracking ADD COLUMN conflict TEXT CHECK(conflict IS NULL OR json_valid(conflict));
CREATE TABLE track_account (
    service TEXT PRIMARY KEY NOT NULL,
    user TEXT NOT NULL,
    name TEXT NOT NULL,
    synced INTEGER,
    -- How the reader counts scores on that service.
    scale INTEGER NOT NULL DEFAULT 0,
    -- The service refuses the saved login; the reader has to sign in again.
    expired INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE track_queue (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    service TEXT NOT NULL,
    change TEXT NOT NULL CHECK(json_valid(change)),
    created INTEGER NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    ready INTEGER NOT NULL DEFAULT 0,
    error TEXT,
    PRIMARY KEY(manga,service)
) WITHOUT ROWID;
-- Values sealed for the Windows account before they get here.
CREATE TABLE secret (name TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL) WITHOUT ROWID;

-- ── Synchronisation between computers ─────────────────────────────────────────────
-- What every device agreed on so far, one row per thing, each field with the moment
-- and the device of its last change. The tables above are compared with it to find
-- what changed here.
CREATE TABLE sync_record (
    kind TEXT NOT NULL,
    key TEXT NOT NULL,
    fields TEXT NOT NULL CHECK(json_valid(fields)),
    -- The tables above hold these values. Not so for things that wait for something
    -- this computer does not have yet.
    here INTEGER NOT NULL DEFAULT 0,
    -- Counts local changes; records above the last exported number still have to leave.
    serial INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(kind,key)
) WITHOUT ROWID;
CREATE INDEX sync_pending ON sync_record(serial) WHERE serial>0;
CREATE INDEX sync_absent ON sync_record(kind) WHERE NOT here;
CREATE TABLE sync_device (
    device TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    applied INTEGER NOT NULL DEFAULT 0,
    seen INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE sync_log (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    label TEXT NOT NULL,
    field TEXT NOT NULL,
    device TEXT NOT NULL,
    -- 1 when the change made here was kept.
    ours INTEGER NOT NULL,
    here TEXT NOT NULL,
    there TEXT NOT NULL
);

-- ── Text found on pages ───────────────────────────────────────────────────────────
CREATE TABLE ocr_page (
    chapter INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    page INTEGER NOT NULL,
    engine TEXT NOT NULL,
    language TEXT NOT NULL,
    done INTEGER NOT NULL,
    PRIMARY KEY(chapter,page)
) WITHOUT ROWID;
CREATE TABLE ocr_region (
    id INTEGER PRIMARY KEY,
    chapter INTEGER NOT NULL,
    page INTEGER NOT NULL,
    position INTEGER NOT NULL,
    -- Pixels of the original picture.
    x INTEGER NOT NULL, y INTEGER NOT NULL, w INTEGER NOT NULL, h INTEGER NOT NULL,
    vertical INTEGER NOT NULL DEFAULT 0,
    text TEXT NOT NULL,
    translation TEXT,
    target TEXT,
    -- The reader corrected the text or the translation.
    edited INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY(chapter,page) REFERENCES ocr_page(chapter,page) ON DELETE CASCADE
);
CREATE INDEX ocr_order ON ocr_region(chapter,page,position);
CREATE TABLE panel_page (
    chapter INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    page INTEGER NOT NULL,
    engine TEXT NOT NULL,
    -- JSON array of [x,y,w,h] in reading order, pixels of the original picture.
    panels TEXT NOT NULL,
    PRIMARY KEY(chapter,page)
) WITHOUT ROWID;

-- ── Things that can be made again ─────────────────────────────────────────────────
CREATE TABLE cache_entry (
    kind TEXT NOT NULL,
    key TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    used INTEGER NOT NULL,
    PRIMARY KEY(kind,key)
) WITHOUT ROWID;
CREATE INDEX cache_age ON cache_entry(kind,used);
CREATE TABLE http_cache (
    url TEXT PRIMARY KEY NOT NULL,
    etag TEXT,
    modified TEXT,
    fetched INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    body BLOB NOT NULL
) WITHOUT ROWID;
CREATE TABLE gpu_profile (
    device TEXT NOT NULL,
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    tile INTEGER NOT NULL,
    open_ms REAL NOT NULL,
    tile_ms REAL NOT NULL,
    error TEXT,
    measured INTEGER NOT NULL,
    PRIMARY KEY(device,provider,model,tile)
) WITHOUT ROWID;

-- ── Indexes ───────────────────────────────────────────────────────────────────────
-- The library in its usual order, pinned titles first.
CREATE INDEX manga_shelf ON manga(favorite,pinned DESC,sort_key);
CREATE INDEX manga_source ON manga(source);
-- Finds a title by what its source calls it, whichever extension brought it.
CREATE INDEX manga_address ON manga(url,source);
CREATE INDEX manga_work ON manga(work) WHERE work IS NOT NULL;
CREATE INDEX chapter_modified_at ON chapter(modified) WHERE modified>0;
CREATE INDEX manga_modified_at ON manga(modified) WHERE modified>0;
CREATE INDEX chapter_offline ON chapter(manga) WHERE offline;
-- The last chapter read of a title, and the counters when history is cleared.
CREATE INDEX chapter_reading ON chapter(manga,visited) WHERE visited IS NOT NULL;
-- What came out when, for the calendar.
CREATE INDEX chapter_date ON chapter(coalesce(uploaded,fetched)) WHERE coalesce(uploaded,fetched) IS NOT NULL;
-- Which volumes are not finished yet.
CREATE INDEX chapter_volume ON chapter(manga,volume) WHERE volume IS NOT NULL AND NOT finished;
CREATE INDEX chapter_scanlator ON chapter(scanlator COLLATE NOCASE,manga) WHERE scanlator IS NOT NULL;
CREATE INDEX member_name ON membership(name,manga);
CREATE INDEX work_preferred ON work(preferred);

-- ── Full text ─────────────────────────────────────────────────────────────────────
-- Everything is indexed in folded form: case, accents and width removed, kana also in
-- romaji, long vowels also written one way. Queries are folded the same way.
CREATE VIRTUAL TABLE manga_fts USING fts5(
    title, alias, people, genres, description, notes,
    content='', contentless_delete=1, tokenize="unicode61 remove_diacritics 2", prefix='2 3'
);
-- Three letter pieces of titles and aliases: finds what a typing slip hides, and
-- languages written without spaces.
CREATE VIRTUAL TABLE manga_tri USING fts5(
    title, content='', contentless_delete=1, tokenize="trigram remove_diacritics 1"
);
CREATE VIEW manga_text AS SELECT m.id,search_form(m.title) AS title,
    coalesce((SELECT group_concat(search_form(title),' ¶ ') FROM manga_alias WHERE manga=m.id),'') AS alias,
    search_form(coalesce(m.author,'')||' '||coalesce(m.artist,'')) AS people,
    title_key(coalesce((SELECT group_concat(value,' ') FROM json_each(m.genres)),'')) AS genres,
    title_key(coalesce(m.description,'')) AS description,title_key(m.notes) AS notes FROM manga m;
CREATE TRIGGER fts_manga_insert AFTER INSERT ON manga BEGIN
    INSERT INTO manga_fts(rowid,title,alias,people,genres,description,notes) SELECT * FROM manga_text WHERE id=NEW.id;
    INSERT INTO manga_tri(rowid,title) VALUES(NEW.id,search_form(NEW.title));
END;
CREATE TRIGGER fts_manga_update AFTER UPDATE OF title,author,artist,genres,description,notes ON manga
WHEN OLD.title IS NOT NEW.title OR OLD.author IS NOT NEW.author OR OLD.artist IS NOT NEW.artist
    OR OLD.genres IS NOT NEW.genres OR OLD.description IS NOT NEW.description OR OLD.notes IS NOT NEW.notes
BEGIN
    INSERT OR REPLACE INTO manga_fts(rowid,title,alias,people,genres,description,notes)
        SELECT * FROM manga_text WHERE id=NEW.id;
    INSERT OR REPLACE INTO manga_tri(rowid,title) SELECT id,title||' ¶ '||alias FROM manga_text WHERE id=NEW.id;
END;
CREATE TRIGGER fts_manga_delete AFTER DELETE ON manga BEGIN
    DELETE FROM manga_fts WHERE rowid=OLD.id;
    DELETE FROM manga_tri WHERE rowid=OLD.id;
END;
CREATE TRIGGER fts_alias_insert AFTER INSERT ON manga_alias BEGIN
    INSERT OR REPLACE INTO manga_fts(rowid,title,alias,people,genres,description,notes)
        SELECT * FROM manga_text WHERE id=NEW.manga;
    INSERT OR REPLACE INTO manga_tri(rowid,title) SELECT id,title||' ¶ '||alias FROM manga_text WHERE id=NEW.manga;
END;
CREATE TRIGGER fts_alias_delete AFTER DELETE ON manga_alias WHEN EXISTS(SELECT 1 FROM manga WHERE id=OLD.manga) BEGIN
    INSERT OR REPLACE INTO manga_fts(rowid,title,alias,people,genres,description,notes)
        SELECT * FROM manga_text WHERE id=OLD.manga;
    INSERT OR REPLACE INTO manga_tri(rowid,title) SELECT id,title||' ¶ '||alias FROM manga_text WHERE id=OLD.manga;
END;
INSERT INTO manga_fts(rowid,title,alias,people,genres,description,notes) SELECT * FROM manga_text;
INSERT INTO manga_tri(rowid,title) SELECT id,search_form(title) FROM manga;

CREATE VIRTUAL TABLE chapter_fts USING fts5(
    title, content='chapter', content_rowid='id', tokenize="unicode61 remove_diacritics 2"
);
CREATE TRIGGER fts_chapter_insert AFTER INSERT ON chapter BEGIN
    INSERT INTO chapter_fts(rowid,title) VALUES(NEW.id,NEW.title);
END;
CREATE TRIGGER fts_chapter_update AFTER UPDATE OF title ON chapter WHEN OLD.title IS NOT NEW.title BEGIN
    INSERT INTO chapter_fts(chapter_fts,rowid,title) VALUES('delete',OLD.id,OLD.title);
    INSERT INTO chapter_fts(rowid,title) VALUES(NEW.id,NEW.title);
END;
CREATE TRIGGER fts_chapter_delete AFTER DELETE ON chapter BEGIN
    INSERT INTO chapter_fts(chapter_fts,rowid,title) VALUES('delete',OLD.id,OLD.title);
END;
INSERT INTO chapter_fts(chapter_fts) VALUES('rebuild');

-- Trigram, because Japanese and Chinese have no spaces to split words at.
CREATE VIRTUAL TABLE ocr_fts USING fts5(
    text, translation, content='ocr_region', content_rowid='id', tokenize="trigram remove_diacritics 1"
);
-- The three letter pieces in use: finds words of two characters by what follows them.
CREATE VIRTUAL TABLE ocr_terms USING fts5vocab(ocr_fts,row);
CREATE TRIGGER fts_ocr_insert AFTER INSERT ON ocr_region BEGIN
    INSERT INTO ocr_fts(rowid,text,translation) VALUES(NEW.id,NEW.text,NEW.translation);
END;
CREATE TRIGGER fts_ocr_update AFTER UPDATE OF text,translation ON ocr_region BEGIN
    INSERT INTO ocr_fts(ocr_fts,rowid,text,translation) VALUES('delete',OLD.id,OLD.text,OLD.translation);
    INSERT INTO ocr_fts(rowid,text,translation) VALUES(NEW.id,NEW.text,NEW.translation);
END;
CREATE TRIGGER fts_ocr_delete AFTER DELETE ON ocr_region BEGIN
    INSERT INTO ocr_fts(ocr_fts,rowid,text,translation) VALUES('delete',OLD.id,OLD.text,OLD.translation);
END;
PRAGMA user_version=7;
