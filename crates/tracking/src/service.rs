//! Accounts, links and the queue of changes that wait for a service.
use crate::{
    Attempt, Client, Endpoints, Grant, LOOPBACK_PORT, PageTexts, Tokens, Tracker,
    local::{self, agree},
    model::{
        Account, Change, Conflict, ConflictField, Entry, Keep, Link, RemoteTitle, ScoreScale,
        Service, Suggestion, Tracked,
    },
    oauth::{Loopback, pasted, random_text},
    tracker,
};
use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use sumiya_core::{
    CancellationToken, ContentKind, Context, Ctl, Error, ErrorKind, Event, MangaId, Notice,
    Priority, Result, SecretStore, Settings, Timestamp, bail, ensure, text,
};
use sumiya_database::{
    Connection, Database, OptionalExtension, Secrets, Transaction, params, rusqlite,
};
use sumiya_exec::Exec;
use tokio::sync::Notify;

/// Gives the settings in force right now.
pub type SettingsSource = Arc<dyn Fn() -> Arc<Settings> + Send + Sync>;
/// Shows an address in the reader's browser.
pub type OpenBrowser = dyn Fn(&str) -> Result<()> + Send + Sync;

/// How often lists are read again without being asked.
const PULL_EVERY: i64 = 6 * 3600;
/// Renew a login this long before it ends.
const EARLY: i64 = 300;
/// Below this two names are not worth suggesting.
const LEAST: f32 = 0.45;

/// The return address to register with a service. It has to match to the letter.
pub fn redirect_address(service: Service) -> String {
    format!("http://127.0.0.1:{LOOPBACK_PORT}/{service}")
}

