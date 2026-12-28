//! Everything known about how a source works, and a way to try it now.
use super::super::online::{health, web::other_ways_out};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog, dialog_scroll},
};
use sumiya_core::{CancellationToken, Ctl, Priority, SourceInfo};
use sumiya_i18n::{bytes, number, percent, relative, t, t_args};
use sumiya_services::online::{Extension, Isolation, Probe, Step, WorkerState};

struct Diagnosis {
    source: SourceInfo,
    extension: Option<Extension>,
    steps: Vec<Step>,
    running: Option<CancellationToken>,
    /// The process of the extension, as it was when last looked at.
    process: Option<(WorkerState, Isolation, u64)>,
}
pub fn diagnose(ui: &mut Ui, source: SourceInfo) {
    let package = source.package.clone();
    let process = process(ui, &source);
    ui.overlays().show(Diagnosis {
        process,
        source,
        extension: None,
        steps: Vec::new(),
        running: None,
    });
    let app = ui.app.clone();
    ui.act(
        async move { app.installed_extensions().await },
        move |ui, list, _| {
            if let Some(d) = ui.overlays().dialog_mut::<Diagnosis>()
                && d.source.package == package
            {
                d.extension = list.into_iter().find(|e| e.installed.package == package);
            }
        },
    );
}
fn process(ui: &Ui, source: &SourceInfo) -> Option<(WorkerState, Isolation, u64)> {
    let status = ui.app.extensions().pool().status();
    status
        .workers
        .into_iter()
        .find(|w| w.package == source.package.as_str())
        .map(|w| (w.state, w.isolation, w.private))
}
impl Diagnosis {
    fn run(ui: &mut Ui) {
        let Some(d) = ui.overlays().dialog_mut::<Self>() else {
            return;
        };
        if d.running.is_some() {
            return;
        }
        let cancel = CancellationToken::new();
        d.running = Some(cancel.clone());
        d.steps.clear();
        let id = d.source.id;
        let (app, desk) = (ui.app.clone(), ui.desk());
        let ctl = Ctl::new(Priority::Visible).cancel_with(cancel.clone());
        let running = cancel.clone();
        let tell = move |step: Step| {
            let running = running.clone();
            desk.put(move |ui, _| {
                if !running.is_cancelled()
                    && let Some(d) = ui.overlays().dialog_mut::<Self>()
                    && d.source.id == id
                {
                    d.steps.push(step);
                }
            });
        };
        ui.work(
            &cancel.clone(),
            async move { app.test_source(id, tell, &ctl).await },
            move |ui, (), _| {
                let Some(source) = ui
                    .overlays()
                    .dialog::<Self>()
                    .filter(|d| d.source.id == id && !cancel.is_cancelled())
                    .map(|d| d.source.clone())
                else {
                    return;
                };
                let now = process(ui, &source);
                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                    d.running = None;
                    d.process = now;
                }
                // The numbers above follow a moment later, once they are written.
                let app = ui.app.clone();
                ui.act(
                    async move { app.settled_source(source.id).await },
                    |ui, new, _| {
                        if let Some(d) = ui
                            .overlays()
                            .dialog_mut::<Self>()
                            .filter(|d| d.source.id == new.id)
                        {
                            d.source = new;
                        }
                    },
                );
            },
        );
    }
    fn facts(&self) -> Vec<(Cow<'static, str>, String)> {
        let h = &self.source.health;
        let mut out = Vec::new();
        out.push((t("status"), health::line(h)));
        if let Some(at) = h.last_success {
            out.push((t("diagnosis-success"), relative(at)));
        }
        if let Some(at) = h.last_failure {
            let why = h
                .last_error
                .as_deref()
                .map(health::past_error)
                .unwrap_or_default();
            out.push((t("diagnosis-failure"), format!("{}. {why}", relative(at))));
        }
        let all = h.successes + h.failures;
        if all > 0 {
            let share = percent(h.successes as f32 / all as f32);
            let (good, all) = (number(f64::from(h.successes)), number(f64::from(all)));
            out.push((
                t("diagnosis-answers"),
                t_args(
                    "diagnosis-answers-value",
                    &[("done", &good), ("total", &all), ("share", &share)],
                ),
            ));
        }
        if let Some(e) = &self.extension {
            let mut version = e.installed.version_name.clone();
            if !e.installed.library.is_empty() {
                version = t_args(
                    "diagnosis-version-value",
                    &[("version", &version), ("library", &e.installed.library)],
                );
            }
            out.push((t("version"), version));
            let fits = if e.installed.supported {
                "diagnosis-fits"
            } else {
                "extensions-unsupported"
            };
            out.push((t("diagnosis-compatibility"), t(fits).into_owned()));
        }
        match self.process {
            Some((state, isolation, memory)) => {
                let name = t(match state {
                    WorkerState::Starting => "process-starting",
                    WorkerState::Busy => "process-busy",
                    WorkerState::Idle => "process-idle",
                    WorkerState::Crashed => "process-crashed",
                });
                let text = if memory > 0 {
                    format!("{name}, {}", bytes(memory))
                } else {
                    name.into_owned()
                };
                out.push((t("diagnosis-process"), text));
                out.push((
                    t("diagnosis-isolation"),
                    isolation_words(isolation).into_owned(),
                ));
            }
            None => out.push((t("diagnosis-process"), t("process-none").into_owned())),
        }
        out
    }
    fn test(&self) -> El {
        let c = p();
        let failed = self.steps.iter().any(|s| s.result.is_err());
        let mut list = col()
            .w_full()
            .key("probe")
            .live_region(rune::LiveRegion::Polite);
        for (i, probe) in Probe::ALL.into_iter().enumerate() {
            let done = self.steps.iter().find(|s| s.probe == probe);
            let current = self.running.is_some() && !failed && i == self.steps.len();
            let name = t(match probe {
                Probe::Start => "probe-start",
                Probe::List => "probe-list",
                Probe::Details => "probe-details",
                Probe::Cover => "probe-cover",
            });
            let (glyph, tail, ink) = match done.map(|s| &s.result) {
                Some(Ok(time)) => (
                    icon(&icons::CHECK, 16.).color(c.success),
                    health::latency(time.as_millis().min(u128::from(u32::MAX)) as u32),
                    c.ink,
                ),
                Some(Err(_)) => (
                    icon(&icons::WARNING, 16.).color(c.danger),
                    t("probe-failed").into_owned(),
                    c.ink,
                ),
                None if current => (spinner(15., c.accent_ink), String::new(), c.ink),
                None => (
                    el().size(16., 16.).child(
                        el().absolute(5., 5.)
                            .size(6., 6.)
                            .radius(3.)
                            .fill(c.line_strong),
                    ),
                    String::new(),
                    c.ink3,
                ),
            };
            list = list.child(
                row()
                    .key(format!("probe-{i}"))
                    .w_full()
                    .min_h((34. * frame().text).round())
                    .gap(11.)
                    .center_y()
                    .child(el().w(18.).child(glyph))
                    .child(label(name, body(13., 520.), ink).grow(1.).shrink().wrap())
                    .child(label(tail, figures(13.5, 560.), c.ink2)),
            );
        }
        if let Some(e) = self.steps.iter().find_map(|s| s.result.as_ref().err()) {
            list = list.child(
                col()
                    .w_full()
                    .pt(8.)
                    .gap(12.)
                    .child(
                        label(
                            sumiya_i18n::error(e),
                            body(13., 480.).lh((19. * frame().text).round()),
                            c.ink,
                        )
                        .w_full()
                        .wrap(),
                    )
                    .child(
                        row()
                            .gaps(8., 8.)
                            .flex_wrap()
                            .children(other_ways_out(e, &self.source)),
                    ),
            );
        }
        list
    }
}
/// What an extension can and cannot reach, in one sentence.
pub fn isolation_words(isolation: Isolation) -> Cow<'static, str> {
    t(match isolation {
        Isolation::Container => "isolation-container",
        Isolation::LowIntegrity => "isolation-low",
        Isolation::Job => "isolation-job",
    })
}
/// Names and values, one pair to a line.
pub fn facts_table(facts: Vec<(Cow<'static, str>, String)>) -> El {
    let c = p();
    let narrow = frame().w < 620.;
    col()
        .w_full()
        .children(facts.into_iter().map(|(name, value)| {
            let line = if narrow {
                col().gap(2.)
            } else {
                row().gap(16.).items_start()
            };
            line.w_full()
                .py(7.)
                .border_sides([0., 0., 1., 0.], c.line)
                .child(
                    label(
                        name,
                        body(12.5, 480.).lh((18. * frame().text).round()),
                        c.ink3,
                    )
                    .w(if narrow { 300. } else { 170. })
                    .wrap(),
                )
                .child(
                    label(
                        value,
                        body(13., 520.).lh((18. * frame().text).round()),
                        c.ink,
                    )
                    .grow(1.)
                    .shrink()
                    .wrap_anywhere()
                    .selectable(true),
                )
        }))
}
impl Dialog for Diagnosis {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let content = col()
            .w_full()
            .gap(18.)
            .pr(8.)
            .child(facts_table(self.facts()))
            .child(
                col()
                    .w_full()
                    .gap(6.)
                    .child(
                        label(t("diagnosis-test"), display(17., 620.), p().ink)
                            .role("heading")
                            .level(3),
                    )
                    .child(self.test()),
            );
        let running = self.running.is_some();
        let run = button("confirm", t("diagnosis-run"))
            .primary()
            .glyph(&icons::PULSE)
            .busy(running)
            .disabled(running)
            .on(|ui, _| Self::run(ui));
        let title = self.source.name.clone();
        if frame().mobile {
            return crate::overlay::form("diagnosis", title.into(), content.child(run), None);
        }
        dialog(
            "diagnosis",
            title,
            600.,
            dialog_scroll("diagnosis-list", content),
            vec![
                button("dismiss", t("close")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                run,
            ],
        )
    }
}
impl Drop for Diagnosis {
    fn drop(&mut self) {
        if let Some(running) = &self.running {
            running.cancel();
        }
    }
}
