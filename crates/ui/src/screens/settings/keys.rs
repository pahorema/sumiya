//! Every command with its keys. A set of keys changes by pressing the new ones.
use super::{SettingsScreen, found, needles, screen};
use crate::{
    Ui,
    commands::{self, Command, GENERAL},
    kit::*,
    overlay::Question,
    reader,
};
use rune::{Key, KeyEvent, TextEdit};
use std::collections::HashMap;
use sumiya_core::NoticeLevel;
use sumiya_i18n::{t, t_args};

pub struct Keys {
    wait: Option<Place>,
    clash: Option<Clash>,
    filter: TextEdit,
}
impl Default for Keys {
    fn default() -> Self {
        Self {
            wait: None,
            clash: None,
            filter: TextEdit::new(""),
        }
    }
}
/// One set of keys of a command. The place after the last one adds another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    id: &'static str,
    at: usize,
}
struct Clash {
    place: Place,
    chord: String,
    other: &'static str,
}
/// What pressing some keys came to.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// Only Ctrl or Shift so far, or a key with no name.
    More,
    Cancel,
    Keys(String),
}
fn hear(e: &KeyEvent) -> Heard {
    let bare = !(e.mods.cmd || e.mods.ctrl || e.mods.alt || e.mods.shift);
    if e.key == Key::Escape && bare {
        return Heard::Cancel;
    }
    commands::chord(e).map_or(Heard::More, Heard::Keys)
}
/// The keys of a command after one set of them became `chord`.
fn changed(mut keys: Vec<String>, at: usize, chord: String) -> Vec<String> {
    if let Some(i) = keys.iter().position(|k| *k == chord) {
        if i != at && at < keys.len() {
            keys.remove(at);
        }
        return keys;
    }
    match keys.get_mut(at) {
        Some(old) => *old = chord,
        None => keys.push(chord),
    }
    keys
}
/// In the reader, the first reader command using a chord takes precedence.
fn reader_keys(ui: &Ui) -> HashMap<&str, &'static str> {
    let mut keys = HashMap::new();
    for one in reader::COMMANDS.iter().filter(|c| c.supported()) {
        for chord in one.chords(ui) {
            keys.entry(chord).or_insert(one.id);
        }
    }
    keys
}
fn title(id: &str) -> Cow<'static, str> {
    t(&format!("command-{id}"))
}
/// `Ctrl+Shift+PageDown` as the keys that are pressed, with the names printed on them.
fn caps(chord: &str) -> Vec<String> {
    let (held, last) = match chord.strip_suffix("++") {
        Some(held) => (held, "+"),
        None if chord == "+" => ("", "+"),
        None => chord.rsplit_once('+').unwrap_or(("", chord)),
    };
    held.split('+')
        .filter(|k| !k.is_empty())
        .chain([last])
        .map(|k| {
            let named =
                k.len() > 1 && !(k.starts_with('F') && k[1..].bytes().all(|b| b.is_ascii_digit()));
            if named {
                t(&format!("key-{}", k.to_lowercase())).into_owned()
            } else {
                k.to_owned()
            }
        })
        .collect()
}

/// Keep the keys of a command, or nothing when they are the usual ones.
fn save(ui: &mut Ui, id: &'static str, keys: Vec<String>) {
    let usual = commands::find(id).is_some_and(|c| c.keys == keys);
    ui.change(|s| {
        if usual {
            s.shortcuts.0.remove(id);
        } else {
            s.shortcuts.0.insert(id.to_owned(), keys);
        }
    });
}
fn assign(ui: &mut Ui, place: Place, chord: String) {
    let keys = changed(commands::keys(ui, place.id), place.at, chord);
    save(ui, place.id, keys);
}

