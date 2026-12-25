//! Sources that do not exist. They answer after a moment, slowly, or not at all, always
//! the same way, so that the screens can be tried and drawn without a network. Compiled
//! only with the feature `fake-sources`, in use only when `MANGA_FAKE` is set.
use super::install::{Intent, Step};
use crate::App;
use std::{
    collections::HashMap,
    io::Cursor,
    path::Path,
    sync::{Mutex, PoisonError},
    time::Duration,
};
use sumiya_core::{
    Ctl, Error, ErrorKind, Feed, Field, FieldControl, FieldValue, MangaSummary, PackageName,
    PageArrival, Picture, RepoId, Result, SourceChapter, SourceDetails, SourceGateway, SourceId,
    SourceInfo, SourceManga, SourcePage, Timestamp, digest, text::title_key,
};
use sumiya_database::{Database, params};
use sumiya_extensions::{Extensions, Phase, RepoPreview};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How the made-up world behaves. `MANGA_FAKE` holds one of these names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    /// Most sources answer, some do not.
    Usual,
    /// The component for extensions is not installed.
    Missing,
    /// Nobody answers.
    Down,
}
impl Mood {
    pub fn wanted() -> Option<Self> {
        match std::env::var("MANGA_FAKE").ok()?.as_str() {
            "missing" => Some(Self::Missing),
            "down" => Some(Self::Down),
            "" => None,
            _ => Some(Self::Usual),
        }
    }
}

const SOME: usize = 3600;
const PAGE: usize = 30;
const FIRST: &[&str] = &[
    "Crimson", "Silent", "Paper", "Iron", "Midnight", "Glass", "Hollow", "Northern", "Second",
    "Broken", "Amber", "Drifting", "Last", "Salt", "Borrowed", "Hidden", "Winter", "Electric",
    "Ninth", "Velvet",
];
const SECOND: &[&str] = &[
    "Garden",
    "Lantern",
    "Courier",
    "Harbour",
    "Sparrow",
    "Kitchen",
    "Orchestra",
    "Labyrinth",
    "Swordsman",
    "Library",
    "Festival",
    "Observatory",
    "Alchemist",
    "Tide",
    "Detective",
    "Railway",
    "Apprentice",
    "Mountain",
    "Theatre",
    "Fox",
];
const THIRD: &[&str] = &[
    "",
    "",
    "",
    " of Kyoto",
    " Chronicle",
    " Club",
    " Without a Name",
    ": The Long Way Home",
    " Diary",
];
const ORIGINAL: &[&str] = &[
    "Kurenai no",
    "Shizuka na",
    "Kami no",
    "Tetsu no",
    "Mayonaka no",
    "Garasu no",
    "Kita no",
    "Kohaku no",
];
const FAMILY: &[&str] = &[
    "Mori",
    "Tanabe",
    "Kuroda",
    "Sakai",
    "Ono",
    "Hayami",
    "Shinohara",
    "Endo",
    "Matsuda",
    "Aoki",
];
const GIVEN: &[&str] = &[
    "Aya", "Kenji", "Rin", "Takumi", "Naoko", "Yuta", "Haruka", "Shin", "Mika", "Jun",
];
const GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Fantasy",
    "Historical",
    "Horror",
    "Mystery",
    "Psychological",
    "Romance",
    "School Life",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Supernatural",
    "Thriller",
];
const NAMES: &[&str] = &[
    "Paper Lantern",
    "Open Shelf",
    "Harbour Scans",
    "Nove Leghe",
    "Kissa",
    "Tideline",
    "Bancarella",
    "Northlight",
    "Quarto Piano",
    "Red Thread",
    "Moka Comics",
    "Lighthouse",
];
const TONGUES: &[&str] = &["en", "it", "es", "fr", "ja", "pt-BR", "de", "id"];

