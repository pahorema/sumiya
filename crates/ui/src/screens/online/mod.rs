//! What the online screens share: pictures by address, controls of extensions, faces of
//! titles found online, and what to say when something is in the way.
pub mod art;
pub mod faces;
pub mod form;
pub mod health;
pub mod start;
pub mod web;

use crate::{Route, Ui, kit::*};
use sumiya_core::{ComponentPhase, Error, ErrorKind, PackageName, SourceId};
use sumiya_i18n::{bytes, language_name, t, t_args};
use sumiya_services::online::{ONLINE_PART, SourcesView};

/// The two lists and individual source pages share a preference. Change only the
/// part edited here, not the snapshot from when this page was opened.
pub(super) fn change_view(ui: &Ui, edit: impl FnOnce(&mut SourcesView) -> bool + Send + 'static) {
    let app = ui.app.clone();
    ui.act(
        async move { app.change_sources_view(edit).await },
        |_, (), _| {},
    );
}
pub(super) fn remember(ui: &Ui, package: PackageName, id: SourceId) {
    change_view(ui, move |v| v.picked.insert(package, id) != Some(id));
}

/// A language may disappear with the last source that used it. Leave it in the
/// picker while selected, so it can still be turned off.
pub(super) fn language_choices(
    all: impl IntoIterator<Item = (String, usize)>,
    wanted: &[String],
) -> Vec<Choice> {
    let mut choices: Vec<_> = all
        .into_iter()
        .map(|(code, n)| Choice {
            name: language_name(&code),
            on: wanted.contains(&code),
            count: Some(n),
            value: code,
        })
        .collect();
    for code in wanted {
        if !choices.iter().any(|o| &o.value == code) {
            choices.push(Choice {
                name: language_name(code),
                on: true,
                count: Some(0),
                value: code.clone(),
            });
        }
    }
    choices
}

/// What keeps every source from answering.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Barrier {
    /// The component extensions run on is not installed.
    Component,
    /// The reader turned the network off.
    OfflineMode,
    NoNetwork,
}
pub fn barrier(ui: &Ui) -> Option<Barrier> {
    if !ui.app.is_online_ready() {
        Some(Barrier::Component)
    } else if ui.settings().network.offline {
        Some(Barrier::OfflineMode)
    } else if !ui.app.conditions().connection.online && ui.uptime().as_secs() > 3 {
        // The system can take a moment to report the connection.
        Some(Barrier::NoNetwork)
    } else {
        None
    }
}

/// Fetch the component for online sources, from wherever it is missed.
pub fn install_component(ui: &mut Ui) {
    let app = ui.app.clone();
    ui.act(
        async move { app.install_component(ONLINE_PART).await },
        |ui, (), _| {
            let name = t("component-online");
            ui.overlays().toast(
                sumiya_core::NoticeLevel::Success,
                t_args("component-ready", &[("name", &name)]),
            );
        },
    );
}
/// How far that is, as a word and a fraction.
fn progress(phase: &ComponentPhase) -> (String, Option<f32>) {
    match phase {
        ComponentPhase::Downloading { bytes: done, total } if *total > 0 => (
            t_args(
                "component-downloading",
                &[("done", &bytes(*done)), ("total", &bytes(*total))],
            ),
            Some(*done as f32 / *total as f32),
        ),
        ComponentPhase::Downloading { .. } => (t("online-preparing").into_owned(), None),
        ComponentPhase::Verifying => (t("component-verifying").into_owned(), None),
        _ => (t("component-installing").into_owned(), None),
    }
}
fn install_button(ui: &Ui, primary: bool) -> El {
    let size = bytes(ui.app.online_size());
    let face = button(
        "online-install",
        t_args("component-install-now", &[("size", &size)]),
    )
    .glyph(&icons::DOWNLOAD);
    if primary { face.primary() } else { face }.on(|ui, _| install_component(ui))
}

