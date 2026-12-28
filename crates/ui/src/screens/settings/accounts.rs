//! Reading trackers: signing in, what waits to be sent, what the reader has to decide.
use super::{SettingsScreen, heading, screen};
use crate::{Ui, kit::*, screens::Ctx, state::SignIn};
use rune::TextEdit;
use std::{collections::HashMap, sync::Arc};
use sumiya_core::{CancellationToken, Ctl, MangaId, NoticeLevel, Priority, ReadingState, Result};
use sumiya_i18n::{Named, number, relative, t, t_args};
use sumiya_services::Unsent;
use sumiya_tracking::{Account, Change, Conflict, ConflictField, Keep, Service, redirect_address};

#[derive(Default)]
pub struct Accounts {
    list: Vec<Account>,
    conflicts: Vec<Conflict>,
    unsent: Vec<Unsent>,
    loaded: bool,
    failed: Option<sumiya_core::Error>,
    forms: HashMap<Service, Form>,
}
struct Form {
    client: TextEdit,
    secret: TextEdit,
    /// What the reader copied from the browser.
    code: TextEdit,
    open: bool,
}
impl Form {
    fn new(client: &str) -> Self {
        Self {
            client: TextEdit::new(client),
            secret: TextEdit::new(""),
            code: TextEdit::new(""),
            open: false,
        }
    }
}
fn title(service: Service) -> &'static str {
    match service {
        Service::AniList => "AniList",
        Service::MyAnimeList => "MyAnimeList",
    }
}
/// Where an application is registered.
fn register(service: Service) -> &'static str {
    match service {
        Service::AniList => "https://anilist.co/settings/developer",
        Service::MyAnimeList => "https://myanimelist.net/apiconfig",
    }
}

impl Accounts {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        self.failed = None;
        for service in Service::ALL {
            let saved = ui
                .settings()
                .tracking
                .clients
                .get(service.as_str())
                .cloned()
                .unwrap_or_default();
            self.forms
                .entry(service)
                .or_insert_with(|| Form::new(&saved));
        }
        let (app, page) = (ui.app.clone(), ctx.page);
        let work = async move {
            Ok((
                app.tracking().accounts().await?,
                app.tracking().conflicts().await?,
                app.unsent_changes().await?,
            ))
        };
        ui.work(&ctx.scope, work, move |ui, result: Result<_>, _| {
            ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                Ok((list, conflicts, unsent)) => {
                    let a = &mut s.accounts;
                    a.failed = None;
                    (a.list, a.conflicts, a.unsent, a.loaded) = (list, conflicts, unsent, true);
                }
                Err(e) if s.accounts.loaded => ui.report(&e),
                Err(e) => s.accounts.failed = Some(e),
            });
        });
    }
    pub fn event(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.loaded {
            self.load(ui, ctx);
        }
    }
}
fn reload(ui: &mut Ui) {
    screen(ui, |s, ui| {
        let ctx = s.ctx.clone();
        s.accounts.load(ui, &ctx);
    });
}
fn form(ui: &mut Ui, service: Service, edit: impl FnOnce(&mut Form)) {
    screen(ui, |s, _| {
        if let Some(form) = s.accounts.forms.get_mut(&service) {
            edit(form);
        }
    });
}
type Browser = dyn Fn(&str) -> Result<()> + Send + Sync;
/// Shows an address in the browser from whichever thread asks.
fn browser(ui: &Ui, stop: CancellationToken) -> Arc<Browser> {
    let desk = ui.desk();
    Arc::new(move |address: &str| {
        let address = address.to_owned();
        let stop = stop.clone();
        desk.put(move |_, tx| {
            if stop.is_cancelled() {
                return;
            }
            // The address carries the proof that the answer is meant for us.
            if let Err(e) = tx.open_url_redacted(&address) {
                tracing::warn!("opening the browser: {e:?}");
            }
        });
        Ok(())
    })
}

