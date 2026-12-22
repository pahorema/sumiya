CREATE TABLE local_history (
    path TEXT NOT NULL PRIMARY KEY,
    title TEXT NOT NULL,
    progress INTEGER NOT NULL CHECK(progress BETWEEN 1 AND pages),
    pages INTEGER NOT NULL,
    visited INTEGER NOT NULL
);
CREATE INDEX recent_local ON local_history(visited DESC);
PRAGMA user_version=4;
