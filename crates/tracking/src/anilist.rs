//! AniList: one GraphQL address, tokens that live a year and cannot be renewed.
use crate::{
    Endpoints, Tracker,
    http::{Http, endpoint, form, json, refuse},
    model::{Change, Entry, RemoteTitle, ScoreScale, Service, Tracked},
    oauth::{Attempt, Client, Grant, Tokens, token},
};
use reqwest::Method;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sumiya_core::{
    Context, Ctl, Day, Error, ErrorKind, Publication, ReadingState, Result, Timestamp, bail, ensure,
};

/// The API allows 90 requests a minute and says so with every answer; while it is
/// "degraded" the documentation promises only 30.
// The public catalogue asks from the same address, 18 times a minute at most.
const PER_MINUTE: u32 = 12;
const CHUNK: u32 = 500;

const TITLE: &str = "id idMal siteUrl format status chapters volumes synonyms description(asHtml:false) \
    startDate{year} title{romaji english native} coverImage{large} \
    staff(perPage:4,sort:RELEVANCE){edges{role node{name{full}}}}";
const ENTRY: &str = "id mediaId status score(format:POINT_100) progress progressVolumes private updatedAt \
    startedAt{year month day} completedAt{year month day}";

pub(crate) struct AniList {
    http: Http,
    at: Endpoints,
}