impl Keys {
    pub fn stop(&mut self) {
        self.wait = None;
        self.clash = None;
    }
    pub fn editing(&self) -> bool {
        self.wait.is_some() || self.clash.is_some()
    }
    /// Hear a key while waiting for one. True when it was meant for this.
    pub fn record(&mut self, ui: &mut Ui, e: &KeyEvent) -> bool {
        let Some(place) = self.wait else { return false };
        let chord = match hear(e) {
            Heard::More => return true,
            Heard::Cancel => {
                self.stop();
                return true;
            }
            Heard::Keys(chord) => chord,
        };
        self.wait = None;
        // The reader has keys of its own, which may be the same as those of other pages.
        let side = if reader::COMMANDS.iter().any(|c| c.id == place.id) {
            reader::COMMANDS
        } else {
            GENERAL
        };
        let other = side
            .iter()
            .find(|c| c.id != place.id && c.supported() && c.chords(ui).any(|k| k == chord));
        match other {
            Some(other) => {
                self.clash = Some(Clash {
                    place,
                    chord,
                    other: other.id,
                })
            }
            None => {
                self.clash = None;
                assign(ui, place, chord);
            }
        }
        true
    }
}
fn listen(ui: &mut Ui, tx: &mut Tx, place: Place) {
    screen(ui, |s, _| (s.keys.wait, s.keys.clash) = (Some(place), None));
    tx.focus_when_shown_and_reveal("shortcut-listening", false);
}
fn take_over(ui: &mut Ui) {
    let mut clash = None;
    screen(ui, |s, _| clash = s.keys.clash.take());
    let Some(Clash {
        place,
        chord,
        other,
    }) = clash
    else {
        return;
    };
    let mut keys = commands::keys(ui, other);
    keys.retain(|k| *k != chord);
    save(ui, other, keys);
    assign(ui, place, chord);
}

fn cap(text: String, soft: bool) -> El {
    let c = p();
    let side = (24. * frame().text).round();
    row()
        .h(side)
        .min_w(side)
        .px(7.)
        .center()
        .radius(3.)
        .fill(c.surface)
        .border_sides([1., 1., 2., 1.], c.line_strong)
        .child(label(text, body(12., 580.), if soft { c.ink3 } else { c.ink }).nowrap())
}
fn chord_view(chord: &str) -> El {
    row()
        .gap(4.)
        .center_y()
        .children(caps(chord).into_iter().map(|k| cap(k, false)))
}