struct Dice(u64);
impl Dice {
    fn of(seed: impl std::fmt::Display) -> Self {
        let hex = digest(seed.to_string().as_bytes());
        Self(u64::from_str_radix(&hex[..15], 16).unwrap_or(7) | 1)
    }
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len())]
    }
}

/// A work of the made-up world.
struct Work {
    title: String,
    other: String,
    author: String,
    genres: Vec<String>,
    status: i64,
    words: String,
}
fn work(n: usize) -> Work {
    let mut d = Dice::of(format!("work{n}"));
    let title = format!("{} {}{}", d.pick(FIRST), d.pick(SECOND), d.pick(THIRD));
    let title = match n % 41 {
        7 => format!("{title} (Official Colored)"),
        19 => format!(
            "{title}: I Was Reborn as the Third Son of a Forgotten House and Now Everyone Wants My Recipes"
        ),
        _ => title,
    };
    let mut genres: Vec<String> = (0..2 + d.below(3))
        .map(|_| d.pick(GENRES).to_owned())
        .collect();
    genres.sort_unstable();
    genres.dedup();
    Work {
        other: format!(
            "{} {}",
            d.pick(ORIGINAL),
            ["Niwa", "Tomoshibi", "Hikyaku", "Minato", "Suzume"][d.below(5)]
        ),
        author: format!("{} {}", d.pick(FAMILY), d.pick(GIVEN)),
        genres,
        status: [1, 1, 1, 2, 2, 6][d.below(6)],
        words: title_key(&title),
        title,
    }
}

