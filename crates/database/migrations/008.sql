-- Chapters of the groups a reader hides are neither listed nor counted as unread.
ALTER TABLE chapter ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
DROP TRIGGER stat_chapter_insert;
DROP TRIGGER stat_chapter_update;
DROP TRIGGER stat_chapter_delete;
CREATE TRIGGER stat_chapter_insert AFTER INSERT ON chapter BEGIN
    UPDATE manga_stat SET total=total+(NOT NEW.hidden),unread=unread+(NOT NEW.finished AND NOT NEW.hidden),
        saved=saved+(NEW.offline!=0),bookmarks=bookmarks+(NEW.bookmark!=0),
        visited=CASE WHEN NEW.visited IS NULL THEN visited ELSE max(coalesce(visited,0),NEW.visited) END,
        latest=CASE WHEN coalesce(NEW.fetched,NEW.uploaded) IS NULL THEN latest
            ELSE max(coalesce(latest,0),coalesce(NEW.fetched,NEW.uploaded)) END
    WHERE manga=NEW.manga;
END;
CREATE TRIGGER stat_chapter_update AFTER UPDATE OF finished,offline,bookmark,visited,hidden ON chapter BEGIN
    UPDATE manga_stat SET total=total+(OLD.hidden!=0)-(NEW.hidden!=0),
        unread=unread+(NOT NEW.finished AND NOT NEW.hidden)-(NOT OLD.finished AND NOT OLD.hidden),
        saved=saved+(NEW.offline!=0)-(OLD.offline!=0),bookmarks=bookmarks+(NEW.bookmark!=0)-(OLD.bookmark!=0)
    WHERE manga=NEW.manga;
    UPDATE manga_stat SET visited=CASE
        WHEN NEW.visited IS NOT NULL AND NEW.visited>=coalesce(visited,0) THEN NEW.visited
        ELSE (SELECT max(visited) FROM chapter WHERE manga=NEW.manga AND visited IS NOT NULL) END
    WHERE manga=NEW.manga AND OLD.visited IS NOT NEW.visited;
END;
CREATE TRIGGER stat_chapter_delete AFTER DELETE ON chapter BEGIN
    UPDATE manga_stat SET total=total-(NOT OLD.hidden),unread=unread-(NOT OLD.finished AND NOT OLD.hidden),
        saved=saved-(OLD.offline!=0),bookmarks=bookmarks-(OLD.bookmark!=0) WHERE manga=OLD.manga;
END;
CREATE TRIGGER group_hidden AFTER INSERT ON excluded_scanlator BEGIN
    UPDATE chapter SET hidden=1 WHERE manga=NEW.manga AND scanlator=NEW.name AND NOT hidden;
END;
CREATE TRIGGER group_shown AFTER DELETE ON excluded_scanlator BEGIN
    UPDATE chapter SET hidden=0 WHERE manga=OLD.manga AND scanlator=OLD.name AND hidden;
END;
CREATE TRIGGER chapter_of_group AFTER INSERT ON chapter
WHEN EXISTS(SELECT 1 FROM excluded_scanlator WHERE manga=NEW.manga AND name=NEW.scanlator) BEGIN
    UPDATE chapter SET hidden=1 WHERE id=NEW.id;
END;
CREATE TRIGGER chapter_changed_group AFTER UPDATE OF scanlator ON chapter WHEN OLD.scanlator IS NOT NEW.scanlator BEGIN
    UPDATE chapter SET hidden=EXISTS(SELECT 1 FROM excluded_scanlator WHERE manga=NEW.manga AND name=NEW.scanlator)
    WHERE id=NEW.id;
END;
UPDATE chapter SET hidden=1
    WHERE EXISTS(SELECT 1 FROM excluded_scanlator x WHERE x.manga=chapter.manga AND x.name=chapter.scanlator);
PRAGMA user_version=8;
