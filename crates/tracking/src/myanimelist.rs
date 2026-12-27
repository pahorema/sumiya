//! MyAnimeList: REST, OAuth 2 with PKCE of the `plain` kind, tokens that are renewed.
use crate::{
    Endpoints, Tracker,
    http::{Http, endpoint, form, json, refuse},
    model::{Change, Entry, RemoteTitle, ScoreScale, Service, Tracked},
    oauth::{Attempt, Client, Grant, Tokens, token},
};
use reqwest::{Method, RequestBuilder, Url};
use serde::{Deserialize, de::DeserializeOwned};
use std::time::Duration;
use sumiya_core::{
    Context, Ctl, Day, Error, ErrorKind, Publication, ReadingState, Result, Timestamp, ensure,
};

/// No limit is documented. One request a second has never been too many.
const PER_MINUTE: u32 = 60;
const PAGE: u32 = 500;
/// Longer searches are answered with an error.
const LONGEST_SEARCH: usize = 64;

const TITLE: &str = "id,title,main_picture,alternative_titles,start_date,synopsis,media_type,status,\
    num_volumes,num_chapters,authors{first_name,last_name}";
const ENTRY: &str = "status,score,num_volumes_read,num_chapters_read,is_rereading,start_date,finish_date,updated_at";

pub(crate) struct MyAnimeList {
    http: Http,
    at: Endpoints,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Node {
    id: i64,
    title: String,
    main_picture: Option<Picture>,
    alternative_titles: Option<Names>,
    start_date: Option<String>,
    synopsis: Option<String>,
    media_type: Option<String>,
    status: Option<String>,
    num_volumes: Option<u32>,
    num_chapters: Option<u32>,
    authors: Option<Vec<Author>>,
    my_list_status: Option<ListStatus>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Picture {
    medium: Option<String>,
    large: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Names {
    synonyms: Option<Vec<String>>,
    en: Option<String>,
    ja: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Author {
    node: AuthorName,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct AuthorName {
    first_name: String,
    last_name: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct ListStatus {
    status: Option<String>,
    score: Option<u8>,
    num_volumes_read: Option<u32>,
    num_chapters_read: Option<u32>,
    is_rereading: Option<bool>,
    start_date: Option<String>,
    finish_date: Option<String>,
    updated_at: Option<String>,
}

/// `2017-10-23`. Dates without a day are left alone.
fn day(text: &str) -> Option<Day> {
    let mut parts = text.split('-').map(str::parse::<u32>);
    let (y, m, d) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    ((1900..2200).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d))
        .then(|| Day::from_civil(y as i32, m, d))
}
fn date(day: Day) -> String {
    let (y, m, d) = day.civil();
    format!("{y:04}-{m:02}-{d:02}")
}
/// `2015-03-02T06:03:11+00:00`.
fn moment(text: &str) -> Option<Timestamp> {
    let start = day(text.get(..10)?)?.start(0).0;
    let clock = text.get(11..19)?;
    let mut parts = clock.split(':').map(str::parse::<i64>);
    let seconds = parts.next()?.ok()? * 3600 + parts.next()?.ok()? * 60 + parts.next()?.ok()?;
    let zone = text.get(19..).unwrap_or_default();
    let offset = match zone.as_bytes() {
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let digit = |b: &u8| i64::from(b.wrapping_sub(b'0').min(9));
            let v = (digit(h1) * 10 + digit(h2)) * 3600 + (digit(m1) * 10 + digit(m2)) * 60;
            if *sign == b'-' { -v } else { v }
        }
        _ => 0,
    };
    Some(Timestamp(start + seconds - offset))
}
fn state(status: Option<&str>) -> ReadingState {
    match status {
        Some("reading") => ReadingState::Reading,
        Some("completed") => ReadingState::Completed,
        Some("on_hold") => ReadingState::Paused,
        Some("dropped") => ReadingState::Dropped,
        Some("plan_to_read") => ReadingState::Planned,
        _ => ReadingState::Unset,
    }
}
fn status(state: ReadingState) -> Option<&'static str> {
    Some(match state {
        ReadingState::Unset => return None,
        ReadingState::Planned => "plan_to_read",
        ReadingState::Reading => "reading",
        ReadingState::Completed => "completed",
        ReadingState::Paused => "on_hold",
        ReadingState::Dropped => "dropped",
    })
}
impl ListStatus {
    fn read(&self) -> Entry {
        Entry {
            id: None,
            state: state(self.status.as_deref()),
            progress: self.num_chapters_read.unwrap_or(0),
            volumes: self.num_volumes_read.unwrap_or(0),
            score: self.score.and_then(|s| ScoreScale::Ten.read(f32::from(s))),
            started: self.start_date.as_deref().and_then(day),
            finished: self.finish_date.as_deref().and_then(day),
            private: false,
            rereading: self.is_rereading.unwrap_or(false),
            updated: self.updated_at.as_deref().and_then(moment),
        }
    }
}
impl Node {
    fn read(&self) -> RemoteTitle {
        let mut titles = Vec::new();
        if let Some(names) = &self.alternative_titles {
            titles.extend(names.en.clone());
            titles.extend(names.ja.clone());
            titles.extend(names.synonyms.iter().flatten().cloned());
        }
        titles.retain(|t| !t.trim().is_empty() && *t != self.title);
        RemoteTitle {
            id: self.id.to_string(),
            title: self.title.clone(),
            titles,
            url: format!("https://myanimelist.net/manga/{}", self.id),
            cover: self
                .main_picture
                .as_ref()
                .and_then(|p| p.large.clone().or_else(|| p.medium.clone())),
            description: self.synopsis.clone().filter(|s| !s.is_empty()),
            chapters: self.num_chapters.filter(|n| *n > 0),
            volumes: self.num_volumes.filter(|n| *n > 0),
            year: self
                .start_date
                .as_deref()
                .and_then(|d| d.get(..4)?.parse().ok()),
            publication: match self.status.as_deref() {
                Some("finished") => Publication::Completed,
                Some("currently_publishing") => Publication::Ongoing,
                Some("on_hiatus") => Publication::Hiatus,
                Some("discontinued") => Publication::Cancelled,
                _ => Publication::Unknown,
            },
            authors: self
                .authors
                .iter()
                .flatten()
                .map(|a| {
                    format!("{} {}", a.node.first_name, a.node.last_name)
                        .trim()
                        .to_owned()
                })
                .filter(|a| !a.is_empty())
                .collect(),
            novel: matches!(self.media_type.as_deref(), Some("novel" | "light_novel")),
            myanimelist: Some(self.id.to_string()),
        }
    }
}

impl MyAnimeList {
    pub fn new(at: Endpoints) -> Result<Self> {
        endpoint(&at.api)?;
        Ok(Self {
            http: Http::new(PER_MINUTE, Default::default())?,
            at,
        })
    }
    fn url(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Url> {
        let mut url = endpoint(&self.at.api)?;
        url.path_segments_mut()
            .map_err(|()| Error::new(ErrorKind::Invalid, "service address"))?
            .pop_if_empty()
            .extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url)
    }
    async fn ask<T: DeserializeOwned>(&self, request: RequestBuilder, ctl: &Ctl) -> Result<T> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Refusal {
            error: String,
            message: String,
        }
        let (code, body) = self.http.send(request, ctl).await?;
        if !code.is_success() {
            let why = json::<Refusal>(&body).unwrap_or_default();
            if code.as_u16() == 403 {
                // "DoS detected", say the documents.
                self.http.close_for(Duration::from_secs(60));
            }
            if why.error == "invalid_token" {
                refuse(401, &why.message)?;
            }
            refuse(code.as_u16(), &format!("{} {}", why.error, why.message))?;
        }
        json(&body)
    }
    async fn tokens(
        &self,
        client: &Client,
        mut fields: Vec<(&str, String)>,
        ctl: &Ctl,
    ) -> Result<Tokens> {
        #[derive(Deserialize)]
        struct Reply {
            access_token: String,
            refresh_token: Option<String>,
            expires_in: Option<i64>,
        }
        fields.push(("client_id", client.id.clone()));
        if let Some(secret) = &client.secret {
            fields.push(("client_secret", secret.clone()));
        }
        let request = self
            .http
            .request(Method::POST, endpoint(&self.at.token)?)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form(fields));
        let (code, body) = self.http.send(request, ctl).await?;
        // Whatever was refused, signing in again is the way out.
        match code.as_u16() {
            400 | 401 => refuse(401, "the service refused the login")?,
            other => refuse(other, "")?,
        }
        let reply: Reply = json(&body)?;
        let mut tokens = token(reply.access_token, reply.expires_in, Timestamp::now());
        tokens.refresh = reply.refresh_token;
        Ok(tokens)
    }
}

#[async_trait::async_trait]
impl Tracker for MyAnimeList {
    fn service(&self) -> Service {
        Service::MyAnimeList
    }

