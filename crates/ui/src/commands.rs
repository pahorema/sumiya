//! Everything that can be done from the keyboard, from the palette or from a menu, by
//! name. The reader can give any of them other keys.
use crate::{Route, Ui, icons, state::MAIN};
use rune::{Icon, Key, KeyEvent, Tx};
use std::borrow::Cow;

pub struct Command {
    /// Also the localisation key of its name, after `command-`.
    pub id: &'static str,
    pub keys: &'static [&'static str],
    pub glyph: &'static Icon,
    /// Whether it makes sense right now.
    pub when: fn(&Ui) -> bool,
    pub run: fn(&mut Ui, &mut Tx),
}
impl Command {
    /// A shortcut may be useful on another page, but not on another kind of device.
    pub fn supported(&self) -> bool {
        !crate::theme::is_mobile()
            || !matches!(
                self.id,
                "new-tab"
                    | "close-tab"
                    | "next-tab"
                    | "previous-tab"
                    | "new-window"
                    | "fullscreen"
                    | "sidebar"
                    | "quit"
                    | "reader-immersive"
                    | "reader-window"
                    | "reader-folder"
                    | "reader-present"
            )
    }
    pub fn chords<'a>(&self, ui: &'a Ui) -> impl Iterator<Item = &'a str> + use<'a> {
        let own = ui.settings().shortcuts.0.get(self.id);
        own.into_iter().flatten().map(String::as_str).chain(
            own.is_none()
                .then_some(self.keys)
                .into_iter()
                .flatten()
                .copied(),
        )
    }
}
const ALWAYS: fn(&Ui) -> bool = |_| true;
/// Where there are windows to move, to fill the screen with and to close.
const WINDOWS: fn(&Ui) -> bool = |_| crate::system::HAS_WINDOWS;
const TABS: fn(&Ui) -> bool = |_| !crate::theme::is_mobile();