/// Keep what was typed about the application registered by the reader.
fn keep(ui: &mut Ui, service: Service) -> Option<String> {
    let (client, secret) = ui
        .screen::<SettingsScreen>()?
        .accounts
        .forms
        .get(&service)
        .map(|f| {
            (
                f.client.text.trim().to_owned(),
                f.secret.text.trim().to_owned(),
            )
        })?;
    ui.change(|s| {
        if client.is_empty() {
            s.tracking.clients.remove(service.as_str());
        } else {
            s.tracking
                .clients
                .insert(service.as_str().to_owned(), client.clone());
        }
    });
    if client.is_empty() {
        ui.overlays().toast(
            NoticeLevel::Warning,
            t("tracking-client-needed").into_owned(),
        );
        return None;
    }
    Some(secret)
}
fn active(ui: &Ui, service: Service) -> Option<&SignIn> {
    ui.window()
        .sign_in
        .as_ref()
        .filter(|s| s.service == service)
}
fn cancel(ui: &mut Ui, service: Service) {
    if active(ui, service).is_some() {
        ui.window_mut().sign_in = None;
    }
}
fn attempt(ui: &mut Ui, service: Service) -> CancellationToken {
    // All windows use the same return address. Only starting another attempt,
    // cancelling it or closing its window should interrupt the browser.
    for window in ui.windows.values_mut() {
        window.sign_in = None;
    }
    let stop = CancellationToken::new();
    ui.window_mut().sign_in = Some(SignIn {
        service,
        page: ui.page().key,
        stop: stop.clone(),
        pasting: false,
    });
    stop
}
fn sign_in(ui: &mut Ui, service: Service, manual: bool) {
    let Some(secret) = keep(ui, service) else {
        return;
    };
    let stop = attempt(ui, service);
    let (app, open) = (ui.app.clone(), browser(ui, stop.clone()));
    let desk = ui.desk();
    ui.app.exec().spawn(async move {
        let ctl = Ctl::new(Priority::Visible).cancel_with(stop.clone());
        let work = async {
            if !secret.is_empty() {
                app.tracking()
                    .set_client_secret(service, Some(secret))
                    .await?;
            }
            ctl.check()?;
            if manual {
                app.tracking().begin_paste(service, &*open).await?;
                Ok(None)
            } else {
                app.sign_in(service, open, &ctl).await.map(Some)
            }
        };
        let result = work.await;
        desk.put(move |ui, tx| signed(ui, tx, &stop, result, false));
    });
}
fn signed(
    ui: &mut Ui,
    tx: &mut Tx,
    stop: &CancellationToken,
    result: Result<Option<Account>>,
    entered_code: bool,
) {
    if stop.is_cancelled() {
        return;
    }
    let Some(sign_in) = ui.window_mut().sign_in.as_mut() else {
        return;
    };
    let (page, service) = (sign_in.page, sign_in.service);
    if matches!(result, Ok(None)) || (entered_code && result.is_err()) {
        sign_in.pasting = true;
    } else {
        ui.window_mut().sign_in = None;
    }
    match result {
        Ok(None) => {
            if ui.page().key == page
                && ui
                    .screen::<SettingsScreen>()
                    .is_some_and(|s| s.section == "tracking" && s.search.text.trim().is_empty())
            {
                tx.focus_when_shown_and_reveal(format!("code-{service}"), false);
            }
        }
        Ok(Some(account)) => {
            ui.with_page::<SettingsScreen, _>(page, |s, _| {
                if let Some(f) = s.accounts.forms.get_mut(&service) {
                    f.open = false;
                    f.secret = TextEdit::new("");
                    f.code = TextEdit::new("");
                }
            });
            ui.overlays().toast(
                NoticeLevel::Success,
                t_args("tracking-connected-as", &[("name", &account.name)]),
            );
            reload(ui);
        }
        Err(e) => ui.report(&e),
    }
}
/// For browsers that cannot reach this computer: the reader copies the answer by hand.
fn pasted(ui: &mut Ui, service: Service) {
    if !active(ui, service).is_some_and(|s| s.pasting) {
        return;
    }
    let Some(text) = ui
        .screen::<SettingsScreen>()
        .and_then(|s| s.accounts.forms.get(&service))
        .filter(|f| !f.code.text.trim().is_empty())
        .map(|f| f.code.text.clone())
    else {
        return;
    };
    let stop = attempt(ui, service);
    let app = ui.app.clone();
    let desk = ui.desk();
    ui.app.exec().spawn(async move {
        let ctl = Ctl::new(Priority::Visible).cancel_with(stop.clone());
        let result = app.tracking().finish_paste(service, &text, &ctl).await;
        desk.put(move |ui, tx| signed(ui, tx, &stop, result.map(Some), true));
    });
}