fn command(
    s: &SettingsScreen,
    ui: &Ui,
    one: &'static Command,
    words: &[String],
    reader: Option<&HashMap<&str, &'static str>>,
) -> El {
    let c = p();
    let mobile = frame().mobile;
    let id = one.id;
    let own = ui.settings().shortcuts.0.get(id);
    let name = title(id);
    let mut sets = row()
        .key(format!("{id}-sets"))
        .gaps(6., 8.)
        .center_y()
        .flex_wrap()
        .justify_end()
        .shrink();
    if mobile {
        sets = sets.w_full();
    }
    let last = Place {
        id,
        at: own.map_or(one.keys.len(), Vec::len),
    };
    let slots = last.at + usize::from(s.keys.wait == Some(last));
    for at in 0..slots {
        let place = Place { id, at };
        if s.keys.wait == Some(place) {
            sets = sets.child(
                row()
                    .key("shortcut-listening")
                    .role("button")
                    .label(t("shortcuts-press"))
                    .focusable(true)
                    .min_h((32. * frame().text).round().max(touch(0., 48.)))
                    .px(12.)
                    .center_y()
                    .radius(4.)
                    .border(1.5, c.accent_ink)
                    .child(
                        label(t("shortcuts-press"), body(12.5, 560.), c.accent_ink)
                            .wrap()
                            .shrink(),
                    )
                    // Before Tab, Space or Return do what they do elsewhere.
                    .on_key_preview(|ui: &mut Ui, e, _| {
                        let mut used = false;
                        screen(ui, |s, ui| used = s.keys.record(ui, e));
                        used
                    })
                    .on_focus_lost(|ui: &mut Ui, _| screen(ui, |s, _| s.keys.wait = None)),
            );
            continue;
        }
        let chord = own.map_or_else(|| one.keys[at], |keys| keys[at].as_str());
        let spoken = format!("{name}: {}", caps(chord).join(" + "));
        sets = sets.child(
            row()
                .key(format!("{id}-{at}"))
                .role("button")
                .label(spoken)
                .focusable(true)
                .px(4.)
                .py(4.)
                .gap(2.)
                .center_y()
                .radius(5.)
                .hover(c.hover)
                .hover_group()
                .cursor(Cursor::Pointer)
                .press(c.press)
                .child(if mobile {
                    label(caps(chord).join(" + "), figures(13., 560.), c.ink)
                        .shrink()
                        .wrap()
                } else {
                    chord_view(chord)
                })
                .child(
                    row()
                        .key(format!("{id}-{at}-remove"))
                        .role("button")
                        .label(t("shortcuts-remove"))
                        .help(t("shortcuts-remove"))
                        .size(touch(20., 48.), touch(20., 48.))
                        .press(c.press)
                        .center()
                        .radius(3.)
                        .hover(c.press)
                        .group_opacity(touch(0.35, 1.), 1.)
                        .child(icon(&icons::CLOSE, 11.).color(c.ink3))
                        .on_press(move |ui: &mut Ui| {
                            let mut keys = commands::keys(ui, id);
                            if at < keys.len() {
                                keys.remove(at);
                            }
                            save(ui, id, keys);
                        }),
                )
                .on_press(move |ui: &mut Ui, tx: &mut Tx| listen(ui, tx, place)),
        );
    }
    if slots == 0 {
        sets = sets.child(label(t("shortcuts-none"), body(12.5, 450.), c.ink3).nowrap());
    }
    let mut head = row()
        .w_full()
        .min_h(dense(48., 44., 38.))
        .py(5.)
        .gap(12.)
        .center_y()
        .child(icon(one.glyph, 17.).color(c.ink3))
        .child(
            super::lit(name, body(13.5, 540.), c.ink, words)
                .grow(1.)
                .shrink()
                .wrap(),
        );
    let mut sets = Some(sets);
    if !mobile {
        head = head.children(sets.take());
    }
    head = head.child(tool(
        format!("{id}-add"),
        &icons::PLUS,
        t("shortcuts-add"),
        move |ui, tx| listen(ui, tx, last),
    ));
    // The place stays, so that the keys above and below keep in line.
    let room = !ui.settings().shortcuts.0.is_empty();
    head = head.children(room.then(|| {
        if own.is_some() {
            tool(
                format!("{id}-reset"),
                &icons::RESTORE,
                t("shortcuts-reset"),
                move |ui, _| {
                    ui.change(|s| {
                        s.shortcuts.0.remove(id);
                    });
                },
            )
        } else {
            el().size(32., 1.)
        }
    }));
    let mut block = col()
        .key(format!("command-{id}"))
        .w_full()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(head)
        .children(sets.map(|sets| sets.pb(8.)));
    if let Some(clash) = s.keys.clash.as_ref().filter(|x| x.place.id == id) {
        block = block.child(
            row()
                .role("alert")
                .w_full()
                .pl(29.)
                .pb(10.)
                .gaps(8., 10.)
                .center_y()
                .flex_wrap()
                .child(chord_view(&clash.chord))
                .child(
                    label(
                        t_args("shortcuts-in-use", &[("command", &title(clash.other))]),
                        body(12.5, 480.),
                        c.danger,
                    )
                    .wrap()
                    .shrink(),
                )
                .child(button("shortcut-take", t("shortcuts-take")).on(|ui, _| take_over(ui)))
                .child(
                    button("shortcut-leave", t("cancel"))
                        .quiet()
                        .on(|ui, _| screen(ui, |s, _| s.keys.stop())),
                ),
        );
    }
    // While reading, a general command gives way to one of the reader with the same keys.
    if let Some(reader) = reader {
        for chord in one.chords(ui) {
            if let Some(first) = reader.get(chord) {
                let text = t_args(
                    "shortcuts-shared",
                    &[
                        ("keys", &caps(chord).join(" + ")),
                        ("command", &title(first)),
                    ],
                );
                block = block.child(
                    label(text, body(12., 450.), c.ink3)
                        .w_full()
                        .wrap()
                        .pl(29.)
                        .pb(9.),
                );
            }
        }
    }
    block
}