/// A line at the top of a page that still has something to show.
pub fn barrier_note(ui: &Ui) -> Option<El> {
    let c = p();
    match barrier(ui)? {
        Barrier::Component => {
            if let Some(phase) = ui.app.online_install() {
                let (words, fraction) = progress(&phase);
                let tail = match fraction {
                    Some(f) => el().w(180.).child(meter(f)),
                    None => spinner(16., c.accent_ink),
                };
                return Some(
                    note("online-barrier", &icons::DOWNLOAD, words, Some(tail))
                        .live_region(rune::LiveRegion::Polite),
                );
            }
            Some(note(
                "online-barrier",
                &icons::COMPONENTS,
                t("online-needs-component"),
                Some(install_button(ui, true)),
            ))
        }
        Barrier::OfflineMode => Some(note(
            "online-barrier",
            &icons::CLOUD_OFF,
            t("online-offline-mode"),
            Some(
                button("go-online", t("online-go-online"))
                    .on(|ui, _| ui.change(|s| s.network.offline = false)),
            ),
        )),
        Barrier::NoNetwork => Some(note(
            "online-barrier",
            &icons::CLOUD_OFF,
            t("online-no-network"),
            None,
        )),
    }
}
/// The same for a page with nothing to show without the network.
pub fn barrier_page(ui: &Ui, barrier: Barrier) -> El {
    let c = p();
    match barrier {
        Barrier::Component => {
            if let Some(phase) = ui.app.online_install() {
                let (words, fraction) = progress(&phase);
                return col().grow(1.).w_full().justify_center().child(
                    col()
                        .key("online-installing")
                        .role("status")
                        .live_region(rune::LiveRegion::Polite)
                        .w_full()
                        .max_w(520.)
                        .gap(14.)
                        .child(
                            label(t("online-installing-title"), display(30., 620.), c.ink)
                                .w_full()
                                .wrap(),
                        )
                        .child(meter_with(fraction.unwrap_or(0.), 4., c.accent))
                        .child(
                            row()
                                .gap(9.)
                                .center_y()
                                .children(fraction.is_none().then(|| spinner(15., c.accent_ink)))
                                .child(label(words, body(13.5, 500.), c.ink2)),
                        ),
                );
            }
            empty(
                t("online-component-title"),
                t("online-component-text"),
                vec![install_button(ui, true)],
                false,
            )
        }
        Barrier::OfflineMode => empty(
            t("empty-offline"),
            t("online-offline-text"),
            vec![
                button("go-online", t("online-go-online"))
                    .primary()
                    .on(|ui, _| ui.change(|s| s.network.offline = false)),
                button("to-library", t("nav-library"))
                    .glyph(&icons::LIBRARY)
                    .on(|ui, _| ui.start(Route::Library)),
            ],
            false,
        ),
        Barrier::NoNetwork => empty(
            t("empty-offline"),
            t("online-no-network-text"),
            vec![
                button("to-library", t("nav-library"))
                    .glyph(&icons::LIBRARY)
                    .on(|ui, _| ui.start(Route::Library)),
            ],
            false,
        ),
    }
}

/// A list with the details of one thing beside it. Both share the column the page is
/// centred in, so on a wide screen they stay together; on a narrow one the details slide
/// over the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Split {
    pub docked: bool,
    /// Margins of the list, and its width without them.
    pub left: f32,
    pub right: f32,
    pub list: f32,
    /// Width of the part the list is in.
    pub main: f32,
    pub panel: f32,
}
impl Split {
    pub fn of(max: f32, panel: f32, open: bool) -> Self {
        let left = gutter(max);
        let panel = if frame().phone() {
            room()
        } else {
            panel.min(room())
        };
        let docked = open && room() >= 1000.;
        // Next to the edge of the window the panel goes all the way.
        let outer = if left > 60. { left } else { 0. };
        let (main, right) = if docked {
            (room() - panel - outer, 24.)
        } else {
            (room(), left)
        };
        Self {
            docked,
            left,
            right,
            list: main - left - right,
            main,
            panel,
        }
    }
    pub fn place(&self, details: El) -> El {
        if self.docked {
            details
        } else {
            // The panel owns presses in the gaps between controls, not the list behind it.
            details
                .no_window_drag()
                .pin(None, Some(0.), Some(0.), Some(0.))
                .shadow(0., 40., p().shadow)
                .transition(from_side())
        }
    }
}

