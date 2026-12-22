-- Only a response from the installed extension may supply an artwork URL.
CREATE TABLE artwork (
    manga INTEGER NOT NULL PRIMARY KEY REFERENCES manga(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    thumbnail BLOB
);
ALTER TABLE download ADD COLUMN completed INTEGER NOT NULL DEFAULT 0;
UPDATE download SET completed=coalesce((SELECT pages FROM chapter WHERE chapter.id=download.chapter),0)
WHERE state='done';
PRAGMA user_version=5;
