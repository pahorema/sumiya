//! What to do when a source does not answer: the page that says so, the check of a site
//! only the reader can pass, and the settings of a source.
use super::{
    Remedy, barrier, barrier_page,
    form::{At, Form},
    remedies,
};
use crate::{
    Route, Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use std::rc::Rc;
use sumiya_core::{CancellationToken, Ctl, Error, ErrorKind, NoticeLevel, Priority, SourceInfo};
use sumiya_extensions::WebTexts;
use sumiya_i18n::{t, t_args};

type Then = Rc<dyn Fn(&mut Ui, &mut Tx)>;

/// The same without "retry", beside a button that already does it.
pub fn other_ways_out(e: &Error, source: &SourceInfo) -> Vec<El> {
    let others: Vec<Remedy> = remedies(e)
        .iter()
        .copied()
        .filter(|r| *r != Remedy::Retry)
        .collect();
    ways(e, &others, source, false, |_, _| {})
}
/// Buttons for the ways out of a failure, the likeliest first. It stands out when `lead`:
/// where the failure is what the page is about.
pub fn ways_out(
    e: &Error,
    source: &SourceInfo,
    lead: bool,
    retry: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> Vec<El> {
    ways(e, remedies(e), source, lead, retry)
}
fn challenge_page(e: &Error) -> Option<&str> {
    if e.kind() != ErrorKind::Challenge {
        return None;
    }
    e.args()
        .iter()
        .find(|(key, value)| *key == "url" && !value.is_empty())
        .map(|(_, url)| url.as_str())
}
fn ways(
    e: &Error,
    list: &[Remedy],
    source: &SourceInfo,
    lead: bool,
    retry: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> Vec<El> {
    let retry: Then = Rc::new(retry);
    let mut out = Vec::new();
    for (i, remedy) in list.iter().enumerate() {
        let again = retry.clone();
        let about = source.clone();
        let face = |key: &'static str, title: &'static str, glyph: &'static Icon| {
            let face = button(key, t(title)).glyph(glyph);
            if lead && i == 0 { face.primary() } else { face }
        };
        out.push(match remedy {
            Remedy::Retry => {
                face("retry", "retry", &icons::REFRESH).on(move |ui, tx| again(ui, tx))
            }
            Remedy::Check => {
                let page = challenge_page(e).map(str::to_owned);
                face("site-check", "sources-verify", &icons::GLOBE).on(move |ui, _| {
                    Check::at(ui, about.clone(), page.clone(), again.clone());
                })
            }
            Remedy::Preferences if source.configurable => {
                face("to-preferences", "sources-preferences", &icons::SETTINGS)
                    .on(move |ui, _| Preferences::open(ui, about.clone()))
            }
            Remedy::Extension => face("to-extension", "sources-to-extension", &icons::EXTENSIONS)
                .on(move |ui, _| ui.go(Route::Extensions)),
            Remedy::GoOnline => {
                face("go-online", "online-go-online", &icons::GLOBE).on(move |ui, tx| {
                    ui.change(|s| s.network.offline = false);
                    again(ui, tx);
                })
            }
            Remedy::Install => face("online-install", "online-install", &icons::DOWNLOAD)
                .on(|ui, _| super::install_component(ui)),
            Remedy::Preferences | Remedy::Wait => continue,
        });
    }
    out
}
/// A whole page for a source that did not answer.
pub fn trouble(
    ui: &Ui,
    e: &Error,
    source: &SourceInfo,
    retry: impl Fn(&mut Ui, &mut Tx) + 'static,
) -> El {
    if let Some(b) = barrier(ui) {
        return barrier_page(ui, b);
    }
    let title = match remedies(e)[0] {
        Remedy::Check => t("dialog-challenge").into_owned(),
        Remedy::Wait => t("source-wait-title").into_owned(),
        Remedy::Extension => t("source-broken-title").into_owned(),
        _ => t_args("search-source-failed", &[("source", &source.name)]),
    };
    let mut hint = sumiya_i18n::error(e);
    if remedies(e)[0] == Remedy::Check {
        hint = t("source-check-text").into_owned();
    } else if let Some(at) = source.health.last_success {
        hint = format!(
            "{hint}\n{}",
            t_args(
                "sources-last-success",
                &[("date", &sumiya_i18n::relative(at))]
            )
        );
    }
    empty(title, hint, ways_out(e, source, true, retry), false)
}

/// A site wants to know whether it is talking to a person. Explains, opens the site in a
/// window the reader alone operates, and waits.
pub struct Check {
    source: SourceInfo,
    page: Option<String>,
    site: Option<String>,
    open: Option<CancellationToken>,
    failed: Option<Error>,
    then: Then,
}
impl Check {
    pub fn open(ui: &mut Ui, source: SourceInfo, then: impl Fn(&mut Ui, &mut Tx) + 'static) {
        Self::at(ui, source, None, Rc::new(then));
    }
    fn at(ui: &mut Ui, source: SourceInfo, page: Option<String>, then: Then) {
        let id = source.id;
        ui.overlays().show(Self {
            source,
            page,
            site: None,
            open: None,
            failed: None,
            then,
        });
        let app = ui.app.clone();
        ui.act(async move { app.site_of(id).await }, move |ui, site, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Self>()
                && d.source.id == id
            {
                d.site = site;
            }
        });
    }
    fn start(ui: &mut Ui) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        if d.open.is_some() {
            return;
        }
        let cancel = CancellationToken::new();
        d.open = Some(cancel.clone());
        d.failed = None;
        let (id, name, page) = (d.source.id, &d.source.name, d.page.clone());
        let texts = WebTexts {
            title: t("web-window-title").into_owned(),
            question: t_args("web-window-question", &[("source", name)]),
        };
        let app = ui.app.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(cancel.clone());
        ui.work(
            &cancel.clone(),
            async move { app.check_site(id, page, texts, &ctl).await },
            move |ui, result, tx| {
                let Some(d) = ui
                    .overlays()
                    .dialog_mut::<Self>()
                    .filter(|d| d.source.id == id && !cancel.is_cancelled())
                else {
                    return;
                };
                d.open = None;
                match result {
                    Ok(_) => {
                        let then = d.then.clone();
                        ui.overlays().close_dialog();
                        ui.overlays()
                            .toast(NoticeLevel::Success, t("sources-verify-done"));
                        then(ui, tx);
                    }
                    // Closed without agreeing: the reader knows.
                    Err(e) if e.is_cancelled() => {}
                    Err(e) => d.failed = Some(e),
                }
            },
        );
    }
}
impl Dialog for Check {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let words = |text: Cow<'static, str>| {
            label(
                text,
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
        };
        let mut content = col().w_full().gap(12.).child(words(Cow::Owned(t_args(
            "web-check-text",
            &[("source", &self.source.name)],
        ))));
        if let Some(site) = &self.site {
            content = content.child(
                row()
                    .key("site")
                    .w_full()
                    .padding(10.)
                    .gap(9.)
                    .center_y()
                    .radius(3.)
                    .fill(c.bg)
                    .border(1., c.line)
                    .child(icon(&icons::GLOBE, 15.).color(c.ink3))
                    .child(
                        label(site.clone(), mono(12.5), c.ink)
                            .selectable(true)
                            .grow(1.)
                            .shrink()
                            .wrap_anywhere(),
                    ),
            );
        }
        content = content.child(words(t("web-check-private")));
        if let Some(e) = &self.failed {
            content = content.child(note(
                "web-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                None,
            ));
        }
        let mut actions = vec![button("dismiss", t("cancel")).quiet().on(|ui, _| {
            ui.dismiss();
        })];
        actions.push(if self.open.is_some() {
            content = content.child(
                row()
                    .gap(10.)
                    .center_y()
                    .live_region(rune::LiveRegion::Polite)
                    .child(spinner(16., c.accent_ink))
                    .child(words(t("web-check-open")).shrink()),
            );
            button("confirm", t("web-check-start"))
                .primary()
                .glyph(&icons::GLOBE)
                .disabled(true)
                .on(|_, _| {})
        } else {
            button("confirm", t("web-check-start"))
                .primary()
                .glyph(&icons::GLOBE)
                .on(|ui, _| Self::start(ui))
                .autofocus()
        });
        if frame().mobile {
            let actions = row()
                .w_full()
                .gaps(8., 8.)
                .flex_wrap()
                .justify_end()
                .children(actions);
            return crate::overlay::form(
                "web-check",
                t("dialog-challenge"),
                content.child(actions),
                None,
            );
        }
        dialog("web-check", t("dialog-challenge"), 500., content, actions)
    }
}
impl Drop for Check {
    fn drop(&mut self) {
        // Closes the browser window even when navigation dismisses all dialogs.
        if let Some(open) = &self.open {
            open.cancel();
        }
    }
}

