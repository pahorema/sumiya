//! Opening a chapter: what the reader needs to know before the first page.
use crate::{
    App,
    reading::{Craft, Engine, PageBytes},
};
use async_trait::async_trait;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};
use sumiya_core::{
    Chapter, ChapterId, ContentKind, Ctl, Manga, MangaId, PageId, PageMark, Picture,
    PreferenceScope, Preferences, Priority, Result,
};
use sumiya_downloads::Lease;
use sumiya_reader::{Book, Bytes, DecodeOptions, Shelf, TocEntry, layout::PageShape};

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
    pub kind: ContentKind,
    /// Keeps the pages from being trimmed while the chapter is open.
    pub lease: Option<Lease>,
}

/// Where the pages of a chapter live.
#[derive(Clone, Debug)]
enum Home {
    Book(PathBuf),
    Downloads,
}

/// Serves pages from books on disk and from everything else through the downloads.
pub(crate) struct Pages {
    pub shelf: Shelf,
    homes: Mutex<HashMap<ChapterId, Home>>,
}
impl Pages {
    pub fn new(shelf: Shelf) -> Self {
        Self {
            shelf,
            homes: Mutex::default(),
        }
    }
    fn known(&self, id: ChapterId) -> Option<Home> {
        self.homes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .cloned()
    }
    fn learn(&self, id: ChapterId, home: Home) {
        let mut homes = self.homes.lock().unwrap_or_else(PoisonError::into_inner);
        if homes.len() > 512 {
            homes.clear();
        }
        homes.insert(id, home);
    }
}

fn home_of(manga: &Manga, chapter: &Chapter) -> Home {
    if manga.source.is_local() {
        Home::Book(PathBuf::from(&chapter.url))
    } else {
        Home::Downloads
    }
}

impl App {
    async fn home(&self, id: ChapterId, ctl: &Ctl) -> Result<Home> {
        if let Some(home) = self.0.pages.known(id) {
            return Ok(home);
        }
        let home = self
            .query_with(ctl, move |library| {
                let chapter = library.chapter(id)?;
                Ok(home_of(&library.manga(chapter.manga)?, &chapter))
            })
            .await?;
        self.0.pages.learn(id, home.clone());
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
        let (chapter, manga, next, previous, marks) = self
            .query_with(ctl, move |library| {
                let chapter = library.chapter(id)?;
                let manga = library.manga(chapter.manga)?;
                let other = |id: Option<ChapterId>| id.map(|id| library.chapter(id)).transpose();
                Ok((
                    other(library.next_chapter(id)?)?,
                    other(library.previous_chapter(id)?)?,
                    library.chapter_marks(id)?,
                    chapter,
                    manga,
                ))
            })
            .await
            .map(|(next, previous, marks, chapter, manga)| {
                (chapter, manga, next, previous, marks)
            })?;
        let home = home_of(&manga, &chapter);
        self.0.pages.learn(id, home.clone());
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
            kind,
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
            decode: Box::new(|bytes: &[u8]| {
                sumiya_reader::decode(bytes, &DecodeOptions::default())
            }),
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

    pub async fn save_preferences(&self, scope: PreferenceScope, value: Preferences) -> Result<()> {
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                app.database().save_preferences(scope, &value)
            })
            .await
    }
    pub async fn forget_preferences(&self, scope: PreferenceScope) -> Result<()> {
        let app = self.clone();
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                app.database().forget_preferences(scope)
            })
            .await
    }
    /// Page marks of a chapter, after one was added or removed.
    pub async fn chapter_marks(&self, id: ChapterId) -> Result<Vec<PageMark>> {
        self.query(move |library| library.chapter_marks(id)).await
    }
    /// The whole chapter list of a title, for the overview inside the reader.
    pub async fn chapter_list(&self, id: MangaId) -> Result<Vec<Chapter>> {
        self.query(move |library| library.chapters(id)).await
    }
}

/// From the most general to the most specific.
pub fn scopes(manga: &Manga, chapter: ChapterId) -> Vec<PreferenceScope> {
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