pub static GENERAL: &[Command] = &[
    Command {
        id: "palette",
        keys: &["Ctrl+K", "Ctrl+P"],
        glyph: &icons::SEARCH,
        when: ALWAYS,
        run: crate::palette::open,
    },
    Command {
        id: "home",
        keys: &["Alt+Home", "Ctrl+1"],
        glyph: &icons::HOME,
        when: ALWAYS,
        run: |ui, _| ui.start(Route::Home),
    },
    Command {
        id: "library",
        keys: &["Ctrl+2"],
        glyph: &icons::LIBRARY,
        when: ALWAYS,
        run: |ui, _| ui.start(Route::Library),
    },
    Command {
        id: "updates",
        keys: &["Ctrl+3"],
        glyph: &icons::UPDATES,
        when: ALWAYS,
        run: |ui, _| ui.start(Route::Updates),
    },
    Command {
        id: "history",
        keys: &["Ctrl+4", "Ctrl+H"],
        glyph: &icons::HISTORY,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::History),
    },
    Command {
        id: "discover",
        keys: &["Ctrl+5"],
        glyph: &icons::EXPLORE,
        when: ALWAYS,
        run: |ui, _| ui.start(Route::Discover),
    },
    Command {
        id: "search",
        keys: &["Ctrl+Shift+F"],
        glyph: &icons::SEARCH,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Search(String::new())),
    },
    Command {
        id: "sources",
        keys: &["Ctrl+6"],
        glyph: &icons::SOURCES,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Sources),
    },
    Command {
        id: "collections",
        keys: &[],
        glyph: &icons::SHELVES,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Collections),
    },
    Command {
        id: "marks",
        keys: &[],
        glyph: &icons::BOOKMARK,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Marks),
    },
    Command {
        id: "extensions",
        keys: &[],
        glyph: &icons::EXTENSIONS,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Extensions),
    },
    Command {
        id: "downloads",
        keys: &["Ctrl+J"],
        glyph: &icons::DOWNLOAD,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Downloads),
    },
    Command {
        id: "statistics",
        keys: &[],
        glyph: &icons::STATISTICS,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Statistics),
    },
    Command {
        id: "settings",
        keys: &["Ctrl+,"],
        glyph: &icons::SETTINGS,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Settings(None)),
    },
    Command {
        id: "open-file",
        keys: &["Ctrl+O"],
        glyph: &icons::FILE,
        when: ALWAYS,
        run: |ui, tx| crate::files::open(ui, tx, false),
    },
    Command {
        id: "open-folder",
        keys: &["Ctrl+Shift+O"],
        glyph: &icons::FOLDER,
        when: ALWAYS,
        run: |ui, tx| crate::files::open(ui, tx, true),
    },
    Command {
        id: "back",
        keys: &["Alt+Left", "BrowserBack"],
        glyph: &icons::BACK,
        when: |ui| ui.can_go(false),
        run: |ui, _| ui.step(false),
    },
    Command {
        id: "forward",
        keys: &["Alt+Right", "BrowserForward"],
        glyph: &icons::NEXT,
        when: |ui| ui.can_go(true),
        run: |ui, _| ui.step(true),
    },
    Command {
        id: "new-tab",
        keys: &["Ctrl+T"],
        glyph: &icons::TAB_NEW,
        when: TABS,
        run: |ui, _| ui.open_tab(Route::Home, true),
    },
    Command {
        id: "close-tab",
        keys: &["Ctrl+W"],
        glyph: &icons::CLOSE,
        when: TABS,
        run: close_tab,
    },
    Command {
        id: "next-tab",
        keys: &["Ctrl+Tab"],
        glyph: &icons::NEXT,
        when: many_tabs,
        run: |ui, _| turn_tab(ui, 1),
    },
    Command {
        id: "previous-tab",
        keys: &["Ctrl+Shift+Tab"],
        glyph: &icons::PREV,
        when: many_tabs,
        run: |ui, _| turn_tab(ui, -1),
    },
    Command {
        id: "new-window",
        keys: &["Ctrl+N"],
        glyph: &icons::WINDOW,
        when: WINDOWS,
        run: |ui, tx| crate::shell::open_window(ui, tx, Route::Home),
    },
    Command {
        id: "fullscreen",
        keys: &["F11"],
        glyph: &icons::EXPAND,
        when: WINDOWS,
        run: |_, tx| tx.toggle_full_screen(),
    },
    Command {
        id: "sidebar",
        keys: &["Ctrl+B"],
        glyph: &icons::SIDEBAR,
        when: TABS,
        run: |ui, _| ui.change(|s| s.appearance.sidebar_collapsed ^= true),
    },
    Command {
        id: "incognito",
        keys: &["Ctrl+Shift+N"],
        glyph: &icons::INCOGNITO,
        when: ALWAYS,
        run: |ui, _| ui.change(|s| s.privacy.incognito ^= true),
    },
    Command {
        id: "offline",
        keys: &[],
        glyph: &icons::CLOUD_OFF,
        when: ALWAYS,
        run: |ui, _| ui.change(|s| s.network.offline ^= true),
    },
    Command {
        id: "keyboard-help",
        keys: &["F1", "Shift+?"],
        glyph: &icons::KEYBOARD,
        when: ALWAYS,
        run: |ui, _| ui.go(Route::Settings(Some("shortcuts"))),
    },
    Command {
        id: "quit",
        keys: &["Ctrl+Q"],
        glyph: &icons::CLOSE,
        when: WINDOWS,
        run: |_, tx| tx.request_quit(),
    },
];

fn many_tabs(ui: &Ui) -> bool {
    ui.window().tabs.len() > 1
}
fn turn_tab(ui: &mut Ui, by: isize) {
    let window = ui.window();
    let n = window.tabs.len() as isize;
    ui.select_tab((window.active as isize + by).rem_euclid(n) as usize);
}
fn close_tab(ui: &mut Ui, tx: &mut Tx) {
    let window = ui.window();
    if window.tabs.len() == 1 && ui.window_key() != MAIN {
        tx.close_window();
    } else {
        ui.close_tab(window.active);
    }
}

pub fn all() -> impl Iterator<Item = &'static Command> {
    GENERAL.iter().chain(crate::reader::COMMANDS)
}
pub fn find(id: &str) -> Option<&'static Command> {
    all().find(|c| c.id == id)
}
/// The keys of a command: the reader's own, or the usual ones.
pub fn keys(ui: &Ui, id: &str) -> Vec<String> {
    match ui.settings().shortcuts.0.get(id) {
        Some(own) => own.clone(),
        None => find(id).map_or_else(Vec::new, |c| {
            c.keys.iter().map(|k| (*k).to_owned()).collect()
        }),
    }
}

