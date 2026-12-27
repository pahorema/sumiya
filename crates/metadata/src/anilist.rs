//! The public catalogue of AniList, read without an account.
//!
//! Limits, from the documentation of the service (read in December 2026): 90 requests a
//! minute, 30 while it is "degraded", as it has been for long, plus a limiter for bursts
//! that is not quantified. After a 429 nothing may be sent until `Retry-After` has gone
//! by, and clients that ignore it are blocked. Collecting data in bulk is forbidden, so
//! only what someone looks at is asked for, and answers are kept for a while.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{
    ContentKind, Ctl, Day, Error, ErrorKind, Publication, Result, Settings, Timestamp, digest,
    ensure,
};
use sumiya_database::{Database, OptionalExtension, params};
use sumiya_diagnostics::{Counter, Metric};
use sumiya_exec::Exec;

const ENDPOINT: &str = "https://graphql.anilist.co";
/// Well below the 30 a minute promised, because progress tracking asks the same service
/// from the same address.
const PER_MINUTE: usize = 18;
/// Between two requests, for the limiter of bursts.
const GAP: Duration = Duration::from_millis(400);
/// Someone who waits longer than this is told instead.
const PATIENCE: Duration = Duration::from_secs(12);
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: usize = 4 << 20;
const PAGE: u32 = 30;
const HOUR: i64 = 3600;
/// Answers this old are thrown away even when nothing fresher can be had.
const KEEP: i64 = 60 * 24 * HOUR;

