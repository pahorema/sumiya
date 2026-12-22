ALTER TABLE chapter ADD COLUMN finished INTEGER NOT NULL DEFAULT 0;
ALTER TABLE chapter ADD COLUMN bookmark INTEGER NOT NULL DEFAULT 0;
UPDATE chapter SET finished=1 WHERE pages>0 AND progress>=pages;
CREATE TABLE setting (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL CHECK(json_valid(value)));
CREATE TABLE category (name TEXT NOT NULL COLLATE NOCASE PRIMARY KEY);
CREATE TABLE membership (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    name TEXT NOT NULL COLLATE NOCASE REFERENCES category(name) ON DELETE CASCADE,
    PRIMARY KEY (manga,name)
);
CREATE TABLE tracking (
    manga INTEGER NOT NULL REFERENCES manga(id) ON DELETE CASCADE,
    service TEXT NOT NULL,
    remote TEXT NOT NULL,
    progress REAL NOT NULL DEFAULT 0,
    PRIMARY KEY(manga,service)
);
CREATE TABLE download (
    chapter INTEGER PRIMARY KEY REFERENCES chapter(id) ON DELETE CASCADE,
    state TEXT NOT NULL CHECK(state IN ('queued','active','paused','failed','done')),
    priority INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    ready INTEGER NOT NULL DEFAULT 0,
    owner TEXT, lease INTEGER,
    upscale INTEGER NOT NULL DEFAULT 0,
    message TEXT
);
CREATE INDEX chapter_progress ON chapter(manga,position,finished);
CREATE INDEX chapter_visited ON chapter(visited DESC);
CREATE INDEX download_order ON download(state,priority DESC,ready);
PRAGMA user_version=2;
