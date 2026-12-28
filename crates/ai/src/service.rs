//! The one door to everything this crate does.
use crate::{
    clean::{Filler, Ground, Patch, ground, painted},
    dictionary::{Dictionary, Lookup, Match},
    fonts::Fonts,
    language::Language,
    panels::{Layout, Panels},
    raster::Rgb,
    read::{PageText, Reader, Region},
    store::{Store, TRANSLATION_EDITED, page_key},
    translate::Translator,
    typeset::{Lettering, Room, letter},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU8, Ordering},
    },
};
use sumiya_core::{
    ChapterId, ContentHash, Ctl, Error, ErrorKind, PageId, Paths, Picture, Result, Settings,
};
use sumiya_database::Database;
use sumiya_diagnostics::Metric;
use sumiya_exec::{Exec, Flights};
use sumiya_inference::Engine;
use tokio::sync::OnceCell;

/// Parts of the component catalogue this crate uses. All files of a part are in a
/// folder of their own below the place of the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Text,
    Translation,
    /// A second network, better at Japanese comics.
    MangaTranslation,
    Panels,
    Cleaning,
    Dictionary,
}
impl Part {
    pub const ALL: [Self; 6] = [
        Self::Text,
        Self::Translation,
        Self::MangaTranslation,
        Self::Panels,
        Self::Cleaning,
        Self::Dictionary,
    ];
    /// Its name in the catalogue.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Translation => "translation",
            Self::MangaTranslation => "translation-manga",
            Self::Panels => "panels",
            Self::Cleaning => "cleaning",
            Self::Dictionary => "dictionary-ja",
        }
    }
    const fn folder(self) -> &'static str {
        match self {
            Self::Text => "models-ai/text",
            Self::Translation => "models-ai/translation",
            Self::MangaTranslation => "models-ai/translation-manga",
            Self::Panels => "models-ai/panels",
            Self::Cleaning => "models-ai/cleaning",
            Self::Dictionary => "models-ai/dictionary",
        }
    }
}
/// What can be installed, in the form `sumiya_components` wants. Hand it to
/// `Catalogue::extend`.
pub fn components() -> Result<Vec<sumiya_components::Part>> {
    let mut parts: Vec<sumiya_components::Part> =
        serde_json::from_str(include_str!("../components.json"))?;
    if cfg!(target_os = "android") {
        for part in &mut parts {
            if matches!(part.id.as_str(), "translation" | "translation-manga") {
                part.depends.push(vec![Part::Text.id().into()]);
            }
        }
    }
    Ok(parts)
}

/// Finds an installed part, as `Components::location` does.
pub type Locate = Arc<dyn Fn(&str) -> Option<PathBuf> + Send + Sync>;
/// The settings as they are now.
pub type Current = Arc<dyn Fn() -> Arc<Settings> + Send + Sync>;

/// A page ready to be shown in another language, in pixels of the original picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// The page without the text that is replaced.
    pub patches: Vec<Patch>,
    /// What to write, one for each region with a translation.
    pub letterings: Vec<Lettering>,
}