pub struct Fake {
    extensions: Extensions,
    mood: Mood,
    works: Vec<Work>,
    /// Titles of the library exist online too.
    own: Vec<MangaSummary>,
    preferences: Mutex<HashMap<SourceId, Vec<(String, FieldValue)>>>,
}
impl Fake {
    pub fn new(extensions: Extensions, own: Vec<MangaSummary>, mood: Mood) -> Self {
        Self {
            extensions,
            mood,
            works: (0..SOME).map(work).collect(),
            own,
            preferences: Mutex::default(),
        }
    }
    pub fn is_ready(&self) -> bool {
        self.mood != Mood::Missing
    }
    async fn wait(&self, time: Duration, ctl: &Ctl) -> Result<()> {
        tokio::select! {
            () = tokio::time::sleep(time) => Ok(()),
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }
    /// Every source has its own manners.
    async fn answer(&self, source: SourceId, ctl: &Ctl) -> Result<()> {
        if self.mood == Mood::Missing {
            return Err(Error::new(ErrorKind::Component, "made up"));
        }
        // Every source takes a time of its own, far enough from the others that the answers
        // always come in the same order.
        const PLACES: i64 = 41;
        let place = (source.0.rem_euclid(PLACES) * 17).rem_euclid(PLACES);
        let time = 60 + place.unsigned_abs() * 13;
        let fail = |kind, key: Option<&'static str>| {
            let e = Error::new(kind, "a made-up failure");
            Err(match key {
                Some(key) => e.key(key).arg("status", 503).arg("seconds", 90),
                None => e,
            })
        };
        if self.mood == Mood::Down {
            self.wait(Duration::from_millis(time), ctl).await?;
            return fail(ErrorKind::Network, None);
        }
        let manner = source.0.rem_euclid(23);
        let time = if manner == 9 { 7000 } else { time };
        self.wait(Duration::from_millis(time), ctl).await?;
        match manner {
            5 => fail(ErrorKind::Network, Some("error-source-down")),
            12 => fail(ErrorKind::Challenge, None),
            15 => fail(ErrorKind::RateLimited, Some("error-rate-limited-for")),
            _ => Ok(()),
        }
    }
    fn about(&self, source: SourceId, n: usize) -> SourceManga {
        if let Some(m) = self.own.get(n.wrapping_sub(SOME)) {
            return SourceManga {
                url: format!("/own/{n}"),
                title: m.title.clone(),
                cover: Some(format!("fake://cover/{n}")),
                author: m.author.clone(),
                genres: m.genres.clone(),
                status: m.publication.code(),
                ..SourceManga::default()
            };
        }
        let w = &self.works[n % SOME];
        SourceManga {
            url: format!("/{n}"),
            title: w.title.clone(),
            // Some sources have no picture for some titles.
            cover: (!(source.0 as usize + n).is_multiple_of(29))
                .then(|| format!("fake://cover/{n}")),
            description: Some(format!(
                "Alternative names: {}\n\nA story about {}.",
                w.other, w.words
            )),
            author: Some(w.author.clone()),
            artist: None,
            status: w.status,
            genres: w.genres.clone(),
            memo: None,
        }
    }
    pub async fn fields(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        self.wait(Duration::from_millis(80), ctl).await?;
        let mut fields = vec![
            field(
                "title",
                "Title",
                None,
                FieldControl::Text {
                    value: "A made-up title".into(),
                    secret: false,
                    saved: true,
                },
            ),
            field(
                "lines",
                "Alternative server",
                Some("Used when the usual one is busy."),
                FieldControl::Toggle { value: true },
            ),
            field("sep", "", None, FieldControl::Label),
            field(
                "note",
                "The account is only needed for chapters that are not free.",
                None,
                FieldControl::Label,
            ),
            field(
                "user",
                "Name",
                None,
                FieldControl::Text {
                    value: String::new(),
                    secret: false,
                    saved: false,
                },
            ),
            field(
                "word",
                "Password",
                None,
                FieldControl::Text {
                    value: String::new(),
                    secret: true,
                    saved: true,
                },
            ),
            field(
                "size",
                "Size of the pages",
                Some("Large pages take longer."),
                FieldControl::Select {
                    value: 1,
                    choices: ["Small", "Medium", "Original"].map(str::to_owned).into(),
                },
            ),
        ];
        let saved = self
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (key, value) in saved.get(&source).into_iter().flatten() {
            if let Some(field) = fields.iter_mut().find(|f| f.key == *key) {
                match (&mut field.control, value) {
                    (FieldControl::Toggle { value }, FieldValue::Toggle(new)) => *value = *new,
                    (
                        FieldControl::Select { value, .. } | FieldControl::Tri { value },
                        FieldValue::Select(new),
                    ) => *value = *new,
                    (FieldControl::Text { saved, .. }, FieldValue::Text(new)) => {
                        *saved = !new.is_empty()
                    }
                    _ => {}
                }
            }
        }
        Ok(fields)
    }
    pub async fn keep_fields(
        &self,
        source: SourceId,
        edits: Vec<(String, FieldValue)>,
        ctl: &Ctl,
    ) -> Result<Vec<Field>> {
        self.preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(source)
            .or_default()
            .extend(edits);
        self.fields(source, ctl).await
    }
    pub async fn check(&self, ctl: &Ctl) -> Result<u32> {
        self.wait(Duration::from_millis(600), ctl).await?;
        Ok(3)
    }
    pub async fn preview(&self, url: &str, ctl: &Ctl) -> Result<RepoPreview> {
        self.wait(Duration::from_millis(300), ctl).await?;
        if !url.starts_with("https://") {
            return Err(Error::new(ErrorKind::Invalid, "made up").key("error-repository-format"));
        }
        let known = self
            .extensions
            .repositories()?
            .into_iter()
            .find(|r| r.url == url)
            .map(|r| r.id);
        Ok(RepoPreview {
            url: url.to_owned(),
            name: "Tideline".into(),
            fingerprint: digest(url.as_bytes()),
            website: Some("https://example.org/".into()),
            extensions: 212,
            sources: 640,
            known,
        })
    }
    pub async fn add(&self, db: &Database, preview: &RepoPreview) -> Result<()> {
        db.write(|tx| {
            tx.execute(
                "INSERT INTO repo(url,fingerprint,validators,catalog,name,refreshed) VALUES(?,?,'{}','{}',?,unixepoch())",
                params![preview.url, preview.fingerprint, preview.name],
            )?;
            Ok(())
        })
    }
    /// Every phase of an installation, and the rows it would leave.
    pub(super) async fn install(
        &self,
        db: &Database,
        repo: RepoId,
        package: &PackageName,
        intent: Intent,
        tell: &Step,
        ctl: &Ctl,
    ) -> Result<()> {
        const SIZE: u64 = 1_900_000;
        for n in 0..=20 {
            tell(Phase::Downloading {
                bytes: SIZE / 20 * n,
                total: Some(SIZE),
            });
            self.wait(Duration::from_millis(70), ctl).await?;
        }
        tell(Phase::Verifying);
        self.wait(Duration::from_millis(500), ctl).await?;
        tell(Phase::Loading);
        self.wait(Duration::from_millis(700), ctl).await?;
        // One of them never starts.
        if package.as_str().ends_with("77") {
            return Err(Error::new(ErrorKind::Load, "made up"));
        }
        db.write(|tx| {
            ctl.check()?;
            if matches!(intent, Intent::Update) {
                let pending: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM install i JOIN catalog_entry c ON i.repo=c.repo AND i.package=c.package
                     WHERE i.repo=? AND i.package=? AND NOT i.pinned AND i.version<c.version)",
                    params![repo.0, package.as_str()],
                    |r| r.get(0),
                )?;
                if !pending {
                    return Err(Error::new(ErrorKind::Conflict, "no pending update"));
                }
            }
            tx.execute(
                "INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name,lib,warning,installed)
                 SELECT package,repo,version,?3||version,'X','[]',name,version_name,lib,warning,unixepoch() FROM catalog_entry
                 WHERE repo=?1 AND package=?2
                 ON CONFLICT(package) DO UPDATE SET version=excluded.version,version_name=excluded.version_name,
                    hash=excluded.hash,installed=excluded.installed",
                params![repo.0, package.as_str(), digest(package.as_str().as_bytes())],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO source(id,package,name,language,configurable,latest)
                 SELECT j.value->>'id',c.package,j.value->>'name',j.value->>'language',1,1
                 FROM catalog_entry c, json_each(c.sources) j WHERE c.repo=? AND c.package=?",
                params![repo.0, package.as_str()],
            )?;
            Ok(())
        })
    }
}
fn field(key: &str, title: &str, summary: Option<&str>, control: FieldControl) -> Field {
    Field {
        key: key.into(),
        title: title.into(),
        summary: summary.map(str::to_owned),
        control,
    }
}

