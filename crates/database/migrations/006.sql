ALTER TABLE local_history ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
ALTER TABLE local_history ADD COLUMN thumbnail BLOB;
CREATE INDEX local_favorites ON local_history(favorite);
PRAGMA user_version=6;