/// Something made from an installed part, made again when the part moves.
struct Slot<T, K = PathBuf>(Mutex<Option<(K, Arc<T>)>>);
impl<T, K> Default for Slot<T, K> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}
impl<T, K: Clone + Eq> Slot<T, K> {
    fn get(&self, place: K, make: impl FnOnce(K) -> T) -> Arc<T> {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((known, made)) = &*slot
            && *known == place
        {
            return made.clone();
        }
        let made = Arc::new(make(place.clone()));
        *slot = Some((place, made.clone()));
        made
    }
    fn clear(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

struct Shared {
    exec: Exec,
    /// The dictionary is usable even before the graphics card is known.
    engine: std::sync::OnceLock<Engine>,
    settings: Current,
    locate: Locate,
    /// What menus can offer, refreshed by the disk worker when parts change.
    available: AtomicU8,
    store: Store,
    work: PathBuf,
    fonts: Fonts,
    reader: Slot<Reader>,
    panels: Slot<Panels>,
    filler: Slot<Filler>,
    translator: Slot<Translator, [Option<PathBuf>; 2]>,
    dictionary: Slot<OnceCell<Dictionary>>,
    reading: Flights<(PageId, ContentHash), PageText>,
    looking: Flights<(PageId, String), Layout>,
    translating: Flights<(PageId, String), Arc<Vec<String>>>,
}
/// The detectors, reader and lettering share one conversion. A cache hit needs none.
struct Source {
    picture: Picture,
    rgb: OnceCell<Arc<Rgb>>,
}
impl Source {
    fn new(picture: &Picture) -> Arc<Self> {
        Arc::new(Self {
            picture: picture.clone(),
            rgb: OnceCell::new(),
        })
    }
    async fn rgb(&self, exec: &Exec, ctl: &Ctl) -> Result<&Arc<Rgb>> {
        self.rgb
            .get_or_try_init(|| {
                let picture = self.picture.clone();
                exec.cpu(ctl, move || Ok(Arc::new(Rgb::of(&picture))))
            })
            .await
    }
}
/// Cheap to clone.
#[derive(Clone)]
pub struct Ai(Arc<Shared>);

fn missing(part: Part) -> Error {
    let key = match part {
        Part::Text => "error-text-component",
        Part::Translation | Part::MangaTranslation => "error-translation-component",
        Part::Panels => "error-panels-component",
        Part::Cleaning => "error-component",
        Part::Dictionary => "error-dictionary-component",
    };
    Error::new(
        ErrorKind::Component,
        format!("{} is not installed", part.id()),
    )
    .key(key)
}

fn available(engine: Option<&Engine>, locate: &Locate) -> u8 {
    let ready = engine.filter(|engine| engine.available().is_ok());
    let mut mask = 0;
    for part in Part::ALL {
        // Text and corrections are readable even after losing the card.
        if (ready.is_some() || !matches!(part, Part::Panels | Part::Cleaning))
            && locate(part.id()).is_some()
        {
            mask |= 1 << part as u8;
        }
    }
    mask
}

impl Ai {
    pub fn new(
        exec: Exec,
        db: Database,
        paths: &Paths,
        engine: Option<Engine>,
        settings: Current,
        locate: Locate,
    ) -> Self {
        Self(Arc::new(Shared {
            available: AtomicU8::new(available(engine.as_ref(), &locate)),
            store: Store::new(db, &paths.cache()),
            work: paths.engines().join("text"),
            fonts: Fonts::default(),
            reader: Slot::default(),
            panels: Slot::default(),
            filler: Slot::default(),
            translator: Slot::default(),
            dictionary: Slot::default(),
            reading: exec.flights(),
            looking: exec.flights(),
            translating: exec.flights(),
            exec,
            engine: engine.map_or_else(Default::default, std::sync::OnceLock::from),
            settings,
            locate,
        }))
    }
    /// The card was discovered after the profile was opened.
    pub fn attach(&self, engine: Engine) {
        self.0.engine.get_or_init(|| engine);
    }
    fn engine(&self) -> Result<&Engine> {
        self.0.engine.get().ok_or_else(|| {
            Error::new(ErrorKind::Gpu, "no graphics card for networks").key("error-gpu-none")
        })
    }
    fn place(&self, part: Part) -> Option<PathBuf> {
        Some((self.0.locate)(part.id())?.join(part.folder()))
    }
    pub fn has(&self, part: Part) -> bool {
        self.0.available.load(Ordering::Relaxed) & (1 << part as u8) != 0
    }
    /// Parts were installed or removed. Blocks on disk.
    pub fn refresh(&self) {
        let s = &self.0;
        s.available
            .store(available(s.engine.get(), &s.locate), Ordering::Relaxed);
        s.reader.clear();
        s.panels.clear();
        s.filler.clear();
        s.translator.clear();
        s.dictionary.clear();
    }
    async fn disk<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        work: impl FnOnce(&Store) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let store = self.0.store.clone();
        self.0.exec.disk(ctl, move || work(&store)).await
    }
    async fn content(&self, picture: &Picture, ctl: &Ctl) -> Result<ContentHash> {
        let picture = picture.clone();
        self.0
            .exec
            .cpu(ctl, move || Ok(fingerprint(&picture)))
            .await
    }
    /// Bring corrections on old cropped pages into the coordinates of the
    /// original. Blocks on disk; the crop is only requested for edited pages.
    pub fn restore_origin(
        &self,
        page: PageId,
        crop: impl FnOnce() -> Result<Option<(Picture, u32, u32)>>,
    ) -> Result<()> {
        self.0.store.restore_origin(page, || {
            Ok(crop()?.map(|(picture, x, y)| (fingerprint(&picture), x, y)))
        })
    }

    /// The language to read in: the one the reader set, or the one of the title.
    pub fn source(&self, title: Option<&str>) -> Option<Language> {
        let settings = (self.0.settings)();
        settings
            .ai
            .from
            .parse()
            .ok()
            .or_else(|| title?.parse().ok())
    }
    /// The language to translate into. `application` is the language of the interface.
    pub fn target(&self, application: &str) -> Language {
        let settings = (self.0.settings)();
        settings
            .ai
            .to
            .parse()
            .or_else(|()| application.parse())
            .unwrap_or(Language::English)
    }
    /// Whether a pair of languages can be translated here, and why not.
    pub fn can_translate(&self, from: Language, to: Language) -> Result<()> {
        self.translator()?.voice(from, to).map(drop)
    }
    fn translator(&self) -> Result<Arc<Translator>> {
        let folders = [Part::Translation, Part::MangaTranslation].map(|p| self.place(p));
        if folders == [None, None] {
            return Err(missing(Part::Translation));
        }
        let engine = self.engine()?;
        Ok(self.0.translator.get(folders, |[general, manga]| {
            Translator::new(engine.clone(), general, manga)
        }))
    }

    /// Panels in reading order, the page without its border, and where a scan of two
    /// pages can be cut.
    pub async fn layout(
        &self,
        page: PageId,
        picture: &Picture,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<Layout> {
        let place = self
            .place(Part::Panels)
            .ok_or_else(|| missing(Part::Panels))?;
        let content = self.content(picture, ctl).await?;
        self.panels(page, Source::new(picture), content, place, rtl, ctl)
            .await
    }
    async fn panels(
        &self,
        page: PageId,
        source: Arc<Source>,
        content: ContentHash,
        place: PathBuf,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<Layout> {
        if let Some(known) = self.disk(ctl, move |s| s.layout(&content, rtl)).await? {
            return Ok(known);
        }
        let ai = self.clone();
        self.0
            .looking
            .run(
                (page, format!("{content} {rtl}")),
                ctl,
                move |ctl| async move {
                    let panels = ai.0.panels.get(place.join("panels.onnx"), Panels::new);
                    let rgb = source.rgb(&ai.0.exec, &ctl).await?;
                    let found = panels.find(ai.engine()?, rgb, rtl, &ctl).await?;
                    let saved = found.clone();
                    ai.disk(&ctl, move |s| s.save_layout(page, &content, rtl, &saved))
                        .await?;
                    Ok(found)
                },
            )
            .await
    }

    /// The text of a page in reading order. `title` is the language of the title, as
    /// its source gives it.
    pub async fn text(
        &self,
        page: PageId,
        picture: &Picture,
        title: Option<&str>,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<PageText> {
        self.read(page, Source::new(picture), title, rtl, ctl).await
    }
    async fn read(
        &self,
        page: PageId,
        source: Arc<Source>,
        title: Option<&str>,
        rtl: bool,
        ctl: &Ctl,
    ) -> Result<PageText> {
        let place = self.place(Part::Text).ok_or_else(|| missing(Part::Text))?;
        let hint = self.source(title);
        let content = self.content(&source.picture, ctl).await?;
        let detector = self.place(Part::Panels);
        let panels = detector.is_some();
        let key = page_key(&content, hint, rtl, panels);
        let (known, earlier) = self
            .disk(ctl, move |s| {
                match s.page(&key)? {
                    Some(p) => Ok((Some(s.adopt(page, &key, p)?), None)),
                    // The detector only affects the order. Reuse earlier
                    // recognitions even if the layout itself was evicted.
                    None if panels => Ok((None, s.page(&page_key(&content, hint, rtl, false))?)),
                    None => Ok((None, None)),
                }
            })
            .await?;
        if let Some(known) = known {
            return Ok(known);
        }
        let ai = self.clone();
        self.0
            .reading
            .run((page, key), ctl, move |ctl| async move {
                let _timer = Metric::Ocr.timer();
                let mut order = Vec::new();
                let mut reading = key;
                if let Some(folder) = detector {
                    match ai
                        .panels(page, source.clone(), content, folder, rtl, &ctl)
                        .await
                    {
                        Ok(layout) => order = layout.panels,
                        Err(e) if e.is_cancelled() => return Err(e),
                        Err(e) => {
                            tracing::warn!("panels: {e:#}");
                            reading = page_key(&content, hint, rtl, false);
                        }
                    }
                }
                let read = if let Some(mut earlier) = earlier {
                    earlier.regions = crate::read::ordered(earlier.regions, &order, rtl);
                    earlier
                } else {
                    let engine = ai.engine()?.clone();
                    let reader =
                        ai.0.reader
                            .get(place, |f| Reader::new(engine, f, ai.0.work.clone()));
                    let rgb = source.rgb(&ai.0.exec, &ctl).await?;
                    reader.read(rgb, hint, &order, rtl, &ctl).await?
                };
                ai.disk(&ctl, move |s| {
                    if reading == key {
                        s.save_page(&key, &read)?;
                    }
                    s.adopt(page, &reading, read)
                })
                .await
            })
            .await
    }

    /// The text of a page with its translation. What the reader translated by hand stays.
    pub async fn translated(
        &self,
        page: PageId,
        picture: &Picture,
        title: Option<&str>,
        rtl: bool,
        to: Language,
        ctl: &Ctl,
    ) -> Result<PageText> {
        self.translate(page, Source::new(picture), title, rtl, to, ctl)
            .await
    }

    /// Translate and letter in one pass over the page.
    pub async fn lettered(
        &self,
        page: PageId,
        picture: &Picture,
        title: Option<&str>,
        rtl: bool,
        to: Language,
        ctl: &Ctl,
    ) -> Result<(PageText, Sheet)> {
        let source = Source::new(picture);
        let text = self
            .translate(page, source.clone(), title, rtl, to, ctl)
            .await?;
        let sheet = self.make_sheet(&source, &text, ctl).await?;
        Ok((text, sheet))
    }
    async fn translate(
        &self,
        page: PageId,
        source: Arc<Source>,
        title: Option<&str>,
        rtl: bool,
        to: Language,
        ctl: &Ctl,
    ) -> Result<PageText> {
        if !self.has(Part::Translation) && !self.has(Part::MangaTranslation) {
            return Err(missing(Part::Translation));
        }
        let mut text = self.read(page, source, title, rtl, ctl).await?;
        let Some(from) = text.language.filter(|_| !text.regions.is_empty()) else {
            return Ok(text);
        };
        if !text.regions.iter().any(|r| missing_translation(r, to)) {
            return Ok(text);
        }
        let translator = self.translator()?;
        translator.voice(from, to)?;
        let lines: Vec<String> = text.regions.iter().map(|r| r.text.clone()).collect();
        let jobs: Vec<bool> = text
            .regions
            .iter()
            .map(|r| missing_translation(r, to))
            .collect();
        let name = format!(
            "{from} {to} {jobs:?} {}",
            ContentHash::of_parts(lines.iter().map(String::as_bytes))
        );
        let ai = self.clone();
        let done = self
            .0
            .translating
            .run((page, name), ctl, move |ctl| async move {
                let _timer = Metric::Translate.timer();
                let voice = translator.name(from, to)?;
                let (key, wanted) = (voice.clone(), lines.clone());
                let known = ai
                    .disk(&ctl, move |s| s.lines(&key, from, to, &wanted))
                    .await?;
                let done = match known {
                    Some(done) => done,
                    None => {
                        let done = if jobs.iter().all(|j| *j) {
                            translator.translate(&lines, from, to, &ctl).await?
                        } else {
                            translator
                                .translate_some(&lines, Some(&jobs), from, to, &ctl)
                                .await?
                        };
                        if done.iter().all(|line| !line.trim().is_empty()) {
                            ai.disk(&ctl, move |s| {
                                s.save_lines(&voice, from, to, &lines, &done)?;
                                Ok(done)
                            })
                            .await?
                        } else {
                            done
                        }
                    }
                };
                Ok(Arc::new(done))
            })
            .await?;
        // Two windows can be waiting for identical lines in different balloons.
        // Share the answers, never the positions or row ids.
        for (region, answer) in text.regions.iter_mut().zip(Arc::unwrap_or_clone(done)) {
            if missing_translation(region, to) {
                region.translation = (!answer.trim().is_empty()).then_some(answer);
                region.target = region.translation.as_ref().map(|_| to);
            }
        }
        self.disk(ctl, move |s| {
            s.save_translation(&text.regions)?;
            Ok(text)
        })
        .await
    }

    /// Take the text off a page and lay its translation out in the same places.
    pub async fn sheet(&self, picture: &Picture, text: &PageText, ctl: &Ctl) -> Result<Sheet> {
        self.make_sheet(&Source::new(picture), text, ctl).await
    }
    async fn make_sheet(&self, source: &Source, text: &PageText, ctl: &Ctl) -> Result<Sheet> {
        let settings = (self.0.settings)();
        let regions: Vec<Region> = text
            .regions
            .iter()
            .filter(|r| has_translation(r))
            .cloned()
            .collect();
        if regions.is_empty() {
            return Ok(Sheet {
                patches: Vec::new(),
                letterings: Vec::new(),
            });
        }
        let shared = self.0.clone();
        let size = source.picture.size();
        let page = source.rgb(&self.0.exec, ctl).await?.clone();
        let (page, places) = self
            .0
            .exec
            .cpu(ctl, move || {
                let scale = f32::from(settings.ai.font_scale) / 100.;
                let mut places: Vec<(Lettering, Ground)> = Vec::with_capacity(regions.len());
                for region in &regions {
                    let (Some(words), Some(to)) = (&region.translation, region.target) else {
                        continue;
                    };
                    let ground = ground(&page, region);
                    let room = Room::of(&page, region, &ground);
                    let font = shared.fonts.get(&settings.ai.font, to)?;
                    places.push((
                        letter(words, to, region, &ground, &room, &font, scale, size),
                        ground,
                    ));
                }
                Ok((page, places))
            })
            .await?;
        let filler = self
            .0
            .engine
            .get()
            .filter(|engine| !engine.hot() && self.has(Part::Cleaning))
            .and_then(|engine| Some((engine, self.place(Part::Cleaning)?)))
            .map(|(engine, p)| {
                (
                    engine,
                    self.0.filler.get(p.join("cleaning.onnx"), Filler::new),
                )
            });
        let mut sheet = Sheet {
            patches: Vec::new(),
            letterings: Vec::new(),
        };
        for (lettering, ground) in places {
            ctl.check()?;
            sheet.letterings.push(lettering);
            if ground.mask.is_empty() {
                continue;
            }
            let drawn = match &filler {
                Some((engine, filler)) if !ground.flat => {
                    match filler.fill(engine, &page, ground.clone(), ctl).await {
                        Ok(patch) => Some(patch),
                        Err(e) if e.is_cancelled() => return Err(e),
                        Err(e) => {
                            tracing::warn!("filling in a drawing: {e:#}");
                            None
                        }
                    }
                }
                _ => None,
            };
            sheet.patches.push(match drawn {
                Some(patch) => patch,
                None => {
                    let page = page.clone();
                    self.0
                        .exec
                        .cpu(ctl, move || painted(&page, &ground))
                        .await?
                }
            });
        }
        Ok(sheet)
    }

    /// The reader's own version of a text. Its translation is made again.
    pub async fn correct_text(&self, region: i64, text: String, ctl: &Ctl) -> Result<()> {
        self.disk(ctl, move |s| s.correct_text(region, text.trim()))
            .await
    }
    pub async fn correct_translation(
        &self,
        region: i64,
        text: String,
        to: Language,
        ctl: &Ctl,
    ) -> Result<()> {
        self.disk(ctl, move |s| s.correct_translation(region, text.trim(), to))
            .await
    }
    /// Back to what the networks read.
    pub async fn revert(&self, region: i64, ctl: &Ctl) -> Result<()> {
        self.disk(ctl, move |s| s.revert(region)).await
    }

    /// How many pages have been read in this profile.
    pub async fn count(&self, ctl: &Ctl) -> Result<u32> {
        self.disk(ctl, Store::count).await
    }
    /// Saved chapters that still have pages to read, the last opened first.
    pub async fn unread(&self, limit: usize, ctl: &Ctl) -> Result<Vec<ChapterId>> {
        self.disk(ctl, move |s| s.unread(limit)).await
    }
    /// Pages of a chapter that have been read.
    pub async fn done(&self, chapter: ChapterId, ctl: &Ctl) -> Result<Vec<u32>> {
        self.disk(ctl, move |s| s.done(chapter)).await
    }
    /// Make room in the files that can be made again.
    pub async fn trim(&self, ctl: &Ctl) -> Result<u64> {
        self.disk(ctl, Store::trim).await
    }

    async fn dictionary(&self, ctl: &Ctl) -> Result<Dictionary> {
        let place = self
            .place(Part::Dictionary)
            .ok_or_else(|| missing(Part::Dictionary))?;
        let cell = self.0.dictionary.get(place.clone(), |_| OnceCell::new());
        let found = cell
            .get_or_try_init(|| {
                let inner = ctl.clone();
                self.0
                    .exec
                    .disk(ctl, move || Dictionary::open(&place, &inner))
            })
            .await?;
        Ok(found.clone())
    }
    /// The best dictionary match at each successive word of a balloon.
    pub async fn words(&self, sentence: String, limit: usize, ctl: &Ctl) -> Result<Vec<Match>> {
        let dictionary = self.dictionary(ctl).await?;
        self.0
            .exec
            .disk(ctl, move || dictionary.words(&sentence, limit))
            .await
    }
    /// The words at a character of a sentence, counted from zero.
    pub async fn look_up(&self, sentence: String, at: usize, ctl: &Ctl) -> Result<Lookup> {
        let dictionary = self.dictionary(ctl).await?;
        self.0
            .exec
            .disk(ctl, move || dictionary.look_up(&sentence, at))
            .await
    }
}

fn fingerprint(picture: &Picture) -> ContentHash {
    let size = [
        picture.width().to_le_bytes(),
        picture.height().to_le_bytes(),
    ];
    ContentHash::of_parts([size.as_flattened(), picture.pixels()])
}

fn missing_translation(region: &Region, to: Language) -> bool {
    !region.text.trim().is_empty() && (region.target != Some(to) || !has_translation(region))
}

fn has_translation(region: &Region) -> bool {
    region
        .translation
        .as_ref()
        .is_some_and(|t| region.edited & TRANSLATION_EDITED != 0 || !t.trim().is_empty())
}

impl PageText {
    /// The region at a point of the page and the character of its text there.
    pub fn character_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let (_, along, at, region, line) = self
            .regions
            .iter()
            .enumerate()
            .filter(|(_, r)| r.area.grown(2.).contains(x, y))
            .flat_map(|(at, region)| {
                region.lines.iter().map(move |line| {
                    let (distance, along) = line.position(x, y, region.vertical);
                    (distance, along, at, region, line)
                })
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        let near = |i: &usize| (line.marks[*i] - along).abs();
        let letter = (0..line.marks.len()).min_by(|i, j| near(i).total_cmp(&near(j)))?;
        // A corrected text may be shorter than what was read.
        let last = region.text.chars().count().checked_sub(1)?;
        Some((at, (line.start + letter).min(last)))
    }
}

/// A folder made ready by hand, for tests and tools.
pub fn located(root: &Path) -> Locate {
    let root = root.to_owned();
    Arc::new(move |id| {
        let part = Part::ALL.into_iter().find(|p| p.id() == id)?;
        root.join(part.folder()).is_dir().then(|| root.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{clean::tests::region, geometry::Rect, read::TextLine};
    use std::collections::HashSet;

    #[test]
    fn saved_text_remains_accessible_without_a_graphics_card() {
        let folder = tempfile::tempdir().unwrap();
        let paths = Paths::single(folder.path());
        let exec = Exec::new(Default::default()).unwrap();
        let dictionary = folder.path().join(Part::Dictionary.folder());
        std::fs::create_dir_all(folder.path().join(Part::Text.folder())).unwrap();
        std::fs::create_dir_all(&dictionary).unwrap();
        let ai = Ai::new(
            exec.clone(),
            Database::open(&paths.database()).unwrap(),
            &paths,
            None,
            Arc::new(|| Arc::new(Settings::default())),
            located(folder.path()),
        );
        assert!(ai.has(Part::Text));
        assert!(ai.has(Part::Dictionary));
        std::fs::remove_dir(dictionary).unwrap();
        assert!(ai.has(Part::Dictionary));
        ai.refresh();
        assert!(!ai.has(Part::Dictionary));
        exec.shutdown(std::time::Duration::from_secs(5));
    }

    #[test]
    fn replacing_the_general_network_invalidates_the_translator() {
        let root = std::env::current_dir().unwrap();
        let manga = root.join("manga");
        let slot = Slot::default();
        let load = |name: &str| {
            let folders = [Some(root.join(name)), Some(manga.clone())];
            slot.get(folders, |[general, _]| general.unwrap())
        };
        let first = load("general");
        assert!(Arc::ptr_eq(&first, &load("general")));
        assert!(!Arc::ptr_eq(&first, &load("new")));
    }

    #[test]
    fn an_empty_machine_answer_leaves_the_original_visible() {
        let mut r = region(Rect::new(0., 0., 32., 24.));
        r.translation = Some("  ".into());
        assert!(!has_translation(&r));
        r.edited = TRANSLATION_EDITED;
        assert!(has_translation(&r));
    }

    #[test]
    fn only_a_missing_answer_is_retried_not_a_blank_source_or_its_neighbours() {
        let mut ready = region(Rect::new(0., 0., 32., 24.));
        ready.translation = Some("Hi".into());
        ready.target = Some(Language::English);
        let mut blank = ready.clone();
        blank.text.clear();
        blank.translation = None;
        let mut failed = ready.clone();
        failed.text = "missing".into();
        failed.translation = Some(String::new());
        let lines = [ready, blank, failed];
        let pending: Vec<_> = lines
            .iter()
            .filter(|r| missing_translation(r, Language::English))
            .map(|r| r.text.as_str())
            .collect();
        assert_eq!(pending, ["missing"]);
    }

    #[test]
    fn the_components_are_sound() {
        let parts = components().unwrap();
        let mut all = sumiya_components::Catalogue::built_in().unwrap();
        if parts.iter().all(|p| all.part(&p.id).is_none()) {
            all.extend(parts.clone()).unwrap();
        }
        let ids: HashSet<&str> = parts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, Part::ALL.map(Part::id).into());
        for part in &parts {
            let folder = Part::ALL
                .into_iter()
                .find(|p| p.id() == part.id)
                .unwrap()
                .folder();
            assert!(
                part.files
                    .iter()
                    .flat_map(|f| &f.take)
                    .all(|t| t.to.starts_with(&format!("{folder}/")))
            );
            assert!(
                part.files
                    .iter()
                    .all(|f| f.url.starts_with("https://") && !f.url.contains("/main/"))
            );
            assert!(!part.proof().is_empty() && part.size >= part.download());
        }
    }
    #[test]
    fn a_letter_on_the_second_slanted_line() {
        let slanted = |y| {
            let place = crate::geometry::Leaning {
                center: (100., y),
                half: (50., 5.),
                along: (0.8, 0.6),
            };
            let mut r = region(place.bounds());
            r.lines[0].corners = Some(place.corners());
            r.lines[0].marks = vec![0.125, 0.375, 0.625, 0.875];
            r
        };
        let page = PageText {
            regions: vec![slanted(100.), slanted(120.)],
            language: None,
            width: 200,
            height: 200,
        };
        // Both boxes contain this point, but only the second line does.
        assert_eq!(page.character_at(90., 112.5), Some((1, 1)));
        assert_eq!(page.character_at(110., 107.5), Some((0, 2)));
    }

    #[test]
    fn a_letter_under_the_pointer() {
        let line = |x: f32, text: &str, start| TextLine {
            area: Rect::new(x, 100., 30., 120.),
            text: text.to_owned(),
            start,
            marks: (0..4).map(|i| (i as f32 + 0.5) / 4.).collect(),
            ..TextLine::default()
        };
        let mut block = region(Rect::new(100., 100., 80., 120.));
        block.vertical = true;
        block.text = "だから昨日早く寝".to_owned();
        block.lines = vec![line(150., "だから昨", 0), line(100., "日早く寝", 4)];
        let mut page = PageText {
            regions: vec![block],
            language: None,
            width: 500,
            height: 500,
        };
        assert_eq!(page.character_at(165., 110.), Some((0, 0)));
        assert_eq!(page.character_at(165., 205.), Some((0, 3)));
        assert_eq!(page.character_at(110., 140.), Some((0, 5)));
        assert_eq!(page.character_at(400., 140.), None);
        page.regions[0].text = "短い".to_owned();
        assert_eq!(page.character_at(110., 215.), Some((0, 1)));
    }
}