#[async_trait::async_trait]
impl SourceGateway for Fake {
    fn sources(&self) -> Result<Vec<SourceInfo>> {
        self.extensions.sources()
    }
    async fn list(
        &self,
        source: SourceId,
        feed: &Feed,
        page: u32,
        ctl: &Ctl,
    ) -> Result<SourcePage> {
        self.answer(source, ctl).await?;
        let mut order: Vec<usize> = (0..SOME + self.own.len())
            // Not every source has every work.
            .filter(|n| {
                Dice::of(format!("{source}/{n}")).below(100) < if *n < SOME { 34 } else { 60 }
            })
            .collect();
        let seed = match feed {
            Feed::Popular => "popular",
            Feed::Latest => "latest",
            Feed::Search { .. } => "",
        };
        if let Feed::Search { query, filters } = feed {
            let words = title_key(query);
            let genre = filters
                .iter()
                .find_map(|(key, _)| key.strip_prefix("genre.")?.parse::<usize>().ok())
                .map(|g| GENRES[g % GENRES.len()]);
            let author = filters.iter().find_map(|(key, value)| match value {
                FieldValue::Text(name) if key == "author" => Some(title_key(name)),
                _ => None,
            });
            order.retain(|n| {
                let m = self.about(source, *n);
                let other = if *n < SOME {
                    title_key(&self.works[*n].other)
                } else {
                    String::new()
                };
                let by = title_key(m.author.as_deref().unwrap_or_default());
                (words.is_empty()
                    || words.split(' ').all(|w| title_key(&m.title).contains(w))
                    || other.contains(&words)
                    || by.contains(&words))
                    && genre.is_none_or(|g| m.genres.iter().any(|own| own == g))
                    && author.as_ref().is_none_or(|a| by.contains(a))
            });
        } else {
            // Popular works are nearly the same everywhere.
            order.sort_by_cached_key(|n| {
                Dice::of(format!("{seed}{n}")).below(1 << 20)
                    + Dice::of(format!("{source}{seed}{n}")).below(1 << 15)
            });
        }
        let from = (page.max(1) as usize - 1) * PAGE;
        let items = order
            .iter()
            .skip(from)
            .take(PAGE)
            .map(|n| self.about(source, *n))
            .collect();
        Ok(SourcePage {
            items,
            more: order.len() > from + PAGE,
        })
    }
    async fn details(
        &self,
        source: SourceId,
        manga: &SourceManga,
        ctl: &Ctl,
    ) -> Result<SourceDetails> {
        self.answer(source, ctl).await?;
        let mut d = Dice::of(format!("chapters{}{source}", manga.url));
        let count = 3 + d.below(120) as i64;
        let now = Timestamp::now().get();
        let chapters = (1..=count)
            .rev()
            .map(|n| SourceChapter {
                url: format!("{}/{n}", manga.url),
                title: if n % 5 == 0 {
                    format!("Ch. {n}: {}", FIRST[n as usize % FIRST.len()])
                } else {
                    format!("Chapter {n}")
                },
                scanlator: Some("Tideline".into()),
                uploaded: (now - (count - n) * 7 * 86_400) * 1000,
                number: n as f64,
                memo: None,
            })
            .collect();
        let description = "Everyone in the harbour knows the shop, and nobody remembers when it opened. Its new keeper is \
                           sixteen, cannot swim, and has just found a door that was not there yesterday.";
        let manga = SourceManga {
            description: Some(format!(
                "{description}\n\n{}",
                manga.description.clone().unwrap_or_default()
            )),
            ..manga.clone()
        };
        Ok(SourceDetails { manga, chapters })
    }
    async fn pages(
        &self,
        source: SourceId,
        chapter: &SourceChapter,
        first: u32,
        limit: u32,
        dir: &Path,
        arrival: &(dyn Fn(PageArrival) + Send + Sync),
        ctl: &Ctl,
    ) -> Result<u32> {
        const PAGES: u32 = 12;
        self.answer(source, ctl).await?;
        arrival(PageArrival::Count(PAGES));
        for index in first..PAGES.min(first.saturating_add(limit)) {
            let bytes = draw(&format!("{}{index}", chapter.url), 720, 1080)?;
            std::fs::write(dir.join(format!("{index}.img")), &bytes)?;
            arrival(PageArrival::Page {
                index,
                bytes: bytes.len() as u64,
            });
        }
        Ok(PAGES)
    }
    async fn cover(&self, _: SourceId, url: &str, ctl: &Ctl) -> Result<Vec<u8>> {
        self.wait(Duration::from_millis(15), ctl).await?;
        draw(url, 300, 450)
    }
    async fn filters(&self, source: SourceId, ctl: &Ctl) -> Result<Vec<Field>> {
        self.wait(Duration::from_millis(60), ctl).await?;
        if self.mood == Mood::Missing {
            return Err(Error::new(ErrorKind::Component, "made up"));
        }
        if source.0.rem_euclid(23) == 3 {
            return Ok(Vec::new());
        }
        let choice = |list: &[&str]| FieldControl::Select {
            value: 0,
            choices: list.iter().map(|s| (*s).to_owned()).collect(),
        };
        let mut fields = vec![
            field(
                "hint",
                "Filters are ignored while searching by title.",
                None,
                FieldControl::Label,
            ),
            field(
                "order",
                "Order by",
                None,
                choice(&["Popularity", "Rating", "Last update", "Title"]),
            ),
            field(
                "author",
                "Author",
                None,
                FieldControl::Text {
                    value: String::new(),
                    secret: false,
                    saved: false,
                },
            ),
            field(
                "status.0",
                "Status / Ongoing",
                None,
                FieldControl::Toggle { value: false },
            ),
            field(
                "status.1",
                "Status / Completed",
                None,
                FieldControl::Toggle { value: false },
            ),
            field(
                "status.2",
                "Status / On hiatus",
                None,
                FieldControl::Toggle { value: false },
            ),
        ];
        for (n, genre) in GENRES.iter().enumerate() {
            fields.push(field(
                &format!("genre.{n}"),
                &format!("Genres / {genre}"),
                None,
                FieldControl::Tri { value: 0 },
            ));
        }
        fields.push(field("line", "", None, FieldControl::Label));
        fields.push(field(
            "country",
            "Country",
            None,
            choice(&["Any", "Japan", "Korea", "China", "Italy"]),
        ));
        Ok(fields)
    }
}

