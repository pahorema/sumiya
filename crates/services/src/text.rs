//! Text, translation, panels and dictionary for the interface: knows which chapter a page
//! belongs to, what language it is in, and when nobody is using the computer.
use crate::{
    App, decode_picture,
    reading::{Area, FindPanels, Lettered, PageBytes, PageWords, ReadText, TextRegion, gutters},
    scopes,
};
use async_trait::async_trait;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
pub use sumiya_ai::dictionary::{Match, Word};
use sumiya_ai::{Ai, Language, PageText, Part, Rect, Sheet};
use sumiya_core::{
    CancellationToken, ChapterId, Ctl, Error, ErrorKind, Event, PageId, Picture, Priority, Result,
};

/// How long nobody may have touched the computer before saved chapters are read.
const QUIET: Duration = Duration::from_secs(120);
/// How often to look whether there is something to do.
const PAUSE: Duration = Duration::from_secs(60);

/// A chapter whose pages are being read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub chapter: ChapterId,
    pub done: u32,
    pub total: u32,
}
/// A translated page, and how to show it.
#[derive(Clone, Debug, PartialEq)]
pub struct Translated {
    pub text: PageText,
    pub sheet: Sheet,
    pub from: Option<Language>,
    pub to: Language,
}
/// What matters about the chapter of a page.
#[derive(Clone, Debug, Default)]
struct About {
    language: Option<String>,
    rtl: bool,
    pages: u32,
}

/// Lives as long as the application; the service is made of it wherever it is needed.
pub struct TextState {
    ai: Ai,
    work: Mutex<Option<(Progress, CancellationToken)>>,
}
impl TextState {
    pub fn new(ai: Ai) -> Self {
        Self {
            ai,
            work: Mutex::default(),
        }
    }
    /// Parts were installed or removed.
    pub(crate) fn refresh(&self) {
        self.ai.refresh();
    }
}
/// Cheap to clone.
#[derive(Clone)]
pub struct TextService {
    app: App,
    state: Arc<TextState>,
}

impl App {
    /// Text recognition, translation, panels and dictionary.
    pub fn text(&self) -> TextService {
        TextService::new(self.clone(), self.0.text.clone())
    }
    pub fn has_panel_finder(&self) -> bool {
        self.0.text.ai.has(Part::Panels)
    }
}
impl TextService {
    pub fn new(app: App, state: Arc<TextState>) -> Self {
        Self { app, state }
    }
    pub fn ai(&self) -> &Ai {
        &self.state.ai
    }
    /// The networks for text and panels share the card with enhancement.
    fn networks(&self) -> &Ai {
        if let Some(gpu) = self.app.gpu() {
            gpu.touch();
        }
        self.ai()
    }
    /// Read saved chapters while nobody uses the computer, if the reader wants that.
    pub fn start(&self) {
        let service = self.clone();
        self.app.exec().service("text", move |stop| async move {
            service.keep_reading(stop).await
        });
    }

    async fn about(
        &self,
        chapter: ChapterId,
        original: Option<(u32, &Picture)>,
        ctl: &Ctl,
    ) -> Result<About> {
        let (chapter, manga) = self
            .app
            .query_with(ctl, move |library| {
                let chapter = library.chapter(chapter)?;
                let manga = library.manga(chapter.manga)?;
                Ok((chapter, manga))
            })
            .await?;
        let (db, gateway) = (self.app.database().clone(), self.app.gateway().clone());
        let original = original.map(|(index, picture)| (self.ai().clone(), index, picture.clone()));
        self.app
            .exec()
            .disk(ctl, move || {
                if let Some((ai, index, picture)) = original {
                    ai.restore_origin(PageId::new(chapter.id, index), || {
                        let m = sumiya_reader::margins(&picture);
                        if m.left == 0 && m.top == 0 {
                            return Ok(None);
                        }
                        let cropped = picture.crop(
                            m.left,
                            m.top,
                            picture.width() - m.left - m.right,
                            picture.height() - m.top - m.bottom,
                        )?;
                        Ok(Some((cropped, m.left, m.top)))
                    })?;
                }
                let (preferences, _) = db.preferences(&scopes(&manga, chapter.id))?;
                // The edition matters, not the language the work was written in.
                let source = || {
                    let all = gateway.sources().ok()?;
                    all.into_iter()
                        .find(|s| s.id == manga.source)
                        .map(|s| s.language)
                };
                Ok(About {
                    language: chapter.language.or_else(source).or(manga.language),
                    rtl: preferences.rtl,
                    pages: chapter.pages.unwrap_or(0),
                })
            })
            .await
    }
    async fn picture(&self, page: PageId, ctl: &Ctl) -> Result<Picture> {
        let bytes = self.app.bytes(page, ctl).await?;
        self.app
            .exec()
            .cpu(ctl, move || decode_picture(&bytes))
            .await
    }