    fn authorise(&self, attempt: &Attempt) -> Result<String> {
        let mut url = endpoint(&self.at.authorise)?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &attempt.client.id)
            .append_pair("state", &attempt.state)
            // The only method the service supports: the challenge is the verifier.
            .append_pair("code_challenge", &attempt.verifier)
            .append_pair("code_challenge_method", "plain");
        if let Some(redirect) = &attempt.redirect {
            url.query_pairs_mut().append_pair("redirect_uri", redirect);
        }
        Ok(url.into())
    }

    async fn redeem(&self, attempt: &Attempt, grant: Grant, ctl: &Ctl) -> Result<Tokens> {
        let Grant::Code(code) = grant else {
            return Err(Error::new(ErrorKind::Invalid, "a code was expected"));
        };
        let mut fields = vec![
            ("grant_type", "authorization_code".to_owned()),
            ("code", code),
            ("code_verifier", attempt.verifier.clone()),
        ];
        if let Some(redirect) = &attempt.redirect {
            fields.push(("redirect_uri", redirect.clone()));
        }
        self.tokens(&attempt.client, fields, ctl).await
    }

    async fn refresh(&self, client: &Client, tokens: &Tokens, ctl: &Ctl) -> Result<Tokens> {
        let Some(refresh) = &tokens.refresh else {
            return Err(Error::new(ErrorKind::Auth, "no way to renew the login")
                .key("error-tracking-login"));
        };
        let fields = vec![
            ("grant_type", "refresh_token".to_owned()),
            ("refresh_token", refresh.clone()),
        ];
        let mut next = self.tokens(client, fields, ctl).await?;
        if next.refresh.is_none() {
            next.refresh = tokens.refresh.clone();
        }
        Ok(next)
    }