/// Flat shapes in a few colours, different enough to tell neighbours apart.
fn shapes(seed: &str, w: u32, h: u32) -> image::RgbImage {
    let mut d = Dice::of(seed);
    let color = |hue: f32, s: f32, v: f32| {
        let f = |n: f32| {
            let k = (n + hue / 60.) % 6.;
            ((v - v * s * k.min(4. - k).clamp(0., 1.)) * 255.) as u8
        };
        image::Rgb([f(5.), f(3.), f(1.)])
    };
    let hue = d.below(360) as f32;
    let ground = color(
        hue,
        0.3 + d.below(50) as f32 / 100.,
        0.3 + d.below(60) as f32 / 100.,
    );
    let mut out = image::RgbImage::from_pixel(w, h, ground);
    for _ in 0..4 + d.below(4) {
        let turn = [0., 30., 180., 210.][d.below(4)];
        let tone = color(
            (hue + turn) % 360.,
            d.below(90) as f32 / 100.,
            0.3 + d.below(70) as f32 / 100.,
        );
        let (cx, cy) = (d.below(w as usize) as i32, d.below(h as usize) as i32);
        let r = (w / 10) as i32 + d.below(w as usize * 2 / 5) as i32;
        let round = d.below(3) > 0;
        for y in (cy - r).max(0)..(cy + r).min(h as i32) {
            for x in (cx - r).max(0)..(cx + r).min(w as i32) {
                if !round || (x - cx).pow(2) + (y - cy).pow(2) < r * r {
                    out.put_pixel(x as u32, y as u32, tone);
                }
            }
        }
    }
    out
}
fn draw(seed: &str, w: u32, h: u32) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    shapes(seed, w, h)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .map_err(|e| Error::from_cause(ErrorKind::Internal, e))?;
    Ok(bytes)
}
/// A picture for an address nobody can reach.
pub fn picture(url: &str, side: u32) -> Result<Picture> {
    let (w, h) = if url.contains("icon") {
        (side, side)
    } else {
        (side * 2 / 3, side)
    };
    sumiya_reader::decode_scaled(&draw(url, w.max(8), h.max(8))?, side)
}