struct Login {
    tracker: Arc<dyn Tracker>,
    /// Held while tokens are renewed, so that two requests never do it twice: the
    /// second renewal would revoke what the first one obtained.
    tokens: tokio::sync::Mutex<Option<Tokens>>,
}
struct Inner {
    exec: Exec,
    db: Database,
    secrets: Secrets,
    settings: SettingsSource,
    logins: HashMap<Service, Login>,
    attempts: Mutex<HashMap<Service, Attempt>>,
    wake: Notify,
    port: u16,
    /// One round of exchanges at a time.
    round: tokio::sync::Mutex<()>,
}
#[derive(Clone)]
pub struct Tracking(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
fn background() -> Ctl {
    Ctl::new(Priority::Background)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlushReport {
    pub sent: u32,
    pub failed: u32,
    pub waiting: u32,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Titles added to the library without a source.
    pub created: u32,
    /// Titles of the library recognised and linked.
    pub linked: u32,
    /// Linked already.
    pub known: u32,
    pub failed: u32,
}

impl Tracking {
    pub fn new(
        exec: Exec,
        db: Database,
        store: Arc<dyn SecretStore>,
        settings: SettingsSource,
    ) -> Result<Self> {
        let trackers = Service::ALL
            .iter()
            .map(|s| tracker(*s, Endpoints::official(*s)))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self::with(
            exec,
            db,
            store,
            settings,
            trackers,
            LOOPBACK_PORT,
        ))
    }
    /// With trackers and a return port of the caller's choice.
    pub fn with(
        exec: Exec,
        db: Database,
        store: Arc<dyn SecretStore>,
        settings: SettingsSource,
        trackers: Vec<Arc<dyn Tracker>>,
        port: u16,
    ) -> Self {
        Self(Arc::new(Inner {
            exec,
            secrets: Secrets::new(db.clone(), store),
            db,
            settings,
            logins: trackers
                .into_iter()
                .map(|tracker| {
                    (
                        tracker.service(),
                        Login {
                            tracker,
                            tokens: tokio::sync::Mutex::new(None),
                        },
                    )
                })
                .collect(),
            attempts: Mutex::default(),
            wake: Notify::new(),
            port,
            round: tokio::sync::Mutex::new(()),
        }))
    }

    async fn disk<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Inner) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let inner = self.0.clone();
        self.0
            .exec
            .disk(&Ctl::new(Priority::Prefetch), move || f(&inner))
            .await
    }
    fn login(&self, service: Service) -> Result<&Login> {
        self.0
            .logins
            .get(&service)
            .or_kind(ErrorKind::Unsupported, "service not available")
    }

    /// Send waiting changes and read the lists again from time to time.
    pub fn start(&self) {
        let me = self.clone();
        self.0
            .exec
            .service("tracking", move |stop| async move { me.serve(stop).await });
    }
    async fn serve(&self, stop: CancellationToken) {
        let ctl = background().cancel_with(stop.clone());
        loop {
            if !(self.0.settings)().network.offline {
                if let Err(e) = self.flush(&ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("tracking changes not sent: {e:#}");
                }
                if let Err(e) = self.pull_when_due(&ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("tracking lists not read: {e:#}");
                }
            }
            tokio::select! {
                () = stop.cancelled() => return,
                () = self.0.wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
        }
    }
    async fn pull_when_due(&self, ctl: &Ctl) -> Result<()> {
        let before = Timestamp::now().0 - PULL_EVERY;
        for account in self.accounts().await? {
            if !account.expired && account.synced.is_none_or(|t| t.0 < before) {
                self.pull(account.service, ctl).await?;
            }
        }
        Ok(())
    }
    /// The connection is back: do not wait for the next attempt.
    pub async fn reconnected(&self) -> Result<()> {
        self.disk(|i| {
            i.db.write(|tx| {
                tx.execute("UPDATE track_queue SET ready=0 WHERE attempts>0", [])?;
                Ok(())
            })
        })
        .await?;
        self.0.wake.notify_one();
        Ok(())
    }

    // ── Accounts ──────────────────────────────────────────────────────────────────

    async fn client(&self, service: Service) -> Result<Client> {
        let id = (self.0.settings)()
            .tracking
            .clients
            .get(service.as_str())
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                Error::new(ErrorKind::Auth, "no client identifier")
                    .key("error-tracking-client")
                    .arg("address", redirect_address(service))
            })?;
        let secret = self
            .disk(move |i| i.secrets.get(&format!("track/{service}/client")))
            .await?;
        Ok(Client { id, secret })
    }
    /// Keep the secret of a registration that has one. Nothing removes it.
    pub async fn set_client_secret(&self, service: Service, secret: Option<String>) -> Result<()> {
        self.disk(move |i| {
            let name = format!("track/{service}/client");
            match secret
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            {
                Some(secret) => i.secrets.put(&name, &secret),
                None => i.secrets.remove(&name),
            }
        })
        .await
    }

    /// Sign in through the browser and wait here for its answer.
    pub async fn sign_in(
        &self,
        service: Service,
        open: &OpenBrowser,
        texts: &PageTexts,
        ctl: &Ctl,
    ) -> Result<Account> {
        self.online()?;
        let login = self.login(service)?;
        let client = self.client(service).await?;
        let door = Loopback::open(self.0.port, service.as_str()).await?;
        let attempt = Attempt {
            client,
            redirect: Some(door.address()),
            state: random_text()?,
            verifier: random_text()?,
        };
        open(&login.tracker.authorise(&attempt)?)?;
        let grant = door.wait(&attempt.state, texts, ctl).await?;
        self.enter(service, &attempt, grant, ctl).await
    }
    /// Sign in without a listener: the reader copies the answer from the browser and
    /// gives it to [`Tracking::finish_paste`].
    pub async fn begin_paste(&self, service: Service, open: &OpenBrowser) -> Result<()> {
        let login = self.login(service)?;
        let attempt = Attempt {
            client: self.client(service).await?,
            redirect: match service {
                Service::AniList => None,
                Service::MyAnimeList => Some(redirect_address(service)),
            },
            state: random_text()?,
            verifier: random_text()?,
        };
        let address = login.tracker.authorise(&attempt)?;
        lock(&self.0.attempts).insert(service, attempt);
        open(&address)
    }
    pub async fn finish_paste(&self, service: Service, text: &str, ctl: &Ctl) -> Result<Account> {
        self.online()?;
        let attempt = lock(&self.0.attempts)
            .get(&service)
            .cloned()
            .or_kind(ErrorKind::Invalid, "the sign-in was not started")?;
        let grant = pasted(text, &attempt.state, Timestamp::now()).map_err(|e| {
            if e.kind() == ErrorKind::Invalid {
                e.key("error-tracking-code")
            } else {
                e
            }
        })?;
        let account = self.enter(service, &attempt, grant, ctl).await?;
        lock(&self.0.attempts).remove(&service);
        Ok(account)
    }
    async fn enter(
        &self,
        service: Service,
        attempt: &Attempt,
        grant: Grant,
        ctl: &Ctl,
    ) -> Result<Account> {
        let login = self.login(service)?;
        let tokens = login.tracker.redeem(attempt, grant, ctl).await?;
        let (user, name, scale) = login.tracker.user(&tokens.access, ctl).await?;
        let mut held = login.tokens.lock().await;
        let saved = serde_json::to_string(&tokens)?;
        let account = Account {
            service,
            user: user.clone(),
            name: name.clone(),
            scale,
            synced: None,
            expired: false,
            waiting: 0,
        };
        self.disk(move |i| {
            i.secrets.put(&format!("track/{service}"), &saved)?;
            i.db.write(|tx| {
                // Another person's list has nothing to do with what was agreed before.
                let before: Option<String> = tx
                    .query_row(
                        "SELECT user FROM track_account WHERE service=?",
                        [service.as_str()],
                        |r| r.get(0),
                    )
                    .optional()?;
                if before.is_some_and(|b| b != user) {
                    tx.execute(
                        "UPDATE tracking SET synced=NULL,entry=NULL,conflict=NULL WHERE service=?",
                        [service.as_str()],
                    )?;
                }
                tx.execute(
                    "INSERT INTO track_account(service,user,name,scale) VALUES(?,?,?,?)
                     ON CONFLICT(service) DO UPDATE SET user=excluded.user,name=excluded.name,scale=excluded.scale,expired=0",
                    params![service.as_str(), user, name, scale.code()],
                )?;
                Ok(())
            })
        })
        .await?;
        *held = Some(tokens);
        drop(held);
        self.0.exec.emit(Event::Settings);
        self.0.wake.notify_one();
        Ok(account)
    }
    /// Forget the login and what waits to be sent. Links stay.
    pub async fn sign_out(&self, service: Service) -> Result<()> {
        let login = self.login(service)?;
        *login.tokens.lock().await = None;
        self.disk(move |i| {
            i.secrets.remove(&format!("track/{service}"))?;
            i.db.write(|tx| {
                tx.execute(
                    "DELETE FROM track_account WHERE service=?",
                    [service.as_str()],
                )?;
                tx.execute(
                    "DELETE FROM track_queue WHERE service=?",
                    [service.as_str()],
                )?;
                Ok(())
            })
        })
        .await?;
        self.0.exec.emit(Event::Settings);
        Ok(())
    }
    pub async fn accounts(&self) -> Result<Vec<Account>> {
        self.disk(|i| i.db.read(accounts)).await
    }

    fn online(&self) -> Result<()> {
        ensure!(
            !(self.0.settings)().network.offline,
            Offline,
            "offline mode is on"
        );
        Ok(())
    }

    /// Run a request with a login that is still good, renewing it when the service
    /// says otherwise.
    async fn call<T, F, Fut>(&self, service: Service, ctl: &Ctl, request: F) -> Result<T>
    where
        F: Fn(Arc<dyn Tracker>, String) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.online()?;
        let login = self.login(service)?;
        let access = self.access(service, None, ctl).await?;
        let answer = request(login.tracker.clone(), access.clone()).await;
        let Err(refused) = answer else { return answer };
        if refused.kind() != ErrorKind::Auth {
            return Err(refused);
        }
        let access = self.access(service, Some(&access), ctl).await?;
        let answer = request(login.tracker.clone(), access).await;
        if let Err(e) = &answer
            && e.kind() == ErrorKind::Auth
        {
            self.expired(service).await?;
        }
        answer
    }
    /// `refused` is a token the service has just turned down.
    async fn access(&self, service: Service, refused: Option<&str>, ctl: &Ctl) -> Result<String> {
        let login = self.login(service)?;
        let mut held = login.tokens.lock().await;
        if held.is_none() {
            let saved = self
                .disk(move |i| i.secrets.get(&format!("track/{service}")))
                .await?;
            *held = saved.map(|s| serde_json::from_str(&s)).transpose()?;
        }
        let Some(tokens) = held.clone() else {
            return Err(Error::new(ErrorKind::Auth, "nobody signed in").key("error-tracking-login"));
        };
        let ending = tokens
            .expires
            .is_some_and(|t| t.0 <= Timestamp::now().0 + EARLY);
        // Someone else may have renewed it while we waited for our turn.
        if refused.is_none_or(|r| r != tokens.access) && !ending {
            return Ok(tokens.access);
        }
        let client = self.client(service).await?;
        match login.tracker.refresh(&client, &tokens, ctl).await {
            Ok(next) => {
                let saved = serde_json::to_string(&next)?;
                self.disk(move |i| i.secrets.put(&format!("track/{service}"), &saved))
                    .await?;
                let access = next.access.clone();
                *held = Some(next);
                Ok(access)
            }
            Err(e) => {
                drop(held);
                if e.kind() == ErrorKind::Auth {
                    self.expired(service).await?;
                }
                Err(e)
            }
        }
    }
    async fn expired(&self, service: Service) -> Result<()> {
        let news = self
            .disk(move |i| {
                i.db.write(|tx| {
                    Ok(tx.execute(
                        "UPDATE track_account SET expired=1 WHERE service=? AND NOT expired",
                        [service.as_str()],
                    )? == 1)
                })
            })
            .await?;
        if news {
            let e = Error::new(ErrorKind::Auth, "login refused")
                .key("error-tracking-login")
                .arg("service", service);
            self.0.exec.emit(Event::Notice(Notice::from_error(&e)));
            self.0.exec.emit(Event::Settings);
        }
        Ok(())
    }

    // ── Links ─────────────────────────────────────────────────────────────────────

    pub async fn search(
        &self,
        service: Service,
        text: &str,
        ctl: &Ctl,
    ) -> Result<Vec<RemoteTitle>> {
        self.online()?;
        let text = text.trim();
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let login = self.login(service)?;
        // Searching works without an account, so a missing or broken login is no reason
        // to refuse.
        let token = self.access(service, None, ctl).await.ok();
        let client = self.client(service).await.or_else(|e| match service {
            Service::AniList => Ok(Client {
                id: String::new(),
                secret: None,
            }),
            Service::MyAnimeList => Err(e),
        })?;
        login
            .tracker
            .search(token.as_deref(), &client, text, ctl)
            .await
    }

    /// Titles of the service that may be this one, best first.
    pub async fn suggest(
        &self,
        manga: MangaId,
        service: Service,
        ctl: &Ctl,
    ) -> Result<Vec<Suggestion>> {
        let known = self
            .disk(move |i| i.db.read(|db| identity(db, manga)))
            .await?;
        let mut found: Vec<Suggestion> = Vec::new();
        for name in known.names.iter().take(3) {
            for title in self.search(service, name, ctl).await? {
                if found.iter().all(|s| s.title.id != title.id) {
                    let confidence = known.likeness(&title, service);
                    if confidence >= LEAST {
                        found.push(Suggestion { title, confidence });
                    }
                }
            }
            // Another name is worth a request only while nothing fits well.
            if found.iter().any(|s| s.confidence >= 0.9) {
                break;
            }
        }
        found.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
        Ok(found)
    }

    /// Tie a title to one on a service, then bring both sides together.
    pub async fn link(
        &self,
        manga: MangaId,
        service: Service,
        remote: &str,
        ctl: &Ctl,
    ) -> Result<Link> {
        let id = remote.to_owned();
        let tracked = self
            .call(service, ctl, |t, token| {
                let id = id.clone();
                async move { t.entry(&token, &id, ctl).await }
            })
            .await?;
        let title = tracked.title.clone();
        self.disk(move |i| i.db.write(|tx| tie(tx, manga, service, &title)))
            .await?;
        self.exchange(manga, service, Some(tracked), ctl).await?;
        let links = self.links(manga).await?;
        links
            .into_iter()
            .find(|l| l.service == service)
            .or_kind(ErrorKind::Internal, "the link just made")
    }
    /// The entry on the service stays as it is.
    pub async fn unlink(&self, manga: MangaId, service: Service) -> Result<()> {
        self.disk(move |i| {
            i.db.write(|tx| {
                for table in ["tracking", "track_queue"] {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE manga=? AND service=?"),
                        params![manga.0, service.as_str()],
                    )?;
                }
                Ok(())
            })
        })
        .await?;
        self.0.exec.emit(Event::Tracking(manga));
        Ok(())
    }
    pub async fn links(&self, manga: MangaId) -> Result<Vec<Link>> {
        self.disk(move |i| i.db.read(|db| links(db, manga))).await
    }

    // ── Changes ───────────────────────────────────────────────────────────────────

    /// Something about a title changed here: progress, state, score. Cheap, and safe
    /// to call often. Ignored in incognito mode.
    pub async fn changed(&self, manga: MangaId) -> Result<()> {
        let settings = (self.0.settings)();
        if settings.privacy.incognito {
            return Ok(());
        }
        let queued = self
            .disk(move |i| {
                let ready = Timestamp::now().0 + i64::from(settings.tracking.interval_minutes) * 60;
                i.db.write(|tx| note(tx, manga, &settings, ready))
            })
            .await?;
        if queued {
            self.0.exec.emit(Event::Tracking(manga));
            self.0.wake.notify_one();
        }
        Ok(())
    }

    /// Send every change whose time has come.
    pub async fn flush(&self, ctl: &Ctl) -> Result<FlushReport> {
        self.online()?;
        let _round = self.0.round.lock().await;
        let mut report = FlushReport::default();
        let mut closed: HashSet<Service> = HashSet::new();
        let due = self.disk(|i| i.db.read(due)).await?;
        for (manga, service, change) in due {
            ctl.check()?;
            if closed.contains(&service) || !self.0.logins.contains_key(&service) {
                continue;
            }
            match self.exchange(manga, service, None, ctl).await {
                Ok(()) => {
                    report.sent += 1;
                    // A change made during the exchange has replaced this one.
                    self.disk(move |i| {
                        i.db.write(|tx| {
                            tx.execute(
                                "DELETE FROM track_queue WHERE manga=? AND service=? AND change=?",
                                params![manga.0, service.as_str(), change],
                            )?;
                            Ok(())
                        })
                    })
                    .await?;
                    self.0.exec.emit(Event::Tracking(manga));
                }
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    report.failed += 1;
                    tracing::info!(%service, manga = manga.0, "tracking: {e:#}");
                    if e.kind().is_transient() || e.kind() == ErrorKind::Auth {
                        // The next title would meet the same wall.
                        closed.insert(service);
                    }
                    self.disk(move |i| i.db.write(|tx| postpone(tx, manga, service, &e)))
                        .await?;
                    self.0.exec.emit(Event::Tracking(manga));
                }
            }
        }
        report.waiting = self
            .disk(|i| {
                i.db.read(|db| {
                    Ok(db.query_row("SELECT count(*) FROM track_queue", [], |r| r.get(0))?)
                })
            })
            .await?;
        Ok(report)
    }

    /// Bring one title together on both sides.
    async fn exchange(
        &self,
        manga: MangaId,
        service: Service,
        known: Option<Tracked>,
        ctl: &Ctl,
    ) -> Result<()> {
        let remote: Option<String> = self
            .disk(move |i| {
                i.db.read(|db| {
                    Ok(db
                        .prepare_cached("SELECT remote FROM tracking WHERE manga=? AND service=?")?
                        .query_row(params![manga.0, service.as_str()], |r| r.get(0))
                        .optional()?)
                })
            })
            .await?;
        let Some(remote) = remote else { return Ok(()) };
        let tracked = match known {
            Some(tracked) => tracked,
            None => {
                self.call(service, ctl, |t, token| {
                    let id = remote.clone();
                    async move { t.entry(&token, &id, ctl).await }
                })
                .await?
            }
        };
        let there = tracked.entry.clone();
        let agreed = self
            .disk(move |i| {
                let settings = (i.settings)();
                i.db.read(|db| {
                    let Some(here) = local::here(db, manga)? else {
                        return Ok(None);
                    };
                    let base = local::base(db, manga, service)?;
                    Ok(Some(agree(
                        &here,
                        there.as_ref(),
                        base.as_ref(),
                        &pending(db, manga, service)?,
                        scale(db, service)?,
                        &settings.tracking,
                    )))
                })
            })
            .await?;
        let Some(agreed) = agreed else { return Ok(()) };
        let entry = if agreed.send.is_empty() {
            tracked.entry.clone().unwrap_or_default()
        } else {
            let change = agreed.send.clone();
            self.call(service, ctl, |t, token| {
                let (id, change) = (remote.clone(), change.clone());
                async move { t.update(&token, &id, &change, ctl).await }
            })
            .await?
        };
        let title = tracked.title;
        let touched = agreed.state.is_some() || agreed.score.is_some();
        let read = self
            .disk(move |i| {
                i.db.write(|tx| {
                    tx.execute(
                        "UPDATE tracking SET total=?,title=?,url=? WHERE manga=? AND service=?",
                        params![
                            title.chapters,
                            title.title,
                            title.url,
                            manga.0,
                            service.as_str()
                        ],
                    )?;
                    let read = local::follow(tx, manga, &agreed)?;
                    local::remember(
                        tx,
                        manga,
                        service,
                        &entry,
                        &agreed.conflicts,
                        Timestamp::now(),
                    )?;
                    Ok(read)
                })
            })
            .await?;
        if !read.is_empty() {
            self.0.exec.emit(Event::Chapters(manga, read.clone()));
        }
        if touched || !read.is_empty() {
            self.0.exec.emit(Event::Manga(vec![manga]));
        }
        self.0.exec.emit(Event::Tracking(manga));
        Ok(())
    }

    /// Read the reader's list again and follow what changed there. Returns how many
    /// linked titles were compared.
    pub async fn pull(&self, service: Service, ctl: &Ctl) -> Result<u32> {
        let _round = self.0.round.lock().await;
        let list = self.whole_list(service, ctl).await?;
        let linked = self
            .disk(move |i| i.db.read(|db| linked(db, service)))
            .await?;
        let mut compared = 0;
        for tracked in list {
            for manga in linked.get(&tracked.title.id).into_iter().flatten() {
                ctl.check()?;
                self.exchange(*manga, service, Some(tracked.clone()), ctl)
                    .await?;
                compared += 1;
            }
        }
        self.disk(move |i| {
            i.db.write(|tx| {
                tx.execute(
                    "UPDATE track_account SET synced=? WHERE service=?",
                    params![Timestamp::now().0, service.as_str()],
                )?;
                Ok(())
            })
        })
        .await?;
        Ok(compared)
    }
    async fn whole_list(&self, service: Service, ctl: &Ctl) -> Result<Vec<Tracked>> {
        let user = self
            .accounts()
            .await?
            .into_iter()
            .find(|a| a.service == service)
            .map(|a| a.user)
            .ok_or_else(|| {
                Error::new(ErrorKind::Auth, "nobody signed in").key("error-tracking-login")
            })?;
        let mut all: Vec<Tracked> = Vec::new();
        for part in 0..200 {
            let (mut found, more) = self
                .call(service, ctl, |t, token| {
                    let user = user.clone();
                    async move { t.library(&token, &user, part, ctl).await }
                })
                .await?;
            all.append(&mut found);
            if !more {
                break;
            }
        }
        let mut seen = HashSet::new();
        all.retain(|t| seen.insert(t.title.id.clone()));
        Ok(all)
    }

    /// Bring the whole list into the library: titles already here are linked, the
    /// others are added without a source, ready to be given one.
    pub async fn import(&self, service: Service, ctl: &Ctl) -> Result<ImportReport> {
        let _round = self.0.round.lock().await;
        let list = self.whole_list(service, ctl).await?;
        let mut linked = self
            .disk(move |i| i.db.read(|db| linked(db, service)))
            .await?;
        let mut names = self.disk(|i| i.db.read(Catalogue::load)).await?;
        let mut report = ImportReport::default();
        for tracked in list {
            ctl.check()?;
            let title = tracked.title.clone();
            if linked.contains_key(&title.id) {
                report.known += 1;
                continue;
            }
            let (manga, created) = match names.find(&title, service) {
                Some(manga) => (manga, false),
                None => {
                    let new = title.clone();
                    let entry = tracked.entry.clone().unwrap_or_default();
                    let manga = self
                        .disk(move |i| i.db.write(|tx| add_title(tx, service, &new, &entry)))
                        .await?;
                    (manga, true)
                }
            };
            names.taken.insert((manga, service));
            linked.insert(title.id.clone(), vec![manga]);
            self.disk(move |i| i.db.write(|tx| tie(tx, manga, service, &title)))
                .await?;
            match self.exchange(manga, service, Some(tracked), ctl).await {
                Ok(()) if created => report.created += 1,
                Ok(()) => report.linked += 1,
                Err(e) if e.is_cancelled() || e.kind().is_transient() => return Err(e),
                Err(e) => {
                    tracing::warn!(%service, "title not imported: {e:#}");
                    report.failed += 1;
                }
            }
        }
        self.0.exec.emit(Event::Library);
        Ok(report)
    }

    // ── Conflicts ─────────────────────────────────────────────────────────────────

    pub async fn conflicts(&self) -> Result<Vec<Conflict>> {
        self.disk(|i| i.db.read(conflicts)).await
    }
    pub async fn resolve(
        &self,
        manga: MangaId,
        service: Service,
        field: ConflictField,
        keep: Keep,
    ) -> Result<()> {
        self.disk(move |i| {
            i.db.write(|tx| {
                let mut open = pending(tx, manga, service)?;
                let Some(at) = open.iter().position(|c| c.field == field) else {
                    bail!(NotFound, "no such conflict");
                };
                let settled = open.remove(at);
                // The entry agreed on last already holds their value. Keeping ours
                // needs nothing more: it now counts as a change made here.
                if keep == Keep::There {
                    let sql = match field {
                        ConflictField::State => "UPDATE manga SET state=?1 WHERE id=?2",
                        ConflictField::Score => "UPDATE manga SET rating=nullif(?1,0) WHERE id=?2",
                    };
                    tx.execute(sql, params![settled.there, manga.0])?;
                }
                let rest = (!open.is_empty())
                    .then(|| serde_json::to_string(&open))
                    .transpose()?;
                tx.execute(
                    "UPDATE tracking SET conflict=? WHERE manga=? AND service=?",
                    params![rest, manga.0, service.as_str()],
                )?;
                Ok(())
            })
        })
        .await?;
        self.changed(manga).await?;
        self.0.exec.emit(Event::Manga(vec![manga]));
        self.0.exec.emit(Event::Tracking(manga));
        Ok(())
    }
}

