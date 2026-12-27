//! Reading trackers and Discord presence.
//!
//! Changes made here wait in the database until a service has confirmed them, so they
//! survive being offline and closing the application. Nothing read in incognito mode
//! ever gets this far: it is not in the database, and announcements made meanwhile are
//! ignored.
#![forbid(unsafe_code)]

mod anilist;
mod discord;
mod http;
mod local;
mod model;
mod myanimelist;
mod oauth;
mod service;

pub use discord::{Activity, Link as DiscordLink, Presence};
pub use model::{
    Account, Change, Conflict, ConflictField, Entry, Keep, Link, RemoteTitle, ScoreScale, Service,
    Suggestion, Tracked,
};
pub use oauth::{Attempt, Client, Grant, LOOPBACK_PORT, PageTexts, Tokens};
pub use service::{
    FlushReport, ImportReport, OpenBrowser, SettingsSource, Tracking, redirect_address,
};

use std::{
    sync::{Arc, Mutex},
    time::Instant,
};
use sumiya_core::{Ctl, Result};

/// Addresses of a service. Tests point them at a server of their own.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub authorise: String,
    pub token: String,
    pub api: String,
    /// A page of the service that shows the answer for the reader to copy.
    pub pin: Option<String>,
}
impl Endpoints {
    pub fn official(service: Service) -> Self {
        match service {
            Service::AniList => Self {
                authorise: "https://anilist.co/api/v2/oauth/authorize".to_owned(),
                token: "https://anilist.co/api/v2/oauth/token".to_owned(),
                api: "https://graphql.anilist.co".to_owned(),
                pin: Some("https://anilist.co/api/v2/oauth/pin".to_owned()),
            },
            Service::MyAnimeList => Self {
                authorise: "https://myanimelist.net/v1/oauth2/authorize".to_owned(),
                token: "https://myanimelist.net/v1/oauth2/token".to_owned(),
                api: "https://api.myanimelist.net/v2".to_owned(),
                pin: None,
            },
        }
    }
}

/// One reading tracker on the network.
#[async_trait::async_trait]
pub trait Tracker: Send + Sync + 'static {
    fn service(&self) -> Service;
    /// The address where the reader signs in.
    fn authorise(&self, attempt: &Attempt) -> Result<String>;
    async fn redeem(&self, attempt: &Attempt, grant: Grant, ctl: &Ctl) -> Result<Tokens>;
    async fn refresh(&self, client: &Client, tokens: &Tokens, ctl: &Ctl) -> Result<Tokens>;
    /// Identifier, name and score scale of whoever signed in.
    async fn user(&self, token: &str, ctl: &Ctl) -> Result<(String, String, ScoreScale)>;
    async fn search(
        &self,
        token: Option<&str>,
        client: &Client,
        text: &str,
        ctl: &Ctl,
    ) -> Result<Vec<RemoteTitle>>;
    /// Part `part` of the reader's list, from zero, and whether there is another.
    async fn library(
        &self,
        token: &str,
        user: &str,
        part: u32,
        ctl: &Ctl,
    ) -> Result<(Vec<Tracked>, bool)>;
    async fn entry(&self, token: &str, remote: &str, ctl: &Ctl) -> Result<Tracked>;
    /// Create or change the reader's entry. Returns it as the service has it now.
    async fn update(&self, token: &str, remote: &str, change: &Change, ctl: &Ctl) -> Result<Entry>;
}

/// The client for a service at the given addresses.
pub fn tracker(
    service: Service,
    at: Endpoints,
    anilist: Arc<Mutex<Option<Instant>>>,
) -> Result<Arc<dyn Tracker>> {
    Ok(match service {
        Service::AniList => Arc::new(anilist::AniList::new(at, anilist)?),
        Service::MyAnimeList => Arc::new(myanimelist::MyAnimeList::new(at)?),
    })
}
