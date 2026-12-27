//! Opening a chapter: what the reader needs to know before the first page.
use crate::{
    App,
    reading::{Craft, Engine, PageBytes},
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{
    Chapter, ChapterId, ContentKind, Ctl, Manga, MangaId, PageId, PageMark, Picture,
    PreferenceScope, Preferences, Result,
};
use sumiya_downloads::Lease;
use sumiya_reader::{Book, Bytes, Shelf, TocEntry, layout::PageShape};

pub struct OpenChapter {
    pub chapter: Chapter,
    pub manga: Manga,
    pub pages: u32,
    /// One for each page; sizes are missing where nobody has looked yet.
    pub shapes: Vec<PageShape>,
    pub toc: Vec<TocEntry>,
    pub next: Option<Chapter>,
    pub previous: Option<Chapter>,
    pub marks: Vec<PageMark>,
    pub preferences: Preferences,
    /// Where the preferences were saved; nothing when they are only a suggestion.
    pub preferences_from: Option<PreferenceScope>,
    /// Keeps the pages from being trimmed while the chapter is open.
    pub lease: Option<Lease>,
}

/// Where the pages of a chapter live.
#[derive(Clone, Debug)]
enum Home {
    Book(PathBuf),
    Downloads,
}

#[derive(Default)]
struct Homes {
    entries: HashMap<ChapterId, Home>,
    revision: u64,
}

/// Serves pages from books on disk and from everything else through the downloads.
pub(crate) struct Pages {
    pub shelf: Shelf,
    homes: Mutex<Homes>,
}
impl Pages {
    pub fn new(shelf: Shelf) -> Self {
        Self {
            shelf,
            homes: Mutex::default(),
        }
    }
    fn homes(&self) -> MutexGuard<'_, Homes> {
        self.homes.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub(crate) fn forget_homes(&self) {
        let mut homes = self.homes();
        homes.revision += 1;
        homes.entries.clear();
    }
    fn learn(&self, id: ChapterId, home: &Home, revision: u64) {
        let mut homes = self.homes();
        // A query started before a move must not put the old path back.
        if revision != homes.revision {
            return;
        }
        if homes.entries.len() > 512 {
            homes.entries.clear();
        }
        homes.entries.insert(id, home.clone());
    }
}

fn home_of(manga: &Manga, chapter: &Chapter) -> Home {
    if manga.source.is_local() {
        Home::Book(PathBuf::from(&chapter.url))
    } else {
        Home::Downloads
    }
}

fn neighbours(
    library: &sumiya_library::Library,
    id: ChapterId,
) -> Result<(Option<Chapter>, Option<Chapter>)> {
    let other = |id: Option<ChapterId>| id.map(|id| library.chapter(id)).transpose();
    Ok((
        other(library.previous_chapter(id)?)?,
        other(library.next_chapter(id)?)?,
    ))
}

impl App {
    async fn home(&self, id: ChapterId, ctl: &Ctl) -> Result<Home> {
        let revision = {
            let homes = self.0.pages.homes();
            if let Some(home) = homes.entries.get(&id) {
                return Ok(home.clone());
            }
            homes.revision
        };
        let home = self
            .query_with(ctl, move |library| {
                let chapter = library.chapter(id)?;
                Ok(home_of(&library.manga(chapter.manga)?, &chapter))
            })
            .await?;
        self.0.pages.learn(id, &home, revision);
        Ok(home)
    }
    async fn book(&self, path: PathBuf, ctl: &Ctl) -> Result<Arc<Book>> {
        let (app, inner) = (self.clone(), ctl.clone());
        self.exec()
            .disk(ctl, move || app.0.pages.shelf.open(&path, &inner))
            .await
    }

    /// Everything about a chapter except its pages.
    pub async fn open_chapter(&self, id: ChapterId, ctl: &Ctl) -> Result<OpenChapter> {
        let revision = self.0.pages.homes().revision;
        let (chapter, manga, (previous, next), marks) = self
            .query_with(ctl, move |library| {
                let chapter = library.chapter(id)?;
                let manga = library.manga(chapter.manga)?;
                Ok((
                    chapter,
                    manga,
                    neighbours(library, id)?,
                    library.chapter_marks(id)?,
                ))
            })
            .await?;
        let home = home_of(&manga, &chapter);
        self.0.pages.learn(id, &home, revision);
        let (pages, shapes, toc, lease, info) = match home {
            Home::Book(path) => {
                let book = self.book(path, ctl).await?;
                (
                    book.len(),
                    book.shapes(),
                    book.toc().to_vec(),
                    None,
                    book.info().cloned(),
                )
            }
            Home::Downloads => {
                let lease = self.downloads().open(id);
                let pages = self.downloads().length(id, ctl).await?;
                (
                    pages,
                    vec![PageShape::default(); pages as usize],
                    Vec::new(),
                    Some(lease),
                    None,
                )
            }
        };
        let kind = match manga.kind {
            ContentKind::Unknown => {
                let sizes: Vec<_> = shapes.iter().filter_map(|s| s.size).collect();
                sumiya_reader::layout::guess_kind_with(&sizes, info.as_ref())
            }
            known => known,
        };
        let scopes = scopes(&manga, id);
        let app = self.clone();
        let (preferences, preferences_from) = self
            .exec()
            .disk(ctl, move || app.database().preferences(&scopes))
            .await?;
        let preferences = if preferences_from.is_some() {
            preferences
        } else {
            let mut suggested = self.reading_preset(kind).await?;
            if let Some(rtl) = info.as_ref().and_then(|i| i.right_to_left()) {
                suggested.rtl = rtl;
            }
            suggested
        };
        Ok(OpenChapter {
            chapter,
            manga,
            pages,
            shapes,
            toc,
            next,
            previous,
            marks,
            preferences,
            preferences_from,
            lease,
        })
    }

    /// Look at the head of every page that is already on the disk. Layouts that join or
    /// pair pages need all the sizes; opening the chapter does not wait for them.
    pub async fn measure_chapter(
        &self,
        id: ChapterId,
        pages: u32,
        ctl: &Ctl,
    ) -> Result<Vec<PageShape>> {
        match self.home(id, ctl).await? {
            Home::Book(path) => {
                let book = self.book(path, ctl).await?;
                let inner = ctl.clone();
                self.exec()
                    .disk(ctl, move || {
                        book.measure(&inner)?;
                        Ok(book.shapes())
                    })
                    .await
            }
            Home::Downloads => {
                if let Some(shapes) = self.downloads().measure_saved(id, pages, ctl).await? {
                    return Ok(shapes);
                }
                let folder = self.paths().chapter(id);
                let inner = ctl.clone();
                self.exec()
                    .disk(ctl, move || {
                        use std::io::Read;
                        let mut shapes = vec![PageShape::default(); pages as usize];
                        let mut head = Vec::with_capacity(16 << 10);
                        for (i, shape) in shapes.iter_mut().enumerate() {
                            inner.check()?;
                            let Ok(mut file) = std::fs::File::open(folder.join(format!("{i}.img")))
                            else {
                                continue;
                            };
                            // Extend the same prefix for a JPEG with a large embedded thumbnail.
                            head.clear();
                            for end in [16 << 10, 512 << 10] {
                                let take = end - head.len();
                                let Ok(n) = file.by_ref().take(take as u64).read_to_end(&mut head)
                                else {
                                    break;
                                };
                                if let Ok(found) = sumiya_reader::probe(&head) {
                                    shape.size = Some(found.size());
                                    break;
                                }
                                if n < take {
                                    break;
                                }
                            }
                        }
                        Ok(shapes)
                    })
                    .await
            }
        }
    }

    /// The engine that makes the pages of the reader. `finish` turns a picture into
    /// whatever the screen draws.
    pub fn page_engine<T: Clone + Send + Sync + 'static>(
        &self,
        resample: impl Fn(&Picture, u32, u32, std::ops::Range<u32>) -> Result<Picture>
        + Send
        + Sync
        + 'static,
        finish: impl Fn(&Picture) -> Result<T> + Send + Sync + 'static,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Engine<T> {
        self.warm_enhancement();
        let craft = Craft {
            decode: Box::new(crate::decode_picture),
            trim: Box::new(sumiya_reader::trimmed),
            resample: Box::new(resample),
            finish: Box::new(finish),
        };
        Engine::new(
            self.exec().clone(),
            Arc::new(self.clone()),
            self.enhancer(),
            craft,
            self.budgets().ram,
            wake,
        )
    }

    /// Page marks of a chapter, after one was added or removed.
    pub async fn chapter_marks(&self, id: ChapterId) -> Result<Vec<PageMark>> {
        self.query(move |library| library.chapter_marks(id)).await
    }
    /// The chapters before and after this one, in reading order.
    pub async fn chapter_neighbours(
        &self,
        id: ChapterId,
    ) -> Result<(Option<Chapter>, Option<Chapter>)> {
        self.query(move |library| neighbours(library, id)).await
    }
    /// The whole chapter list of a title, for the overview inside the reader.
    pub async fn chapter_list(&self, id: MangaId) -> Result<Vec<Chapter>> {
        self.query(move |library| library.chapters(id)).await
    }
}

/// From the most general to the most specific.
pub(crate) fn scopes(manga: &Manga, chapter: ChapterId) -> Vec<PreferenceScope> {
    let mut scopes = vec![PreferenceScope::Global];
    if !manga.source.is_local() {
        scopes.push(PreferenceScope::Source(manga.source));
    }
    scopes.push(PreferenceScope::Manga(manga.id));
    scopes.push(PreferenceScope::Chapter(chapter));
    scopes
}

#[async_trait]
impl PageBytes for App {
    async fn bytes(&self, page: PageId, ctl: &Ctl) -> Result<Bytes> {
        match self.home(page.chapter, ctl).await? {
            Home::Book(path) => {
                let book = self.book(path, ctl).await?;
                let inner = ctl.clone();
                self.exec()
                    .disk(ctl, move || book.page(page.index, &inner))
                    .await
            }
            Home::Downloads => {
                let data = self.downloads().page(page.chapter, page.index, ctl).await?;
                self.exec().disk(ctl, move || data.read()).await
            }
        }
    }
}
