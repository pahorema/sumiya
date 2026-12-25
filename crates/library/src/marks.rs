//! Bookmarked pages and favourite pages.
use crate::{
    Library,
    row::{self, bury, clip},
};
use sumiya_core::{
    ChapterId, Event, MangaId, MarkId, MarkKind, PageId, PageMark, Result, Timestamp,
};
use sumiya_database::{Connection, Row, params};

/// A delayed action must still refer to the same page. SQLite can reuse the
/// row number of a mark removed in a different window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MarkKey {
    pub id: MarkId,
    pub page: PageId,
    pub kind: MarkKind,
}

impl From<&PageMark> for MarkKey {
    fn from(mark: &PageMark) -> Self {
        Self {
            id: mark.id,
            page: PageId::new(mark.chapter, mark.page),
            kind: mark.kind,
        }
    }
}

/// The note and date that were actually deleted, for undo.
#[derive(Debug)]
pub struct RemovedMark {
    page: PageId,
    kind: MarkKind,
    note: String,
    created: Timestamp,
}

const MARK: &str =
    "SELECT p.id,p.chapter,c.manga,m.title,c.title,p.page,p.kind,p.note,p.created FROM page_mark p
    JOIN chapter c ON c.id=p.chapter JOIN manga m ON m.id=c.manga";

fn mark(r: &Row<'_>) -> sumiya_database::rusqlite::Result<PageMark> {
    Ok(PageMark {
        id: MarkId(r.get(0)?),
        chapter: ChapterId(r.get(1)?),
        manga: MangaId(r.get(2)?),
        manga_title: r.get(3)?,
        chapter_title: r.get(4)?,
        page: r.get(5)?,
        kind: MarkKind::from_code(r.get(6)?),
        note: r.get(7)?,
        created: Timestamp(r.get(8)?),
    })
}
/// What names a mark on every computer.
fn identity(db: &Connection, page: PageId, kind: MarkKind) -> Result<(String, MangaId)> {
    Ok(db
        .prepare_cached(
            "SELECT json_array(m.source,m.url,c.url,?2,?3),m.id FROM chapter c
             JOIN manga m ON m.id=c.manga WHERE c.id=?1",
        )?
        .query_row(params![page.chapter.0, page.index, kind.code()], |r| {
            Ok((r.get(0)?, MangaId(r.get(1)?)))
        })?)
}

impl Library {
    /// Keep a page, counted from zero. Keeping it again without a note does
    /// not clear one another window has written. Use `set_mark_note` for that.
    pub fn add_page_mark(
        &self,
        chapter: ChapterId,
        page: u32,
        kind: MarkKind,
        note: &str,
    ) -> Result<MarkId> {
        let note = clip(note, 10_000).unwrap_or_default();
        let (id, manga) = self.write(|tx| {
            let id = tx
                .prepare_cached(
                    "INSERT INTO page_mark(chapter,page,kind,note) VALUES(?,?,?,?)
                     ON CONFLICT(chapter,page,kind) DO UPDATE
                     SET note=coalesce(nullif(excluded.note,''),page_mark.note) RETURNING id",
                )?
                .query_row(params![chapter.0, page, kind.code(), note], |r| {
                    r.get(0).map(MarkId)
                })?;
            let (key, manga) = identity(tx, PageId::new(chapter, page), kind)?;
            row::unbury(tx, "mark", &key)?;
            Ok((id, manga))
        })?;
        self.emit(Event::Chapters(manga, vec![chapter]));
        Ok(id)
    }
    pub fn set_mark_note(&self, mark: MarkKey, note: &str) -> Result<()> {
        let note = clip(note, 10_000).unwrap_or_default();
        let manga = self.write(|tx| {
            Ok(tx.prepare_cached(
                "UPDATE page_mark SET note=?5 WHERE id=?1 AND chapter=?2 AND page=?3 AND kind=?4
                 RETURNING (SELECT manga FROM chapter WHERE id=?2)",
            )?.query_row(
                params![mark.id.0, mark.page.chapter.0, mark.page.index, mark.kind.code(), note],
                |r| r.get(0).map(MangaId),
            )?)
        })?;
        self.emit(Event::Chapters(manga, vec![mark.page.chapter]));
        Ok(())
    }