/// How a key press is written: `Ctrl+Shift+K`, `PageDown`, `F11`, `+`.
pub fn chord(e: &KeyEvent) -> Option<String> {
    let m = e.mods;
    let ctrl = m.cmd || m.ctrl;
    let (name, letter): (Cow<'static, str>, bool) = match &e.key {
        Key::Command(c) => (c.to_uppercase().collect::<String>().into(), true),
        Key::Text(s) if s == " " => ("Space".into(), true),
        Key::Text(s) => {
            let typed = s.trim();
            if typed.is_empty() || typed.chars().count() != 1 {
                return None;
            }
            let plain = typed.chars().all(char::is_alphanumeric);
            (typed.to_uppercase().into(), plain)
        }
        Key::Function(n) => (format!("F{n}").into(), true),
        Key::Enter => ("Enter".into(), true),
        Key::Backspace => ("Backspace".into(), true),
        Key::Delete => ("Delete".into(), true),
        Key::Insert => ("Insert".into(), true),
        Key::Left => ("Left".into(), true),
        Key::Right => ("Right".into(), true),
        Key::Up => ("Up".into(), true),
        Key::Down => ("Down".into(), true),
        Key::Home => ("Home".into(), true),
        Key::End => ("End".into(), true),
        Key::PageUp => ("PageUp".into(), true),
        Key::PageDown => ("PageDown".into(), true),
        Key::Tab => ("Tab".into(), true),
        Key::Escape => ("Escape".into(), true),
        Key::BrowserBack => ("BrowserBack".into(), true),
        Key::BrowserForward => ("BrowserForward".into(), true),
        _ => return None,
    };
    let mut out = String::new();
    if ctrl {
        out.push_str("Ctrl+");
    }
    if m.alt {
        out.push_str("Alt+");
    }
    // A sign such as `?` already contains the Shift it took to type.
    if m.shift && (letter || name == "?") {
        out.push_str("Shift+");
    }
    out.push_str(&name);
    Some(out)
}

/// Run the command bound to a key press. True when there was one.
pub fn dispatch(ui: &mut Ui, e: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(chord) = chord(e) else { return false };
    // Reader commands come first: the same key may mean something else on other pages.
    let hit = crate::reader::COMMANDS
        .iter()
        .chain(GENERAL)
        .find(|c| c.chords(ui).any(|k| k == chord) && c.supported() && (c.when)(ui));
    match hit {
        Some(command) => {
            (command.run)(ui, tx);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn press(key: Key, mods: Mods) -> KeyEvent {
        KeyEvent { key, mods }
    }
    #[test]
    fn chords_are_written_one_way() {
        let ctrl_shift = Mods {
            cmd: true,
            shift: true,
            ..Mods::NONE
        };
        for (event, name) in [
            (press(Key::Command('k'), Mods::CMD), "Ctrl+K"),
            (press(Key::Command('f'), ctrl_shift), "Ctrl+Shift+F"),
            (press(Key::Text("n".into()), Mods::NONE), "N"),
            (press(Key::Text("+".into()), Mods::SHIFT), "+"),
            (press(Key::Text("?".into()), Mods::SHIFT), "Shift+?"),
            (press(Key::Text(" ".into()), Mods::SHIFT), "Shift+Space"),
            (
                press(
                    Key::Tab,
                    Mods {
                        ctrl: true,
                        cmd: true,
                        ..Mods::NONE
                    },
                ),
                "Ctrl+Tab",
            ),
            (press(Key::Left, Mods::ALT), "Alt+Left"),
            (press(Key::Function(11), Mods::NONE), "F11"),
        ] {
            assert_eq!(chord(&event).as_deref(), Some(name));
        }
        assert_eq!(chord(&press(Key::CapsLock, Mods::NONE)), None);
    }
    #[test]
    fn names_are_unique_and_no_key_does_two_things() {
        let mut ids: Vec<_> = all().map(|c| c.id).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
        for table in [GENERAL, crate::reader::COMMANDS] {
            let mut keys: Vec<_> = table.iter().flat_map(|c| c.keys).collect();
            let n = keys.len();
            keys.sort_unstable();
            keys.dedup();
            assert_eq!(keys.len(), n);
        }
    }
}