    /// The text of a page in reading order. `picture` is the page as it came, without
    /// enhancement: positions are in its pixels.
    pub async fn page_text(&self, page: PageId, picture: &Picture, ctl: &Ctl) -> Result<PageText> {
        let about = self
            .about(page.chapter, Some((page.index, picture)), ctl)
            .await?;
        self.app
            .on_graphics(self.networks().text(
                page,
                picture,
                about.language.as_deref(),
                about.rtl,
                ctl,
            ))
            .await
    }
    /// The page in the language of the reader: its text, and what to draw over it.
    pub async fn page_translation(
        &self,
        page: PageId,
        picture: &Picture,
        ctl: &Ctl,
    ) -> Result<Translated> {
        let about = self
            .about(page.chapter, Some((page.index, picture)), ctl)
            .await?;
        let to = self.target();
        let (text, sheet) = self
            .app
            .on_graphics(self.networks().lettered(
                page,
                picture,
                about.language.as_deref(),
                about.rtl,
                to,
                ctl,
            ))
            .await?;
        Ok(Translated {
            from: text.language,
            text,
            sheet,
            to,
        })
    }
    /// Whether a network that translates is installed. Cheap enough for menus.
    pub fn can_translate(&self) -> bool {
        self.ai().has(Part::Translation) || self.ai().has(Part::MangaTranslation)
    }
    /// The text of a picture that belongs to no book.
    pub async fn file(&self, picture: &Picture, translate: bool, ctl: &Ctl) -> Result<PageText> {
        let (page, ai) = (PageId::new(ChapterId(0), 0), self.networks());
        if translate {
            self.app
                .on_graphics(ai.translated(page, picture, None, true, self.target(), ctl))
                .await
        } else {
            self.app
                .on_graphics(ai.text(page, picture, None, true, ctl))
                .await
        }
    }
    /// The language translations are written in.
    pub fn target(&self) -> Language {
        self.state.ai.target(sumiya_i18n::current().tag())
    }
    /// The words of a sentence, one after the other, each with what the dictionary says.
    pub async fn words(&self, sentence: String) -> Result<Vec<Match>> {
        let ctl = Ctl::new(Priority::Visible);
        self.ai().words(sentence, 60, &ctl).await
    }

    /// Something better than blank space at telling panels apart, when it is installed.
    pub fn panel_finder(&self) -> Option<Arc<dyn FindPanels>> {
        self.state
            .ai
            .has(Part::Panels)
            .then(|| Arc::new(self.clone()) as Arc<dyn FindPanels>)
    }
    pub fn text_reader(&self) -> Option<Arc<dyn ReadText>> {
        self.state
            .ai
            .has(Part::Text)
            .then(|| Arc::new(self.clone()) as Arc<dyn ReadText>)
    }

    /// The chapter being read, if any.
    pub fn progress(&self) -> Option<Progress> {
        self.work().as_ref().map(|(progress, _)| *progress)
    }
    pub fn stop(&self) {
        if let Some((_, cancel)) = &*self.work() {
            cancel.cancel();
        }
    }
    fn work(&self) -> std::sync::MutexGuard<'_, Option<(Progress, CancellationToken)>> {
        self.state
            .work
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    /// Read every page of a chapter, the one on screen and those after it first.
    /// Announces [`Event::Task`] as it goes; [`Self::progress`] says how far it is.
    pub async fn read_chapter(&self, chapter: ChapterId, from: u32) -> Result<()> {
        self.chapter(
            chapter,
            from,
            &self.app.exec().stopping().child_token(),
            false,
        )
        .await
    }
    async fn chapter(
        &self,
        chapter: ChapterId,
        from: u32,
        cancel: &CancellationToken,
        idle_only: bool,
    ) -> Result<()> {
        {
            let mut work = self.work();
            if work.is_some() {
                return Err(Error::new(ErrorKind::Busy, "another chapter is being read"));
            }
            *work = Some((
                Progress {
                    chapter,
                    done: 0,
                    total: 0,
                },
                cancel.clone(),
            ));
        }
        let _ticket = Ticket(self);
        let ctl = Ctl::new(Priority::Background).cancel_with(cancel.clone());
        let about = self.about(chapter, None, &ctl).await?;
        let done = self.state.ai.done(chapter, &ctl).await?;
        let start = from.min(about.pages);
        let left: Vec<u32> = (start..about.pages)
            .chain(0..start)
            .filter(|p| !done.contains(p))
            .collect();
        let already = about.pages - left.len() as u32;
        for (i, index) in left.iter().enumerate() {
            if idle_only && !self.quiet().await {
                return Err(Error::cancelled());
            }
            self.say(chapter, already + i as u32, about.pages);
            let page = PageId::new(chapter, *index);
            let picture = self.picture(page, &ctl).await?;
            self.app
                .on_graphics(self.networks().text(
                    page,
                    &picture,
                    about.language.as_deref(),
                    about.rtl,
                    &ctl,
                ))
                .await?;
        }
        self.say(chapter, about.pages, about.pages);
        Ok(())
    }
    fn say(&self, chapter: ChapterId, done: u32, total: u32) {
        if let Some((progress, _)) = &mut *self.work() {
            *progress = Progress {
                chapter,
                done,
                total,
            };
        }
        self.app.exec().emit(Event::Task);
    }