    /// Remove the selection in one transaction. If a mark no longer exists, the
    /// rest stay in place too, rather than losing part of the selection and its undo.
    pub fn remove_page_marks(
        &self,
        marks: impl IntoIterator<Item = MarkKey>,
    ) -> Result<Vec<RemovedMark>> {
        let marks = marks.into_iter();
        let mut removed = Vec::with_capacity(marks.size_hint().0);
        let mut touched = Vec::with_capacity(removed.capacity());
        self.write(|tx| {
            let mut delete = tx.prepare_cached(
                "DELETE FROM page_mark WHERE id=? AND chapter=? AND page=? AND kind=? RETURNING note,created",
            )?;
            for MarkKey { id, page, kind } in marks {
                removed.push(delete.query_row(params![id.0, page.chapter.0, page.index, kind.code()], |r| {
                    Ok(RemovedMark { page, kind, note: r.get(0)?, created: Timestamp(r.get(1)?) })
                })?);
                let (key, manga) = identity(tx, page, kind)?;
                bury(tx, "mark", &key)?;
                touched.push((manga, page.chapter));
            }
            Ok(())
        })?;
        self.marks_changed(touched);
        Ok(removed)
    }

    /// Undo must not replace a mark made since the deletion.
    pub fn restore_page_marks(&self, marks: &[RemovedMark]) -> Result<()> {
        let mut touched = Vec::with_capacity(marks.len());
        self.write(|tx| {
            let mut restore = tx.prepare_cached(
                "INSERT INTO page_mark(chapter,page,kind,note,created) VALUES(?,?,?,?,?)
                 ON CONFLICT(chapter,page,kind) DO NOTHING",
            )?;
            for mark in marks {
                let page = mark.page;
                if restore.execute(params![
                    page.chapter.0,
                    page.index,
                    mark.kind.code(),
                    mark.note,
                    mark.created.0
                ])? > 0
                {
                    let (key, manga) = identity(tx, page, mark.kind)?;
                    row::unbury(tx, "mark", &key)?;
                    touched.push((manga, page.chapter));
                }
            }
            Ok(())
        })?;
        self.marks_changed(touched);
        Ok(())
    }

    fn marks_changed(&self, mut touched: Vec<(MangaId, ChapterId)>) {
        touched.sort_unstable();
        touched.dedup();
        for group in touched.chunk_by(|a, b| a.0 == b.0) {
            self.emit(Event::Chapters(
                group[0].0,
                group.iter().map(|t| t.1).collect(),
            ));
        }
    }