fn accounts(db: &Connection) -> Result<Vec<Account>> {
    let rows = db
        .prepare_cached(
            "SELECT service,user,name,scale,synced,expired,
                (SELECT count(*) FROM track_queue q WHERE q.service=track_account.service)
             FROM track_account ORDER BY service",
        )?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, u32>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(service, user, name, scale, synced, expired, waiting)| {
            Some(Account {
                service: service.parse().ok()?,
                user,
                name,
                scale: ScoreScale::from_code(scale),
                synced: synced.map(Timestamp),
                expired,
                waiting,
            })
        })
        .collect())
}
fn scale(db: &Connection, service: Service) -> Result<ScoreScale> {
    Ok(db
        .prepare_cached("SELECT scale FROM track_account WHERE service=?")?
        .query_row([service.as_str()], |r| r.get(0))
        .optional()?
        .map(ScoreScale::from_code)
        .unwrap_or_default())
}
fn pending(db: &Connection, manga: MangaId, service: Service) -> Result<Vec<Conflict>> {
    let raw: Option<Option<String>> = db
        .prepare_cached("SELECT conflict FROM tracking WHERE manga=? AND service=?")?
        .query_row(params![manga.0, service.as_str()], |r| r.get(0))
        .optional()?;
    Ok(raw
        .flatten()
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_default())
}
fn conflicts(db: &Connection) -> Result<Vec<Conflict>> {
    let rows = db
        .prepare_cached(
            "SELECT t.manga,t.service,m.title,t.conflict FROM tracking t JOIN manga m ON m.id=t.manga
             WHERE t.conflict IS NOT NULL ORDER BY m.sort_key",
        )?
        .query_map([], |r| {
            Ok((
                MangaId(r.get(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (manga, service, title, raw) in rows {
        let Ok(service) = service.parse::<Service>() else {
            continue;
        };
        for mut c in serde_json::from_str::<Vec<Conflict>>(&raw)? {
            c.link = Some((manga, service));
            c.title.clone_from(&title);
            out.push(c);
        }
    }
    Ok(out)
}

fn links(db: &Connection, manga: MangaId) -> Result<Vec<Link>> {
    let rows = db
        .prepare_cached(
            "SELECT t.entry,t.state,t.progress,t.volumes,t.score,t.started,t.completed,t.private,
                t.service,t.remote,t.title,t.url,t.total,t.synced,q.change,q.error
             FROM tracking t LEFT JOIN track_queue q ON q.manga=t.manga AND q.service=t.service
             WHERE t.manga=? ORDER BY t.service",
        )?
        .query_map([manga.0], |r| {
            Ok((
                local::entry(r)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, String>(11)?,
                r.get::<_, Option<u32>>(12)?,
                r.get::<_, Option<i64>>(13)?,
                r.get::<_, Option<String>>(14)?,
                r.get::<_, Option<String>>(15)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for (entry, service, remote, title, url, total, synced, change, error) in rows {
        // Links to services Sumiya does not speak to are kept for backups only.
        let Ok(service) = service.parse() else {
            continue;
        };
        out.push(Link {
            manga,
            service,
            remote,
            title,
            url,
            total,
            entry,
            synced: synced.map(Timestamp),
            waiting: change
                .map(|c| serde_json::from_str::<Change>(&c))
                .transpose()?,
            error,
        });
    }
    Ok(out)
}
/// Which titles of the library are linked to each title of a service. Two editions of
/// a work may share one.
fn linked(db: &Connection, service: Service) -> Result<HashMap<String, Vec<MangaId>>> {
    let mut out: HashMap<String, Vec<MangaId>> = HashMap::new();
    let mut stmt = db.prepare_cached("SELECT remote,manga FROM tracking WHERE service=?")?;
    for row in stmt.query_map([service.as_str()], |r| {
        Ok((r.get::<_, String>(0)?, MangaId(r.get(1)?)))
    })? {
        let (remote, manga) = row?;
        out.entry(remote).or_default().push(manga);
    }
    Ok(out)
}
fn tie(tx: &Transaction<'_>, manga: MangaId, service: Service, title: &RemoteTitle) -> Result<()> {
    tx.execute(
        "INSERT INTO tracking(manga,service,remote,title,url,total) VALUES(?,?,?,?,?,?)
         ON CONFLICT(manga,service) DO UPDATE SET title=excluded.title,url=excluded.url,total=excluded.total,
            entry=CASE WHEN remote=excluded.remote THEN entry END,synced=CASE WHEN remote=excluded.remote THEN synced END,
            conflict=CASE WHEN remote=excluded.remote THEN conflict END,remote=excluded.remote",
        params![
            manga.0,
            service.as_str(),
            title.id,
            title.title,
            title.url,
            title.chapters
        ],
    )?;
    Ok(())
}

/// Write down what each service still has to hear about a title.
fn note(tx: &Transaction<'_>, manga: MangaId, settings: &Settings, ready: i64) -> Result<bool> {
    let Some(here) = local::here(tx, manga)? else {
        return Ok(false);
    };
    let services: Vec<String> = tx
        .prepare_cached(
            "SELECT t.service FROM tracking t JOIN track_account a ON a.service=t.service WHERE t.manga=?",
        )?
        .query_map([manga.0], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut any = false;
    for service in services.iter().filter_map(|s| s.parse::<Service>().ok()) {
        let base = local::base(tx, manga, service)?;
        let change = agree(
            &here,
            base.as_ref(),
            base.as_ref(),
            &pending(tx, manga, service)?,
            scale(tx, service)?,
            &settings.tracking,
        )
        .send;
        if change.is_empty() {
            // Put back as it was before anything left.
            any |= tx.execute(
                "DELETE FROM track_queue WHERE manga=? AND service=?",
                params![manga.0, service.as_str()],
            )? > 0;
            continue;
        }
        tx.prepare_cached(
            "INSERT INTO track_queue(manga,service,change,created,ready) VALUES(?,?,?,unixepoch(),?)
             ON CONFLICT(manga,service) DO UPDATE SET change=excluded.change,
                ready=CASE WHEN attempts>0 THEN ready ELSE min(ready,excluded.ready) END",
        )?
        .execute(params![
            manga.0,
            service.as_str(),
            serde_json::to_string(&change)?,
            ready
        ])?;
        any = true;
    }
    Ok(any)
}
fn due(db: &Connection) -> Result<Vec<(MangaId, Service, String)>> {
    let rows = db
        .prepare_cached(
            "SELECT q.manga,q.service,q.change FROM track_queue q JOIN track_account a ON a.service=q.service
             WHERE q.ready<=unixepoch() AND NOT a.expired ORDER BY q.created,q.manga",
        )?
        .query_map([], |r| {
            Ok((
                MangaId(r.get(0)?),
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(m, s, c)| Some((m, s.parse().ok()?, c)))
        .collect())
}
fn postpone(tx: &Transaction<'_>, manga: MangaId, service: Service, e: &Error) -> Result<()> {
    // Waiting longer helps when the service is out of reach. When it refuses the change
    // itself, once a day is enough.
    let (base, most) = if e.kind().is_transient() {
        (60, 6 * 3600)
    } else {
        (86_400, 86_400)
    };
    let text: String = format!("{}\n{e}", e.message_key())
        .chars()
        .take(400)
        .collect();
    tx.execute(
        "UPDATE track_queue SET attempts=attempts+1,ready=unixepoch()+min(?3<<min(attempts,10),?4),error=?5
         WHERE manga=?1 AND service=?2",
        params![manga.0, service.as_str(), base, most, text],
    )?;
    Ok(())
}

/// What a title is called, for recognising it elsewhere.
struct Identity {
    names: Vec<String>,
    year: Option<i32>,
    novel: bool,
    author: Option<String>,
    /// Already recognised by the metadata service.
    remote: HashMap<Service, String>,
}
fn identity(db: &Connection, manga: MangaId) -> Result<Identity> {
    let mut out = db
        .prepare_cached(
            "SELECT m.title,m.year,m.kind,m.author,w.anilist,w.myanimelist FROM manga m LEFT JOIN work w ON w.id=m.work WHERE m.id=?",
        )?
        .query_row([manga.0], |r| {
            let mut remote = HashMap::new();
            for (service, at) in [(Service::AniList, 4), (Service::MyAnimeList, 5)] {
                if let Some(id) = r.get::<_, Option<i64>>(at)? {
                    remote.insert(service, id.to_string());
                }
            }
            Ok(Identity {
                names: vec![r.get(0)?],
                year: r.get(1)?,
                novel: ContentKind::from_code(r.get(2)?) == ContentKind::Novel,
                author: r.get(3)?,
                remote,
            })
        })
        .optional()?
        .or_kind(ErrorKind::NotFound, "no such title")?;
    out.names.extend(
        db.prepare_cached("SELECT title FROM manga_alias WHERE manga=?")?
            .query_map([manga.0], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    );
    Ok(out)
}
impl Identity {
    fn likeness(&self, title: &RemoteTitle, service: Service) -> f32 {
        if self.remote.get(&service) == Some(&title.id) {
            return 1.;
        }
        let theirs = || std::iter::once(&title.title).chain(&title.titles);
        let mut best = self
            .names
            .iter()
            .flat_map(|a| theirs().map(move |b| text::similarity(a, b)))
            .fold(0., f32::max);
        // Same name, other work: a novel, a remake years later, another author.
        if title.novel != self.novel {
            best *= 0.8;
        }
        if let (Some(a), Some(b)) = (self.year, title.year)
            && (a - b).abs() > 2
        {
            best *= 0.9;
        }
        if let Some(author) = &self.author
            && !title.authors.is_empty()
        {
            let same = title
                .authors
                .iter()
                .map(|a| text::similarity(a, author))
                .fold(0., f32::max);
            if same > 0.8 {
                best += (1. - best) * 0.3;
            }
        }
        best.clamp(0., 1.)
    }
}

/// Names of the whole library, for recognising many titles at once. Only names that
/// are the same but for spelling count: nobody checks these matches.
struct Catalogue {
    names: HashMap<String, Vec<MangaId>>,
    ids: HashMap<(Service, String), MangaId>,
    taken: HashSet<(MangaId, Service)>,
}
impl Catalogue {
    fn load(db: &Connection) -> Result<Self> {
        let mut out = Self {
            names: HashMap::new(),
            ids: HashMap::new(),
            taken: HashSet::new(),
        };
        let mut stmt = db.prepare(
            "SELECT id,title FROM manga WHERE favorite UNION ALL
             SELECT a.manga,a.title FROM manga_alias a JOIN manga m ON m.id=a.manga WHERE m.favorite",
        )?;
        for row in stmt.query_map([], |r| Ok((MangaId(r.get(0)?), r.get::<_, String>(1)?)))? {
            let (manga, name) = row?;
            let key = text::loose_romaji(&name);
            if !key.is_empty() {
                let list = out.names.entry(key).or_default();
                if !list.contains(&manga) {
                    list.push(manga);
                }
            }
        }
        let mut stmt = db.prepare(
            "SELECT m.id,w.anilist,w.myanimelist FROM manga m JOIN work w ON w.id=m.work WHERE m.favorite",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let manga = MangaId(r.get(0)?);
            for (service, at) in [(Service::AniList, 1), (Service::MyAnimeList, 2)] {
                if let Some(id) = r.get::<_, Option<i64>>(at)? {
                    out.ids.entry((service, id.to_string())).or_insert(manga);
                }
            }
        }
        let mut stmt = db.prepare("SELECT manga,service,remote FROM tracking")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            if let Ok(service) = r.get::<_, String>(1)?.parse::<Service>() {
                let manga = MangaId(r.get(0)?);
                out.ids.insert((service, r.get(2)?), manga);
                out.taken.insert((manga, service));
            }
        }
        Ok(out)
    }
    fn find(&self, title: &RemoteTitle, service: Service) -> Option<MangaId> {
        let free = |m: &MangaId| !self.taken.contains(&(*m, service));
        let by_id = [
            Some((service, title.id.clone())),
            title
                .myanimelist
                .clone()
                .map(|id| (Service::MyAnimeList, id)),
        ]
        .into_iter()
        .flatten()
        .find_map(|k| self.ids.get(&k).copied().filter(free));
        by_id.or_else(|| {
            std::iter::once(&title.title)
                .chain(&title.titles)
                .find_map(|name| {
                    // A name shared by two titles proves nothing.
                    match self.names.get(&text::loose_romaji(name))?.as_slice() {
                        [one] => Some(*one).filter(free),
                        _ => None,
                    }
                })
        })
    }
}

/// Descriptions come with a little HTML.
fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('>') else {
            rest = &rest[at..];
            break;
        };
        if rest[at..]
            .get(..3)
            .is_some_and(|t| t.eq_ignore_ascii_case("<br"))
            && !out.ends_with('\n')
        {
            out.push('\n');
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    for (code, c) in [
        ("&quot;", "\""),
        ("&#039;", "'"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&amp;", "&"),
    ] {
        out = out.replace(code, c);
    }
    out.trim().to_owned()
}

fn add_title(
    tx: &Transaction<'_>,
    service: Service,
    title: &RemoteTitle,
    entry: &Entry,
) -> Result<MangaId> {
    let author = title.authors.first();
    let id: i64 = tx.query_row(
        "INSERT INTO manga(package,source,url,title,sort_key,author,description,publication,kind,cover_url,year,favorite,state,rating,added)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12,?13,unixepoch())
         ON CONFLICT(package,source,url) DO UPDATE SET favorite=1 RETURNING id",
        params![
            format!("unbound/{service}"),
            service.placeholder(),
            title.url,
            title.title,
            text::sort_key(&title.title),
            author,
            title.description.as_deref().map(plain_text),
            title.publication.code(),
            if title.novel { ContentKind::Novel } else { ContentKind::Unknown }.code(),
            title.cover,
            title.year,
            entry.state.code(),
            entry.score
        ],
        |r| r.get(0),
    )?;
    for name in title.titles.iter().take(40) {
        // Not `OR IGNORE`, which would also rule in the trigger that feeds the search.
        tx.prepare_cached(
            "INSERT INTO manga_alias(manga,title) VALUES(?,?) ON CONFLICT DO NOTHING",
        )?
        .execute(params![id, name])?;
    }
    if let Some(author) = author {
        tx.execute(
            "INSERT OR IGNORE INTO manga_person VALUES(?,?,0)",
            params![id, author],
        )?;
    }
    Ok(MangaId(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptions_without_markup() {
        assert_eq!(
            plain_text("One<br><br>\nTwo <i>three</i> &amp; 4 < 5"),
            "One\n\nTwo three & 4 < 5"
        );
    }
    #[test]
    fn likeness() {
        let mine = Identity {
            names: vec!["Shingeki no Kyojin".into(), "Attack on Titan".into()],
            year: Some(2009),
            novel: false,
            author: Some("Hajime Isayama".into()),
            remote: HashMap::new(),
        };
        let title = |name: &str, novel, year, author: &str| RemoteTitle {
            title: name.into(),
            novel,
            year,
            authors: vec![author.into()],
            ..RemoteTitle::default()
        };
        let right = mine.likeness(
            &title("Attack on Titan", false, Some(2009), "Hajime Isayama"),
            Service::AniList,
        );
        let novel = mine.likeness(
            &title("Attack on Titan", true, Some(2014), "Hiroshi Seko"),
            Service::AniList,
        );
        let other = mine.likeness(
            &title("Vagabond", false, None, "Takehiko Inoue"),
            Service::AniList,
        );
        assert!(
            right > 0.99 && novel < 0.8 && other < LEAST,
            "{right} {novel} {other}"
        );
    }
}
