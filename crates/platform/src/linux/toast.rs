//! The notification service of the desktop.
//!
//! It knows notifications by a number of its own and says a word when somebody clicks. One
//! thread of the process listens for that word and starts this program again with the link:
//! the same way a click arrives on Windows, and the running copy receives it.
use super::{
    bus::{self, Bus, WAIT},
    desktop,
};
use crate::{Launch, Toast, ToastProgress, ToastStatus};
use rune_dbus::{Connection, MatchRule, SubscriptionId, Value, VarDict};
use std::{
    collections::HashMap,
    fs,
    process::{Command, Stdio},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::Result;

const SERVICE: &str = "org.freedesktop.Notifications";
const PLACE: &str = "/org/freedesktop/Notifications";
/// The word for a click on the notification itself.
const WHOLE: &str = "default";
/// Notifications whose links are remembered.
const KEPT: usize = 200;

/// One that was shown.
struct Shown {
    id: u32,
    group: String,
    tag: String,
    /// What each word opens.
    links: HashMap<String, String>,
    /// The right to come to the front, given just before the word.
    token: Option<String>,
    /// Out of sight, perhaps still in a list.
    gone: bool,
    /// Somebody put it away.
    dismissed: bool,
    until: Option<Instant>,
}
#[derive(Default)]
struct Board(Vec<Shown>);
impl Board {
    fn at(&mut self, id: u32) -> Option<&mut Shown> {
        self.0.iter_mut().find(|s| s.id == id)
    }
    fn of(&self, group: &str, tag: &str) -> Option<&Shown> {
        self.0.iter().find(|s| s.group == group && s.tag == tag)
    }
    fn put(&mut self, shown: Shown) {
        self.0
            .retain(|s| s.id != shown.id && (s.group != shown.group || s.tag != shown.tag));
        self.0.push(shown);
        let extra = self.0.len().saturating_sub(KEPT);
        self.0.drain(..extra);
    }
}

struct Centre {
    bus: Connection,
    /// The service understands markup, and would take `<` for the start of some.
    markup: bool,
    actions: bool,
    board: Mutex<Board>,
}
impl Centre {
    fn board(&self) -> MutexGuard<'_, Board> {
        self.board.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// The one of this process, made when the first notification is wanted.
    fn get() -> Result<Arc<Self>> {
        static CENTRE: Mutex<Option<Arc<Centre>>> = Mutex::new(None);
        let mut centre = CENTRE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(centre) = centre.as_ref().filter(|c| !c.bus.is_closed()) {
            return Ok(centre.clone());
        }
        let bus = Bus::Session.alone()?;
        let abilities: Vec<String> = bus
            .call(
                Some(SERVICE),
                PLACE,
                Some(SERVICE),
                "GetCapabilities",
                &(),
                WAIT,
            )
            .map_err(|e| bus::failed(e, "notification service"))?;
        let can = |name: &str| abilities.iter().any(|a| a == name);
        let signal = bus
            .subscribe(MatchRule::signal().path(PLACE).interface(SERVICE), WAIT)
            .map_err(|e| bus::failed(e, "notification service"))?;
        let fresh = Arc::new(Self {
            markup: can("body-markup"),
            actions: can("actions"),
            bus,
            board: Mutex::default(),
        });
        let mine = fresh.clone();
        std::thread::Builder::new()
            .name("notifications".into())
            .spawn(move || mine.listen(signal))?;
        *centre = Some(fresh.clone());
        Ok(fresh)
    }

    /// Asleep until the service speaks or something is due to be taken away.
    fn listen(&self, signal: SubscriptionId) {
        loop {
            let due = self.board().0.iter().filter_map(|s| s.until).min();
            // Something shown meanwhile may be due earlier than what we wait for.
            const LONGEST: Duration = Duration::from_secs(60);
            let wait = due.map_or(LONGEST, |due| {
                due.saturating_duration_since(Instant::now()).min(LONGEST)
            });
            match self.bus.wait_signal(signal, Some(wait), None) {
                Ok(message) => match message.header.member.as_deref() {
                    Some("ActivationToken") => {
                        if let Ok((id, token)) = message.decode_body::<(u32, String)>()
                            && let Some(shown) = self.board().at(id)
                        {
                            shown.token = Some(token);
                        }
                    }
                    Some("ActionInvoked") => {
                        if let Ok((id, word)) = message.decode_body::<(u32, String)>() {
                            self.clicked(id, &word);
                        }
                    }
                    Some("NotificationClosed") => {
                        if let Ok((id, why)) = message.decode_body::<(u32, u32)>() {
                            self.closed(id, why);
                        }
                    }
                    _ => {}
                },
                Err(rune_dbus::Error::TimedOut) => {}
                Err(e) => {
                    tracing::debug!("notifications: {e}");
                    self.bus.close();
                    return;
                }
            }
            let now = Instant::now();
            let old: Vec<u32> = self
                .board()
                .0
                .iter()
                .filter(|s| s.until.is_some_and(|until| until <= now))
                .map(|s| s.id)
                .collect();
            for id in old {
                self.take_away(id);
            }
        }
    }
    fn clicked(&self, id: u32, word: &str) {
        let (link, token) = {
            let mut board = self.board();
            let Some(shown) = board.at(id) else { return };
            (shown.links.get(word).cloned(), shown.token.take())
        };
        let Some(link) = link else { return };
        // The name beside the running file: its own path follows it when an update puts it
        // aside.
        let started = std::env::current_exe().and_then(|running| {
            let mut command = Command::new(running.with_file_name("sumiya"));
            command
                .arg(link)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            if let Some(token) = token {
                // The names of Wayland and of X11.
                command
                    .env("XDG_ACTIVATION_TOKEN", &token)
                    .env("DESKTOP_STARTUP_ID", &token);
            }
            command.spawn()
        });
        match started {
            // It hands the link over and leaves: somebody has to notice.
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => tracing::warn!("opening the link of a notification: {e}"),
        }
    }
    fn closed(&self, id: u32, why: u32) {
        // 1 is out of time: many desktops keep it in a list, where it can still be clicked.
        const EXPIRED: u32 = 1;
        const DISMISSED: u32 = 2;
        let mut board = self.board();
        if let Some(shown) = board.at(id) {
            shown.gone = true;
            shown.dismissed = why == DISMISSED;
            if why != EXPIRED {
                shown.links.clear();
            }
        }
    }
    fn take_away(&self, id: u32) {
        // Closing one that is gone already is an error of some services.
        let _ = self.bus.call::<_, ()>(
            Some(SERVICE),
            PLACE,
            Some(SERVICE),
            "CloseNotification",
            &(id,),
            WAIT,
        );
        self.board().0.retain(|s| s.id != id);
    }

    /// `more` is added to what the desktop is told; `body` stands in for that of the toast.
    fn show(&self, app: &str, toast: &Toast, body: &str, more: VarDict) -> Result<()> {
        let replaces = self
            .board()
            .of(&toast.group, &toast.tag)
            .filter(|s| !s.gone)
            .map_or(0, |s| s.id);
        let (actions, links) = if self.actions {
            words(toast)
        } else {
            Default::default()
        };
        let body = if self.markup {
            escaped(body)
        } else {
            body.to_owned()
        };
        let mut hints = hints(app, toast);
        hints.extend(more);
        let sent = self.bus.call::<_, u32>(
            Some(SERVICE),
            PLACE,
            Some(SERVICE),
            "Notify",
            &(
                "Sumiya",
                replaces,
                app,
                &toast.title,
                body,
                actions,
                hints,
                -1i32,
            ),
            WAIT,
        );
        let id = match sent {
            Ok(id) => id,
            // Plasma refuses the same words twice within a second. They are there already.
            Err(e)
                if replaces != 0
                    && e.error_name()
                        .is_some_and(|name| name.ends_with(".ExcessNotificationGeneration")) =>
            {
                replaces
            }
            Err(e) => return Err(bus::failed(e, "showing a notification")),
        };
        self.board().put(Shown {
            id,
            group: toast.group.clone(),
            tag: toast.tag.clone(),
            links,
            token: None,
            gone: false,
            dismissed: false,
            until: toast.expires.map(|life| Instant::now() + life),
        });
        Ok(())
    }
}

/// Pairs of a word and its label, as the service wants them, and what each word opens.
fn words(toast: &Toast) -> (Vec<String>, HashMap<String, String>) {
    let (mut actions, mut links) = (Vec::new(), HashMap::new());
    let mut add = |word: &str, label: &str, launch: &Launch| {
        // A button whose link cannot be made would do nothing.
        if let Some(link) = launch.link() {
            actions.extend([word.to_owned(), label.to_owned()]);
            links.insert(word.to_owned(), link);
        }
    };
    add(WHOLE, "", &toast.open);
    for (at, (label, launch)) in toast.buttons.iter().take(5).enumerate() {
        add(&format!("button-{at}"), label, launch);
    }
    (actions, links)
}
fn hints(app: &str, toast: &Toast) -> VarDict {
    let mut hints = VarDict::from([
        ("desktop-entry".to_owned(), Value::from(app)),
        ("suppress-sound".to_owned(), Value::Bool(!toast.sound)),
    ]);
    if toast.sound {
        let sound = Value::from("message-new-instant");
        hints.insert("sound-name".to_owned(), sound);
    }
    if let Some(heading) = &toast.heading {
        // Plasma writes it next to the name of the program.
        hints.insert(
            "x-kde-origin-name".to_owned(),
            Value::from(heading.as_str()),
        );
    }
    if let Some(picture) = &toast.picture {
        let address = Value::from(desktop::address(picture));
        hints.insert("image-path".to_owned(), address);
    }
    hints
}
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// What the user chose for this program in the settings of Plasma, the one desktop that
/// writes it where it can be read.
fn silenced(settings: &str, app: &str) -> bool {
    let mut here = false;
    let (mut popups, mut history) = (true, true);
    for line in settings.lines().map(str::trim) {
        if line.starts_with('[') {
            here = line == format!("[Applications][{app}]");
        } else if here && let Some((name, value)) = line.split_once('=') {
            match name.trim() {
                "ShowPopups" => popups = value.trim() != "false",
                "ShowInHistory" => history = value.trim() != "false",
                _ => {}
            }
        }
    }
    !popups && !history
}

pub struct Toaster {
    app: String,
    centre: OnceLock<Arc<Centre>>,
}
impl Toaster {
    /// `app_id` is [`crate::APP_ID`], the name of the desktop entry.
    pub fn new(app_id: &str) -> Result<Self> {
        Ok(Self {
            app: app_id.to_owned(),
            centre: OnceLock::new(),
        })
    }
    fn centre(&self) -> Result<&Arc<Centre>> {
        if let Some(centre) = self.centre.get() {
            return Ok(centre);
        }
        let centre = Centre::get()?;
        Ok(self.centre.get_or_init(|| centre))
    }
    pub fn status(&self) -> Result<ToastStatus> {
        if let Err(e) = self.centre() {
            // A bare window manager, without any service for it.
            tracing::debug!("no notifications: {e:#}");
            return Ok(ToastStatus::DisabledEverywhere);
        }
        let settings = desktop::config().join("plasmanotifyrc");
        let settings = fs::read_to_string(settings).unwrap_or_default();
        Ok(if silenced(&settings, &self.app) {
            ToastStatus::DisabledHere
        } else {
            ToastStatus::Enabled
        })
    }
    pub fn show(&self, toast: &Toast) -> Result<()> {
        self.centre()?
            .show(&self.app, toast, &toast.body, VarDict::new())
    }

    /// Show the bar. It appears without disturbing when `quiet` is set.
    pub fn show_progress(&self, p: &ToastProgress, quiet: bool) -> Result<()> {
        let mut more = VarDict::new();
        if let Some(part) = p.fraction {
            // Not every desktop draws it: the amount is also written down.
            let part = if part.is_finite() { part } else { 0. };
            let percent = (part.clamp(0., 1.) * 100.).round() as i32;
            more.insert("value".to_owned(), Value::I32(percent));
        }
        if quiet {
            more.insert("urgency".to_owned(), Value::U8(0));
        }
        self.centre()?
            .show(&self.app, &p.toast, &progress_text(p), more)
    }
    /// Move the bar of a notification already shown. Returns `false` when the reader put
    /// it away: then it should not be shown again for the same work. Where the desktop takes
    /// it off the screen after a while it stays off: moving the bar would pop it up again.
    pub fn update_progress(&self, p: &ToastProgress) -> Result<bool> {
        let (in_sight, wanted) = self
            .centre()?
            .board()
            .of(&p.toast.group, &p.toast.tag)
            .map_or((false, false), |s| (!s.gone, !s.dismissed));
        if in_sight {
            self.show_progress(p, true)?;
        }
        Ok(wanted)
    }

    fn remove_those(&self, which: impl Fn(&Shown) -> bool) -> Result<()> {
        let centre = self.centre()?;
        let list: Vec<u32> = centre
            .board()
            .0
            .iter()
            .filter(|s| which(s))
            .map(|s| s.id)
            .collect();
        for id in list {
            centre.take_away(id);
        }
        Ok(())
    }
    /// Take one away from the screen and from the list of the desktop.
    pub fn remove(&self, group: &str, tag: &str) -> Result<()> {
        self.remove_those(|s| s.group == group && s.tag == tag)
    }
    pub fn remove_group(&self, group: &str) -> Result<()> {
        self.remove_those(|s| s.group == group)
    }
    /// Everything this process showed: what earlier ones left belongs to the desktop.
    pub fn remove_all(&self) -> Result<()> {
        self.remove_those(|_| true)
    }
    /// How many are in sight.
    pub fn shown(&self) -> Result<u32> {
        let centre = self.centre()?;
        let count = centre.board().0.iter().filter(|s| !s.gone).count();
        Ok(count as u32)
    }
}
fn progress_text(p: &ToastProgress) -> String {
    let mut lines = Vec::new();
    if !p.toast.body.is_empty() {
        lines.push(p.toast.body.clone());
    }
    let work: Vec<&str> = [p.status.as_str(), p.amount.as_str()]
        .into_iter()
        .filter(|text| !text.is_empty())
        .collect();
    if !work.is_empty() {
        lines.push(work.join(" · "));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use sumiya_core::{ChapterId, MangaId};

    fn sample() -> Toast {
        Toast {
            heading: Some("Nuovi capitoli".into()),
            picture: Some("/home/è/a b.png".into()),
            buttons: vec![
                ("Scarica".into(), Launch::Save(vec![ChapterId(4)])),
                // No link can be made, so no button either.
                ("Tutti".into(), Launch::Save(vec![ChapterId(4); 200])),
            ],
            ..Toast::new(
                "releases",
                "manga-1",
                "Tom & <Jerry>",
                "Capitolo 1",
                Launch::Manga(MangaId(1)),
            )
        }
    }
    #[test]
    fn words_and_hints() {
        let toast = sample();
        let (actions, links) = words(&toast);
        assert_eq!(actions, ["default", "", "button-0", "Scarica"]);
        assert_eq!(links["default"], "sumiya://manga/1");
        assert!(links["button-0"].starts_with("sumiya://save/4/"));
        let hints = hints("Sumiya.MangaReader", &toast);
        assert_eq!(
            hints["image-path"].as_str(),
            Some("file:///home/%C3%A8/a%20b.png")
        );
        assert_eq!(hints["suppress-sound"], Value::Bool(true));
        assert_eq!(escaped("a & <b>"), "a &amp; &lt;b&gt;");
    }
    #[test]
    fn one_place_for_each_tag() {
        let shown = |id, tag: &str| Shown {
            id,
            group: "g".into(),
            tag: tag.into(),
            links: HashMap::new(),
            token: None,
            gone: false,
            dismissed: false,
            until: None,
        };
        let mut board = Board::default();
        board.put(shown(1, "a"));
        board.put(shown(2, "b"));
        board.put(shown(3, "a"));
        assert_eq!(board.0.iter().map(|s| s.id).collect::<Vec<_>>(), [2, 3]);
        for id in 10..10 + KEPT as u32 {
            board.put(shown(id, &id.to_string()));
        }
        assert_eq!(board.0.len(), KEPT);
        assert!(board.of("g", "a").is_none() && board.at(10).is_some());
    }
    #[test]
    fn settings_of_plasma() {
        let text = "[Applications][heroic]\nSeen=true\nShowPopups=false\nShowInHistory=false\n\n\
            [Applications][Sumiya.MangaReader]\nSeen=true\nShowPopups=false\n";
        assert!(!silenced(text, "Sumiya.MangaReader") && silenced(text, "heroic"));
        assert!(silenced(
            &format!("{text}ShowInHistory=false\n"),
            "Sumiya.MangaReader"
        ));
        assert!(!silenced("", "heroic"));
    }
    #[test]
    fn progress_is_also_written_down() {
        let mut p = ToastProgress {
            toast: sample(),
            fraction: Some(0.3),
            amount: "3 di 10".into(),
            status: "Download".into(),
        };
        assert_eq!(progress_text(&p), "Capitolo 1\nDownload · 3 di 10");
        (p.toast.body, p.amount) = (String::new(), String::new());
        assert_eq!(progress_text(&p), "Download");
    }
}