/// Who wants to know. Nothing is asked in the background unless the settings allow it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    ByReader,
    /// The reader explicitly asked for a fresh answer.
    Refresh,
    InBackground,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Titles {
    pub romaji: Option<String>,
    pub english: Option<String>,
    pub native: Option<String>,
}
impl Titles {
    /// English, else Latin letters, else the original.
    pub fn best(&self) -> &str {
        [&self.english, &self.romaji, &self.native]
            .into_iter()
            .flatten()
            .next()
            .map_or("", String::as_str)
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    #[default]
    Unknown,
    Manga,
    Novel,
    OneShot,
    /// An anime, among the relations.
    Animation,
}
/// Enough to show a tile.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Brief {
    pub id: i64,
    pub titles: Titles,
    pub format: Format,
    pub publication: Publication,
    pub kind: ContentKind,
    pub year: Option<i32>,
    pub cover: Option<String>,
    /// Main colour of the cover, `0xRRGGBB`.
    pub tint: Option<u32>,
    /// 0 to 100.
    pub score: Option<u8>,
    pub adult: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub native: Option<String>,
    /// As the catalogue puts it: "Story & Art".
    pub role: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicTag {
    pub name: String,
    /// How much of the work it describes, percent.
    pub rank: u8,
    pub spoiler: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelationKind {
    Prequel,
    Sequel,
    Parent,
    SideStory,
    SpinOff,
    Alternative,
    Adaptation,
    Source,
    Compilation,
    Other,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Relation {
    pub kind: RelationKind,
    pub entry: Brief,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub brief: Brief,
    pub myanimelist: Option<i64>,
    pub synonyms: Vec<String>,
    /// Plain text.
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub tags: Vec<TopicTag>,
    pub staff: Vec<Person>,
    pub chapters: Option<u32>,
    pub volumes: Option<u32>,
    pub banner: Option<String>,
    pub popularity: u32,
    /// The page to open in a browser.
    pub page: String,
    /// Only for an entry asked for by its identifier, like the recommendations.
    pub relations: Vec<Relation>,
    pub recommendations: Vec<Brief>,
}
impl Entry {
    /// Names of those who wrote it, then of those who drew it.
    pub fn authors(&self) -> Vec<&str> {
        self.credited(&[
            "story & art",
            "story",
            "original creator",
            "original story",
            "writer",
        ])
    }
    pub fn artists(&self) -> Vec<&str> {
        self.credited(&[
            "story & art",
            "art",
            "illustration",
            "illustrator",
            "character design",
        ])
    }
    fn credited(&self, roles: &[&str]) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for role in roles {
            // "Art (vols 1-3)" is still art, "Art assistance" is not.
            let plain = |r: &str| {
                r.split('(')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase()
            };
            for p in self.staff.iter().filter(|p| plain(&p.role) == *role) {
                if !out.contains(&p.name.as_str()) {
                    out.push(&p.name);
                }
            }
        }
        out
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntryPage {
    pub items: Vec<Entry>,
    pub more: bool,
}
/// The lists of the page where new works are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Discover {
    Trending,
    Popular,
    /// Best scores.
    Top,
    /// Started lately.
    New,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Pace {
    sent: VecDeque<Instant>,
    closed: Arc<Mutex<Option<Instant>>>,
}
impl Pace {
    /// How long to wait before sending; books the request when that is nothing.
    fn book(&mut self, now: Instant) -> Duration {
        if let Some(until) = lock(&self.closed).filter(|u| *u > now) {
            return until - now;
        }
        while self
            .sent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            self.sent.pop_front();
        }
        if self.sent.len() >= PER_MINUTE {
            return Duration::from_secs(60) - now.duration_since(self.sent[0]);
        }
        if let Some(last) = self
            .sent
            .back()
            .map(|t| now.duration_since(*t))
            .filter(|d| *d < GAP)
        {
            return GAP - last;
        }
        self.sent.push_back(now);
        Duration::ZERO
    }
}

/// Cheap to clone. Share one, so that everyone keeps to the same limit.
#[derive(Clone)]
pub struct AniList(Arc<Inner>);
struct Inner {
    client: reqwest::Client,
    endpoint: String,
    db: Database,
    exec: Exec,
    pace: Mutex<Pace>,
    settings: Arc<dyn Fn() -> Arc<Settings> + Send + Sync>,
}

const FIELDS: &str = "id idMal title{romaji english native} synonyms format status countryOfOrigin isAdult
 startDate{year} chapters volumes genres averageScore popularity description(asHtml:false) siteUrl bannerImage
 coverImage{extraLarge large color} tags{name rank isMediaSpoiler isGeneralSpoiler}
 staff(sort:RELEVANCE,perPage:8){edges{role node{name{full native}}}}";
const BRIEF: &str =
    "id type title{romaji english native} format status countryOfOrigin isAdult startDate{year}
 averageScore coverImage{extraLarge large color}";

impl AniList {
    pub fn new(
        db: Database,
        exec: Exec,
        settings: Arc<dyn Fn() -> Arc<Settings> + Send + Sync>,
        closed: Arc<Mutex<Option<Instant>>>,
    ) -> Result<Self> {
        Self::at(ENDPOINT, db, exec, settings, closed)
    }
    /// The service at another address. Only for tests, which run one on this computer.
    #[doc(hidden)]
    pub fn at(
        endpoint: &str,
        db: Database,
        exec: Exec,
        settings: Arc<dyn Fn() -> Arc<Settings> + Send + Sync>,
        closed: Arc<Mutex<Option<Instant>>>,
    ) -> Result<Self> {
        let local = endpoint.starts_with("http://127.0.0.1:");
        ensure!(
            local || endpoint.starts_with("https://"),
            Invalid,
            "the address is not encrypted"
        );
        let client = reqwest::Client::builder()
            .https_only(!local)
            .user_agent(concat!("Sumiya/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| Error::from_cause(ErrorKind::Internal, e))?;
        Ok(Self(Arc::new(Inner {
            client,
            endpoint: endpoint.to_owned(),
            db,
            exec,
            pace: Mutex::new(Pace {
                closed,
                sent: VecDeque::new(),
            }),
            settings,
        })))
    }

    /// Search by any name. Works for adults are left out unless asked for.
    pub async fn search(
        &self,
        name: &str,
        adult: bool,
        page: u32,
        asked: Asked,
        ctl: &Ctl,
    ) -> Result<EntryPage> {
        let name = name.trim();
        if name.is_empty() {
            return Ok(EntryPage::default());
        }
        let query = format!(
            "query($search:String,$page:Int,$perPage:Int,$adult:Boolean){{Page(page:$page,perPage:$perPage){{pageInfo{{hasNextPage}}
             media(search:$search,type:MANGA,isAdult:$adult,sort:SEARCH_MATCH){{{FIELDS}}}}}}}"
        );
        let mut variables = json!({"search":name,"page":page.max(1),"perPage":PAGE});
        if !adult {
            variables["adult"] = false.into();
        }
        self.page(&query, variables, 24 * HOUR, asked, ctl).await
    }
    /// Everything about one work, with what it is related to and what its readers like.
    pub async fn entry(&self, id: i64, asked: Asked, ctl: &Ctl) -> Result<Entry> {
        let query = format!(
            "query($id:Int){{Media(id:$id,type:MANGA){{{FIELDS} relations{{edges{{relationType(version:2) node{{{BRIEF}}}}}}}
             recommendations(sort:RATING_DESC,perPage:20){{nodes{{mediaRecommendation{{{BRIEF}}}}}}}}}}}"
        );
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "Media")]
            media: Option<RawMedia>,
        }
        let data: Data = self
            .ask(&query, json!({"id":id}), 7 * 24 * HOUR, asked, ctl)
            .await?;
        data.media
            .map(RawMedia::into_entry)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, format!("entry {id}")))
    }
    /// One of the lists, of one genre or of all.
    pub async fn discover(
        &self,
        list: Discover,
        genre: Option<&str>,
        page: u32,
        asked: Asked,
        ctl: &Ctl,
    ) -> Result<EntryPage> {
        let query = format!(
            "query($page:Int,$perPage:Int,$sort:[MediaSort],$genre:String,$status:MediaStatus,$before:FuzzyDateInt,$after:FuzzyDateInt)
             {{Page(page:$page,perPage:$perPage){{pageInfo{{hasNextPage}} media(type:MANGA,isAdult:false,format_not:NOVEL,
             sort:$sort,genre:$genre,status:$status,startDate_lesser:$before,startDate_greater:$after){{{FIELDS}}}}}}}"
        );
        // Values that are not wanted must be missing: null would be searched for.
        let mut variables = json!({"page":page.max(1),"perPage":PAGE});
        variables["sort"] = match list {
            Discover::Trending => json!(["TRENDING_DESC", "POPULARITY_DESC"]),
            Discover::Popular => json!(["POPULARITY_DESC"]),
            Discover::Top => json!(["SCORE_DESC"]),
            Discover::New => {
                let today = Timestamp::now().day(0);
                variables["before"] = fuzzy(today.plus(1)).into();
                variables["after"] = fuzzy(today.plus(-180)).into();
                variables["status"] = "RELEASING".into();
                json!(["START_DATE_DESC", "POPULARITY_DESC"])
            }
        };
        if let Some(genre) = genre {
            variables["genre"] = genre.into();
        }
        self.page(&query, variables, 6 * HOUR, asked, ctl).await
    }
    /// The genres [`Self::discover`] accepts.
    pub async fn genres(&self, asked: Asked, ctl: &Ctl) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "GenreCollection")]
            genres: Vec<Option<String>>,
        }
        let data: Data = self
            .ask(
                "query{GenreCollection}",
                json!({}),
                30 * 24 * HOUR,
                asked,
                ctl,
            )
            .await?;
        // Not something to offer among the others.
        Ok(data
            .genres
            .into_iter()
            .flatten()
            .filter(|g| g != "Hentai")
            .collect())
    }

    async fn page(
        &self,
        query: &str,
        variables: Value,
        ttl: i64,
        asked: Asked,
        ctl: &Ctl,
    ) -> Result<EntryPage> {
        #[derive(Deserialize)]
        struct Data {
            #[serde(rename = "Page")]
            page: RawPage,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct RawPage {
            page_info: Option<PageInfo>,
            #[serde(default)]
            media: Vec<Option<RawMedia>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct PageInfo {
            has_next_page: Option<bool>,
        }
        let data: Data = self.ask(query, variables, ttl, asked, ctl).await?;
        Ok(EntryPage {
            more: data
                .page
                .page_info
                .and_then(|i| i.has_next_page)
                .unwrap_or(false),
            items: data
                .page
                .media
                .into_iter()
                .flatten()
                .map(RawMedia::into_entry)
                .collect(),
        })
    }

    /// Answer from the cache while it is fresh, else from the service. When the service
    /// cannot be reached an old answer is better than none.
    async fn ask<T: for<'a> Deserialize<'a>>(
        &self,
        query: &str,
        variables: Value,
        ttl: i64,
        asked: Asked,
        ctl: &Ctl,
    ) -> Result<T> {
        let body = serde_json::to_vec(&json!({"query":query,"variables":variables}))?;
        let key = format!("anilist:{}", digest(&body));
        let (db, k) = (self.0.db.clone(), key.clone());
        let saved = self
            .0
            .exec
            .disk(ctl, move || {
                db.read(|db| {
                    Ok(db
                        .prepare_cached("SELECT body,expires FROM http_cache WHERE url=?")?
                        .query_row([&k], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
                        .optional()?)
                })
            })
            .await?;
        let now = Timestamp::now().get();
        let parse = |raw: &[u8]| {
            serde_json::from_slice::<Answer<T>>(raw)
                .ok()
                .and_then(|a| a.data)
        };
        let old = match saved {
            Some((raw, expires)) => {
                let value = parse(&raw);
                if asked != Asked::Refresh
                    && expires > now
                    && let Some(value) = value
                {
                    return Ok(value);
                }
                value
            }
            None => None,
        };
        let settings = &(self.0.settings)().network;
        if settings.offline {
            return old.ok_or_else(|| Error::new(ErrorKind::Offline, "offline mode is on"));
        }
        if asked == Asked::InBackground && !settings.catalogues {
            return old.ok_or_else(|| {
                Error::new(
                    ErrorKind::Permission,
                    "catalogues are only asked on request",
                )
                .key("error-catalogue-off")
            });
        }
        let raw = match self.send(body, ctl).await {
            Ok(raw) => raw,
            Err(e) if e.kind().is_transient() => match old {
                Some(value) => {
                    tracing::info!("using an old answer of the catalogue: {e}");
                    return Ok(value);
                }
                None => return Err(e),
            },
            Err(e) => return Err(e),
        };
        let answer: Answer<T> = serde_json::from_slice(&raw)
            .map_err(|e| Error::from(e).context("answer of the catalogue"))?;
        let Some(value) = answer.data else {
            return Err(answer.errors.first().map_or_else(
                || Error::new(ErrorKind::Corrupt, "an empty answer of the catalogue"),
                |e| refusal(e.status.unwrap_or(0), &e.message),
            ));
        };
        let db = self.0.db.clone();
        let store = move || {
            db.write(|tx| {
                tx.execute(
                    "DELETE FROM http_cache WHERE url>='anilist:' AND url<'anilist;' AND fetched<?",
                    [now - KEEP],
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO http_cache(url,fetched,expires,body) VALUES(?,?,?,?)",
                    params![key, now, now + ttl, raw],
                )?;
                Ok(())
            })
        };
        if let Err(e) = self.0.exec.disk(ctl, store).await {
            tracing::warn!("keeping an answer of the catalogue: {e:#}");
        }
        Ok(value)
    }

    async fn turn(&self, ctl: &Ctl) -> Result<()> {
        loop {
            let wait = lock(&self.0.pace).book(Instant::now());
            if wait.is_zero() {
                return Ok(());
            }
            if wait > PATIENCE {
                return Err(busy(wait));
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
            }
        }
    }
    async fn send(&self, body: Vec<u8>, ctl: &Ctl) -> Result<Vec<u8>> {
        self.turn(ctl).await?;
        let _timer = Metric::Http.timer();
        let work = async {
            let mut response = self
                .0
                .client
                .post(&self.0.endpoint)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .body(body)
                .send()
                .await
                .map_err(network)?;
            let status = response.status().as_u16();
            if status == 429 {
                let seconds = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .unwrap_or(60)
                    .clamp(1, 3600);
                let wait = Duration::from_secs(seconds);
                let pace = lock(&self.0.pace);
                let mut closed = lock(&pace.closed);
                *closed = (*closed).max(Some(Instant::now() + wait));
                return Err(busy(wait));
            }
            let mut raw = Vec::new();
            while let Some(part) = response.chunk().await.map_err(network)? {
                ensure!(
                    raw.len() + part.len() <= MAX_BODY,
                    Corrupt,
                    "the answer is too large"
                );
                raw.extend_from_slice(&part);
            }
            Counter::BytesDownloaded.add(raw.len() as u64);
            if status != 200 {
                let said = serde_json::from_slice::<Answer<Value>>(&raw)
                    .ok()
                    .and_then(|a| a.errors.into_iter().next())
                    .map_or_else(|| format!("status {status}"), |e| e.message);
                return Err(refusal(status, &said));
            }
            Ok(raw)
        };
        tokio::select! {
            result = work => result,
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
        }
    }
}

fn fuzzy(day: Day) -> i64 {
    let (y, m, d) = day.civil();
    i64::from(y) * 10_000 + i64::from(m) * 100 + i64::from(d)
}
fn busy(wait: Duration) -> Error {
    Error::new(
        ErrorKind::RateLimited,
        format!("the catalogue wants a pause of {} s", wait.as_secs()),
    )
    .key("error-catalogue-busy")
    .arg("seconds", wait.as_secs().max(1))
}
fn refusal(status: u16, message: &str) -> Error {
    let message: String = message.chars().take(200).collect();
    let detail = format!("the catalogue answered {status}: {message}");
    match status {
        404 => Error::new(ErrorKind::NotFound, detail),
        429 => busy(Duration::from_secs(60)),
        // How the service says that it is closed for repairs.
        403 | 500..=599 => Error::new(ErrorKind::Network, detail).key("error-catalogue-down"),
        400 => Error::new(ErrorKind::Internal, detail),
        _ => Error::new(ErrorKind::Network, detail),
    }
}
fn network(e: reqwest::Error) -> Error {
    let kind = if e.is_timeout() {
        ErrorKind::Timeout
    } else {
        ErrorKind::Network
    };
    Error::from_cause(kind, e.without_url())
}

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<RawError>,
}
#[derive(Deserialize)]
struct RawError {
    #[serde(default)]
    message: String,
    status: Option<u16>,
}

// The service leaves out or nulls almost anything.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawMedia {
    id: i64,
    id_mal: Option<i64>,
    #[serde(rename = "type")]
    medium: Option<String>,
    title: Option<RawTitle>,
    synonyms: Option<Vec<Option<String>>>,
    format: Option<String>,
    status: Option<String>,
    country_of_origin: Option<String>,
    is_adult: Option<bool>,
    start_date: Option<RawDate>,
    chapters: Option<u32>,
    volumes: Option<u32>,
    genres: Option<Vec<Option<String>>>,
    average_score: Option<u8>,
    popularity: Option<u32>,
    description: Option<String>,
    site_url: Option<String>,
    banner_image: Option<String>,
    cover_image: Option<RawCover>,
    tags: Option<Vec<Option<RawTag>>>,
    staff: Option<Edges<RawStaff>>,
    relations: Option<Edges<RawRelation>>,
    recommendations: Option<Nodes>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct RawTitle {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
}
#[derive(Deserialize)]
struct RawDate {
    year: Option<i32>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawCover {
    extra_large: Option<String>,
    large: Option<String>,
    color: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RawTag {
    name: String,
    rank: Option<u8>,
    is_media_spoiler: Option<bool>,
    is_general_spoiler: Option<bool>,
}
#[derive(Deserialize)]
struct Edges<T> {
    edges: Option<Vec<Option<T>>>,
}
#[derive(Deserialize)]
struct RawStaff {
    role: Option<String>,
    node: Option<RawPerson>,
}
#[derive(Deserialize)]
struct RawPerson {
    name: Option<RawName>,
}
#[derive(Deserialize)]
struct RawName {
    full: Option<String>,
    native: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRelation {
    relation_type: Option<String>,
    node: Option<RawMedia>,
}
#[derive(Deserialize)]
struct Nodes {
    nodes: Option<Vec<Option<RawRecommendation>>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawRecommendation {
    media_recommendation: Option<RawMedia>,
}

fn some(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}
/// Pictures are fetched later, so their addresses must be safe to follow.
fn picture(s: Option<String>) -> Option<String> {
    some(s).filter(|s| s.starts_with("https://") && s.len() < 2048)
}
impl RawMedia {
    fn brief(&mut self) -> Brief {
        let title = self.title.take().unwrap_or_default();
        let cover = self.cover_image.take().unwrap_or_default();
        let format = match (self.medium.as_deref(), self.format.as_deref()) {
            (Some("ANIME"), _) => Format::Animation,
            (_, Some("MANGA")) => Format::Manga,
            (_, Some("NOVEL")) => Format::Novel,
            (_, Some("ONE_SHOT")) => Format::OneShot,
            _ => Format::Unknown,
        };
        Brief {
            id: self.id,
            titles: Titles {
                romaji: some(title.romaji),
                english: some(title.english),
                native: some(title.native),
            },
            format,
            publication: match self.status.as_deref() {
                Some("RELEASING") => Publication::Ongoing,
                Some("FINISHED") => Publication::Completed,
                Some("CANCELLED") => Publication::Cancelled,
                Some("HIATUS") => Publication::Hiatus,
                _ => Publication::Unknown,
            },
            kind: match (format, self.country_of_origin.as_deref()) {
                (Format::Novel, _) => ContentKind::Novel,
                (_, Some("JP")) => ContentKind::Manga,
                (_, Some("KR")) => ContentKind::Manhwa,
                (_, Some("CN" | "TW" | "HK")) => ContentKind::Manhua,
                _ => ContentKind::Unknown,
            },
            year: self.start_date.as_ref().and_then(|d| d.year),
            cover: picture(cover.extra_large).or_else(|| picture(cover.large)),
            tint: cover
                .color
                .and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok())
                .filter(|c| *c <= 0xff_ffff),
            score: self.average_score.map(|s| s.min(100)),
            adult: self.is_adult.unwrap_or(false),
        }
    }
    fn into_entry(mut self) -> Entry {
        let brief = self.brief();
        Entry {
            myanimelist: self.id_mal,
            synonyms: self
                .synonyms
                .unwrap_or_default()
                .into_iter()
                .filter_map(some)
                .collect(),
            description: some(self.description)
                .map(|d| plain(&d))
                .filter(|d| !d.is_empty()),
            genres: self
                .genres
                .unwrap_or_default()
                .into_iter()
                .filter_map(some)
                .collect(),
            tags: self
                .tags
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .map(|t| TopicTag {
                    spoiler: t.is_media_spoiler.unwrap_or(false)
                        || t.is_general_spoiler.unwrap_or(false),
                    rank: t.rank.unwrap_or(0).min(100),
                    name: t.name,
                })
                .collect(),
            staff: self
                .staff
                .and_then(|s| s.edges)
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let name = e.node?.name?;
                    Some(Person {
                        native: some(name.native),
                        name: some(name.full)?,
                        role: e.role.unwrap_or_default(),
                    })
                })
                .collect(),
            chapters: self.chapters.filter(|n| *n > 0),
            volumes: self.volumes.filter(|n| *n > 0),
            banner: picture(self.banner_image),
            popularity: self.popularity.unwrap_or(0),
            page: some(self.site_url)
                .filter(|u| u.starts_with("https://anilist.co/"))
                .unwrap_or_else(|| format!("https://anilist.co/manga/{}", brief.id)),
            relations: self
                .relations
                .and_then(|r| r.edges)
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let kind = match e.relation_type.as_deref() {
                        Some("PREQUEL") => RelationKind::Prequel,
                        Some("SEQUEL") => RelationKind::Sequel,
                        Some("PARENT") => RelationKind::Parent,
                        Some("SIDE_STORY") => RelationKind::SideStory,
                        Some("SPIN_OFF") => RelationKind::SpinOff,
                        Some("ALTERNATIVE") => RelationKind::Alternative,
                        Some("ADAPTATION") => RelationKind::Adaptation,
                        Some("SOURCE") => RelationKind::Source,
                        Some("COMPILATION" | "CONTAINS") => RelationKind::Compilation,
                        _ => RelationKind::Other,
                    };
                    Some(Relation {
                        kind,
                        entry: e.node?.brief(),
                    })
                })
                .collect(),
            recommendations: self
                .recommendations
                .and_then(|r| r.nodes)
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .filter_map(|n| Some(n.media_recommendation?.brief()))
                .collect(),
            brief,
        }
    }
}