/// What can be done about a failure of a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    Retry,
    /// The site wants to see a person.
    Check,
    Preferences,
    /// The extension is broken or too old.
    Extension,
    /// Only time helps.
    Wait,
    GoOnline,
    Install,
}
pub fn remedies(e: &Error) -> &'static [Remedy] {
    use Remedy::*;
    match (e.kind(), e.message_key()) {
        (ErrorKind::Challenge, _) => &[Check, Retry],
        (ErrorKind::Offline, _) => &[GoOnline, Retry],
        (ErrorKind::Component, "error-webview-missing") => &[Retry],
        (ErrorKind::Component, _) => &[Install],
        (ErrorKind::RateLimited, _) => &[Wait, Retry],
        (ErrorKind::Auth, _) | (_, "error-source-login") => &[Preferences, Check, Retry],
        (ErrorKind::Load, _)
        | (_, "error-source-incompatible" | "error-source-answer" | "error-extension-altered") => {
            &[Extension, Retry]
        }
        (
            _,
            "error-extension-disabled"
            | "error-source-missing"
            | "error-source-browser"
            | "error-source-this-computer",
        ) => &[Extension],
        _ => &[Retry],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_or_tapping_the_details_cannot_close_them_through_the_list() {
        use rune::{Env, Runtime, TouchPhase};

        let mut window = Runtime::new(
            false,
            |_, _| {
                let split = Split {
                    docked: false,
                    main: 412.,
                    panel: 412.,
                    left: 16.,
                    right: 16.,
                    list: 380.,
                };
                let description = col().key("description").w_full().h(1300.);
                let details = col()
                    .w(split.panel)
                    .h_full()
                    .fill(p().bg)
                    .child(scroller("details", description));
                row()
                    .w_full()
                    .h_full()
                    .child(
                        el().w(split.main)
                            .h_full()
                            .on_press(|closed: &mut bool| *closed = true),
                    )
                    .child(split.place(details))
            },
            (412., 915.),
            Env::new(true, 1.),
        );
        window.frame(0.);
        window.update(|_, tx| tx.scroll_to_instant("details", 0., 1300.));
        window.settle_all();
        window.frame(1. / 60.);
        let before = window.find("description").unwrap().1;
        window.touch(1, TouchPhase::Started, 191., 382., 0.);
        window.touch(1, TouchPhase::Moved, 191., 440., 0.05);
        window.touch(1, TouchPhase::Moved, 191., 496., 0.1);
        window.touch(1, TouchPhase::Ended, 191., 496., 0.5);
        window.frame(1. / 60.);
        assert!(window.find("description").unwrap().1 > before);
        assert!(!window.state);
        window.touch(2, TouchPhase::Started, 191., 382., 1.);
        window.touch(2, TouchPhase::Ended, 191., 382., 1.05);
        window.frame(1. / 60.);
        assert!(!window.state);
    }
    #[test]
    fn last_source_removed_still_leaves_its_language_deselectable() {
        let options = language_choices([("it".into(), 1)], &["en".into(), "it".into()]);
        let missing = options.iter().find(|o| o.value == "en").unwrap();
        assert!(missing.on && missing.count == Some(0));
        assert_eq!(options.iter().filter(|o| o.value == "it").count(), 1);
    }
    #[test]
    fn every_failure_has_a_way_out() {
        let of = |kind| Error::new(kind, "");
        assert_eq!(remedies(&of(ErrorKind::Challenge))[0], Remedy::Check);
        assert_eq!(remedies(&of(ErrorKind::Component)), [Remedy::Install]);
        assert_eq!(remedies(&of(ErrorKind::Load))[0], Remedy::Extension);
        assert_eq!(
            remedies(&of(ErrorKind::Network).key("error-source-login"))[0],
            Remedy::Preferences
        );
        for kind in [
            ErrorKind::Timeout,
            ErrorKind::Network,
            ErrorKind::Internal,
            ErrorKind::Corrupt,
            ErrorKind::NotFound,
        ] {
            assert!(remedies(&of(kind)).contains(&Remedy::Retry));
        }
    }
}
