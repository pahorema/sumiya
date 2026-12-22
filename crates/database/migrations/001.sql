CREATE TABLE IF NOT EXISTS repo (
    id INTEGER PRIMARY KEY,
    url TEXT NOT NULL UNIQUE,
    fingerprint TEXT NOT NULL,
    validators TEXT NOT NULL,
    catalog TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS install (
    package TEXT PRIMARY KEY NOT NULL,
    repo INTEGER NOT NULL REFERENCES repo(id),
    version INTEGER NOT NULL,
    hash TEXT NOT NULL,
    classes TEXT NOT NULL,
    sources TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS manga (
    id INTEGER PRIMARY KEY,
    package TEXT NOT NULL,
    source INTEGER NOT NULL,
    url TEXT NOT NULL,
    data TEXT NOT NULL,
    favorite INTEGER NOT NULL DEFAULT 0,
    UNIQUE(package,source,url)
);
CREATE TABLE IF NOT EXISTS chapter (
    id INTEGER PRIMARY KEY,
    manga INTEGER NOT NULL REFERENCES manga(id),
    url TEXT NOT NULL,
    data TEXT NOT NULL,
    position INTEGER NOT NULL,
    pages INTEGER,
    offline INTEGER NOT NULL DEFAULT 0,
    progress INTEGER NOT NULL DEFAULT 0,
    visited INTEGER,
    UNIQUE(manga,url)
);
PRAGMA user_version=1;
