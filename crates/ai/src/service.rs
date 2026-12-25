//! The one door to everything this crate does.
use crate::{
    clean::{Filler, Ground, Patch, ground, painted},
    dictionary::{Dictionary, Kanji, Lookup, Ruby, Word},
    fonts::Fonts,
    language::Language,
    panels::{Layout, Panels},
    raster::Rgb,
    read::{PageText, Reader, Region},
    store::{Store, TRANSLATION_EDITED},
    translate::Translator,
    typeset::{Lettering, Room, letter},
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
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
    Ok(serde_json::from_str(include_str!("../components.json"))?)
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
struct Slot<T>(Mutex<Option<(PathBuf, Arc<T>)>>);
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}
impl<T> Slot<T> {
    fn get(&self, place: PathBuf, make: impl FnOnce(PathBuf) -> T) -> Arc<T> {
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
    /// Nothing on a computer without a usable card: only the dictionary works there.
    engine: Option<Engine>,
    settings: Current,
    locate: Locate,
    store: Store,
    work: PathBuf,
    fonts: Fonts,
    reader: Slot<Reader>,
    panels: Slot<Panels>,
    filler: Slot<Filler>,
    translator: Slot<Translator>,
    dictionary: Slot<OnceCell<Dictionary>>,
    reading: Flights<(PageId, String), PageText>,
    looking: Flights<(PageId, String), Layout>,
    translating: Flights<(PageId, String), PageText>,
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
            engine,
            settings,
            locate,
        }))
    }
    fn engine(&self) -> Result<&Engine> {
        self.0.engine.as_ref().ok_or_else(|| {
            Error::new(ErrorKind::Gpu, "no graphics card for networks").key("error-gpu-none")
        })
    }
    fn place(&self, part: Part) -> Option<PathBuf> {
        Some((self.0.locate)(part.id())?.join(part.folder()))
    }
    pub fn has(&self, part: Part) -> bool {
        self.place(part).is_some()
    }
    /// Parts were installed or removed.
    pub fn refresh(&self) {
        let s = &self.0;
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
        let pixels = picture.pixels().clone();
        let size = [
            picture.width().to_le_bytes(),
            picture.height().to_le_bytes(),
        ]
        .concat();
        self.0
            .exec
            .cpu(ctl, move || {
                Ok(ContentHash::of_parts([size.as_slice(), &pixels]))
            })
            .await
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
        // One slot for two folders: either of them moving makes a new translator.
        let name: PathBuf = folders
            .iter()
            .map(|f| f.clone().unwrap_or_default())
            .collect();
        let engine = self.engine()?.clone();
        Ok(self.0.translator.get(name, |_| {
            let [general, manga] = folders;
            Translator::new(engine, general, manga)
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
        if let Some(known) = self.disk(ctl, move |s| s.layout(&content, rtl)).await? {
            return Ok(known);
        }
        let (ai, picture) = (self.clone(), picture.clone());
        self.0
            .looking
            .run(
                (page, format!("{content} {rtl}")),
                ctl,
                move |ctl| async move {
                    let panels = ai.0.panels.get(place.join("panels.onnx"), Panels::new);
                    let source =
                        Arc::new(ai.0.exec.cpu(&ctl, move || Ok(Rgb::of(&picture))).await?);
                    let found = panels.find(ai.engine()?, &source, rtl, &ctl).await?;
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
        let place = self.place(Part::Text).ok_or_else(|| missing(Part::Text))?;
        let hint = self.source(title);
        let content = self.content(picture, ctl).await?;
        let known = self
            .disk(ctl, move |s| {
                s.page(&content, hint, rtl)?
                    .map(|p| s.adopt(page, &content, p))
                    .transpose()
            })
            .await?;
        if let Some(known) = known {
            return Ok(known);
        }
        let (ai, picture) = (self.clone(), picture.clone());
        let name = format!("{content} {hint:?} {rtl}");
        self.0
            .reading
            .run((page, name), ctl, move |ctl| async move {
                let _timer = Metric::Ocr.timer();
                // The order of the panels is the order of what is said in them.
                let panels = match ai.layout(page, &picture, rtl, &ctl).await {
                    Ok(layout) => layout.panels,
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => {
                        if e.kind() != ErrorKind::Component {
                            tracing::warn!("panels: {e:#}");
                        }
                        Vec::new()
                    }
                };
                let engine = ai.engine()?.clone();
                let reader =
                    ai.0.reader
                        .get(place, |f| Reader::new(engine, f, ai.0.work.clone()));
                let read = reader.read(&picture, hint, &panels, rtl, &ctl).await?;
                ai.disk(&ctl, move |s| {
                    s.save_page(&content, hint, rtl, &read)?;
                    s.adopt(page, &content, read)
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
        let translator = self.translator()?;
        let text = self.text(page, picture, title, rtl, ctl).await?;
        let Some(from) = text.language.filter(|_| !text.regions.is_empty()) else {
            return Ok(text);
        };
        translator.voice(from, to)?;
        let ready = |r: &Region| r.translation.is_some() && r.target == Some(to);
        if text.regions.iter().all(ready) {
            return Ok(text);
        }
        let lines: Vec<String> = text.regions.iter().map(|r| r.text.clone()).collect();
        let name = format!(
            "{to} {}",
            ContentHash::of_parts(lines.iter().map(String::as_bytes))
        );
        let ai = self.clone();
        self.0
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
                        let done = translator.translate(&lines, from, to, &ctl).await?;
                        let copy = done.clone();
                        ai.disk(&ctl, move |s| s.save_lines(&voice, from, to, &lines, &copy))
                            .await?;
                        done
                    }
                };
                let mut text = text;
                for (region, done) in text.regions.iter_mut().zip(done) {
                    let by_hand =
                        region.edited & TRANSLATION_EDITED != 0 && region.target == Some(to);
                    if !by_hand {
                        region.translation = Some(done);
                        region.target = Some(to);
                    }
                }
                ai.disk(&ctl, move |s| {
                    s.save_translation(&text.regions)?;
                    Ok(text)
                })
                .await
            })
            .await
    }

    /// Take the text off a page and lay its translation out in the same places.
    pub async fn sheet(&self, picture: &Picture, text: &PageText, ctl: &Ctl) -> Result<Sheet> {
        let settings = (self.0.settings)();
        let regions: Vec<Region> = text
            .regions
            .iter()
            .filter(|r| r.translation.is_some())
            .cloned()
            .collect();
        let (shared, source) = (self.0.clone(), picture.clone());
        let size = picture.size();
        let (page, places) = self
            .0
            .exec
            .cpu(ctl, move || {
                let page = Arc::new(Rgb::of(&source));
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
            .place(Part::Cleaning)
            .map(|p| self.0.filler.get(p.join("cleaning.onnx"), Filler::new));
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
                Some(filler) if !ground.flat => match filler
                    .fill(self.engine()?, &page, ground.clone(), ctl)
                    .await
                {
                    Ok(patch) => Some(patch),
                    Err(e) if e.is_cancelled() => return Err(e),
                    Err(e) => {
                        tracing::warn!("filling in a drawing: {e:#}");
                        None
                    }
                },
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
    async fn ask<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce(&Dictionary) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let dictionary = self.dictionary(ctl).await?;
        self.0.exec.disk(ctl, move || f(&dictionary)).await
    }
    /// The words at a character of a sentence, counted from zero.
    pub async fn look_up(&self, sentence: String, at: usize, ctl: &Ctl) -> Result<Lookup> {
        self.ask(ctl, move |d| d.look_up(&sentence, at)).await
    }
    pub async fn find_words(&self, typed: String, limit: usize, ctl: &Ctl) -> Result<Vec<Word>> {
        self.ask(ctl, move |d| d.search(&typed, limit)).await
    }
    pub async fn kanji(&self, c: char, ctl: &Ctl) -> Result<Option<Kanji>> {
        self.ask(ctl, move |d| d.kanji(c)).await
    }
    /// Readings over the characters of a sentence, or none when the reader does not want
    /// them.
    pub async fn furigana(&self, sentence: String, ctl: &Ctl) -> Result<Vec<Ruby>> {
        if !(self.0.settings)().ai.furigana {
            return Ok(Vec::new());
        }
        self.ask(ctl, move |d| d.furigana(&sentence)).await
    }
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