pub fn view(s: &SettingsScreen, ui: &Ui) -> El {
    let c = p();
    let words = needles(&s.keys.filter.text);
    let mut block = col().w_full().child(
        row()
            .w_full()
            .py(14.)
            .gaps(8., 8.)
            .center_y()
            .flex_wrap()
            .child(
                row().grow(1.).min_w(250.).child(field(
                    Field {
                        key: "shortcuts-filter",
                        glyph: Some(&icons::SEARCH),
                        hint: t("shortcuts-filter"),
                        edit: &s.keys.filter,
                    }
                    .search(),
                    |ui: &mut Ui| ui.edit::<SettingsScreen>(|s| &mut s.keys.filter),
                    |_, _| {},
                    |_, _| {},
                )),
            )
            .child(
                button("shortcuts-print", t("shortcuts-print"))
                    .quiet()
                    .glyph(&icons::OPEN)
                    .on(print),
            )
            .child(
                button("shortcuts-reset-all", t("shortcuts-reset-all"))
                    .quiet()
                    .disabled(ui.settings().shortcuts.0.is_empty())
                    .on(|ui, _| {
                        ui.confirm(Question::new(
                            t("shortcuts-reset-all"),
                            t("shortcuts-reset-body"),
                            t("reset"),
                            |ui, _| {
                                ui.change(|s| s.shortcuts.0.clear());
                            },
                        ));
                    }),
            ),
    );
    block = block.child(
        label(t("shortcuts-hint"), body(12.5, 450.), c.ink3)
            .w_full()
            .wrap(),
    );
    let mut any = false;
    let reader = reader_keys(ui);
    for (head, table, shared) in [
        ("shortcuts-general", GENERAL, Some(&reader)),
        ("shortcuts-reader", reader::COMMANDS, None),
    ] {
        let list: Vec<El> = table
            .iter()
            .filter(|x| x.supported())
            .filter(|x| {
                if words.is_empty() {
                    return true;
                }
                let mut keys = String::new();
                for chord in x.chords(ui) {
                    keys.push_str(chord);
                    keys.push('\n');
                    keys.push_str(&caps(chord).join(" "));
                    keys.push('\n');
                }
                found(&words, &[&title(x.id), &keys])
            })
            .map(|x| command(s, ui, x, &words, shared))
            .collect();
        if !list.is_empty() {
            any = true;
            block = block.child(super::heading(t(head), None)).children(list);
        }
    }
    if !any {
        block = block.child(label(t("empty-search"), display(20., 620.), c.ink).pt(36.));
    }
    block
}