    /// Marks of one title in reading order, or of all of them with the newest first.
    pub fn page_marks(
        &self,
        manga: Option<MangaId>,
        kind: Option<MarkKind>,
    ) -> Result<Vec<PageMark>> {
        let kind = kind.map(MarkKind::code);
        self.read(|db| match manga {
            Some(id) => row::collect(
                db,
                &format!("{MARK} WHERE c.manga=?1 AND (?2 IS NULL OR p.kind=?2) ORDER BY c.position DESC,p.page,p.kind"),
                params![id.0, kind],
                mark,
            ),
            None => row::collect(
                db,
                &format!("{MARK} WHERE ?1 IS NULL OR p.kind=?1 ORDER BY p.created DESC,p.id DESC"),
                params![kind],
                mark,
            ),
        })
    }
    pub fn chapter_marks(&self, chapter: ChapterId) -> Result<Vec<PageMark>> {
        self.read(|db| {
            row::collect(
                db,
                &format!("{MARK} WHERE p.chapter=? ORDER BY p.page,p.kind"),
                [chapter.0],
                mark,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    #[test]
    fn stale_actions_cannot_edit_or_remove_a_different_page() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let chapter = t.lib.chapters(id).unwrap()[0].id;
        let bookmark = |page, note: &str| {
            t.lib
                .add_page_mark(chapter, page, MarkKind::Bookmark, note)
                .unwrap()
        };
        bookmark(1, "first");
        bookmark(2, "second");
        let before = t.lib.chapter_marks(chapter).unwrap();
        let first = MarkKey::from(&before[0]);
        let second = MarkKey::from(&before[1]);
        t.lib.remove_page_marks([second]).unwrap();
        bookmark(3, "third");
        assert!(t.lib.set_mark_note(second, "late").is_err());
        assert!(t.lib.remove_page_marks([first, second]).is_err());
        let now = t.lib.chapter_marks(chapter).unwrap();
        assert_eq!(
            now.iter()
                .map(|m| (m.page, m.note.as_str()))
                .collect::<Vec<_>>(),
            [(1, "first"), (3, "third")]
        );
    }

    #[test]
    fn undo_uses_the_deleted_note_and_never_overwrites_a_newer_mark() {
        let t = Fixture::new();
        let id = t.title(&["1"]);
        let chapter = t.lib.chapters(id).unwrap()[0].id;
        let kind = MarkKind::Bookmark;
        t.lib.add_page_mark(chapter, 1, kind, "old").unwrap();
        t.lib.add_page_mark(chapter, 2, kind, "second").unwrap();
        let before = t.lib.chapter_marks(chapter).unwrap();
        t.lib
            .set_mark_note(MarkKey::from(&before[0]), "edited")
            .unwrap();
        let removed = t
            .lib
            .remove_page_marks(before.iter().map(MarkKey::from))
            .unwrap();
        t.lib.add_page_mark(chapter, 2, kind, "new").unwrap();
        t.lib.restore_page_marks(&removed).unwrap();
        let now = t.lib.chapter_marks(chapter).unwrap();
        assert_eq!(now[0].note, "edited");
        assert_eq!(now[0].created, before[0].created);
        assert_eq!(now[1].note, "new");
    }

    #[test]
    fn keeping_and_dropping_pages() {
        let t = Fixture::new();
        let (a, b) = (
            t.title_at("/a", "A", &["2", "1"]),
            t.title_at("/b", "B", &["1"]),
        );
        let c = t.lib.chapters(a).unwrap();
        let one = t
            .lib
            .add_page_mark(c[0].id, 4, MarkKind::Favourite, "wow")
            .unwrap();
        assert_eq!(
            t.lib
                .add_page_mark(c[0].id, 4, MarkKind::Favourite, "look")
                .unwrap(),
            one
        );
        t.lib
            .add_page_mark(c[0].id, 4, MarkKind::Bookmark, "")
            .unwrap();
        t.lib
            .add_page_mark(c[1].id, 9, MarkKind::Bookmark, "")
            .unwrap();
        let other = t.lib.chapters(b).unwrap()[0].id;
        t.lib
            .add_page_mark(other, 0, MarkKind::Bookmark, "")
            .unwrap();
        let list = t.lib.page_marks(Some(a), None).unwrap();
        assert_eq!(
            list.iter().map(|m| (m.page, m.kind)).collect::<Vec<_>>(),
            [
                (9, MarkKind::Bookmark),
                (4, MarkKind::Bookmark),
                (4, MarkKind::Favourite)
            ]
        );
        assert_eq!(
            (list[2].note.as_str(), list[2].manga_title.as_str()),
            ("look", "A")
        );
        assert_eq!(
            t.lib
                .page_marks(None, Some(MarkKind::Bookmark))
                .unwrap()
                .len(),
            3
        );
        let key = MarkKey::from(&list[2]);
        t.lib.set_mark_note(key, "again").unwrap();
        t.lib
            .add_page_mark(c[0].id, 4, MarkKind::Favourite, "")
            .unwrap();
        assert_eq!(t.lib.chapter_marks(c[0].id).unwrap()[1].note, "again");
        t.lib.set_mark_note(key, "").unwrap();
        assert_eq!(t.lib.chapter_marks(c[0].id).unwrap()[1].note, "");
        t.lib.remove_page_marks([key]).unwrap();
        assert_eq!(t.lib.chapter_marks(c[0].id).unwrap().len(), 1);
        assert!(
            t.lib
                .add_page_mark(ChapterId(999), 0, MarkKind::Bookmark, "")
                .is_err()
        );
    }
}
