//! Preferences of the whole application, saved as one JSON document per profile.
//! Every section has defaults, so documents written by other versions always load.
use crate::{GroupBy, SortKey, UpscaleSettings, model::coded};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

coded! {
    /// The first four codes are those of version 0.2.
    Theme {
        #[default] Dark = 0,
        Light = 1,
        Amoled = 2,
        System = 3,
        Custom = 4,
    }
}
coded! {
    /// The first four codes are those of version 0.2.
    AccentChoice {
        Saffron = 0,
        Sky = 1,
        /// The bubble on the icon.
        #[default] Bubblegum = 2,
        Windows = 3,
        /// Taken from the cover on screen.
        Dynamic = 4,
        Custom = 5,
    }
}
coded! {
    LibraryView {
        #[default] Grid = 0,
        List = 1,
        Compact = 2,
        Detailed = 3,
    }
}
coded! {
    Motion {
        #[default] System = 0,
        Full = 1,
        Reduced = 2,
    }
}
coded! {
    /// What the application does when its window closes.
    CloseAction {
        #[default] Quit = 0,
        Tray = 1,
    }
}
coded! {
    HomeSection {
        #[default] Continue = 0,
        Releases = 1,
        Added = 2,
        Favourites = 3,
        Collections = 4,
        Suggestions = 5,
        Statistics = 6,
    }
}
coded! {
    WheelAction {
        /// Scroll, then turn the page at its end.
        #[default] ScrollThenTurn = 0,
        Turn = 1,
        Zoom = 2,
        Scroll = 3,
    }
}
coded! {
    DoubleClick {
        #[default] Zoom = 0,
        Fullscreen = 1,
        FitWidth = 2,
        None = 3,
    }
}