/// The settings an extension offers for one of its sources.
pub struct Preferences {
    source: SourceInfo,
    form: Option<Form>,
    failed: Option<Error>,
    saving: bool,
    scope: CancellationToken,
}
const FORM: At = |ui| {
    ui.overlays()
        .dialog_mut::<Preferences>()
        .and_then(|d| d.form.as_mut())
};
impl Preferences {
    pub fn open(ui: &mut Ui, source: SourceInfo) {
        ui.overlays().show(Self {
            source,
            form: None,
            failed: None,
            saving: false,
            scope: CancellationToken::new(),
        });
        Self::load(ui);
    }
    fn load(ui: &mut Ui) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        d.failed = None;
        let (id, scope) = (d.source.id, d.scope.clone());
        let app = ui.app.clone();
        let ctl = Ctl::new(Priority::Visible).cancel_with(scope.clone());
        ui.work(
            &scope.clone(),
            async move { app.source_preferences(id, &ctl).await },
            move |ui, result, _| {
                let Some(d) = ui
                    .overlays()
                    .dialog_mut::<Self>()
                    .filter(|d| d.source.id == id && !scope.is_cancelled())
                else {
                    return;
                };
                match result {
                    Ok(fields) => d.form = Some(Form::new(fields)),
                    Err(e) => d.failed = Some(e),
                }
            },
        );
    }
    fn save(ui: &mut Ui, _: &mut Tx) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        if d.saving {
            return;
        }
        let Some(edits) = d.form.as_ref().map(Form::changes).filter(|e| !e.is_empty()) else {
            ui.overlays().close_dialog();
            return;
        };
        d.saving = true;
        d.failed = None;
        let (id, scope) = (d.source.id, d.scope.clone());
        let app = ui.app.clone();
        // A dismissed dialog's save still completes, but cannot close a new dialog.
        ui.work(
            &CancellationToken::new(),
            async move {
                app.set_source_preferences(id, edits, &Ctl::new(Priority::Visible))
                    .await
            },
            move |ui, result, _| {
                let open = ui
                    .overlays()
                    .dialog_mut::<Self>()
                    .filter(|d| d.source.id == id && !scope.is_cancelled());
                match (result, open) {
                    (Ok(_), open) => {
                        if open.is_some() {
                            ui.overlays().close_dialog();
                        }
                        ui.overlays()
                            .toast(NoticeLevel::Success, t("preferences-saved"));
                    }
                    (Err(e), Some(d)) => {
                        d.saving = false;
                        d.failed = Some(e);
                    }
                    (Err(e), None) => ui.report(&e),
                }
            },
        );
    }
}
impl Dialog for Preferences {
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        self.saving || ui.discard_changes(self.form.as_ref().is_some_and(|f| f.count() > 0))
    }
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let words = |text: Cow<'static, str>| {
            label(
                text,
                body(13.5, 450.).lh((20. * frame().text).round()),
                c.ink2,
            )
            .w_full()
            .wrap()
        };
        let mut content = col().w_full().gap(10.);
        let mut useful = false;
        content = match &self.form {
            Some(form) if form.is_useful() => {
                useful = true;
                let fields = form.sheet(ui, "pref", FORM, Self::save).pr(8.);
                let fields = if self.saving { fields.inert() } else { fields };
                content.child(if frame().mobile {
                    fields
                } else {
                    dialog_scroll("preferences", fields)
                })
            }
            Some(_) => content.child(words(t("sources-no-preferences"))),
            None if self.failed.is_some() => content,
            // Starting the extension takes a second or two the first time.
            None => content.child(
                row()
                    .gap(10.)
                    .center_y()
                    .py(16.)
                    .child(spinner(17., c.accent_ink))
                    .child(words(t("source-starting")).shrink()),
            ),
        };
        if let Some(e) = &self.failed {
            let again = self
                .form
                .is_none()
                .then(|| button("preferences-retry", t("retry")).on(|ui, _| Self::load(ui)));
            content = content.child(note(
                "preferences-failed",
                &icons::WARNING,
                sumiya_i18n::error(e),
                again,
            ));
        }
        if frame().mobile {
            let action = useful.then(|| {
                button("confirm", t("save"))
                    .primary()
                    .busy(self.saving)
                    .disabled(self.saving)
                    .on(Self::save)
            });
            return crate::overlay::form(
                "source-preferences",
                t_args("preferences-of", &[("source", &self.source.name)]).into(),
                content,
                action,
            );
        }
        let close = |title: &'static str| {
            button("dismiss", t(title)).quiet().on(|ui, _| {
                ui.dismiss();
            })
        };
        let actions = if useful {
            vec![
                close("cancel"),
                button("confirm", t("save"))
                    .primary()
                    .busy(self.saving)
                    .disabled(self.saving)
                    .on(Self::save),
            ]
        } else {
            vec![close("close")]
        };
        dialog(
            "source-preferences",
            t_args("preferences-of", &[("source", &self.source.name)]),
            600.,
            content,
            actions,
        )
    }
}
impl Drop for Preferences {
    fn drop(&mut self) {
        self.scope.cancel();
    }
}

/// A language code small enough to stand beside a name, its full name in the tooltip.
pub fn language(code: &str) -> El {
    let short = if matches!(code, "all" | "multi" | "") {
        "∗".to_owned()
    } else {
        code.to_uppercase()
    };
    let name = sumiya_i18n::language_name(code);
    tag(short).help(name.clone()).label(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_site_check_uses_the_challenged_page_when_known() {
        let url = "https://example.org/books/42?page=7";
        let challenge = Error::new(ErrorKind::Challenge, "").arg("source", "books");
        assert_eq!(challenge_page(&challenge), None);
        assert_eq!(challenge_page(&challenge.arg("url", url)), Some(url));
        let login = Error::new(ErrorKind::Auth, "").arg("url", url);
        assert_eq!(challenge_page(&login), None);
    }
}