#[test]
fn a_damaged_account_can_be_reloaded_after_repair() {
    use crate::{Route, screens::testing::until};

    crate::test_window(Route::Settings(None), |window| {
        let app = window.state.app.clone();
        let db = app.database();
        db.write(|tx| {
            tx.execute("INSERT INTO track_account(service,user,name,scale) VALUES ('anilist','1','Emilia','bad')", [])?;
            Ok(())
        }).unwrap();
        window.state.go(Route::Settings(Some("tracking")));
        until(window, "account error", |w| {
            w.find("accounts-retry").is_some()
        });
        db.write(|tx| {
            tx.execute("UPDATE track_account SET scale=0", [])?;
            Ok(())
        })
        .unwrap();
        window.click("accounts-retry");
        until(window, "connected account", |w| {
            w.find("anilist-out").is_some()
        });
    });
}

#[test]
fn reconnecting_an_expired_account_can_be_cancelled() {
    use crate::{Route, screens::testing::until};

    crate::test_window(Route::Settings(None), |window| {
        window.state.app.database().write(|tx| {
            tx.execute("INSERT INTO track_account(service,user,name,expired) VALUES ('anilist','1','Emilia',1)", [])?;
            Ok(())
        }).unwrap();
        window.state.go(Route::Settings(Some("tracking")));
        until(window, "reconnect", |w| w.find("anilist-open").is_some());
        window.click("anilist-open");
        window.frame(1. / 60.);
        assert!(window.find("client-anilist").is_some());
        window.click("anilist-close");
        window.frame(1. / 60.);
        assert!(window.find("client-anilist").is_none());
        assert!(window.find("anilist-open").is_some());
    });
}

#[test]
fn an_old_browser_answer_cannot_reopen_or_clear_a_new_sign_in() {
    crate::test_window(crate::Route::Settings(Some("tracking")), |window| {
        let ui = &mut window.state;
        let service = Service::AniList;
        let old = attempt(ui, service);
        let current = attempt(ui, service);
        signed(ui, &mut Tx::default(), &old, Ok(None), false);
        assert!(!active(ui, service).unwrap().pasting);
        cancel(ui, service);
        assert!(current.is_cancelled());
    });
}

#[test]
fn signing_in_survives_leaving_settings_and_shows_the_answer_on_return() {
    use crate::{Route, screens::testing::until};

    crate::test_window(Route::Settings(Some("tracking")), |window| {
        let service = Service::AniList;
        let ui = &mut window.state;
        let stop = attempt(ui, service);
        screen(ui, |s, ui| s.go(ui, "general"));
        assert!(!stop.is_cancelled());
        ui.replace(Route::Library);
        assert!(!stop.is_cancelled());
        ui.go(Route::Settings(Some("tracking")));
        until(window, "waiting for the browser", |w| {
            w.find(&format!("{service}-stop")).is_some()
        });
        window.state.go(Route::Home);
        signed(
            &mut window.state,
            &mut Tx::default(),
            &stop,
            Ok(None),
            false,
        );
        window.state.step(false);
        until(window, "paste the browser answer", |w| {
            w.find(&format!("code-{service}")).is_some()
        });
        window.click(&format!("{service}-close"));
        assert!(stop.is_cancelled());
    });
}