    async fn user(&self, token: &str, ctl: &Ctl) -> Result<(String, String, ScoreScale)> {
        #[derive(Deserialize)]
        struct User {
            id: i64,
            name: String,
        }
        let url = self.url(&["users", "@me"], &[])?;
        let user: User = self
            .ask(self.http.request(Method::GET, url).bearer_auth(token), ctl)
            .await?;
        Ok((user.id.to_string(), user.name, ScoreScale::Ten))
    }

    async fn search(
        &self,
        token: Option<&str>,
        client: &Client,
        text: &str,
        ctl: &Ctl,
    ) -> Result<Vec<RemoteTitle>> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            node: Node,
        }
        let text: String = text.chars().take(LONGEST_SEARCH).collect();
        let url = self.url(
            &["manga"],
            &[
                ("q", &text),
                ("limit", "20"),
                ("nsfw", "true"),
                ("fields", TITLE),
            ],
        )?;
        let request = self.http.request(Method::GET, url);
        let request = match token {
            Some(token) => request.bearer_auth(token),
            None => request.header("X-MAL-CLIENT-ID", &client.id),
        };
        let list: List = self.ask(request, ctl).await?;
        Ok(list.data.iter().map(|i| i.node.read()).collect())
    }

    async fn library(
        &self,
        token: &str,
        _: &str,
        part: u32,
        ctl: &Ctl,
    ) -> Result<(Vec<Tracked>, bool)> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<Item>,
            #[serde(default)]
            paging: Paging,
        }
        #[derive(Deserialize)]
        struct Item {
            node: Node,
            list_status: Option<ListStatus>,
        }
        #[derive(Default, Deserialize)]
        struct Paging {
            next: Option<String>,
        }
        let url = self.url(
            &["users", "@me", "mangalist"],
            &[
                ("fields", &format!("{TITLE},list_status{{{ENTRY}}}")),
                ("limit", &PAGE.to_string()),
                ("offset", &(part * PAGE).to_string()),
                ("nsfw", "true"),
            ],
        )?;
        let list: List = self
            .ask(self.http.request(Method::GET, url).bearer_auth(token), ctl)
            .await?;
        // The address of the next page is not followed, only noted: it is their word
        // for whether there is one.
        let more = list.paging.next.is_some() && !list.data.is_empty();
        let found = list
            .data
            .iter()
            .map(|i| Tracked {
                title: i.node.read(),
                entry: i.list_status.as_ref().map(ListStatus::read),
            })
            .collect();
        Ok((found, more))
    }

    async fn entry(&self, token: &str, remote: &str, ctl: &Ctl) -> Result<Tracked> {
        ensure!(
            remote.bytes().all(|b| b.is_ascii_digit()) && !remote.is_empty(),
            Invalid,
            "identifier of a title"
        );
        let url = self.url(
            &["manga", remote],
            &[("fields", &format!("{TITLE},my_list_status{{{ENTRY}}}"))],
        )?;
        let node: Node = self
            .ask(self.http.request(Method::GET, url).bearer_auth(token), ctl)
            .await?;
        ensure!(
            remote.parse::<i64>() == Ok(node.id),
            Corrupt,
            "wrong title in the service reply"
        );
        Ok(Tracked {
            title: node.read(),
            entry: node.my_list_status.as_ref().map(ListStatus::read),
        })
    }

    async fn update(&self, token: &str, remote: &str, change: &Change, ctl: &Ctl) -> Result<Entry> {
        ensure!(!change.is_empty(), Invalid, "nothing to change");
        remote
            .parse::<i64>()
            .or_kind(ErrorKind::Invalid, "identifier of a title")?;
        let mut fields: Vec<(&str, String)> = Vec::new();
        if let Some(status) = change.state.and_then(status) {
            fields.push(("status", status.to_owned()));
        }
        if let Some(score) = change.score {
            let shown = if score == 0 {
                0.
            } else {
                ScoreScale::Ten.show(score)
            };
            fields.push(("score", format!("{shown:.0}")));
        }
        if let Some(n) = change.progress {
            fields.push(("num_chapters_read", n.to_string()));
        }
        if let Some(n) = change.volumes {
            fields.push(("num_volumes_read", n.to_string()));
        }
        // Not in the reference, but accepted: other readers have sent them for years.
        if let Some(d) = change.started {
            fields.push(("start_date", date(d)));
        }
        if let Some(d) = change.finished {
            fields.push(("finish_date", date(d)));
        }
        let url = self.url(&["manga", remote, "my_list_status"], &[])?;
        let request = self
            .http
            .request(Method::PATCH, url)
            .bearer_auth(token)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(form(fields));
        Ok(self.ask::<ListStatus>(request, ctl).await?.read())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        assert_eq!(day("2017-10-23").map(date).as_deref(), Some("2017-10-23"));
        assert_eq!((day("2017-10"), day("2017"), day("")), (None, None, None));
        assert_eq!(moment("1970-01-02T00:00:10+00:00"), Some(Timestamp(86_410)));
        assert_eq!(moment("1970-01-02T01:00:10+01:00"), Some(Timestamp(86_410)));
        assert_eq!(moment("nonsense"), None);
    }
}
