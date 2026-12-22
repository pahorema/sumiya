//! Bookmarked pages and favourite pages.
use crate::{
    Library,
    row::{self, bury, clip},
};
use sumiya_core::{ChapterId, Event, MangaId, MarkId, MarkKind, PageMark, Result, Timestamp};
use sumiya_database::{Connection, OptionalExtension, Row, params};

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
fn identity(db: &Connection, id: MarkId) -> Result<Option<(String, ChapterId, MangaId)>> {
    Ok(db
        .prepare_cached(
            "SELECT json_array(m.source,m.url,c.url,p.page,p.kind),c.id,m.id FROM page_mark p
             JOIN chapter c ON c.id=p.chapter JOIN manga m ON m.id=c.manga WHERE p.id=?",
        )?
        .query_row([id.0], |r| {
            Ok((r.get(0)?, ChapterId(r.get(1)?), MangaId(r.get(2)?)))
        })
        .optional()?)
}

impl Library {
    /// Keep a page, counted from zero. Keeping it again only changes its note.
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
                     ON CONFLICT(chapter,page,kind) DO UPDATE SET note=excluded.note RETURNING id",
                )?
                .query_row(params![chapter.0, page, kind.code(), note], |r| {
                    r.get(0).map(MarkId)
                })?;
            let (key, _, manga) = identity(tx, id)?.unwrap_or_default();
            row::unbury(tx, "mark", &key)?;
            Ok((id, manga))
        })?;
        self.emit(Event::Chapters(manga, vec![chapter]));
        Ok(id)
    }
    pub fn set_mark_note(&self, id: MarkId, note: &str) -> Result<()> {
        let note = clip(note, 10_000).unwrap_or_default();
        let place = self.write(|tx| {
            row::execute(
                tx,
                "UPDATE page_mark SET note=? WHERE id=?",
                &[&note, &id.0],
            )?;
            identity(tx, id)
        })?;
        if let Some((_, chapter, manga)) = place {
            self.emit(Event::Chapters(manga, vec![chapter]));
        }
        Ok(())
    }
    pub fn remove_page_mark(&self, id: MarkId) -> Result<()> {
        let place = self.write(|tx| {
            let place = identity(tx, id)?;
            if let Some((key, ..)) = &place {
                row::execute(tx, "DELETE FROM page_mark WHERE id=?", &[&id.0])?;
                bury(tx, "mark", key)?;
            }
            Ok(place)
        })?;
        if let Some((_, chapter, manga)) = place {
            self.emit(Event::Chapters(manga, vec![chapter]));
        }
        Ok(())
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
        t.lib.set_mark_note(one, "again").unwrap();
        assert_eq!(t.lib.chapter_marks(c[0].id).unwrap()[1].note, "again");
        t.lib.remove_page_mark(one).unwrap();
        assert_eq!(t.lib.chapter_marks(c[0].id).unwrap().len(), 1);
        assert!(
            t.lib
                .add_page_mark(ChapterId(999), 0, MarkKind::Bookmark, "")
                .is_err()
        );
    }
}