/// A public catalogue on this computer, for [`sumiya_metadata::AniList::at`]. Returns its
/// address.
pub fn catalogue(exec: &sumiya_exec::Exec) -> Result<String> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let address = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
    exec.service("made-up catalogue", move |stop| async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        loop {
            let (mut stream, _) = tokio::select! {
                () = stop.cancelled() => return,
                Ok(next) = listener.accept() => next,
            };
            tokio::spawn(async move {
                let mut asked = Vec::new();
                let mut buffer = [0; 8192];
                // The question comes in one or two pieces, the length in the head.
                while let Ok(n) = stream.read(&mut buffer).await {
                    asked.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&asked);
                    let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                        let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok());
                        body.len() >= length.unwrap_or(0)
                    });
                    if whole || n == 0 {
                        break;
                    }
                }
                let body = answer(&String::from_utf8_lossy(&asked)).to_string();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body.as_bytes()).await;
            });
        }
    });
    Ok(address)
}
fn answer(asked: &str) -> serde_json::Value {
    use serde_json::{Value, json};
    let body: Value = asked
        .split_once("\r\n\r\n")
        .and_then(|(_, b)| serde_json::from_str(b).ok())
        .unwrap_or_default();
    let query = body["query"].as_str().unwrap_or_default();
    let entry = |n: usize| {
        let w = work(n);
        let mut d = Dice::of(format!("entry{n}"));
        json!({
            "id": n + 1, "type": "MANGA", "title": {"english": w.title, "romaji": w.other}, "synonyms": [],
            "format": "MANGA", "status": if w.status == 2 { "FINISHED" } else { "RELEASING" }, "countryOfOrigin": "JP",
            "isAdult": false, "startDate": {"year": 1994 + d.below(32)}, "chapters": 20 + d.below(180), "genres": w.genres,
            "averageScore": 55 + d.below(42), "popularity": d.below(200_000), "siteUrl": format!("https://example.org/{n}"),
            "description": "Everyone in the harbour knows the shop, and nobody remembers when it opened. Its new keeper is sixteen, cannot swim, and has just found a door that was not there yesterday.",
            "coverImage": {"extraLarge": format!("https://example.org/cover/{n}")},
            "staff": {"edges": [{"role": "Story & Art", "node": {"name": {"full": w.author}}}]},
        })
    };
    if query.contains("GenreCollection") {
        return json!({"data": {"GenreCollection": GENRES}});
    }
    let v = &body["variables"];
    if let Some(id) = v["id"].as_u64() {
        let mut one = entry(id as usize - 1);
        let near: Vec<Value> = (1..13)
            .map(|n| json!({"mediaRecommendation": entry((id as usize * 31 + n * 17) % SOME)}))
            .collect();
        one["recommendations"] = json!({"nodes": near});
        return json!({"data": {"Media": one}});
    }
    let page = v["page"].as_u64().unwrap_or(1) as usize - 1;
    let list: Vec<Value> = if let Some(words) = v["search"].as_str() {
        let mut one = entry(Dice::of(words).below(SOME));
        // Whatever the reader has is in the catalogue too.
        one["title"] = json!({"english": words});
        vec![one]
    } else {
        let mut d = Dice::of(format!("{}{}", v["sort"], v["genre"]));
        let from = d.below(SOME);
        (0..30)
            .map(|n| entry((from + (page * 30 + n) * 13) % SOME))
            .collect()
    };
    json!({"data": {"Page": {"pageInfo": {"hasNextPage": page < 4}, "media": list}}})
}

