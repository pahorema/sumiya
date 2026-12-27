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
    NoticeLevel, Priority, Result, SecretStore, Settings, Timestamp, bail, ensure, text,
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

enum Pending {
    Browser(String),
    Paste(Attempt),
}
impl Pending {
    fn state(&self) -> &str {
        match self {
            Self::Browser(state) => state,
            Self::Paste(attempt) => &attempt.state,
        }
    }
}

struct Login {
    tracker: Arc<dyn Tracker>,
    pending: Mutex<Option<Pending>>,
    /// Held while tokens are renewed, so that two requests never do it twice: the
    /// second renewal would revoke what the first one obtained.
    tokens: Arc<tokio::sync::Mutex<Option<Tokens>>>,
    /// One list or queue at a time for this service. Interactive operations
    /// take only `turn`, which is released between titles and list pages.
    batch: tokio::sync::Mutex<()>,
    turn: tokio::sync::Mutex<()>,
    session: Mutex<CancellationToken>,
    wake: Notify,
}
impl Login {
    fn session(&self) -> CancellationToken {
        lock(&self.session).clone()
    }

    async fn turn(
        &self,
        session: &CancellationToken,
        ctl: &Ctl,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        Self::wait(&self.turn, session, ctl).await
    }

    async fn batch(
        &self,
        session: &CancellationToken,
        ctl: &Ctl,
        notify: Option<&Exec>,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>> {
        ctl.check()?;
        if session.is_cancelled() {
            return Err(Error::cancelled());
        }
        if let Ok(guard) = self.batch.try_lock() {
            return Ok(guard);
        }
        if let Some(exec) = notify {
            exec.emit(Event::Notice(Notice::new(
                NoticeLevel::Info,
                "tracking-waiting-for-queue",
            )));
        }
        Self::wait(&self.batch, session, ctl).await
    }

    async fn wait<'a>(
        lock: &'a tokio::sync::Mutex<()>,
        session: &CancellationToken,
        ctl: &Ctl,
    ) -> Result<tokio::sync::MutexGuard<'a, ()>> {
        tokio::select! {
            biased;
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
            () = session.cancelled() => Err(Error::cancelled()),
            guard = lock.lock() => Ok(guard),
        }
    }

    fn changed_account(&self) {
        std::mem::take(&mut *lock(&self.session)).cancel();
    }
}
struct Inner {
    exec: Exec,
    db: Database,
    secrets: Secrets,
    settings: SettingsSource,
    logins: HashMap<Service, Login>,
    port: u16,
    /// Both services use the same return port. Release it before binding again.
    listener: tokio::sync::Mutex<()>,
    browser: Mutex<CancellationToken>,
}
impl Inner {
    fn wake(&self) {
        for login in self.logins.values() {
            login.wake.notify_one();
        }
    }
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
        anilist: Arc<Mutex<Option<std::time::Instant>>>,
    ) -> Result<Self> {
        let trackers = Service::ALL
            .iter()
            .map(|s| tracker(*s, Endpoints::official(*s), anilist.clone()))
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
                            pending: Mutex::new(None),
                            tokens: Arc::default(),
                            batch: tokio::sync::Mutex::new(()),
                            turn: tokio::sync::Mutex::new(()),
                            session: Mutex::default(),
                            wake: Notify::new(),
                        },
                    )
                })
                .collect(),
            port,
            listener: tokio::sync::Mutex::new(()),
            browser: Mutex::new(CancellationToken::new()),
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
        for &service in self.0.logins.keys() {
            let me = self.clone();
            self.0.exec.service("tracking", move |stop| async move {
                me.serve(service, stop).await;
            });
        }
    }
    async fn serve(&self, service: Service, stop: CancellationToken) {
        let ctl = background().cancel_with(stop.clone());
        let login = &self.0.logins[&service];
        loop {
            if !(self.0.settings)().network.offline {
                if let Err(e) = self.flush_service(service, &ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("tracking changes not sent: {e:#}");
                }
                if let Err(e) = self.pull_when_due(service, &ctl).await
                    && !e.is_cancelled()
                {
                    tracing::warn!("tracking lists not read: {e:#}");
                }
            }
            tokio::select! {
                () = stop.cancelled() => return,
                () = login.wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
        }
    }
    async fn pull_when_due(&self, service: Service, ctl: &Ctl) -> Result<()> {
        let before = Timestamp::now().0 - PULL_EVERY;
        if self
            .accounts()
            .await?
            .iter()
            .any(|a| a.service == service && !a.expired && a.synced.is_none_or(|t| t.0 < before))
        {
            self.pull_list(service, ctl, false).await?;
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
        self.0.wake();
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
        ctl.check()?;
        let waiting = ctl.cancel.child_token();
        std::mem::replace(&mut *lock(&self.0.browser), waiting.clone()).cancel();
        let client = self.client(service).await?;
        let listener = self.0.listener.lock().await;
        let browser = ctl.clone().cancel_with(waiting);
        browser.check()?;
        let door = Loopback::open(self.0.port, service.as_str()).await?;
        let attempt = Attempt {
            client,
            redirect: Some(door.address()),
            state: random_text()?,
            verifier: random_text()?,
        };
        open(&login.tracker.authorise(&attempt)?)?;
        *lock(&login.pending) = Some(Pending::Browser(attempt.state.clone()));
        let grant = door.wait(&attempt.state, texts, &browser).await?;
        drop(door);
        drop(listener);
        self.enter(service, &attempt, grant, &browser).await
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
        open(&login.tracker.authorise(&attempt)?)?;
        *lock(&login.pending) = Some(Pending::Paste(attempt));
        Ok(())
    }
    pub async fn finish_paste(&self, service: Service, text: &str, ctl: &Ctl) -> Result<Account> {
        self.online()?;
        let attempt = match &*lock(&self.login(service)?.pending) {
            Some(Pending::Paste(attempt)) => attempt.clone(),
            _ => bail!(Invalid, "the sign-in was not started"),
        };
        let grant = pasted(text, &attempt.state, Timestamp::now()).map_err(|e| {
            if e.kind() == ErrorKind::Invalid {
                e.key("error-tracking-code")
            } else {
                e
            }
        })?;
        self.enter(service, &attempt, grant, ctl).await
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
        // Never change whose account a running exchange is using. Nor may a
        // late browser response undo a disconnect or a newer sign-in.
        let _turn = login.turn.lock().await;
        let mut held = login.tokens.lock().await;
        ctl.check()?;
        if lock(&login.pending)
            .as_ref()
            .is_none_or(|p| p.state() != attempt.state)
        {
            return Err(Error::cancelled());
        }
        let saved = serde_json::to_string(&tokens)?;
        let mut account = Account {
            service,
            user: user.clone(),
            name: name.clone(),
            scale,
            synced: None,
            expired: false,
            waiting: 0,
        };
        account.waiting = self.disk(move |i| {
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
                if before.as_deref() != Some(user.as_str()) {
                    // Older versions left the last exchange behind on logout.
                    // Keep never-synced entries imported from a backup.
                    forget(tx, service, before.is_none())?;
                } else {
                    // A refused login postpones the queue for a day. There is
                    // no reason to keep waiting after reconnecting it.
                    tx.execute(
                        "UPDATE track_queue SET attempts=0,ready=0,error=NULL WHERE service=? AND attempts>0",
                        [service.as_str()],
                    )?;
                }
                tx.execute(
                    "INSERT INTO track_account(service,user,name,scale) VALUES(?,?,?,?)
                     ON CONFLICT(service) DO UPDATE SET user=excluded.user,name=excluded.name,scale=excluded.scale,expired=0,synced=NULL",
                    params![service.as_str(), user, name, scale.code()],
                )?;
                Ok(tx.query_row("SELECT count(*) FROM track_queue WHERE service=?", [service.as_str()], |r| r.get(0))?)
            })
        })
        .await?;
        login.changed_account();
        *held = Some(tokens);
        drop(held);
        lock(&login.pending).take_if(|p| p.state() == attempt.state);
        self.0.exec.emit(Event::Settings);
        login.wake.notify_one();
        Ok(account)
    }
    /// Forget the login and what waits to be sent. Links stay.
    pub async fn sign_out(&self, service: Service) -> Result<()> {
        let login = self.login(service)?;
        // Interrupt a request waiting for the rate limit before taking the
        // turn. A write already in progress finishes before the account goes.
        login.session().cancel();
        let _turn = login.turn.lock().await;
        let mut held = login.tokens.lock().await;
        login.changed_account();
        *lock(&login.pending) = None;
        self.disk(move |i| {
            i.secrets.remove(&format!("track/{service}"))?;
            i.db.write(|tx| {
                tx.execute(
                    "DELETE FROM track_account WHERE service=?",
                    [service.as_str()],
                )?;
                forget(tx, service, false)
            })
        })
        .await?;
        *held = None;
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
        let session = login.session();
        let send = async {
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
        };
        tokio::select! {
            biased;
            () = session.cancelled() => Err(Error::cancelled()),
            result = send => result,
        }
    }
    /// `refused` is a token the service has just turned down.
    async fn access(&self, service: Service, refused: Option<&str>, ctl: &Ctl) -> Result<String> {
        let login = self.login(service)?;
        let mut held = tokio::select! {
            held = login.tokens.clone().lock_owned() => held,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        if held.is_none() {
            let saved = self
                .disk(move |i| i.secrets.get(&format!("track/{service}")))
                .await;
            if let Err(e) = &saved
                && e.kind() == ErrorKind::Auth
            {
                self.expired(service).await?;
            }
            *held = saved?.map(|s| serde_json::from_str(&s)).transpose()?;
        }
        let Some(tokens) = held.as_ref() else {
            return Err(Error::new(ErrorKind::Auth, "nobody signed in").key("error-tracking-login"));
        };
        let ending = tokens
            .expires
            .is_some_and(|t| t.0 <= Timestamp::now().0 + EARLY);
        // Someone else may have renewed it while we waited for our turn.
        if refused.is_none_or(|r| r != tokens.access) && !ending {
            return Ok(tokens.access.clone());
        }
        let client = self.client(service).await?;
        ctl.check()?;
        // A refresh can revoke the old login. Once it leaves, the page may
        // stop waiting but the new login must still reach the vault.
        let tracker = login.tracker.clone();
        let tokens = tokens.clone();
        let me = self.clone();
        let renew = background().cancel_with(login.session());
        let renewal = self.0.exec.vital(async move {
            let next = tracker.refresh(&client, &tokens, &renew).await;
            if let Err(e) = &next
                && e.kind() == ErrorKind::Auth
            {
                me.expired(service).await?;
            }
            let next = next?;
            let saved = serde_json::to_string(&next)?;
            let access = next.access.clone();
            *held = Some(next);
            me.disk(move |i| i.secrets.put(&format!("track/{service}"), &saved))
                .await?;
            Ok(access)
        });
        tokio::select! {
            result = renewal => result.map_err(|e| Error::from_cause(ErrorKind::Internal, e))?,
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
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
        let login = self.login(service)?;
        let _turn = login.turn(&login.session(), ctl).await?;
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
        self.exchange(manga, service, Some(tracked), false, ctl)
            .await?;
        let links = self.links(manga).await?;
        links
            .into_iter()
            .find(|l| l.service == service)
            .or_kind(ErrorKind::Internal, "the link just made")
    }
    /// The entry on the service stays as it is.
    pub async fn unlink(&self, manga: MangaId, service: Service) -> Result<()> {
        let _turn = self.login(service)?.turn.lock().await;
        self.disk(move |i| {
            i.db.write(|tx| {
                for table in ["tracking", "track_queue"] {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE manga=? AND service=?"),
                        params![manga.0, service.as_str()],
                    )?;
                }
                touch(tx, manga)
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
            self.0.wake();
        }
        Ok(())
    }

    /// Send every change whose time has come.
    pub async fn flush(&self, ctl: &Ctl) -> Result<FlushReport> {
        let (a, b) = tokio::join!(
            self.flush_service(Service::AniList, ctl),
            self.flush_service(Service::MyAnimeList, ctl),
        );
        let (a, b) = (a?, b?);
        Ok(FlushReport {
            sent: a.sent + b.sent,
            failed: a.failed + b.failed,
            waiting: a.waiting + b.waiting,
        })
    }

    /// Send only this service's changes, without waiting for another service.
    pub async fn flush_service(&self, service: Service, ctl: &Ctl) -> Result<FlushReport> {
        self.online()?;
        let mut report = FlushReport::default();
        let Some(login) = self.0.logins.get(&service) else {
            return Ok(report);
        };
        let session = login.session();
        let _batch = login
            .batch(
                &session,
                ctl,
                (ctl.priority() != Priority::Background).then_some(&self.0.exec),
            )
            .await?;
        let due = self.disk(move |i| i.db.read(|db| due(db, service))).await?;
        for (manga, change) in due {
            let _turn = login.turn(&session, ctl).await?;
            match self.exchange(manga, service, None, true, ctl).await {
                Ok(()) => report.sent += 1,
                Err(e) if e.is_cancelled() => return Err(e),
                Err(e) => {
                    report.failed += 1;
                    tracing::info!(%service, manga = manga.0, "tracking: {e:#}");
                    let closed = e.kind().is_transient() || e.kind() == ErrorKind::Auth;
                    self.disk(move |i| i.db.write(|tx| postpone(tx, manga, service, &change, &e)))
                        .await?;
                    self.0.exec.emit(Event::Tracking(manga));
                    if closed {
                        break;
                    }
                }
            }
        }
        report.waiting = self
            .disk(move |i| {
                i.db.read(|db| {
                    Ok(db.query_row(
                        "SELECT count(*) FROM track_queue WHERE service=?",
                        [service.as_str()],
                        |r| r.get(0),
                    )?)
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
        from_queue: bool,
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
        let Some(remote) = remote else {
            // Sync can remove a link without going through `unlink`.
            return self
                .disk(move |i| {
                    i.db.write(|tx| {
                        tx.execute(
                            "DELETE FROM track_queue WHERE manga=?1 AND service=?2 AND NOT EXISTS(
                        SELECT 1 FROM tracking WHERE manga=?1 AND service=?2)",
                            params![manga.0, service.as_str()],
                        )?;
                        Ok(())
                    })
                })
                .await;
        };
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
        ensure!(
            tracked.title.id == remote,
            Corrupt,
            "wrong title in the service reply"
        );
        // Finish a read-only comparison in the same transaction. Otherwise
        // remember exactly what we looked at before releasing the database.
        let update = self
            .disk(move |i| {
                let settings = (i.settings)();
                let mut effects = None;
                let update = i.db.write(|tx| {
                    let Some(here) = local::here(tx, manga)? else {
                        return Ok(None);
                    };
                    let scale = scale(tx, service)?;
                    let agreed = compare(
                        tx,
                        manga,
                        service,
                        &here,
                        tracked.entry.as_ref(),
                        local::base(tx, manga, service)?.as_ref(),
                        scale,
                        &settings,
                    )?;
                    if agreed.send.is_empty() {
                        effects = Some(apply(
                            tx,
                            manga,
                            service,
                            &tracked.title,
                            &agreed,
                            &tracked.entry.unwrap_or_default(),
                        )?);
                        return Ok(None);
                    }
                    // A first link or import can fail just like a queued change.
                    // Keep it recoverable even if the program exits during the request.
                    if !from_queue {
                        tx.prepare_cached(
                            "INSERT INTO track_queue(manga,service,change,created,ready)
                         VALUES(?,?,?,unixepoch(),0) ON CONFLICT(manga,service) DO NOTHING",
                        )?
                        .execute(params![
                            manga.0,
                            service.as_str(),
                            serde_json::to_string(&agreed.send)?
                        ])?;
                    }
                    Ok(Some((tracked, here, agreed, scale)))
                })?;
                if let Some(effects) = effects {
                    effects.emit(i, manga);
                }
                Ok(update)
            })
            .await?;
        let Some((tracked, before, mut agreed, scale)) = update else {
            return Ok(());
        };
        let entry = self
            .call(service, ctl, |t, token| {
                let (id, change) = (remote.clone(), agreed.send.clone());
                async move { t.update(&token, &id, &change, ctl).await }
            })
            .await?;
        ensure!(
            confirmed(&agreed.send, &entry, scale),
            Corrupt,
            "the service did not confirm the change"
        );
        self.disk(move |i| {
            let settings = (i.settings)();
            let effects = i.db.write(|tx| {
                let Some(now) = local::here(tx, manga)? else {
                    return Ok(None);
                };
                // A reader may even have undone a change while it was on the
                // wire. Compare their latest edits with the original reply, not
                // with our own update, then queue against the confirmed result.
                let changed = now != before;
                if changed {
                    agreed = compare(
                        tx,
                        manga,
                        service,
                        &now,
                        tracked.entry.as_ref(),
                        local::base(tx, manga, service)?.as_ref(),
                        scale,
                        &settings,
                    )?;
                }
                let effects = apply(tx, manga, service, &tracked.title, &agreed, &entry)?;
                if changed && !settings.privacy.incognito {
                    let ready =
                        Timestamp::now().0 + i64::from(settings.tracking.interval_minutes) * 60;
                    if note(tx, manga, &settings, ready)? {
                        i.wake();
                    }
                }
                Ok(Some(effects))
            })?;
            if let Some(effects) = effects {
                effects.emit(i, manga);
            }
            Ok(())
        })
        .await
    }

    /// Read the reader's list again and follow what changed there. Returns how many
    /// linked titles were compared.
    pub async fn pull(&self, service: Service, ctl: &Ctl) -> Result<u32> {
        self.pull_list(service, ctl, true).await
    }
    // A scheduled list refresh must not bypass the reader's interval or the
    // service's backoff. The explicit “send now” action includes waiting titles.
    async fn pull_list(&self, service: Service, ctl: &Ctl, include_queued: bool) -> Result<u32> {
        let login = self.login(service)?;
        let session = login.session();
        let _batch = login
            .batch(&session, ctl, include_queued.then_some(&self.0.exec))
            .await?;
        let list = self.whole_list(service, &session, ctl).await?;
        let linked = self
            .disk(move |i| i.db.read(|db| linked(db, service, include_queued)))
            .await?;
        let mut compared = 0;
        for tracked in list {
            let Some(editions) = linked.get(&tracked.title.id) else {
                continue;
            };
            // The first edition may have changed the entry on the service.
            let mut known = Some(tracked);
            for manga in editions {
                let _turn = login.turn(&session, ctl).await?;
                self.exchange(*manga, service, known.take(), false, ctl)
                    .await?;
                compared += 1;
            }
        }
        let _turn = login.turn(&session, ctl).await?;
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
    async fn whole_list(
        &self,
        service: Service,
        session: &CancellationToken,
        ctl: &Ctl,
    ) -> Result<Vec<Tracked>> {
        let login = self.login(service)?;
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
            let _turn = login.turn(session, ctl).await?;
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
        let login = self.login(service)?;
        let session = login.session();
        let _batch = login.batch(&session, ctl, Some(&self.0.exec)).await?;
        let list = self.whole_list(service, &session, ctl).await?;
        let linked = self
            .disk(move |i| i.db.read(|db| linked(db, service, true)))
            .await?;
        let mut names = self.disk(|i| i.db.read(Catalogue::load)).await?;
        let mut report = ImportReport::default();
        let mut changed = false;
        let result = async {
            for tracked in list {
                let _turn = login.turn(&session, ctl).await?;
                if linked.contains_key(&tracked.title.id) {
                    report.known += 1;
                    continue;
                }
                let found = names.find(&tracked.title, service);
                let (manga, tracked) = self
                    .disk(move |i| {
                        i.db.write(|tx| {
                            let manga = match found {
                                Some(manga) => manga,
                                None => add_title(
                                    tx,
                                    service,
                                    &tracked.title,
                                    tracked.entry.as_ref().unwrap_or(&Entry::default()),
                                )?,
                            };
                            tie(tx, manga, service, &tracked.title)?;
                            Ok((manga, tracked))
                        })
                    })
                    .await?;
                changed = true;
                names.taken.insert((manga, service));
                match self
                    .exchange(manga, service, Some(tracked), false, ctl)
                    .await
                {
                    Ok(()) if found.is_none() => report.created += 1,
                    Ok(()) => report.linked += 1,
                    Err(e) if e.is_cancelled() || e.kind().is_transient() => return Err(e),
                    Err(e) => {
                        tracing::warn!(%service, "title not imported: {e:#}");
                        report.failed += 1;
                    }
                }
            }
            Ok(report)
        }
        .await;
        if changed {
            self.0.exec.emit(Event::Library);
        }
        result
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
        let _turn = self.login(service)?.turn.lock().await;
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

/// Keep the catalogue links, not the disconnected reader's list or outbox.
fn forget(tx: &Transaction<'_>, service: Service, synced_only: bool) -> Result<()> {
    tx.execute(
        "DELETE FROM track_queue WHERE service=?",
        [service.as_str()],
    )?;
    tx.execute(
        "UPDATE tracking SET synced=NULL,entry=NULL,conflict=NULL,state=0,score=NULL,
            progress=0,local_progress=NULL,volumes=0,started=NULL,completed=NULL,private=0
         WHERE service=?1 AND (NOT ?2 OR synced IS NOT NULL)",
        params![service.as_str(), synced_only],
    )?;
    Ok(())
}

fn confirmed(change: &Change, entry: &Entry, scale: ScoreScale) -> bool {
    change.state.is_none_or(|s| s == entry.state)
        && change.progress.is_none_or(|p| p == entry.progress)
        && change.volumes.is_none_or(|v| v == entry.volumes)
        && change
            .score
            .is_none_or(|s| scale.same((s != 0).then_some(s), entry.score))
        && change.started.is_none_or(|d| Some(d) == entry.started)
        && change.finished.is_none_or(|d| Some(d) == entry.finished)
}

fn compare(
    db: &Connection,
    manga: MangaId,
    service: Service,
    here: &local::Here,
    there: Option<&Entry>,
    base: Option<&local::Base>,
    scale: ScoreScale,
    settings: &Settings,
) -> Result<local::Agreement> {
    let mut agreed = agree(
        here,
        there,
        base.map(|b| &b.entry),
        base.and_then(|b| b.local_progress),
        &pending(db, manga, service)?,
        scale,
        &settings.tracking,
    );
    // Following an entry can mark only numbered chapters this source has.
    // If the source stops at 10 and the service says 12, the resulting 10
    // is not evidence that the reader marked chapter 12 unread.
    if let (Some(next), Some(remote)) = (agreed.send.progress, there)
        && next < remote.progress
        && !db.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM chapter WHERE manga=?1 AND number>=?2 AND number<?2+1)",
        )?.query_row(params![manga.0, remote.progress], |r| r.get::<_, bool>(0))?
    {
        agreed.send.progress = None;
        agreed.local_progress = Some(here.progress);
    }
    Ok(agreed)
}

struct Effects {
    read: Vec<sumiya_core::ChapterId>,
    touched: bool,
}
impl Effects {
    fn emit(self, i: &Inner, manga: MangaId) {
        let read = !self.read.is_empty();
        if read {
            i.exec.emit(Event::Chapters(manga, self.read));
        }
        if read || self.touched {
            i.exec.emit(Event::Manga(vec![manga]));
        }
        i.exec.emit(Event::Tracking(manga));
    }
}

fn apply(
    tx: &Transaction<'_>,
    manga: MangaId,
    service: Service,
    title: &RemoteTitle,
    agreed: &local::Agreement,
    entry: &Entry,
) -> Result<Effects> {
    let matches = tx
        .prepare_cached(
            "UPDATE tracking SET total=?,title=?,url=? WHERE manga=? AND service=? AND remote=?",
        )?
        .execute(params![
            title.chapters,
            title.title,
            title.url,
            manga.0,
            service.as_str(),
            title.id
        ])?;
    ensure!(
        matches == 1,
        NotFound,
        "the link changed during the exchange"
    );
    let read = local::follow(tx, manga, agreed)?;
    local::remember(tx, manga, service, entry, agreed, Timestamp::now())?;
    tx.prepare_cached("DELETE FROM track_queue WHERE manga=? AND service=?")?
        .execute(params![manga.0, service.as_str()])?;
    Ok(Effects {
        read,
        touched: agreed.state.is_some() || agreed.score.is_some(),
    })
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
fn linked(
    db: &Connection,
    service: Service,
    include_queued: bool,
) -> Result<HashMap<String, Vec<MangaId>>> {
    let mut out: HashMap<String, Vec<MangaId>> = HashMap::new();
    let mut stmt = db.prepare_cached(
        "SELECT remote,manga FROM tracking t WHERE service=?1 AND (?2 OR NOT EXISTS(
            SELECT 1 FROM track_queue q WHERE q.manga=t.manga AND q.service=t.service))",
    )?;
    for row in stmt.query_map(params![service.as_str(), include_queued], |r| {
        Ok((r.get::<_, String>(0)?, MangaId(r.get(1)?)))
    })? {
        let (remote, manga) = row?;
        out.entry(remote).or_default().push(manga);
    }
    Ok(out)
}
fn touch(tx: &Transaction<'_>, manga: MangaId) -> Result<()> {
    tx.prepare_cached(
        "UPDATE manga SET modified=CAST(unixepoch('subsec')*1000 AS INTEGER) WHERE id=?",
    )?
    .execute([manga.0])?;
    Ok(())
}
fn tie(tx: &Transaction<'_>, manga: MangaId, service: Service, title: &RemoteTitle) -> Result<()> {
    if tx
        .prepare_cached("DELETE FROM tracking WHERE manga=? AND service=? AND remote<>?")?
        .execute(params![manga.0, service.as_str(), title.id])?
        != 0
    {
        tx.execute(
            "DELETE FROM track_queue WHERE manga=? AND service=?",
            params![manga.0, service.as_str()],
        )?;
    }
    tx.execute(
        "INSERT INTO tracking(manga,service,remote,title,url,total) VALUES(?,?,?,?,?,?)
         ON CONFLICT(manga,service) DO UPDATE SET title=excluded.title,url=excluded.url,total=excluded.total",
        params![
            manga.0,
            service.as_str(),
            title.id,
            title.title,
            title.url,
            title.chapters
        ],
    )?;
    touch(tx, manga)
}

/// Write down what each service still has to hear about a title.
fn note(tx: &Transaction<'_>, manga: MangaId, settings: &Settings, ready: i64) -> Result<bool> {
    let services: Vec<String> = tx
        .prepare_cached(
            "SELECT t.service FROM tracking t JOIN track_account a ON a.service=t.service WHERE t.manga=?",
        )?
        .query_map([manga.0], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if services.is_empty() {
        return Ok(false);
    }
    let Some(here) = local::here(tx, manga)? else {
        return Ok(false);
    };
    let mut any = false;
    for service in services.iter().filter_map(|s| s.parse::<Service>().ok()) {
        let base = local::base(tx, manga, service)?;
        let change = compare(
            tx,
            manga,
            service,
            &here,
            base.as_ref().map(|b| &b.entry),
            base.as_ref(),
            scale(tx, service)?,
            settings,
        )?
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
fn due(db: &Connection, service: Service) -> Result<Vec<(MangaId, String)>> {
    Ok(db.prepare_cached(
            "SELECT q.manga,q.change FROM track_queue q JOIN track_account a ON a.service=q.service
             WHERE q.service=? AND q.ready<=unixepoch() AND NOT a.expired ORDER BY q.created,q.manga",
        )?
        .query_map([service.as_str()], |r| Ok((MangaId(r.get(0)?), r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
fn postpone(
    tx: &Transaction<'_>,
    manga: MangaId,
    service: Service,
    change: &str,
    e: &Error,
) -> Result<()> {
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
         WHERE manga=?1 AND service=?2 AND change=?6",
        params![manga.0, service.as_str(), base, most, text, change],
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
    names: HashMap<(String, bool), Vec<MangaId>>,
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
            "SELECT id,title,kind FROM manga WHERE favorite UNION ALL
             SELECT a.manga,a.title,m.kind FROM manga_alias a JOIN manga m ON m.id=a.manga WHERE m.favorite",
        )?;
        for row in stmt.query_map([], |r| {
            Ok((
                MangaId(r.get(0)?),
                r.get::<_, String>(1)?,
                ContentKind::from_code(r.get(2)?) == ContentKind::Novel,
            ))
        })? {
            let (manga, name, novel) = row?;
            let key = text::loose_romaji(&name);
            if !key.is_empty() {
                let list = out.names.entry((key, novel)).or_default();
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
                    match self
                        .names
                        .get(&(text::loose_romaji(name), title.novel))?
                        .as_slice()
                    {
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
        "INSERT INTO manga(package,source,url,title,sort_key,author,description,publication,kind,cover_url,year,favorite,state,rating,added,id)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12,?13,unixepoch(),?14)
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
            entry.score,
            sumiya_database::next_manga_id(tx)?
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