/// Says that what comes out lives as long as the state that goes in.
fn finder<F: for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static>(f: F) -> F {
    f
}
#[derive(Clone, Copy)]
enum Credential {
    Client,
    Secret,
    Code,
}
fn typed(
    key: String,
    hint: Cow<'static, str>,
    edit: &TextEdit,
    credential: Credential,
    pick: impl Fn(&mut Form) -> &mut TextEdit + Copy + 'static,
    service: Service,
) -> El {
    let find = finder(move |ui| {
        ui.edit::<SettingsScreen>(|s| {
            pick(
                s.accounts
                    .forms
                    .entry(service)
                    .or_insert_with(|| Form::new("")),
            )
        })
    });
    let shape = Field {
        key: &key,
        glyph: None,
        hint,
        edit,
    };
    let input = match credential {
        Credential::Secret => secret_field(shape, find, |_, _| {}, |_, _| {}),
        Credential::Client => field(
            shape.keyboard(rune::InputMode::Text, rune::EnterKeyHint::Next),
            find,
            |_, _| {},
            move |_, tx| {
                if frame().mobile {
                    tx.focus_when_shown_and_reveal(format!("secret-{service}"), false);
                }
            },
        ),
        Credential::Code => field(
            shape.keyboard(rune::InputMode::Text, rune::EnterKeyHint::Go),
            find,
            |_, _| {},
            move |ui, _| {
                if frame().mobile {
                    pasted(ui, service);
                }
            },
        ),
    };
    row().w_full().child(input)
}
fn step(n: u32, text: Cow<'static, str>) -> El {
    let c = p();
    row()
        .w_full()
        .gap(11.)
        .items_start()
        .child(label(n.to_string(), figures(15., 650.), c.accent_ink).w(12.))
        .child(
            label(
                text,
                body(13., 450.).lh((19. * frame().text).round()),
                c.ink2,
            )
            .grow(1.)
            .shrink()
            .wrap(),
        )
}