/// Rows of repositories, extensions and sources in a profile that has none of these.
/// `installed` counts sources, not extensions.
pub fn fill(db: &Database, catalogue: usize, installed: usize) -> Result<()> {
    let now = Timestamp::now().get();
    db.write(|tx| {
        for (id, name, url) in [
            (101, "Open Shelf", "https://example.org/shelf/index.pb"),
            (102, "Tideline", "https://tideline.example.org/repo/index.pb"),
        ] {
            tx.execute(
                "INSERT INTO repo(id,url,fingerprint,validators,catalog,name,refreshed) VALUES(?,?,?,'{}','{}',?,?)",
                params![id, url, digest(url.as_bytes()), name, now - i64::from(id - 100) * 7200],
            )?;
        }
        let mut sources = 0;
        for n in 0..catalogue {
            let mut d = Dice::of(format!("extension{n}"));
            let base = NAMES[n % NAMES.len()];
            let name = match n / NAMES.len() {
                0 => base.to_owned(),
                k => format!("{base} {}", SECOND[(k * 7 + n) % SECOND.len()]),
            };
            let package = format!("org.example.extension.n{n}");
            let repo = if n % 9 == 8 { 102 } else { 101 };
            let several = n % 6 == 1;
            let tongues: Vec<&str> = if several { TONGUES.to_vec() } else { vec![TONGUES[d.below(TONGUES.len())]] };
            let list: Vec<serde_json::Value> = tongues
                .iter()
                .enumerate()
                .map(|(k, l)| {
                    let id = 1000 + n * 10 + k;
                    serde_json::json!({"id": id, "name": name, "language": l, "url": format!("https://{}.example.org", title_key(&name).replace(' ', "-"))})
                })
                .collect();
            let warning = [1, 1, 1, 2, 3, 0][d.below(6)];
            let version = 3 + d.below(60) as i64;
            tx.execute(
                "INSERT INTO catalog_entry(repo,package,name,version,version_name,lib,warning,apk_url,jar_url,icon_url,sources)
                 VALUES(?,?,?,?,?,?,?,'https://example.org/a.apk',NULL,?,?)",
                params![
                    repo,
                    package,
                    name,
                    version,
                    format!("1.6.{version}"),
                    if n % 37 == 36 { "1.7" } else { "1.6" },
                    warning,
                    format!("https://example.org/icon/{n}.png"),
                    serde_json::to_string(&list)?
                ],
            )?;
            if sources >= installed {
                continue;
            }
            // Some are a version behind, some can go back.
            let have = version - i64::from(n % 5 == 2);
            tx.execute(
                "INSERT INTO install(package,repo,version,hash,classes,sources,name,version_name,lib,warning,pinned,installed)
                 VALUES(?,?,?,?,'X','[]',?,?,'1.6',?,?,?)",
                params![package, repo, have, digest(package.as_bytes()), name, format!("1.6.{have}"), warning, n % 11 == 10, now - 86_400 * n as i64],
            )?;
            if n % 4 == 0 {
                tx.execute(
                    "INSERT INTO predecessor(package,repo,version,hash,classes,sources,version_name) VALUES(?,?,?,?,'X','[]',?)",
                    params![package, repo, have - 1, digest(format!("{package}-").as_bytes()), format!("1.6.{}", have - 1)],
                )?;
            }
            for (k, l) in tongues.iter().enumerate() {
                if sources >= installed {
                    break;
                }
                sources += 1;
                let id = (1000 + n * 10 + k) as i64;
                tx.execute(
                    "INSERT INTO source(id,package,name,language,configurable,latest) VALUES(?,?,?,?,?,?)",
                    params![id, package, name, l, id % 3 != 0, id % 7 != 0],
                )?;
                if n % 3 == 2 {
                    continue;
                }
                let manner = id % 23;
                let bad = matches!(manner, 5 | 12 | 15);
                let error = match manner {
                    5 => Some("error-source-down"),
                    12 => Some("error-challenge"),
                    15 => Some("error-rate-limited-for"),
                    _ => None,
                };
                tx.execute(
                    "INSERT INTO source_state(source,favorite,enabled,position,last_success,last_failure,last_error,latency_ms,successes,failures)
                     VALUES(?,?,?,?,?,?,?,?,?,?)",
                    params![
                        id,
                        n < 2 && k == 0,
                        n % 13 != 12,
                        n as i64 + 1,
                        now - 3600 * (1 + n as i64) - if bad { 900_000 } else { 0 },
                        bad.then_some(now - 1800),
                        error,
                        if manner == 9 { 7000 } else { 80 + d.below(700) as i64 },
                        20 + d.below(300) as i64,
                        if bad { 9 } else { d.below(4) as i64 }
                    ],
                )?;
            }
        }
        Ok(())
    })
}

impl App {
    pub(crate) fn fake(&self) -> Option<&Fake> {
        self.0.online.fake.as_deref()
    }
}