coded! {
    /// How the pages of new downloads are kept.
    PageFormat {
        /// The very bytes the site sends.
        #[default] Original = 0,
        Jpeg = 1,
        Webp = 2,
        Avif = 3,
        Jxl = 4,
    }
}
coded! {
    /// How enhanced pages in black and white are written in an export, always without loss.
    /// Those in colour lose a little: they are JPEG XL next to JPEG XL, JPEG otherwise.
    ExportFormat {
        #[default] Png = 0,
        Webp = 1,
        Jxl = 2,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// A BCP 47 tag; empty follows the system.
    pub language: String,
    pub appearance: Appearance,
    pub home: Vec<HomeSlot>,
    pub library: LibrarySettings,
    pub reader: ReaderSettings,
    pub upscaling: UpscaleSettings,
    pub downloads: DownloadSettings,
    pub updates: UpdateSettings,
    pub network: NetworkSettings,
    pub cache: CacheSettings,
    pub notifications: NotificationSettings,
    pub privacy: PrivacySettings,
    pub power: PowerSettings,
    pub windows: WindowsSettings,
    pub tracking: TrackingSettings,
    pub backup: BackupSettings,
    pub ai: AiSettings,
    pub shortcuts: Shortcuts,
    pub diagnostics: DiagnosticSettings,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            language: String::new(),
            appearance: Appearance::default(),
            home: HomeSlot::defaults(),
            library: LibrarySettings::default(),
            reader: ReaderSettings::default(),
            upscaling: UpscaleSettings::default(),
            downloads: DownloadSettings::default(),
            updates: UpdateSettings::default(),
            network: NetworkSettings::default(),
            cache: CacheSettings::default(),
            notifications: NotificationSettings::default(),
            privacy: PrivacySettings::default(),
            power: PowerSettings::default(),
            windows: WindowsSettings::default(),
            tracking: TrackingSettings::default(),
            backup: BackupSettings::default(),
            ai: AiSettings::default(),
            shortcuts: Shortcuts::default(),
            diagnostics: DiagnosticSettings::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    pub accent: AccentChoice,
    /// `0xRRGGBB`, used with [`AccentChoice::Custom`].
    pub custom_accent: u32,
    /// Ground and ink of [`Theme::Custom`], `0xRRGGBB`. Everything else derives.
    pub custom_ground: u32,
    pub custom_ink: u32,
    pub motion: Motion,
    /// Percent.
    pub text_scale: u16,
    /// Width of a cover in the grid, in points.
    pub cover_width: u16,
    /// 0 airy, 1 normal, 2 tight.
    pub density: u8,
    /// Points; the sidebar turns into icons when it gets narrow.
    pub sidebar_width: u16,
    pub sidebar_collapsed: bool,
    /// Entries of the sidebar the reader took away, by screen name.
    pub sidebar_hidden: Vec<String>,
    pub show_unread: bool,
    pub show_saved: bool,
    pub show_language: bool,
    pub show_source: bool,
    pub show_progress: bool,
    pub hover_preview: bool,
    pub mica: bool,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            accent: AccentChoice::Bubblegum,
            custom_accent: 0xfd83ab,
            custom_ground: 0x151829,
            custom_ink: 0xeeeadf,
            motion: Motion::System,
            text_scale: 100,
            cover_width: 168,
            density: 1,
            sidebar_width: 212,
            sidebar_collapsed: false,
            sidebar_hidden: Vec::new(),
            show_unread: true,
            show_saved: false,
            show_language: false,
            show_source: false,
            show_progress: true,
            hover_preview: true,
            mica: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSlot {
    pub section: HomeSection,
    pub visible: bool,
}
impl HomeSlot {
    pub fn defaults() -> Vec<Self> {
        HomeSection::ALL
            .iter()
            .map(|&section| Self {
                section,
                visible: section != HomeSection::Statistics,
            })
            .collect()
    }
    /// Every section exactly once, in the saved order, new ones at the end.
    pub fn complete(saved: &[Self]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for slot in saved.iter().chain(&Self::defaults()) {
            if !out.iter().any(|s| s.section == slot.section) {
                out.push(*slot);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibrarySettings {
    pub view: LibraryView,
    pub sort: SortKey,
    pub descending: bool,
    pub group: GroupBy,
    /// Open on the home page rather than on the library.
    pub start_home: bool,
    /// Watch the folders of the library for changes.
    pub watch_folders: bool,
    /// Mark a title as being read when one of its chapters is opened.
    pub auto_state: bool,
}
impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            view: LibraryView::Grid,
            sort: SortKey::Title,
            descending: false,
            group: GroupBy::None,
            start_home: true,
            watch_folders: true,
            auto_state: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderSettings {
    pub wheel: WheelAction,
    pub double_click: DoubleClick,
    /// Multiplies wheel distances, 0.25 to 4.
    pub scroll_speed: f32,
    /// How long a flick keeps going, 0 (stops at once) to 1.
    pub inertia: f32,
    /// Zoom towards the pointer instead of the middle of the page.
    pub zoom_at_pointer: bool,
    pub lens_zoom: f32,
    pub lens_size: u16,
    /// Hide the bars until the pointer comes near.
    pub immersive: bool,
    pub show_clock: bool,
    pub show_battery: bool,
    pub show_page: bool,
    pub show_chapter: bool,
    pub show_progress_line: bool,
    /// Seconds a page stays during automatic advance.
    pub advance_seconds: f32,
    /// Points per second a strip moves during automatic advance.
    pub advance_speed: f32,
    pub keep_awake: bool,
    /// Turn pages with a controller.
    pub controller: bool,
}
impl Default for ReaderSettings {
    fn default() -> Self {
        Self {
            wheel: WheelAction::ScrollThenTurn,
            double_click: DoubleClick::Zoom,
            scroll_speed: 1.,
            inertia: 0.5,
            zoom_at_pointer: true,
            lens_zoom: 2.5,
            lens_size: 260,
            immersive: false,
            show_clock: false,
            show_battery: false,
            show_page: true,
            show_chapter: true,
            show_progress_line: true,
            advance_seconds: 8.,
            advance_speed: 60.,
            keep_awake: true,
            controller: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    pub workers: u8,
    pub per_source: u8,
    /// KiB per second for everything together; 0 is unlimited.
    pub bandwidth: u32,
    /// Only between these two minutes of the day.
    pub schedule: Option<(u16, u16)>,
    /// Queue new chapters of titles being read.
    pub new_chapters: bool,
    /// Keep this many unread chapters saved for every title being read.
    pub keep_ahead: u8,
    /// Remove read chapters this many days after reading. `None` keeps them.
    pub remove_read_days: Option<u16>,
    /// Where chapters go. Empty means inside the profile.
    pub folder: Option<PathBuf>,
    /// Save each chapter as a CBZ in `folder`, named after `name_pattern`.
    pub as_cbz: bool,
    /// Placeholders: {source} {title} {volume} {number} {chapter} {group}.
    pub name_pattern: String,
    pub format: PageFormat,
    /// Each format has a scale of its own, from [`Self::LOWEST_QUALITY`] to 100.
    pub jpeg_quality: u8,
    pub webp_quality: u8,
    pub avif_quality: u8,
    pub jxl_quality: u8,
    pub export_format: ExportFormat,
}
impl DownloadSettings {
    /// Below this text falls apart in every format.
    pub const LOWEST_QUALITY: u8 = 30;

    /// The one that goes with the chosen format.
    pub fn quality(&self) -> u8 {
        match self.format {
            PageFormat::Original => 100,
            PageFormat::Jpeg => self.jpeg_quality,
            PageFormat::Webp => self.webp_quality,
            PageFormat::Avif => self.avif_quality,
            PageFormat::Jxl => self.jxl_quality,
        }
    }
}
impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            workers: 2,
            per_source: 1,
            bandwidth: 0,
            schedule: None,
            new_chapters: false,
            keep_ahead: 0,
            remove_read_days: None,
            folder: None,
            as_cbz: false,
            name_pattern: "{title}/{chapter}".to_owned(),
            // Pages of manga look about the same with these four numbers.
            format: PageFormat::Original,
            jpeg_quality: 85,
            webp_quality: 80,
            avif_quality: 65,
            jxl_quality: 90,
            export_format: ExportFormat::Png,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateSettings {
    /// Hours between two checks of the library; 0 only on request.
    pub library_hours: u16,
    pub skip_completed: bool,
    pub skip_unread: bool,
    pub only_reading: bool,
    /// Install new versions of extensions from repositories already trusted.
    pub extensions: bool,
    /// Look for new versions of the application.
    pub application: bool,
    /// Where the signed manifest of the application is published.
    pub feed: String,
}
impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            library_hours: 0,
            skip_completed: true,
            skip_unread: false,
            only_reading: false,
            extensions: false,
            application: false,
            feed: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkSettings {
    /// No request leaves the computer.
    pub offline: bool,
    pub timeout_seconds: u16,
    pub retries: u8,
    /// Language codes searches are limited to; empty means all.
    pub languages: Vec<String>,
    /// How many extension processes may live at once; 0 decides from free memory.
    pub workers: u8,
    /// Minutes an idle extension process stays alive.
    pub idle_minutes: u8,
    /// Ask public catalogues about titles in the background, not only on request.
    pub catalogues: bool,
}
impl Default for NetworkSettings {
    fn default() -> Self {
        Self {
            offline: false,
            timeout_seconds: 60,
            retries: 2,
            languages: Vec::new(),
            workers: 0,
            idle_minutes: 5,
            catalogues: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheSettings {
    /// Limits in MiB; `None` follows the memory of the machine.
    pub ram_mib: Option<u32>,
    pub texture_mib: Option<u32>,
    pub results_mib: Option<u32>,
    pub covers_mib: Option<u32>,
    pub online_mib: Option<u32>,
    /// Where results and other files that can be made again go.
    pub folder: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    pub enabled: bool,
    pub releases: bool,
    pub downloads: bool,
    pub errors: bool,
}
impl Default for NotificationSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            releases: true,
            downloads: true,
            errors: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacySettings {
    /// Nothing read is remembered: no progress, history, statistics, tracking,
    /// presence, recent lists or search history.
    pub incognito: bool,
    pub statistics: bool,
    pub search_history: bool,
    /// Days history is kept; `None` keeps it.
    pub history_days: Option<u16>,
    pub clear_cache_on_exit: bool,
    pub discord: bool,
    /// Show the title being read in Discord, rather than only that one is reading.
    pub discord_title: bool,
}
impl Default for PrivacySettings {
    fn default() -> Self {
        Self {
            incognito: false,
            statistics: true,
            search_history: true,
            history_days: None,
            clear_cache_on_exit: false,
            discord: false,
            discord_title: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerSettings {
    /// Do less in the background on battery.
    pub save_on_battery: bool,
    /// Do less in the background all the time.
    pub always_save: bool,
}
impl Default for PowerSettings {
    fn default() -> Self {
        Self {
            save_on_battery: true,
            always_save: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowsSettings {
    pub close: CloseAction,
    pub jump_list: bool,
    pub taskbar_progress: bool,
}
impl Default for WindowsSettings {
    fn default() -> Self {
        Self {
            close: CloseAction::Quit,
            jump_list: true,
            taskbar_progress: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackingSettings {
    pub progress: bool,
    pub scores: bool,
    pub states: bool,
    pub dates: bool,
    /// Minutes between two rounds; 0 sends every change at once.
    pub interval_minutes: u16,
    /// Client identifiers registered by the user, by service name.
    pub clients: BTreeMap<String, String>,
}
impl Default for TrackingSettings {
    fn default() -> Self {
        Self {
            progress: true,
            scores: true,
            states: true,
            dates: true,
            interval_minutes: 0,
            clients: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupSettings {
    /// Hours between automatic backups; 0 turns them off.
    pub every_hours: u16,
    pub keep: u8,
    pub folder: Option<PathBuf>,
    /// Where other installations meet: a folder or a WebDAV address.
    pub sync_target: Option<String>,
    pub sync_minutes: u16,
    pub sync_library: bool,
    pub sync_progress: bool,
    pub sync_settings: bool,
    pub sync_statistics: bool,
}
impl Default for BackupSettings {
    fn default() -> Self {
        Self {
            every_hours: 24,
            keep: 7,
            folder: None,
            sync_target: None,
            sync_minutes: 30,
            sync_library: true,
            sync_progress: true,
            sync_settings: false,
            sync_statistics: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSettings {
    /// Language read on the page; empty follows the title.
    pub from: String,
    /// Language translations are written in; empty follows the application.
    pub to: String,
    pub font: String,
    /// Percent.
    pub font_scale: u16,
    /// Recognise the text of saved chapters in the background.
    pub index_saved: bool,
}
impl Default for AiSettings {
    fn default() -> Self {
        Self {
            from: String::new(),
            to: String::new(),
            font: String::new(),
            font_scale: 100,
            index_saved: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticSettings {
    /// error, warn, info, debug or trace.
    pub level: String,
    pub keep_days: u8,
    /// Frame times and cache counters over the reader.
    pub overlay: bool,
}
impl Default for DiagnosticSettings {
    fn default() -> Self {
        Self {
            level: "info".to_owned(),
            keep_days: 14,
            overlay: false,
        }
    }
}

/// Keys chosen by the reader, by command name. A command missing here keeps its
/// default keys; an empty list takes them away.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Shortcuts(pub BTreeMap<String, Vec<String>>);

impl Shortcuts {
    /// Version 0.2 kept the typed character, not the name of the chord.
    pub fn keep_page_keys(&mut self, command: &str, mut keys: Vec<String>) {
        self.0.entry(command.to_owned()).or_insert_with(|| {
            for key in &mut keys {
                if key == " " {
                    *key = "Space".into();
                } else if key.chars().count() == 1 {
                    *key = key.to_uppercase();
                }
            }
            keys
        });
    }
}

impl Settings {
    /// Values brought into range.
    pub fn checked(mut self) -> Self {
        let a = &mut self.appearance;
        a.text_scale = a.text_scale.clamp(80, 160);
        a.cover_width = a.cover_width.clamp(96, 320);
        a.density = a.density.min(2);
        a.sidebar_width = a.sidebar_width.clamp(168, 360);
        self.home = HomeSlot::complete(&self.home);
        let r = &mut self.reader;
        let clean = |v: f32, lo: f32, hi: f32, usual: f32| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                usual
            }
        };
        r.scroll_speed = clean(r.scroll_speed, 0.25, 4., 1.);
        r.inertia = clean(r.inertia, 0., 1., 0.5);
        r.lens_zoom = clean(r.lens_zoom, 1.25, 8., 2.5);
        r.lens_size = r.lens_size.clamp(120, 640);
        r.advance_seconds = clean(r.advance_seconds, 1., 120., 8.);
        r.advance_speed = clean(r.advance_speed, 5., 1000., 60.);
        self.upscaling = self.upscaling.checked();
        let d = &mut self.downloads;
        d.workers = d.workers.clamp(1, 8);
        d.per_source = d.per_source.clamp(1, 4);
        d.keep_ahead = d.keep_ahead.min(50);
        for quality in [
            &mut d.jpeg_quality,
            &mut d.webp_quality,
            &mut d.avif_quality,
            &mut d.jxl_quality,
        ] {
            *quality = (*quality).clamp(DownloadSettings::LOWEST_QUALITY, 100);
        }
        if !d.name_pattern.contains("{chapter}") && !d.name_pattern.contains("{number}") {
            d.name_pattern = DownloadSettings::default().name_pattern;
        }
        self.network.timeout_seconds = self.network.timeout_seconds.clamp(5, 600);
        self.network.retries = self.network.retries.min(5);
        self.network.workers = self.network.workers.min(8);
        self.network.idle_minutes = self.network.idle_minutes.clamp(1, 120);
        self.backup.keep = self.backup.keep.clamp(1, 60);
        self.backup.sync_minutes = self.backup.sync_minutes.max(5);
        self.ai.font_scale = self.ai.font_scale.clamp(50, 200);
        self.diagnostics.keep_days = self.diagnostics.keep_days.clamp(1, 90);
        self
    }

    /// Read a saved document of any version. Version 0.2 kept one flat record.
    pub fn from_saved(raw: &serde_json::Value) -> Self {
        let flat = raw.get("appearance").is_none() && raw.get("theme").is_some();
        if flat {
            return serde_json::from_value::<Flat>(raw.clone())
                .map(Self::from)
                .unwrap_or_default()
                .checked();
        }
        // One damaged section should not cost the others.
        let mut clean = serde_json::to_value(Self::default()).unwrap_or_default();
        if let (Some(target), Some(saved)) = (clean.as_object_mut(), raw.as_object()) {
            for (key, value) in saved {
                let before = target.insert(key.clone(), value.clone());
                if serde_json::from_value::<Self>(serde_json::Value::Object(target.clone()))
                    .is_err()
                {
                    match before {
                        Some(v) => target.insert(key.clone(), v),
                        None => target.remove(key),
                    };
                }
            }
        }
        let mut settings = serde_json::from_value::<Self>(clean).unwrap_or_default();
        for (old, command) in [
            ("page-next", "reader-next"),
            ("page-previous", "reader-previous"),
        ] {
            if let Some(keys) = settings.shortcuts.0.remove(old) {
                settings.shortcuts.keep_page_keys(command, keys);
            }
        }
        settings.checked()
    }
}

/// The document of version 0.2.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Flat {
    english: bool,
    grid: bool,
    order: i64,
    theme: i64,
    accent: i64,
    updates: bool,
    toasts: bool,
    prune: bool,
    texture_mib: Option<u32>,
    results_mib: Option<u32>,
    download_4x: bool,
    upscaling: crate::AutoMode,
    factor: u8,
    quality: crate::Profile,
    noise: crate::Noise,
    ahead: Option<u8>,
    download_gpu: bool,
}
impl From<Flat> for Settings {
    fn from(old: Flat) -> Self {
        let mut s = Self {
            language: if old.english { "en" } else { "it" }.to_owned(),
            ..Self::default()
        };
        s.appearance.theme = Theme::from_code(old.theme);
        // Version 0.2 always wrote a colour, and its first one was simply its own: whoever
        // never chose gets the colour of this version.
        s.appearance.accent = match AccentChoice::from_code(old.accent) {
            AccentChoice::Saffron => AccentChoice::default(),
            chosen => chosen,
        };
        s.library.view = if old.grid {
            LibraryView::Grid
        } else {
            LibraryView::List
        };
        s.library.sort = SortKey::from_code(old.order);
        s.library.descending = old.order != 0;
        s.updates.library_hours = if old.updates { 24 } else { 0 };
        s.notifications.enabled = old.toasts;
        s.downloads.remove_read_days = old.prune.then_some(7);
        s.cache.texture_mib = old.texture_mib;
        s.cache.results_mib = old.results_mib;
        s.upscaling = UpscaleSettings {
            mode: old.upscaling,
            factor: old.factor,
            profile: old.quality,
            noise: old.noise,
            ahead: old.ahead.unwrap_or(2),
            downloads: old.download_gpu,
            download_factor: if old.download_4x { 4 } else { 2 },
            ..UpscaleSettings::default()
        };
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AutoMode, Noise, Profile};

    #[test]
    fn version_0_2_settings_carry_over() {
        let raw = serde_json::json!({
            "english": true, "grid": false, "order": 1, "theme": 2, "accent": 3, "updates": true,
            "toasts": true, "prune": true, "texture_mib": 512, "results_mib": null,
            "download_4x": true, "upscaling": "Needed", "factor": 4, "quality": "Balanced",
            "noise": "Detect", "ahead": 5, "download_gpu": true
        });
        let s = Settings::from_saved(&raw);
        assert_eq!(s.language, "en");
        assert_eq!(
            (s.appearance.theme, s.appearance.accent),
            (Theme::Amoled, AccentChoice::Windows)
        );
        assert_eq!(
            (s.library.view, s.library.sort),
            (LibraryView::List, SortKey::LastRead)
        );
        assert_eq!(s.downloads.remove_read_days, Some(7));
        let untouched = Settings::from_saved(&serde_json::json!({"theme": 0, "accent": 0}));
        assert_eq!(untouched.appearance.accent, AccentChoice::Bubblegum);
        assert_eq!(s.cache.texture_mib, Some(512));
        assert_eq!(s.upscaling.mode, AutoMode::Needed);
        assert_eq!(
            (s.upscaling.profile, s.upscaling.noise),
            (Profile::Quality, Noise::Detect)
        );
        assert_eq!(
            (
                s.upscaling.factor,
                s.upscaling.ahead,
                s.upscaling.download_factor
            ),
            (4, 5, 4)
        );
        let again = Settings::from_saved(&serde_json::to_value(&s).unwrap());
        assert_eq!(again, s);
    }
    #[test]
    fn page_keys_follow_the_reader_commands_unless_already_set() {
        let s = Settings::from_saved(&serde_json::json!({
            "shortcuts": {
                "page-next": ["n", " ", "PageDown", "è"],
                "page-previous": ["p"],
                "reader-previous": []
            }
        }));
        assert_eq!(
            s.shortcuts.0["reader-next"],
            ["N", "Space", "PageDown", "È"]
        );
        assert!(s.shortcuts.0["reader-previous"].is_empty());
        assert_eq!(s.shortcuts.0.len(), 2);
    }
    #[test]
    fn old_text_settings_keep_the_languages_and_leave_out_retired_options() {
        let s = Settings::from_saved(&serde_json::json!({
            "ai": {"from": "ja", "to": "it", "furigana": false}
        }));
        let saved = serde_json::to_value(s.ai).unwrap();
        assert_eq!(saved["from"], "ja");
        assert_eq!(saved["to"], "it");
        assert!(saved.get("furigana").is_none());
    }
    #[test]
    fn a_damaged_section_does_not_spoil_the_rest() {
        let mut raw = serde_json::to_value(Settings::default()).unwrap();
        raw["reader"] = "nonsense".into();
        raw["library"]["sort"] = 7.into();
        raw["future"] = 1.into();
        let s = Settings::from_saved(&raw);
        assert_eq!(s.reader, ReaderSettings::default());
        assert_eq!(s.library.sort, SortKey::Rating);
    }
    #[test]
    fn home_sections_are_complete_and_unique() {
        let saved = [
            HomeSlot {
                section: HomeSection::Added,
                visible: false,
            },
            HomeSlot {
                section: HomeSection::Added,
                visible: true,
            },
        ];
        let all = HomeSlot::complete(&saved);
        assert_eq!(all.len(), HomeSection::ALL.len());
        assert_eq!(all[0], saved[0]);
    }
}