fn service(s: &SettingsScreen, ui: &Ui, service: Service, width: f32) -> El {
    let c = p();
    let account = s.accounts.list.iter().find(|a| a.service == service);
    let name = title(service);
    let mut head = row()
        .w_full()
        .min_h((60. * frame().text).round())
        .py(8.)
        .gaps(8., 14.)
        .center_y()
        .flex_wrap();
    let state: String = match account {
        Some(a) if a.expired => t_args("tracking-expired", &[("service", name)]),
        Some(a) => {
            let mut parts = vec![t_args("tracking-connected-as", &[("name", &a.name)])];
            parts.push(t_args(
                "tracking-queue",
                &[("count", &a.waiting.to_string())],
            ));
            if let Some(at) = a.synced {
                parts.push(t_args("tracking-synced", &[("date", &relative(at))]));
            }
            parts.join(" · ")
        }
        None => t("tracking-off").into_owned(),
    };
    let bad = account.is_some_and(|a| a.expired);
    head = head.child(
        col()
            .grow(1.)
            .shrink()
            .min_w(200.)
            .gap(3.)
            .child(label(name, display(18., 620.), c.ink))
            .child(
                label(state, body(12.5, 450.), if bad { c.danger } else { c.ink3 })
                    .w_full()
                    .wrap(),
            ),
    );
    let form_now = s.accounts.forms.get(&service);
    let attempt = active(ui, service);
    let open = form_now.is_some_and(|f| f.open) || attempt.is_some();
    match account {
        Some(a) if !a.expired => {
            head = head
                .child(
                    button(format!("{service}-sync"), t("tracking-send"))
                        .glyph(&icons::REFRESH)
                        .on(move |ui, _| {
                            let app = ui.app.clone();
                            let work = async move {
                                let ctl = Ctl::new(Priority::Adjacent);
                                let report = app.tracking().flush_service(service, &ctl).await?;
                                app.tracking().pull(service, &ctl).await?;
                                let waiting = app
                                    .tracking()
                                    .accounts()
                                    .await?
                                    .iter()
                                    .find(|a| a.service == service)
                                    .map_or(0, |a| a.waiting);
                                Ok((waiting, report.failed))
                            };
                            ui.act(work, |ui, (waiting, failed), _| {
                                let level = if waiting > 0 || failed > 0 {
                                    NoticeLevel::Warning
                                } else {
                                    NoticeLevel::Success
                                };
                                ui.overlays().toast(
                                    level,
                                    t_args("tracking-queue", &[("count", &waiting.to_string())]),
                                );
                                reload(ui);
                            });
                        }),
                )
                .child(
                    button(format!("{service}-import"), t("tracking-import-short"))
                        .quiet()
                        .on(move |ui, _| import(ui, service))
                        .help(t_args("tracking-import", &[("service", name)])),
                )
                .child(
                    button(format!("{service}-out"), t("tracking-disconnect"))
                        .quiet()
                        .on(move |ui, _| {
                            let app = ui.app.clone();
                            ui.act(
                                async move { app.tracking().sign_out(service).await },
                                |ui, (), _| reload(ui),
                            );
                        }),
                );
        }
        _ if !open => {
            head = head.child(
                button(
                    format!("{service}-open"),
                    t_args("tracking-connect", &[("service", name)]),
                )
                .glyph(&icons::LINK)
                .on(move |ui, _| {
                    form(ui, service, |f| f.open = true);
                }),
            );
        }
        _ => {}
    }
    let mut block = col()
        .key(format!("service-{service}"))
        .w_full()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(head);
    let Some(f) = form_now.filter(|_| open) else {
        return block;
    };
    let address = redirect_address(service);
    let copy = address.clone();
    let waiting = attempt.is_some_and(|s| !s.pasting);
    let mut steps = col().w(width.min(620.)).pb(18.).gap(12.);
    steps = steps
        .child(step(
            1,
            t_args("tracking-step-register", &[("service", name)]).into(),
        ))
        .child(
            row().w_full().pl(touch(23., 0.)).child(
                button(format!("{service}-register"), t("tracking-register"))
                    .glyph(&icons::OPEN)
                    .on(move |_, tx| {
                        if let Err(e) = tx.open_url(register(service)) {
                            tracing::warn!("opening the browser: {e:?}");
                        }
                    }),
            ),
        )
        .child(step(2, t("tracking-step-address")))
        .child(
            row().pl(23.).w_full().child(
                row()
                    .w_full()
                    .min_h(touch(36., 48.))
                    .pl(11.)
                    .pr(3.)
                    .gap(8.)
                    .center_y()
                    .radius(4.)
                    .fill(c.bg)
                    .border(1., c.line)
                    .child(
                        label(address, mono(12.5), c.ink)
                            .selectable(true)
                            .grow(1.)
                            .shrink()
                            .wrap_anywhere(),
                    )
                    .child(tool(
                        format!("{service}-copy"),
                        &icons::COPY,
                        t("copy"),
                        move |ui, tx| {
                            tx.copy(copy.clone());
                            ui.overlays()
                                .toast(NoticeLevel::Success, t("copied").into_owned());
                        },
                    )),
            ),
        )
        .child(step(3, t("tracking-step-client")))
        .child(
            col()
                .pl(23.)
                .w_full()
                .gap(8.)
                .child(typed(
                    format!("client-{service}"),
                    t("tracking-client"),
                    &f.client,
                    Credential::Client,
                    |f| &mut f.client,
                    service,
                ))
                .child(typed(
                    format!("secret-{service}"),
                    t("tracking-secret"),
                    &f.secret,
                    Credential::Secret,
                    |f| &mut f.secret,
                    service,
                )),
        );
    let mut actions = row()
        .w_full()
        .pl(touch(23., 0.))
        .pt(4.)
        .gaps(8., 8.)
        .flex_wrap();
    if waiting {
        actions = actions
            .child(
                row()
                    .h(32.)
                    .gap(9.)
                    .center_y()
                    .child(spinner(16., c.accent_ink))
                    .child(label(t("tracking-waiting"), body(13., 520.), c.ink2)),
            )
            .child(
                button(format!("{service}-stop"), t("cancel"))
                    .quiet()
                    .on(move |ui, _| cancel(ui, service)),
            );
    } else {
        actions = actions
            .child(
                button(
                    format!("{service}-in"),
                    t_args("tracking-connect", &[("service", name)]),
                )
                .primary()
                .glyph(&icons::LINK)
                .on(move |ui, _| sign_in(ui, service, false)),
            )
            .child(
                button(format!("{service}-paste"), t("tracking-by-hand"))
                    .quiet()
                    .on(move |ui, _| sign_in(ui, service, true)),
            )
            .child(
                button(format!("{service}-close"), t("cancel"))
                    .quiet()
                    .on(move |ui, _| {
                        cancel(ui, service);
                        form(ui, service, |f| f.open = false);
                    }),
            );
    }
    steps = steps.child(actions);
    if attempt.is_some_and(|s| s.pasting) {
        steps = steps.child(step(4, t("tracking-step-code"))).child(
            row()
                .pl(23.)
                .w_full()
                .gap(8.)
                .child(el().grow(1.).shrink().child(typed(
                    format!("code-{service}"),
                    t("tracking-code"),
                    &f.code,
                    Credential::Code,
                    |f| &mut f.code,
                    service,
                )))
                .child(
                    button(format!("{service}-code"), t("continue"))
                        .primary()
                        .on(move |ui, _| pasted(ui, service)),
                ),
        );
    }
    block = block.child(steps);
    block
}

