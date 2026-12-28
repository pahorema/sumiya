//! What happens without being asked: new chapters, chapters kept ahead of the reader.
use crate::{Downloads, Pick, Place, fetch::settled, queue};
use sumiya_core::{ChapterId, MangaId, ReadingState, Result};
use sumiya_database::{Connection, OptionalExtension, rusqlite};

/// Titles the reader is in the middle of: said so, or in the library with something
/// read and nothing said.
const READING: &str = "SELECT m.id FROM manga m JOIN manga_stat s ON s.manga=m.id
    WHERE m.source!=0 AND (m.state=?1 OR (m.state=?2 AND m.favorite AND s.visited IS NOT NULL))";

fn being_read(db: &Connection, manga: MangaId) -> Result<bool> {
    Ok(db
        .prepare_cached(&format!("{READING} AND m.id=?3"))?
        .query_row(
            rusqlite::params![
                ReadingState::Reading.code(),
                ReadingState::Unset.code(),
                manga.0
            ],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

impl Downloads {
    /// Titles eligible for automatic downloads when the settings change.
    pub async fn reading_titles(&self) -> Result<Vec<MangaId>> {
        self.disk(&settled(), |i| {
            i.db.read(|db| {
                Ok(db
                    .prepare_cached(READING)?
                    .query_map(
                        [ReadingState::Reading.code(), ReadingState::Unset.code()],
                        |r| Ok(MangaId(r.get(0)?)),
                    )?
                    .collect::<rusqlite::Result<_>>()?)
            })
        })
        .await
    }

    /// Called after an update found `chapters` new for a title. Queues them when the
    /// reader wants that, and fills the stock of chapters kept ahead.
    pub async fn after_update(&self, manga: MangaId, chapters: Vec<ChapterId>) -> Result<usize> {
        let settings = (self.0.settings)();
        let mut added = 0;
        if settings.downloads.new_chapters && !chapters.is_empty() {
            let wanted = self
                .disk(&settled(), move |i| {
                    i.db.read(|db| {
                        if !being_read(db, manga)? {
                            return Ok(Vec::new());
                        }
                        // Not those of groups the reader left out, nor chapters
                        // already read from another group.
                        let next = queue::next_unread(db, manga, u32::MAX, false)?;
                        Ok(next.into_iter().filter(|c| chapters.contains(c)).collect())
                    })
                })
                .await?;
            added += self.add_quietly(wanted).await?;
        }
        Ok(added + self.keep_ahead(manga).await?)
    }

    /// Titles whose chapters were marked read together. Expiry scans the whole
    /// library, so do it once for the batch, not once for every title.
    pub async fn after_finish(&self, titles: &[MangaId]) -> Result<usize> {
        if titles.is_empty() {
            return Ok(0);
        }
        let mut added = 0;
        let mut failure = None;
        if (self.0.settings)().downloads.keep_ahead > 0 {
            for &manga in titles {
                match self.keep_ahead(manga).await {
                    Ok(n) => added += n,
                    // A problem on one title must not strand the others.
                    Err(e) => {
                        failure.get_or_insert(e);
                    }
                }
            }
        }
        if let Some(days) = (self.0.settings)().downloads.remove_read_days {
            self.expire(days).await?;
        }
        failure.map_or(Ok(added), Err)
    }

    /// Make sure the next few unread chapters of a title are saved or on their way.
    pub async fn keep_ahead(&self, manga: MangaId) -> Result<usize> {
        let count = u32::from((self.0.settings)().downloads.keep_ahead);
        if count == 0 {
            return Ok(0);
        }
        let wanted = self
            .disk(&settled(), move |i| {
                i.db.read(|db| {
                    if being_read(db, manga)? {
                        queue::next_unread(db, manga, count, true)
                    } else {
                        Ok(Vec::new())
                    }
                })
            })
            .await?;
        self.add_quietly(wanted).await
    }

    /// Never revives what the reader paused or gave up on.
    async fn add_quietly(&self, chapters: Vec<ChapterId>) -> Result<usize> {
        if chapters.is_empty() {
            return Ok(0);
        }
        let upscale = (self.0.settings)().upscaling.downloads;
        self.disk(&settled(), move |i| {
            let count =
                i.db.write(|tx| queue::insert(tx, &chapters, Place::Bottom, upscale, false))?;
            if count > 0 {
                i.exec.emit(sumiya_core::Event::Queue);
                i.wake.notify_one();
            }
            Ok(count)
        })
        .await
    }

    /// Shorthand for "download now".
    pub async fn now(&self, chapters: Vec<ChapterId>, upscale: bool) -> Result<usize> {
        self.enqueue(Pick::Chapters(chapters), Place::Top, upscale)
            .await
    }
}