    async fn quiet(&self) -> bool {
        self.app.settings().ai.index_saved
            && !self.app.graphics_paused()
            && self.app.can_run_networks()
            && self.state.ai.has(Part::Text)
            && !self.app.is_saving()
            && self.app.is_idle(QUIET).await
    }

    async fn keep_reading(&self, stop: CancellationToken) {
        // A page that cannot be read today would be tried again and again.
        let mut failed: HashSet<ChapterId> = HashSet::new();
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(PAUSE) => {}
            }
            while !stop.is_cancelled() && self.quiet().await {
                let ctl = Ctl::new(Priority::Background).cancel_with(stop.clone());
                let next = match self.state.ai.unread(failed.len() + 1, &ctl).await {
                    Ok(list) => list.into_iter().find(|c| !failed.contains(c)),
                    Err(e) => {
                        tracing::warn!("looking for chapters to read: {e:#}");
                        None
                    }
                };
                let Some(chapter) = next else { break };
                match self.chapter(chapter, 0, &stop.child_token(), true).await {
                    Ok(()) => {}
                    Err(e) if e.is_cancelled() || e.kind() == ErrorKind::Busy => break,
                    Err(e) => {
                        tracing::warn!(%chapter, "reading a saved chapter: {e:#}");
                        failed.insert(chapter);
                    }
                }
            }
        }
    }
}
/// Leaves the place free however the work ends.
struct Ticket<'a>(&'a TextService);
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        *self.0.work() = None;
        self.0.app.exec().emit(Event::Task);
    }
}

fn part(r: &Rect, width: u32, height: u32) -> Area {
    let (w, h) = (width as f32, height as f32);
    Area {
        x: r.x / w,
        y: r.y / h,
        w: r.w / w,
        h: r.h / h,
    }
}
#[async_trait]
impl ReadText for TextService {
    async fn read(
        &self,
        page: PageId,
        picture: &Picture,
        translate: bool,
        crop: bool,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<PageWords> {
        let about = self
            .about(page.chapter, Some((page.index, picture)), ctl)
            .await?;
        let language = about.language.as_deref();
        let ai = self.networks();
        let (text, mut sheet) = if translate {
            let (text, sheet) = self
                .app
                .on_graphics(ai.lettered(page, picture, language, rtl, self.target(), ctl))
                .await?;
            (text, Some(sheet))
        } else {
            (
                self.app
                    .on_graphics(ai.text(page, picture, language, rtl, ctl))
                    .await?,
                None,
            )
        };
        // Corrections and recognition always use the full page. Only the overlay
        // belongs to the cropped picture, including the baselines of its letters.
        let margins = if crop {
            let picture = picture.clone();
            self.app
                .exec()
                .cpu(ctl, move || Ok(sumiya_reader::margins(&picture)))
                .await?
        } else {
            sumiya_reader::Margins::default()
        };
        let (w, h) = (
            text.width - margins.left - margins.right,
            text.height - margins.top - margins.bottom,
        );
        let (x, y) = (margins.left as f32, margins.top as f32);
        let area = |r: Rect| part(&r.moved(-x, -y), w, h);
        if let Some(sheet) = &mut sheet {
            for lettering in &mut sheet.letterings {
                for line in &mut lettering.lines {
                    line.x -= x;
                    line.y -= y;
                }
            }
        }
        Ok(PageWords {
            japanese: text.language == Some(Language::Japanese) && self.ai().has(Part::Dictionary),
            sheet: sheet.map(|sheet| Lettered {
                size: (w, h),
                patches: sheet
                    .patches
                    .into_iter()
                    .map(|x| (area(x.area), x.picture))
                    .collect(),
                letterings: sheet.letterings,
            }),
            regions: text
                .regions
                .into_iter()
                .map(|r| TextRegion {
                    id: r.id,
                    area: area(r.area),
                    text: r.text,
                    translation: r.translation.filter(|_| translate),
                })
                .collect(),
        })
    }
}
#[async_trait]
impl FindPanels for TextService {
    async fn panels(&self, page: PageId, picture: &Picture, ctl: &Ctl) -> Result<Vec<Area>> {
        // The order is decided later, by whoever knows how the book is read.
        match self
            .app
            .on_graphics(self.networks().layout(page, picture, true, ctl))
            .await
        {
            Ok(layout) => Ok(layout
                .panels
                .iter()
                .map(|r| part(r, picture.width(), picture.height()))
                .collect()),
            Err(e) if e.is_cancelled() || e.kind() == ErrorKind::Busy => Err(e),
            Err(e) => {
                tracing::warn!("panels: {e:#}");
                let picture = picture.clone();
                self.app
                    .exec()
                    .cpu(ctl, move || Ok(gutters(&picture)))
                    .await
            }
        }
    }
}
