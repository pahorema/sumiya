//! Parts of the settings with a shape of their own: what the search finds them by, and
//! which saved values they stand for.
use super::{
    SettingsScreen, about, accounts, data, folders, graphics, keys, line, look, machine, newer,
    parts, presets, reset_all, screen, system,
};
use crate::{
    Ui,
    kit::{chart::Press, *},
    screens::downloads,
};
use rune::TextEdit;
use sumiya_core::Settings;
use sumiya_downloads::{NameParts, expand};
use sumiya_i18n::{t, t_args};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    Language,
    ResetAll,
    Themes,
    Accents,
    Sidebar,
    Home,
    Folders,
    Presets,
    Engine,
    Models,
    Speed,
    TextParts,
    Backups,
    BackupFolder,
    Mihon,
    Meeting,
    Devices,
    Profiles,
    Newer,
    CacheFolder,
    DownloadFolder,
    NamePattern,
    Languages,
    Caches,
    Blocked,
    Toasts,
    Erase,
    Discord,
    PowerNow,
    Shell,
    Accounts,
    Conflicts,
    Keys,
    Live,
    Database,
    Logs,
    Parts,
    About,
}
impl Own {
    /// Messages the search looks in; the first is its name, the second explains it.
    pub fn words(self) -> &'static [&'static str] {
        match self {
            Self::Language => &["set-language", "set-language-hint"],
            Self::ResetAll => &["settings-reset-all", "dialog-reset-settings-body"],
            Self::Themes => &[
                "set-appearance-theme",
                "set-appearance-theme-hint",
                "theme-dark",
                "theme-light",
                "theme-amoled",
                "theme-custom",
            ],
            Self::Accents => &[
                "set-appearance-accent",
                "set-appearance-accent-hint",
                "accent-custom",
                "accent-dynamic",
            ],
            Self::Sidebar => &[
                "set-appearance-sidebar-hidden",
                "set-appearance-sidebar-hidden-hint",
            ],
            Self::Home => &["settings-home", "settings-home-hint"],
            Self::Folders => &[
                "library-folders",
                "library-folders-hint",
                "library-folder-add",
            ],
            Self::Presets => &[
                "pref-preset",
                "settings-presets-hint",
                "pref-layout",
                "pref-fit",
                "pref-rtl",
                "pref-zones",
                "pref-background",
            ],
            Self::Engine => &["settings-hardware", "graphics-needed", "graphics-more"],
            Self::Models => &["model-add", "model-add-hint"],
            Self::Speed => &["upscaling-calibrate", "graphics-measure-hint"],
            Self::TextParts => &[
                "settings-ai",
                "component-ocr",
                "component-translation",
                "component-translation-manga",
                "component-panels",
                "component-cleaning",
                "component-dictionary",
            ],
            Self::Backups => &["backup-create", "backup-restore"],
            Self::BackupFolder => &["set-backup-folder", "set-backup-folder-hint"],
            Self::Mihon => &[
                "backup-mihon-import",
                "backup-mihon-export",
                "backup-mihon-hint",
            ],
            Self::Meeting => &[
                "sync-title",
                "set-backup-sync-target",
                "sync-webdav",
                "sync-password",
                "sync-user",
                "sync-words",
                "sync-words-hint",
            ],
            Self::Devices => &["sync-devices"],
            Self::Profiles => &["profile-title", "profile-hint", "profile-new"],
            Self::Newer => &["app-update-title", "app-update-check"],
            Self::CacheFolder => &["set-cache-folder", "set-cache-folder-hint"],
            Self::DownloadFolder => &["set-downloads-folder", "set-downloads-folder-hint"],
            Self::NamePattern => &["set-downloads-name-pattern", "settings-pattern-hint"],
            Self::Languages => &["set-network-languages", "set-network-languages-hint"],
            Self::Caches => &["settings-cache-now", "cache-clear"],
            Self::Blocked => &["notify-off-in-windows"],
            Self::Toasts => &["settings-toast-test", "settings-toast-test-hint"],
            Self::Erase => &["settings-erase", "history-clear", "statistics-clear"],
            Self::Discord => &["discord-now"],
            Self::PowerNow => &["diagnostics-power"],
            Self::Shell => &[
                "explorer-title",
                "explorer-files",
                "explorer-folders",
                "explorer-thumbnails",
                "explorer-links",
            ],
            Self::Accounts => &[
                "tracking-title",
                "set-tracking-clients",
                "set-tracking-clients-hint",
            ],
            Self::Conflicts => &["settings-conflicts"],
            Self::Keys => &["shortcuts-title", "shortcuts-hint"],
            Self::Live => &["diagnostics-title", "settings-live-hint"],
            Self::Database => &["diagnostics-database", "diagnostics-database-check"],
            Self::Logs if is_mobile() => &["diagnostics-logs"],
            Self::Logs => &["diagnostics-logs", "diagnostics-open-logs"],
            Self::Parts if is_mobile() => &[
                "components-title",
                "components-hint",
                "component-onnxruntime",
                "component-models-manga",
                "component-models-illustration",
                "component-webgpu",
            ],
            Self::Parts => &[
                "components-title",
                "components-hint",
                "component-java",
                "component-suwayomi",
                "component-bridge",
                "component-onnxruntime",
                "component-tensorrt-rtx",
                "component-cuda",
                "component-cudnn",
                "component-models-manga",
                "component-models-illustration",
                #[cfg(windows)]
                "component-directml",
                #[cfg(not(windows))]
                "component-webgpu",
            ],
            Self::About if is_mobile() => &["about-title", "about-licences"],
            Self::About => &["about-title", "about-licences", "about-data-folder"],
        }
    }
    /// Too large to stand among the results of a search.
    pub fn is_large(self) -> bool {
        matches!(
            self,
            Self::Presets
                | Self::Home
                | Self::Accounts
                | Self::Conflicts
                | Self::Keys
                | Self::Live
                | Self::Database
                | Self::Logs
                | Self::Parts
                | Self::About
                | Self::Engine
                | Self::Speed
                | Self::TextParts
                | Self::Backups
                | Self::Meeting
                | Self::Devices
                | Self::Profiles
        )
    }
    pub fn changed(self, s: &Settings, usual: &Settings) -> bool {
        let (a, u) = (&s.appearance, &usual.appearance);
        match self {
            Self::Language => s.language != usual.language,
            Self::Themes => a.theme != u.theme,
            Self::Accents => a.accent != u.accent,
            Self::Sidebar => a.sidebar_hidden != u.sidebar_hidden,
            Self::Home => s.home != usual.home,
            Self::NamePattern => s.downloads.name_pattern != usual.downloads.name_pattern,
            Self::Languages => s.network.languages != usual.network.languages,
            Self::Keys => s.shortcuts != usual.shortcuts,
            _ => false,
        }
    }
    /// Folders and registrations are not settings to be thrown away with the others.
    pub fn reset(self, s: &mut Settings, usual: &Settings) {
        let u = &usual.appearance;
        match self {
            Self::Language => s.language.clone_from(&usual.language),
            Self::Themes => s.appearance.theme = u.theme,
            Self::Accents => s.appearance.accent = u.accent,
            Self::Sidebar => s.appearance.sidebar_hidden.clone_from(&u.sidebar_hidden),
            Self::Home => s.home.clone_from(&usual.home),
            Self::NamePattern => s
                .downloads
                .name_pattern
                .clone_from(&usual.downloads.name_pattern),
            Self::Languages => s.network.languages.clone_from(&usual.network.languages),
            Self::Keys => s.shortcuts = usual.shortcuts.clone(),
            _ => {}
        }
    }
    fn back(self, ui: &Ui) -> Option<Press> {
        self.changed(ui.settings(), &Settings::default())
            .then(|| -> Press {
                Box::new(move |ui, _| {
                    ui.change(|s| self.reset(s, &Settings::default()));
                    screen(ui, |s, ui| s.enter(ui));
                })
            })
    }
    /// The usual line, with the name and the explanation from its words.
    pub fn line(self, ui: &Ui, control: El) -> El {
        let words = self.words();
        line(
            &format!("{self:?}"),
            t(words[0]),
            words.get(1).map(|w| t(w)).unwrap_or_default(),
            &[],
            self.back(ui),
            control,
        )
    }

    pub fn view(self, s: &SettingsScreen, ui: &Ui, width: f32) -> El {
        match self {
            Self::Language => self.line(ui, language(ui)),
            Self::ResetAll => line(
                "reset-all",
                t("settings-reset-all"),
                t("dialog-reset-settings-body"),
                &[],
                None,
                button("settings-reset-all", t("reset")).on(|ui, _| reset_all(ui)),
            ),
            Self::Themes => look::themes(self, ui, width),
            Self::Accents => look::accents(self, ui),
            Self::Sidebar => look::sidebar(self, ui),
            Self::Home => look::home(ui),
            Self::Folders => folders::view(s),
            Self::Presets => presets::view(s, ui, width),
            Self::Engine => graphics::engine(s, ui),
            Self::Models => graphics::models(s, ui),
            Self::Speed => graphics::speed(s, ui),
            Self::TextParts => graphics::text_parts(s, ui),
            Self::Backups => data::backups(s, ui),
            Self::BackupFolder => data::backup_folder(ui),
            Self::Mihon => data::mihon(ui),
            Self::Meeting => data::meeting(s, ui),
            Self::Devices => data::devices(s),
            Self::Profiles => data::profiles(s),
            Self::Newer => newer::view(ui),
            Self::CacheFolder => system::cache_folder(ui),
            Self::DownloadFolder => {
                let c = p();
                col()
                    .w_full()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(downloads::space::folder(ui))
            }
            Self::NamePattern => pattern(self, s, ui),
            Self::Languages => look::languages(self, ui),
            Self::Caches => system::caches(s),
            Self::Blocked => system::blocked(s),
            Self::Toasts => system::toasts(s, ui),
            Self::Erase => system::erase(),
            Self::Discord => system::discord(ui),
            Self::PowerNow => system::power(ui),
            Self::Shell => system::shell(s),
            Self::Accounts => accounts::view(s, ui, width),
            Self::Conflicts => accounts::pending(s),
            Self::Keys => keys::view(s, ui),
            Self::Live => machine::live(s, ui, width),
            Self::Database => machine::database(s, ui),
            Self::Logs => machine::logs(s, width),
            Self::Parts => parts::view(s, ui),
            Self::About => about::view(ui, width),
        }
    }
}

