-- Files and pending work can outlive a row. Do not give its number out again.
CREATE TABLE removed_id (manga INTEGER NOT NULL, chapter INTEGER NOT NULL);
INSERT INTO removed_id SELECT
    max(coalesce((SELECT max(CAST(key AS INTEGER)) FROM cache_entry WHERE kind='covers'),0),
        coalesce((SELECT max(CAST(substr(key,6) AS INTEGER)) FROM setting WHERE key GLOB 'book/*'),0)),
    max(coalesce((SELECT max(CAST(key AS INTEGER)) FROM cache_entry WHERE kind='online'),0),
        coalesce((SELECT max(CAST(substr(key,9) AS INTEGER)) FROM setting WHERE key GLOB 'chapter/*'),0));
CREATE TRIGGER removed_manga AFTER DELETE ON manga BEGIN
    UPDATE removed_id SET manga=OLD.id WHERE manga<OLD.id;
    DELETE FROM setting WHERE key='book/'||OLD.id;
END;
CREATE TRIGGER removed_chapter AFTER DELETE ON chapter BEGIN
    UPDATE removed_id SET chapter=OLD.id WHERE chapter<OLD.id;
    DELETE FROM setting WHERE key='chapter/'||OLD.id;
END;

-- A result can be on a screen without its details ever having been fetched.
ALTER TABLE manga ADD COLUMN listed INTEGER;
UPDATE manga SET listed=unixepoch() WHERE source!=0 AND NOT favorite;

CREATE INDEX reading_recent ON manga_stat(visited DESC) WHERE visited IS NOT NULL AND unread>0;
CREATE INDEX release_unseen ON release(manga) WHERE NOT seen;
CREATE INDEX shelf_added ON manga(favorite,added DESC,pinned DESC,sort_key) WHERE favorite=1;
CREATE INDEX shelf_rating ON manga(favorite,pinned DESC,rating DESC,sort_key) WHERE favorite=1;

PRAGMA user_version=11;