/// Bring the list of the service into the library, and say what became of it.
fn import(ui: &mut Ui, service: Service) {
    let app = ui.app.clone();
    ui.act(
        async move { app.import_list(service).await },
        |ui, report, _| {
            let text = t_args(
                "tracking-imported",
                &[
                    ("added", &number(report.created.into())),
                    ("linked", &number(report.linked.into())),
                ],
            );
            let level = if report.failed > 0 {
                NoticeLevel::Warning
            } else {
                NoticeLevel::Success
            };
            let text = if report.failed > 0 {
                format!(
                    "{text} {}",
                    t_args(
                        "tracking-import-failed",
                        &[("count", &report.failed.to_string())]
                    )
                )
            } else {
                text
            };
            ui.overlays().toast(level, text);
            reload(ui);
        },
    );
}

pub fn view(s: &SettingsScreen, ui: &Ui, width: f32) -> El {
    let mut block = col().w_full();
    if let Some(task) = ui.app.task(sumiya_services::TaskKind::TrackerImport) {
        block = block.child(crate::screens::downloads::space::working_on(
            "import",
            t("tracking-importing"),
            task,
            sumiya_services::TaskKind::TrackerImport,
        ));
    }
    if let Some(e) = &s.accounts.failed {
        return block.child(note(
            "accounts-failed",
            &icons::WARNING,
            sumiya_i18n::error(e),
            Some(button("accounts-retry", t("retry")).on(|ui, _| reload(ui))),
        ));
    }
    if !s.accounts.loaded {
        return block.child(skeleton());
    }
    for one in Service::ALL {
        block = block.child(service(s, ui, one, width));
    }
    block
}