/// Text without the tags, the entities and the hidden spoilers of the catalogue.
fn plain(raw: &str) -> String {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find("~!") {
        text.push_str(&rest[..at]);
        // A spoiler nobody closed hides everything after it.
        rest = rest[at..]
            .find("!~")
            .map_or("", |end| &rest[at + end + 2..]);
    }
    text.push_str(rest);
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '<' => {
                let Some(len) = text[at..].find('>').filter(|l| *l < 200) else {
                    out.push(c);
                    continue;
                };
                let tag = text[at + 1..at + len]
                    .trim_start_matches('/')
                    .to_ascii_lowercase();
                if tag.starts_with("br") || tag == "p" {
                    out.push('\n');
                }
                while chars.as_str().len() > text.len() - at - len - 1 {
                    chars.next();
                }
            }
            '&' => {
                let entity = text[at + 1..]
                    .find(';')
                    .filter(|l| *l <= 8)
                    .map(|l| &text[at + 1..at + 1 + l]);
                let decoded = entity.and_then(|e| match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    "mdash" => Some('—'),
                    "ndash" => Some('–'),
                    "hellip" => Some('…'),
                    "rsquo" => Some('’'),
                    "lsquo" => Some('‘'),
                    "ldquo" => Some('“'),
                    "rdquo" => Some('”'),
                    "eacute" => Some('é'),
                    _ => {
                        let n = e.strip_prefix('#')?;
                        let code = match n.strip_prefix(['x', 'X']) {
                            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                            None => n.parse().ok()?,
                        };
                        char::from_u32(code).filter(|c| !c.is_control())
                    }
                });
                match (decoded, entity) {
                    (Some(d), Some(e)) => {
                        out.push(d);
                        for _ in 0..e.chars().count() + 1 {
                            chars.next();
                        }
                    }
                    _ => out.push(c),
                }
            }
            c => out.push(c),
        }
    }
    let mut lines: Vec<&str> = Vec::new();
    for line in out.lines().map(str::trim) {
        if !line.is_empty() || lines.last().is_some_and(|l| !l.is_empty()) {
            lines.push(line);
        }
    }
    lines.join("\n").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn descriptions_become_text() {
        assert_eq!(
            plain(
                "Guts &amp; <i>Griffith</i>.<br><br>\n<br>Second&#039;s line ~!He dies!~ &mdash; end &bogus; 1 < 2"
            ),
            "Guts & Griffith.\n\nSecond's line  — end &bogus; 1 < 2"
        );
        assert_eq!(plain("a ~!never closed"), "a");
    }
    proptest! {
        #[test]
        fn any_description_is_safe(raw in "(\\PC|<|>|&|;|~!|!~|#){0,60}") {
            let _ = plain(&raw);
        }
    }
    #[test]
    fn pacing() {
        let mut pace = Pace::default();
        let start = Instant::now();
        assert_eq!(pace.book(start), Duration::ZERO);
        assert_eq!(pace.book(start), GAP);
        let mut now = start;
        for _ in 1..PER_MINUTE {
            now += GAP;
            assert_eq!(pace.book(now), Duration::ZERO);
        }
        now += GAP;
        let wait = pace.book(now);
        assert!(wait > Duration::from_secs(40) && wait < Duration::from_secs(60));
        assert_eq!(pace.book(now + wait), Duration::ZERO);
        *lock(&pace.closed) = Some(now + Duration::from_secs(200));
        assert_eq!(
            pace.book(now + Duration::from_secs(100)),
            Duration::from_secs(100)
        );
    }
    #[test]
    fn credits() {
        let person = |name: &str, role: &str| Person {
            name: name.into(),
            native: None,
            role: role.into(),
        };
        let e = Entry {
            staff: vec![
                person("Assistant", "Art Assistance"),
                person("Drawer", "Art (vols 1-3)"),
                person("Writer", "Story"),
                person("Both", "Story & Art"),
            ],
            ..Entry::default()
        };
        assert_eq!(e.authors(), ["Both", "Writer"]);
        assert_eq!(e.artists(), ["Both", "Drawer"]);
        assert_eq!(fuzzy(Day::from_civil(2026, 2, 3)), 20_260_203);
    }
}
