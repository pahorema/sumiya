-- When a reader lowers progress on a service, the chapters here stay read.
-- NULL means the same progress on both sides.
ALTER TABLE tracking ADD COLUMN local_progress INTEGER;

PRAGMA user_version=10;