/// A state or a score, as people say it.
fn value(field: ConflictField, raw: i64) -> String {
    match field {
        ConflictField::State => ReadingState::from_code(raw).name().into_owned(),
        ConflictField::Score if raw == 0 => t("rating-none").into_owned(),
        ConflictField::Score => t_args("tracking-score", &[("score", &raw.to_string())]),
    }
}
fn told(change: &Change) -> String {
    let mut parts = Vec::new();
    if let Some(n) = change.progress {
        parts.push(t_args("chapters-count", &[("count", &n.to_string())]));
    }
    if let Some(state) = change.state {
        parts.push(state.name().into_owned());
    }
    if let Some(score) = change.score {
        parts.push(value(ConflictField::Score, score.into()));
    }
    if change.started.is_some() || change.finished.is_some() {
        parts.push(t("set-tracking-dates").into_owned());
    }
    parts.join(", ")
}
fn settle(ui: &mut Ui, manga: MangaId, service: Service, field: ConflictField, keep: Keep) {
    let app = ui.app.clone();
    ui.act(
        async move { app.tracking().resolve(manga, service, field, keep).await },
        |ui, (), _| reload(ui),
    );
}
pub fn pending(s: &SettingsScreen) -> El {
    let c = p();
    let a = &s.accounts;
    let mut block = col().w_full();
    if !a.conflicts.is_empty() {
        block = block.child(heading(t("settings-conflicts"), None)).child(
            label(
                t("settings-conflicts-hint"),
                body(12.5, 450.).lh((18. * frame().text).round()),
                c.ink3,
            )
            .w_full()
            .wrap()
            .py(10.),
        );
        for (i, one) in a.conflicts.iter().enumerate() {
            let Some((manga, service)) = one.link else {
                continue;
            };
            let field = one.field;
            let what = t(if field == ConflictField::State {
                "title-state"
            } else {
                "rating"
            });
            block = block.child(
                row()
                    .key(format!("conflict-{i}"))
                    .w_full()
                    .min_h((56. * frame().text).round())
                    .py(8.)
                    .gaps(8., 10.)
                    .center_y()
                    .flex_wrap()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(
                        col()
                            .grow(1.)
                            .shrink()
                            .min_w(180.)
                            .gap(2.)
                            .child(label(one.title.clone(), body(13.5, 580.), c.ink).truncate())
                            .child(label(
                                format!("{} · {what}", title(service)),
                                body(12., 450.),
                                c.ink3,
                            )),
                    )
                    .child(
                        button(
                            format!("here-{i}"),
                            t_args("conflict-here", &[("value", &value(field, one.here))]),
                        )
                        .on(move |ui, _| {
                            settle(ui, manga, service, field, Keep::Here);
                        }),
                    )
                    .child(
                        button(
                            format!("there-{i}"),
                            t_args(
                                "conflict-there",
                                &[
                                    ("service", title(service)),
                                    ("value", &value(field, one.there)),
                                ],
                            ),
                        )
                        .on(move |ui, _| settle(ui, manga, service, field, Keep::There)),
                    ),
            );
        }
    }
    if !a.unsent.is_empty() {
        block = block.child(heading(t("settings-unsent"), None));
        for (i, one) in a.unsent.iter().take(40).enumerate() {
            let mut detail = format!("{} · {}", title(one.service), told(&one.change));
            if let Some(e) = &one.error {
                detail = format!("{detail} · {}", crate::screens::downloads::why(Some(e)));
            }
            block = block.child(
                row()
                    .key(format!("unsent-{i}"))
                    .w_full()
                    .h((48. * frame().text).round())
                    .center_y()
                    .border_sides([0., 0., 1., 0.], c.line)
                    .child(words(one.title.clone(), detail)),
            );
        }
        if a.unsent.len() > 40 {
            block = block.child(
                label(
                    t_args(
                        "space-more",
                        &[("count", &(a.unsent.len() - 40).to_string())],
                    ),
                    body(12.5, 450.),
                    c.ink3,
                )
                .pt(8.),
            );
        }
    }
    block
}