#[derive(Serialize)]
struct Query<'a, V> {
    query: &'a str,
    variables: V,
}
#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Problem>,
}
#[derive(Deserialize)]
struct Problem {
    #[serde(default)]
    message: String,
    status: Option<u16>,
    validation: Option<serde_json::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Media {
    id: i64,
    id_mal: Option<i64>,
    site_url: Option<String>,
    format: Option<String>,
    status: Option<String>,
    chapters: Option<u32>,
    volumes: Option<u32>,
    synonyms: Option<Vec<Option<String>>>,
    description: Option<String>,
    start_date: Option<Fuzzy>,
    title: Option<Names>,
    cover_image: Option<Cover>,
    staff: Option<Staff>,
    media_list_entry: Option<Box<ListEntry>>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Names {
    romaji: Option<String>,
    english: Option<String>,
    native: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Cover {
    large: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Staff {
    edges: Vec<StaffEdge>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct StaffEdge {
    role: Option<String>,
    node: Option<Person>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Person {
    name: Option<PersonName>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct PersonName {
    full: Option<String>,
}
/// Any part may be missing. Only whole dates are used.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
struct Fuzzy {
    year: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
}
impl Fuzzy {
    fn day(self) -> Option<Day> {
        let (y, m, d) = (self.year?, self.month?, self.day?);
        ((1900..2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d))
            .then(|| Day::from_civil(y, m, d))
    }
}
impl From<Day> for Fuzzy {
    fn from(day: Day) -> Self {
        let (y, m, d) = day.civil();
        Self {
            year: Some(y),
            month: Some(m),
            day: Some(d),
        }
    }
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ListEntry {
    id: i64,
    media_id: i64,
    status: Option<String>,
    score: Option<f32>,
    progress: Option<u32>,
    progress_volumes: Option<u32>,
    private: Option<bool>,
    updated_at: Option<i64>,
    started_at: Option<Fuzzy>,
    completed_at: Option<Fuzzy>,
    media: Option<Media>,
}

fn state(status: Option<&str>) -> (ReadingState, bool) {
    match status {
        Some("CURRENT") => (ReadingState::Reading, false),
        Some("REPEATING") => (ReadingState::Reading, true),
        Some("PLANNING") => (ReadingState::Planned, false),
        Some("COMPLETED") => (ReadingState::Completed, false),
        Some("PAUSED") => (ReadingState::Paused, false),
        Some("DROPPED") => (ReadingState::Dropped, false),
        _ => (ReadingState::Unset, false),
    }
}
fn status(state: ReadingState) -> Option<&'static str> {
    Some(match state {
        ReadingState::Unset => return None,
        ReadingState::Planned => "PLANNING",
        ReadingState::Reading => "CURRENT",
        ReadingState::Completed => "COMPLETED",
        ReadingState::Paused => "PAUSED",
        ReadingState::Dropped => "DROPPED",
    })
}
impl ListEntry {
    fn read(&self) -> Entry {
        let (state, rereading) = state(self.status.as_deref());
        Entry {
            id: Some(self.id.to_string()),
            state,
            rereading,
            progress: self.progress.unwrap_or(0),
            volumes: self.progress_volumes.unwrap_or(0),
            score: self
                .score
                .filter(|s| *s > 0.)
                .map(|s| s.round().clamp(1., 100.) as u8),
            started: self.started_at.and_then(Fuzzy::day),
            finished: self.completed_at.and_then(Fuzzy::day),
            private: self.private.unwrap_or(false),
            updated: self.updated_at.filter(|t| *t > 0).map(Timestamp),
        }
    }
}
impl Media {
    fn read(&self) -> RemoteTitle {
        let names = self.title.as_ref();
        let mut titles: Vec<String> = names
            .into_iter()
            .flat_map(|n| [&n.romaji, &n.english, &n.native])
            .flatten()
            .cloned()
            .chain(self.synonyms.iter().flatten().flatten().cloned())
            .filter(|t| !t.trim().is_empty())
            .collect();
        let mut seen = std::collections::HashSet::new();
        titles.retain(|t| seen.insert(t.clone()));
        let title = titles.first().cloned().unwrap_or_default();
        titles.retain(|t| *t != title);
        RemoteTitle {
            id: self.id.to_string(),
            title,
            titles,
            url: self
                .site_url
                .clone()
                .unwrap_or_else(|| format!("https://anilist.co/manga/{}", self.id)),
            cover: self.cover_image.as_ref().and_then(|c| c.large.clone()),
            description: self.description.clone(),
            chapters: self.chapters.filter(|n| *n > 0),
            volumes: self.volumes.filter(|n| *n > 0),
            year: self.start_date.and_then(|d| d.year),
            publication: match self.status.as_deref() {
                Some("FINISHED") => Publication::Completed,
                Some("RELEASING") => Publication::Ongoing,
                Some("CANCELLED") => Publication::Cancelled,
                Some("HIATUS") => Publication::Hiatus,
                _ => Publication::Unknown,
            },
            authors: self
                .staff
                .iter()
                .flat_map(|s| &s.edges)
                .filter(|e| {
                    e.role
                        .as_deref()
                        .is_some_and(|r| r.contains("Story") || r.contains("Art"))
                })
                .filter_map(|e| e.node.as_ref()?.name.as_ref()?.full.clone())
                .collect(),
            novel: self.format.as_deref() == Some("NOVEL"),
            myanimelist: self.id_mal.map(|n| n.to_string()),
        }
    }
}

impl AniList {
    pub fn new(
        at: Endpoints,
        closed: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
    ) -> Result<Self> {
        endpoint(&at.api)?;
        Ok(Self {
            http: Http::new(PER_MINUTE, closed)?,
            at,
        })
    }
    async fn ask<T: DeserializeOwned>(
        &self,
        token: Option<&str>,
        query: &str,
        variables: impl Serialize,
        ctl: &Ctl,
    ) -> Result<T> {
        let mut request = self
            .http
            .request(Method::POST, endpoint(&self.at.api)?)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body(serde_json::to_vec(&Query { query, variables })?);
        if let Some(token) = token.filter(|t| !t.is_empty()) {
            request = request.bearer_auth(token);
        }
        let (code, body) = self.http.send(request, ctl).await?;
        // Failures also come with status 200, described inside.
        let answer = match json::<Answer<T>>(&body) {
            Ok(answer) => answer,
            Err(e) => {
                refuse(code.as_u16(), "")?;
                return Err(e);
            }
        };
        if let Some(problem) = answer.errors.first() {
            let known = problem.status.unwrap_or(code.as_u16());
            // An unusable token is reported as a bad request.
            let known = if problem.message.contains("Invalid token") {
                401
            } else if known < 300 {
                500
            } else {
                known
            };
            let detail = match &problem.validation {
                Some(v) => format!("{} {v}", problem.message),
                None => problem.message.clone(),
            };
            refuse(known, &detail)?;
        }
        refuse(code.as_u16(), "")?;
        answer
            .data
            .or_kind(ErrorKind::Corrupt, "an answer without data")
    }
}
fn number(id: &str) -> Result<i64> {
    id.parse()
        .or_kind(ErrorKind::Invalid, "identifier of a title")
}

#[async_trait::async_trait]
impl Tracker for AniList {
    fn service(&self) -> Service {
        Service::AniList
    }

    fn authorise(&self, attempt: &Attempt) -> Result<String> {
        let mut url = endpoint(&self.at.authorise)?;
        // Without a secret there is nothing to exchange a code with, so the token
        // itself comes back in the fragment.
        let kind = if attempt.client.secret.is_some() {
            "code"
        } else {
            "token"
        };
        url.query_pairs_mut()
            .append_pair("client_id", &attempt.client.id)
            .append_pair("response_type", kind)
            .append_pair("state", &attempt.state);
        if attempt.client.secret.is_some()
            && let Some(redirect) = &attempt.redirect
        {
            url.query_pairs_mut().append_pair("redirect_uri", redirect);
        }
        Ok(url.into())
    }

    async fn redeem(&self, attempt: &Attempt, grant: Grant, ctl: &Ctl) -> Result<Tokens> {
        #[derive(Deserialize)]
        struct Reply {
            access_token: String,
            expires_in: Option<i64>,
        }
        let code = match grant {
            Grant::Token(tokens) => return Ok(tokens),
            Grant::Code(code) => code,
        };
        let Some(secret) = &attempt.client.secret else {
            return Err(
                Error::new(ErrorKind::Auth, "a code needs the secret of the client")
                    .key("error-tracking-token-wanted"),
            );
        };
        let redirect = attempt
            .redirect
            .clone()
            .unwrap_or_else(|| self.at.pin.clone().unwrap_or_default());
        let request = self
            .http
            .request(Method::POST, endpoint(&self.at.token)?)
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form([
                ("grant_type", "authorization_code".to_owned()),
                ("client_id", attempt.client.id.clone()),
                ("client_secret", secret.clone()),
                ("redirect_uri", redirect),
                ("code", code),
            ]));
        let (code, body) = self.http.send(request, ctl).await?;
        // The body of a refusal is not repeated anywhere: it may quote what was sent.
        refuse(code.as_u16(), "code refused").map_err(|e| e.key("error-tracking-refused"))?;
        let reply: Reply = json(&body)?;
        Ok(token(
            reply.access_token,
            reply.expires_in,
            Timestamp::now(),
        ))
    }

    async fn refresh(&self, _: &Client, _: &Tokens, _: &Ctl) -> Result<Tokens> {
        Err(
            Error::new(ErrorKind::Auth, "the service has no way to renew a login")
                .key("error-tracking-login"),
        )
    }

    async fn user(&self, token: &str, ctl: &Ctl) -> Result<(String, String, ScoreScale)> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Data {
            viewer: Viewer,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Viewer {
            id: i64,
            name: String,
            media_list_options: Option<Options>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Options {
            score_format: Option<String>,
        }
        let data: Data = self
            .ask(
                Some(token),
                "query{Viewer{id name mediaListOptions{scoreFormat}}}",
                (),
                ctl,
            )
            .await?;
        let scale = match data
            .viewer
            .media_list_options
            .and_then(|o| o.score_format)
            .as_deref()
        {
            Some("POINT_10_DECIMAL") => ScoreScale::TenDecimal,
            Some("POINT_10") => ScoreScale::Ten,
            Some("POINT_5") => ScoreScale::Stars,
            Some("POINT_3") => ScoreScale::Smileys,
            _ => ScoreScale::Hundred,
        };
        Ok((data.viewer.id.to_string(), data.viewer.name, scale))
    }

    async fn search(
        &self,
        token: Option<&str>,
        _: &Client,
        text: &str,
        ctl: &Ctl,
    ) -> Result<Vec<RemoteTitle>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Data {
            page: Page,
        }
        #[derive(Deserialize)]
        struct Page {
            media: Vec<Media>,
        }
        #[derive(Serialize)]
        struct Vars<'a> {
            search: &'a str,
        }
        let query = format!(
            "query($search:String){{Page(perPage:20){{media(search:$search,type:MANGA,sort:SEARCH_MATCH){{{TITLE}}}}}}}"
        );
        let data: Data = self.ask(token, &query, Vars { search: text }, ctl).await?;
        Ok(data.page.media.iter().map(Media::read).collect())
    }

    async fn library(
        &self,
        token: &str,
        user: &str,
        part: u32,
        ctl: &Ctl,
    ) -> Result<(Vec<Tracked>, bool)> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Data {
            media_list_collection: Option<Collection>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Collection {
            #[serde(default)]
            lists: Vec<List>,
            has_next_chunk: Option<bool>,
        }
        #[derive(Deserialize)]
        struct List {
            #[serde(default)]
            entries: Vec<ListEntry>,
        }
        #[derive(Serialize)]
        struct Vars {
            user: i64,
            chunk: u32,
            size: u32,
        }
        let query = format!(
            "query($user:Int,$chunk:Int,$size:Int){{MediaListCollection(userId:$user,type:MANGA,chunk:$chunk,perChunk:$size)\
             {{hasNextChunk lists{{entries{{{ENTRY} media{{{TITLE}}}}}}}}}}}"
        );
        let vars = Vars {
            user: number(user)?,
            chunk: part + 1,
            size: CHUNK,
        };
        let data: Data = self.ask(Some(token), &query, vars, ctl).await?;
        let Some(all) = data.media_list_collection else {
            return Ok((Vec::new(), false));
        };
        // Lists the reader made repeat entries of the standard ones.
        let mut seen = std::collections::HashSet::new();
        let found = all
            .lists
            .iter()
            .flat_map(|l| &l.entries)
            .filter(|e| seen.insert(e.media_id))
            .filter_map(|e| {
                Some(Tracked {
                    title: e.media.as_ref()?.read(),
                    entry: Some(e.read()),
                })
            })
            .collect();
        Ok((found, all.has_next_chunk.unwrap_or(false)))
    }

    async fn entry(&self, token: &str, remote: &str, ctl: &Ctl) -> Result<Tracked> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Data {
            media: Option<Media>,
        }
        #[derive(Serialize)]
        struct Vars {
            id: i64,
        }
        let query = format!(
            "query($id:Int){{Media(id:$id,type:MANGA){{{TITLE} mediaListEntry{{{ENTRY}}}}}}}"
        );
        let vars = Vars {
            id: number(remote)?,
        };
        let data: Data = self.ask(Some(token), &query, &vars, ctl).await?;
        let media = data.media.or_kind(ErrorKind::NotFound, "no such title")?;
        ensure!(
            media.id == vars.id,
            Corrupt,
            "wrong title in the service reply"
        );
        Ok(Tracked {
            title: media.read(),
            entry: media.media_list_entry.as_deref().map(ListEntry::read),
        })
    }

    async fn update(&self, token: &str, remote: &str, change: &Change, ctl: &Ctl) -> Result<Entry> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Data {
            save_media_list_entry: Option<ListEntry>,
        }
        /// Fields left out keep their value on the service.
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Vars {
            media_id: i64,
            #[serde(skip_serializing_if = "Option::is_none")]
            status: Option<&'static str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            score_raw: Option<u8>,
            #[serde(skip_serializing_if = "Option::is_none")]
            progress: Option<u32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            progress_volumes: Option<u32>,
            #[serde(skip_serializing_if = "Option::is_none")]
            started_at: Option<Fuzzy>,
            #[serde(skip_serializing_if = "Option::is_none")]
            completed_at: Option<Fuzzy>,
        }
        ensure!(!change.is_empty(), Invalid, "nothing to change");
        let query = format!(
            "mutation($mediaId:Int,$status:MediaListStatus,$scoreRaw:Int,$progress:Int,$progressVolumes:Int,\
             $startedAt:FuzzyDateInput,$completedAt:FuzzyDateInput){{SaveMediaListEntry(mediaId:$mediaId,status:$status,\
             scoreRaw:$scoreRaw,progress:$progress,progressVolumes:$progressVolumes,startedAt:$startedAt,\
             completedAt:$completedAt){{{ENTRY}}}}}"
        );
        let vars = Vars {
            media_id: number(remote)?,
            status: change.state.and_then(status),
            score_raw: change.score,
            progress: change.progress,
            progress_volumes: change.volumes,
            started_at: change.started.map(Fuzzy::from),
            completed_at: change.finished.map(Fuzzy::from),
        };
        let data: Data = self.ask(Some(token), &query, &vars, ctl).await?;
        match data.save_media_list_entry {
            Some(entry) if entry.media_id == vars.media_id => Ok(entry.read()),
            _ => bail!(Corrupt, "the service did not confirm the change"),
        }
    }
}