// ── On paper ─────────────────────────────────────────────────────────────────────────
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
/// Every command with keys on a page made to be printed.
fn paper(ui: &Ui) -> String {
    let lang = sumiya_i18n::current().tag();
    let mut out = format!(
        "<!DOCTYPE html><html lang=\"{lang}\"><head><meta charset=\"utf-8\"><title>Sumiya · {title}</title><style>\
         @page{{margin:14mm}}body{{font:11pt/1.4 'Segoe UI',sans-serif;color:#14172a;margin:24px auto;max-width:190mm}}\
         h1{{font:600 22pt 'Bahnschrift','Segoe UI',sans-serif;margin:0 0 6mm}}h2{{font:600 14pt 'Bahnschrift','Segoe UI',sans-serif;\
         border-bottom:1.5pt solid #14172a;margin:0 0 2mm;padding-bottom:1mm;column-span:all}}section{{columns:2;column-gap:10mm;margin-bottom:8mm}}\
         p{{display:flex;justify-content:space-between;gap:4mm;margin:0;padding:1mm 0;border-bottom:.4pt solid #c9cad6;break-inside:avoid;font-size:9.5pt}}\
         span{{text-align:right}}kbd{{font:600 8.5pt 'Segoe UI',sans-serif;border:.6pt solid #6b6f8c;border-radius:2pt;padding:0 1.4mm;white-space:nowrap}}\
         </style></head><body><h1>{title}</h1>",
        title = escape(&t("shortcuts-title")),
    );
    for (head, table) in [
        ("shortcuts-general", GENERAL),
        ("shortcuts-reader", reader::COMMANDS),
    ] {
        out += &format!("<section><h2>{}</h2>", escape(&t(head)));
        for one in table.iter().filter(|c| c.supported()) {
            let keys = commands::keys(ui, one.id);
            if keys.is_empty() {
                continue;
            }
            let sets: Vec<String> = keys
                .iter()
                .map(|k| {
                    caps(k)
                        .iter()
                        .map(|k| format!("<kbd>{}</kbd>", escape(k)))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .collect();
            out += &format!(
                "<p>{}<span>{}</span></p>",
                escape(&title(one.id)),
                sets.join(" · ")
            );
        }
        out += "</section>";
    }
    out + "</body></html>"
}
/// Shows the overview in the browser, which knows about printers and paper.
fn print(ui: &mut Ui, tx: &mut Tx) {
    let (app, text) = (ui.app.clone(), paper(ui));
    if is_mobile() {
        let mut options = crate::files::options("shortcuts-print");
        options.file_name = Some("sumiya-shortcuts.html".into());
        crate::system::ask_save(
            ui,
            tx,
            options.filter("HTML", &["html"]),
            move |ui, path, _| {
                let place = path.clone();
                ui.act(
                    async move { app.save_text(path, text).await },
                    move |ui, (), _| {
                        crate::system::saved(ui, place, |ui, _| {
                            ui.overlays().toast(NoticeLevel::Success, t("saved"))
                        });
                    },
                );
            },
        );
        return;
    }
    let folder = app.paths().temp();
    let path = folder.join("sumiya-shortcuts.html");
    let file = path.clone();
    let work = async move {
        app.exec()
            .disk(
                &sumiya_core::Ctl::new(sumiya_core::Priority::Visible),
                move || Ok(std::fs::create_dir_all(folder)?),
            )
            .await?;
        app.save_text(file, text).await
    };
    ui.act(work, move |ui, (), tx| {
        if tx.open_path(&path).is_err() {
            ui.overlays()
                .toast(NoticeLevel::Error, t("error-permission"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn press(key: Key, mods: Mods) -> Heard {
        hear(&KeyEvent { key, mods })
    }
    #[test]
    fn the_shared_shortcut_warning_follows_reassignment_and_removal() {
        crate::test_window(crate::Route::Settings(None), |window| {
            let ui = &mut window.state;
            let (a, b) = (&reader::COMMANDS[0], &reader::COMMANDS[1]);
            let chord = "Ctrl+Alt+Shift+F8";
            save(ui, a.id, vec![chord.into()]);
            save(ui, b.id, vec![chord.into()]);
            assert_eq!(reader_keys(ui)[chord], a.id);
            save(ui, a.id, Vec::new());
            assert_eq!(reader_keys(ui)[chord], b.id);
            save(ui, b.id, Vec::new());
            assert!(!reader_keys(ui).contains_key(chord));
        });
    }
    #[test]
    fn chords_are_heard() {
        let both = Mods {
            cmd: true,
            shift: true,
            ..Mods::NONE
        };
        assert_eq!(
            press(Key::Command('k'), both),
            Heard::Keys("Ctrl+Shift+K".into())
        );
        // Keys that move the focus or press buttons elsewhere can be chosen too.
        assert_eq!(press(Key::Tab, Mods::NONE), Heard::Keys("Tab".into()));
        assert_eq!(
            press(Key::Text(" ".into()), Mods::NONE),
            Heard::Keys("Space".into())
        );
        assert_eq!(press(Key::Escape, Mods::NONE), Heard::Cancel);
        assert_eq!(
            press(Key::Escape, Mods::SHIFT),
            Heard::Keys("Shift+Escape".into())
        );
        assert_eq!(press(Key::CapsLock, Mods::NONE), Heard::More);
    }
    #[test]
    fn a_set_of_keys_is_changed_or_added() {
        let keys = || vec!["A".to_owned(), "B".to_owned()];
        assert_eq!(changed(keys(), 0, "C".into()), ["C", "B"]);
        assert_eq!(changed(keys(), 2, "C".into()), ["A", "B", "C"]);
        // The same keys are never there twice.
        assert_eq!(changed(keys(), 0, "B".into()), ["B"]);
        assert_eq!(changed(keys(), 0, "A".into()), ["A", "B"]);
        assert_eq!(changed(keys(), 2, "A".into()), ["A", "B"]);
    }
    #[test]
    fn keys_have_the_names_printed_on_them() {
        let _turn = crate::speak("it");
        assert_eq!(caps("Ctrl+Shift+K"), ["Ctrl", "Maiusc", "K"]);
        assert_eq!(caps("Ctrl++"), ["Ctrl", "+"]);
        assert_eq!(caps("+"), ["+"]);
        assert_eq!(caps("F11"), ["F11"]);
        assert_eq!(caps("PageDown").len(), 1);
    }
    #[test]
    fn every_usual_key_has_a_name() {
        for tag in ["it", "en"] {
            let _turn = crate::speak(tag);
            for chord in commands::all().flat_map(|c| c.keys) {
                for cap in caps(chord) {
                    assert!(!cap.contains("key-"), "{chord}: {cap}");
                }
            }
        }
    }
    #[test]
    fn markup_in_names_stays_text() {
        assert_eq!(escape("<b> & \"x\""), "&lt;b&gt; &amp; &quot;x&quot;");
    }
}
