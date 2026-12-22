//! Reading trackers: signing in, what waits to be sent, what the reader has to decide.
use super::{SettingsScreen, heading, screen};
use crate::{Ui, kit::*, screens::Ctx};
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
    forms: HashMap<Service, Form>,
}
struct Form {
    client: TextEdit,
    secret: TextEdit,
    /// What the reader copied from the browser.
    code: TextEdit,
    /// Waiting for the browser; cancelling closes the door it would knock at.
    waiting: Option<CancellationToken>,
    pasting: bool,
    open: bool,
}
impl Form {
    fn new(client: &str) -> Self {
        Self {
            client: TextEdit::new(client),
            secret: TextEdit::new(""),
            code: TextEdit::new(""),
            waiting: None,
            pasting: false,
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
                    (a.list, a.conflicts, a.unsent, a.loaded) = (list, conflicts, unsent, true);
                }
                Err(e) => ui.report(&e),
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
fn browser(ui: &Ui) -> Arc<Browser> {
    let desk = ui.desk();
    Arc::new(move |address: &str| {
        let address = address.to_owned();
        desk.put(move |_, tx| {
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
fn sign_in(ui: &mut Ui, service: Service) {
    let Some(secret) = keep(ui, service) else {
        return;
    };
    let stop = CancellationToken::new();
    form(ui, service, |f| {
        (f.waiting, f.pasting) = (Some(stop.clone()), false)
    });
    let (app, open) = (ui.app.clone(), browser(ui));
    let desk = ui.desk();
    ui.app.exec().spawn(async move {
        let ctl = Ctl::new(Priority::Visible).cancel_with(stop);
        let work = async {
            if !secret.is_empty() {
                app.tracking()
                    .set_client_secret(service, Some(secret))
                    .await?;
            }
            app.sign_in(service, open, &ctl).await
        };
        let result = work.await;
        desk.put(move |ui, _| signed(ui, service, result));
    });
}
fn signed(ui: &mut Ui, service: Service, result: Result<Account>) {
    form(ui, service, |f| {
        f.waiting = None;
        if result.is_ok() {
            f.pasting = false;
            f.open = false;
            f.secret = TextEdit::new("");
            f.code = TextEdit::new("");
        }
    });
    match result {
        Ok(account) => {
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
fn paste(ui: &mut Ui, service: Service) {
    let Some(secret) = keep(ui, service) else {
        return;
    };
    let (app, open) = (ui.app.clone(), browser(ui));
    ui.act(
        async move {
            if !secret.is_empty() {
                app.tracking()
                    .set_client_secret(service, Some(secret))
                    .await?;
            }
            app.tracking().begin_paste(service, &*open).await
        },
        move |ui, (), tx| {
            form(ui, service, |f| f.pasting = true);
            tx.focus_when_shown(format!("code-{service}"), false);
        },
    );
}
fn pasted(ui: &mut Ui, service: Service) {
    let text = ui
        .screen::<SettingsScreen>()
        .and_then(|s| s.accounts.forms.get(&service))
        .map(|f| f.code.text.clone());
    let Some(text) = text.filter(|x| !x.trim().is_empty()) else {
        return;
    };
    let app = ui.app.clone();
    let desk = ui.desk();
    ui.app.exec().spawn(async move {
        let result = app
            .tracking()
            .finish_paste(service, &text, &Ctl::new(Priority::Visible))
            .await;
        desk.put(move |ui, _| signed(ui, service, result));
    });
}

/// Says that what comes out lives as long as the state that goes in.
fn finder<F: for<'s> Fn(&'s mut Ui) -> Option<&'s mut TextEdit> + Clone + 'static>(f: F) -> F {
    f
}
fn typed(
    key: String,
    hint: Cow<'static, str>,
    edit: &TextEdit,
    secret: bool,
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
    let input = if secret {
        secret_field(shape, find, |_, _| {}, |_, _| {})
    } else {
        field(shape, find, |_, _| {}, |_, _| {})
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

fn service(s: &SettingsScreen, service: Service, width: f32) -> El {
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
    let open = form_now.is_some_and(|f| f.open) || bad;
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
                                let sent = app.tracking().flush(&ctl).await?;
                                app.tracking().pull(service, &ctl).await?;
                                Ok(sent)
                            };
                            ui.act(work, |ui, _, _| {
                                ui.overlays().toast(
                                    NoticeLevel::Success,
                                    t_args("tracking-queue", &[("count", "0")]),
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
    let waiting = f.waiting.is_some();
    let mut steps = col().w(width.min(620.)).pb(18.).gap(12.);
    steps = steps
        .child(step(
            1,
            t_args("tracking-step-register", &[("service", name)]).into(),
        ))
        .child(
            row().pl(23.).child(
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
                    .h(36.)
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
                            .truncate(),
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
                    false,
                    |f| &mut f.client,
                    service,
                ))
                .child(typed(
                    format!("secret-{service}"),
                    t("tracking-secret"),
                    &f.secret,
                    true,
                    |f| &mut f.secret,
                    service,
                )),
        );
    let mut actions = row().pl(23.).pt(4.).gaps(8., 8.).flex_wrap();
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
                    .on(move |ui, _| {
                        form(ui, service, |f| {
                            if let Some(stop) = f.waiting.take() {
                                stop.cancel();
                            }
                        });
                    }),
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
                .on(move |ui, _| sign_in(ui, service)),
            )
            .child(
                button(format!("{service}-paste"), t("tracking-by-hand"))
                    .quiet()
                    .on(move |ui, _| paste(ui, service)),
            )
            .child(
                button(format!("{service}-close"), t("cancel"))
                    .quiet()
                    .on(move |ui, _| form(ui, service, |f| (f.open, f.pasting) = (false, false))),
            );
    }
    steps = steps.child(actions);
    if f.pasting {
        steps = steps.child(step(4, t("tracking-step-code"))).child(
            row()
                .pl(23.)
                .w_full()
                .gap(8.)
                .child(el().grow(1.).shrink().child(typed(
                    format!("code-{service}"),
                    t("tracking-code"),
                    &f.code,
                    false,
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
    if !s.accounts.loaded {
        return block.child(skeleton());
    }
    for one in Service::ALL {
        block = block.child(service(s, one, width));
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
                let known = !e.is_empty() && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
                detail = format!(
                    "{detail} · {}",
                    if known { t(e).into_owned() } else { e.clone() }
                );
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