fn language(ui: &Ui) -> El {
    let now = &ui.settings().language;
    let mut codes = vec![String::new()];
    let mut names = vec![t("set-language-system")];
    for (tag, name) in sumiya_i18n::languages() {
        codes.push(tag);
        names.push(name.into());
    }
    let current = codes.iter().position(|c| c == now).unwrap_or(0);
    select(
        ui,
        "set-language",
        t("set-language"),
        names,
        Some(current),
        if frame().phone() {
            room() - 2. * gutter(room())
        } else {
            210.
        },
        move |ui, i| {
            let code = codes[i].clone();
            ui.change(|s| s.language = code);
        },
    )
}

/// What a file would be called, for a chapter everyone can imagine.
fn sample(pattern: &str) -> String {
    let parts = NameParts {
        source: t("settings-pattern-source").into_owned(),
        title: t("settings-pattern-title").into_owned(),
        volume: Some(2.),
        number: Some(7.),
        chapter: t_args("chapter-number", &[("number", "7")]),
        group: Some("Scan".into()),
    };
    let separator = if is_mobile() { " / " } else { " \\ " };
    format!("{}.cbz", expand(pattern, &parts).join(separator))
}
pub(super) fn usable(pattern: &str) -> bool {
    pattern.contains("{chapter}") || pattern.contains("{number}")
}
fn pattern(own: Own, s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let empty = TextEdit::new("");
    let edit = s.pattern.as_ref().unwrap_or(&empty);
    let good = usable(&edit.text);
    let under = if good {
        sample(&edit.text)
    } else {
        t("settings-pattern-wrong").into_owned()
    };
    let control = col()
        .w(300.)
        .gap(6.)
        .child(row().w_full().child(field(
            Field {
                key: "set-downloads-name-pattern",
                glyph: None,
                hint: "{title}/{chapter}".into(),
                edit,
            },
            |ui: &mut Ui| {
                ui.edit::<SettingsScreen>(|s| s.pattern.get_or_insert_with(|| TextEdit::new("")))
            },
            |ui, _| {
                let typed = ui
                    .screen::<SettingsScreen>()
                    .and_then(|s| s.pattern.as_ref())
                    .map(|e| e.text.trim().to_owned());
                // A name that says nothing of the chapter waits until it does.
                if let Some(typed) = typed.filter(|x| usable(x)) {
                    ui.change(|s| s.downloads.name_pattern = typed);
                }
            },
            |_, _| {},
        )))
        .child(
            label(
                under,
                body(12., 480.).lh((16. * frame().text).round()),
                if good { c.ink2 } else { c.danger },
            )
            .w_full()
            .wrap_anywhere(),
        );
    own.line(ui, control)
}
