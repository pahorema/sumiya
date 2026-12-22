//! What the program and the computer are doing, measured once a second while this is on
//! show; the state of the database; the last lines of the logs.
use super::{SettingsScreen, heading, screen};
use crate::{
    Ui,
    kit::{chart, *},
    screens::Ctx,
};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use sumiya_core::NoticeLevel;
use sumiya_diagnostics::metrics::{self, Snapshot, Summary};
use sumiya_exec::{ExecStats, PoolStats};
use sumiya_i18n::{bytes, number, percent, t, t_args};
use sumiya_platform::ProcessMemory;
use sumiya_services::{Health, LogLine, TaskKind};

const BEAT: Duration = Duration::from_secs(1);
/// Two minutes of the past.
const KEPT: usize = 120;
/// Lines of the logs that are read, and how many are drawn at first.
const LINES: usize = 1500;
const DRAWN: usize = 80;

struct Reading {
    memory: ProcessMemory,
    measured: Snapshot,
    work: ExecStats,
}
#[derive(Default)]
pub struct Machine {
    facts: Option<sumiya_platform::Machine>,
    health: Option<Health>,
    /// Whether every page of the database was read, and not only its size.
    checked: bool,
    logs: Option<Vec<LogLine>>,
    /// Only lines at least this serious: 0 errors, 1 warnings, 4 everything.
    least: Option<u8>,
    drawn: usize,
    past: VecDeque<Reading>,
    next: Option<Instant>,
}

impl Machine {
    pub fn load(&mut self, ui: &Ui, ctx: &Ctx) {
        self.drawn = self.drawn.max(DRAWN);
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.machine().await },
            move |ui, result, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok(facts) => s.machine.facts = Some(facts),
                    Err(e) => ui.report(&e),
                });
            },
        );
        self.load_health(ui, ctx);
        self.load_logs(ui, ctx);
    }
    fn load_health(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.database_sizes().await },
            move |ui, result, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok(health) if !s.machine.checked => s.machine.health = Some(health),
                    Ok(_) => {}
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
    fn load_logs(&mut self, ui: &Ui, ctx: &Ctx) {
        let (app, page) = (ui.app.clone(), ctx.page);
        ui.work(
            &ctx.scope,
            async move { app.recent_logs(LINES).await },
            move |ui, result, _| {
                ui.with_page::<SettingsScreen, _>(page, |s, ui| match result {
                    Ok(lines) => s.machine.logs = Some(lines),
                    Err(e) => ui.report(&e),
                });
            },
        );
    }
    pub fn event(&mut self, ui: &Ui, ctx: &Ctx) {
        if self.health.is_some() && ui.app.task(TaskKind::Database).is_none() {
            self.load_health(ui, ctx);
        }
    }
    /// Take a measure when a second went by. True when there is something new to draw.
    pub fn tick(&mut self, ui: &Ui, tx: &mut Tx) -> bool {
        let now = Instant::now();
        if let Some(next) = self.next.filter(|n| *n > now) {
            tx.wake_after(next - now);
            return false;
        }
        self.next = Some(now + BEAT);
        tx.wake_after(BEAT);
        if self.past.len() == KEPT {
            self.past.pop_front();
        }
        self.past.push_back(Reading {
            memory: sumiya_platform::process_memory(),
            measured: metrics::snapshot(),
            work: ui.app.exec().stats(),
        });
        true
    }
}

fn millis(ms: f64) -> String {
    let shown = if ms < 10. {
        (ms * 10.).round() / 10.
    } else {
        ms.round()
    };
    t_args("unit-milliseconds", &[("time", &number(shown))])
}
fn timing<'a>(measured: &'a Snapshot, name: &str) -> Option<&'a Summary> {
    measured
        .timings
        .iter()
        .find(|(n, s)| *n == name && s.count > 0)
        .map(|(_, s)| s)
}
fn counted(measured: &Snapshot, name: &str) -> u64 {
    measured
        .counters
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(0, |(_, n)| *n)
}
fn sized(measured: &Snapshot, name: &str) -> i64 {
    measured
        .gauges
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(0, |(_, n)| *n)
}
/// `cache.ram.hit` gives `metric-cache-ram-hit`.
fn metric_name(name: &str) -> Cow<'static, str> {
    t(&format!("metric-{}", name.replace(['.', '_'], "-")))
}

/// A number that moves, with its last two minutes.
fn gauge(title: Cow<'static, str>, value: String, detail: String, past: &[f64], width: f32) -> El {
    let c = p();
    col()
        .w(width)
        .gap(2.)
        .py(12.)
        .child(label(title, body(12.5, 480.), c.ink3).truncate())
        .child(
            row()
                .w_full()
                .gap(10.)
                .items_end()
                .child(label(value, figures(25., 640.), c.ink).nowrap())
                .child(el().grow(1.))
                .child(chart::spark(past, ((width * 0.42).min(96.), 26.))),
        )
        .child(label(detail, body(12., 450.), c.ink3).w_full().wrap())
}
fn fact(name: Cow<'static, str>, value: String) -> El {
    let c = p();
    row()
        .w_full()
        .py(7.)
        .gaps(2., 16.)
        .flex_wrap()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(label(name, body(13., 480.), c.ink3).w(170.).wrap())
        .child(
            label(value, body(13., 520.), c.ink)
                .selectable(true)
                .grow(1.)
                .shrink()
                .min_w(200.)
                .wrap(),
        )
}
fn hit_rate(measured: &Snapshot, kind: &str) -> Option<f32> {
    let (hit, miss) = (
        counted(measured, &format!("cache.{kind}.hit")),
        counted(measured, &format!("cache.{kind}.miss")),
    );
    (hit + miss > 0).then(|| hit as f32 / (hit + miss) as f32)
}
fn pool(stats: &PoolStats) -> String {
    let waiting: usize = stats.queued.iter().sum();
    t_args(
        "diagnostics-pool",
        &[
            ("running", &stats.running.to_string()),
            ("threads", &stats.threads.to_string()),
            ("waiting", &waiting.to_string()),
        ],
    )
}

pub fn live(s: &SettingsScreen, ui: &Ui, width: f32) -> El {
    let m = &s.machine;
    let block = col().w_full();
    let Some(now) = m.past.back() else {
        return block.child(skeleton());
    };
    let over = |f: &dyn Fn(&Reading) -> f64| -> Vec<f64> { m.past.iter().map(f).collect() };
    let budget = ui.app.budgets();
    let nothing = || t("diagnostics-not-yet").into_owned();
    // ── The four numbers that say how things are ──
    let (_, each) = columns(width, 200., 24.);
    let kept = sized(&now.measured, "cache.ram.bytes").max(0) as u64;
    let textures = sized(&now.measured, "render.texture_bytes").max(0) as u64;
    let mut top = row()
        .key("gauges")
        .w_full()
        .gaps(4., 24.)
        .flex_wrap()
        .pt(4.)
        .child(gauge(
            t("diagnostics-program-memory"),
            bytes(now.memory.private),
            t_args(
                "diagnostics-pages-kept",
                &[("size", &bytes(kept)), ("limit", &bytes(budget.ram))],
            ),
            &over(&|r| r.memory.private as f64),
            each,
        ))
        .child(gauge(
            t("diagnostics-textures"),
            bytes(textures),
            t_args(
                "diagnostics-textures-detail",
                &[
                    (
                        "count",
                        &sized(&now.measured, "render.texture_count").to_string(),
                    ),
                    ("limit", &bytes(budget.textures)),
                ],
            ),
            &over(&|r| sized(&r.measured, "render.texture_bytes") as f64),
            each,
        ));
    for (title, name) in [
        ("diagnostics-frame-time", "render.frame"),
        ("diagnostics-page-turn", "reader.page_turn"),
    ] {
        let found = timing(&now.measured, name);
        top = top.child(gauge(
            t(title),
            found.map_or_else(|| "–".to_owned(), |x| millis(x.p50_ms)),
            found.map_or_else(nothing, |x| {
                t_args("diagnostics-slowest", &[("time", &millis(x.p99_ms))])
            }),
            &over(&|r| timing(&r.measured, name).map_or(0., |x| x.last_ms)),
            each,
        ));
    }
    let mut block = block.child(top).child(
        row()
            .w_full()
            .py(10.)
            .gaps(8., 8.)
            .flex_wrap()
            .child(
                button("report-copy", t("diagnostics-copy"))
                    .glyph(&icons::COPY)
                    .on(|ui, _| {
                        let app = ui.app.clone();
                        ui.act(
                            async move { app.technical_report().await },
                            |ui, text, tx| {
                                tx.copy(text);
                                ui.overlays().toast(NoticeLevel::Success, t("copied"));
                            },
                        );
                    }),
            )
            .child(
                button("report-save", t("diagnostics-export"))
                    .quiet()
                    .glyph(&icons::EXPORT)
                    .on(|_, tx| save_report(tx))
                    .help(t("diagnostics-export-hint")),
            )
            .child(
                button("measures-again", t("diagnostics-again"))
                    .quiet()
                    .glyph(&icons::RESTORE)
                    .on(|ui, _| {
                        metrics::reset();
                        screen(ui, |s, _| {
                            (s.machine.past, s.machine.next) = (VecDeque::new(), None)
                        });
                    }),
            ),
    );
    // ── The computer ──
    block = block.child(heading(t("diagnostics-computer"), None));
    if let Some(x) = &m.facts {
        let cores = t_args(
            "diagnostics-cores",
            &[
                ("cores", &x.cpu.cores.to_string()),
                ("threads", &x.cpu.threads.to_string()),
            ],
        );
        block = block
            .child(fact(
                t("diagnostics-processor"),
                format!("{}, {cores}", x.cpu.name),
            ))
            .child(fact(
                t("diagnostics-memory"),
                t_args(
                    "diagnostics-free",
                    &[
                        ("free", &bytes(x.memory.ram_free)),
                        ("total", &bytes(x.memory.ram_total)),
                    ],
                ),
            ));
        for a in x.adapters.iter().filter(|a| !a.software) {
            let free = t_args(
                "diagnostics-free",
                &[
                    ("free", &bytes(a.budget.saturating_sub(a.used))),
                    ("total", &bytes(a.dedicated)),
                ],
            );
            block = block.child(fact(
                t("diagnostics-graphics"),
                format!("{}, {free}", a.name),
            ));
        }
        for d in &x.displays {
            let mut text = t_args(
                "diagnostics-screen-value",
                &[
                    ("width", &d.width.to_string()),
                    ("height", &d.height.to_string()),
                    ("rate", &d.refresh_hz.to_string()),
                    ("scale", &percent(d.scale)),
                ],
            );
            if d.hdr {
                text = format!("{text}, {}", t("diagnostics-hdr"));
            }
            block = block.child(fact(t("diagnostics-screen"), text));
        }
    }
    let state = ui.app.conditions().connection;
    let mut link = t(if state.online {
        "diagnostics-online"
    } else {
        "diagnostics-disconnected"
    })
    .into_owned();
    if state.metered {
        link = format!("{link}, {}", t("diagnostics-metered"));
    }
    block = block.child(fact(t("diagnostics-network"), link));
    // ── What was found ready, and what waits ──
    block = block.child(heading(t("diagnostics-cache"), None));
    for (kind, name) in [
        ("ram", "diagnostics-hits-memory"),
        ("disk", "diagnostics-hits-disk"),
    ] {
        let text = hit_rate(&now.measured, kind).map_or_else(nothing, |r| {
            t_args("diagnostics-cache-hits", &[("percent", &percent(r))])
        });
        block = block.child(fact(t(name), text));
    }
    let (made, taken) = (
        counted(&now.measured, "prefetch.done"),
        counted(&now.measured, "prefetch.used"),
    );
    let ahead = if made > 0 {
        t_args(
            "diagnostics-ahead-value",
            &[
                ("used", &number(taken as f64)),
                ("done", &number(made as f64)),
            ],
        )
    } else {
        nothing()
    };
    block = block
        .child(fact(t("diagnostics-ahead"), ahead))
        .child(heading(t("diagnostics-queues"), None))
        .child(fact(t("diagnostics-pool-cpu"), pool(&now.work.cpu)))
        .child(fact(t("diagnostics-pool-disk"), pool(&now.work.disk)))
        .child(fact(
            t("diagnostics-extensions"),
            t_args(
                "diagnostics-workers",
                &[("count", &sized(&now.measured, "source.workers").to_string())],
            ),
        ));
    // ── How long things take ──
    block
        .child(heading(t("diagnostics-timings"), None))
        .child(timings(&now.measured, width))
}
fn timings(measured: &Snapshot, width: f32) -> El {
    let c = p();
    let list: Vec<&(&'static str, Summary)> = measured
        .timings
        .iter()
        .filter(|(_, s)| s.count > 0)
        .collect();
    if list.is_empty() {
        return label(t("diagnostics-not-yet"), body(13., 480.), c.ink3).py(12.);
    }
    // The rarest numbers go first when there is little room.
    let shown: &[usize] = if width < 460. {
        &[1, 3]
    } else {
        &[0, 1, 2, 3, 4]
    };
    let heads = [
        "diagnostics-count",
        "diagnostics-median",
        "diagnostics-most",
        "diagnostics-worst",
        "diagnostics-longest",
    ];
    let cell = |text: String, ink: Color, style: TextStyle| {
        row()
            .w(78.)
            .justify_end()
            .child(label(text, style, ink).nowrap())
    };
    let mut head = row()
        .w_full()
        .py(7.)
        .gap(4.)
        .items_end()
        .border_sides([0., 0., 1., 0.], c.line)
        .child(el().grow(1.));
    for &i in shown {
        head = head.child(cell(t(heads[i]).into_owned(), c.ink3, body(11.5, 520.)));
    }
    let mut table = col()
        .key("timings")
        .role("table")
        .label(t("diagnostics-timings"))
        .w_full()
        .child(head);
    for (name, s) in list {
        let values = [
            number(s.count as f64),
            millis(s.p50_ms),
            millis(s.p95_ms),
            millis(s.p99_ms),
            millis(s.max_ms),
        ];
        let spoken = shown
            .iter()
            .map(|i| format!("{} {}", t(heads[*i]), values[*i]))
            .collect::<Vec<_>>()
            .join(", ");
        let title = metric_name(name);
        let mut line = row()
            .key(format!("timing-{name}"))
            .role("row")
            .label(format!("{title}: {spoken}"))
            .w_full()
            .py(6.)
            .gap(4.)
            .center_y()
            .border_sides([0., 0., 1., 0.], c.line)
            .child(
                label(title, body(13., 480.), c.ink2)
                    .grow(1.)
                    .shrink()
                    .truncate(),
            );
        for &i in shown {
            line = line.child(cell(
                values[i].clone(),
                if i == 1 { c.ink } else { c.ink2 },
                figures(13.5, 520.),
            ));
        }
        table = table.child(line);
    }
    table
}
/// Ask where the report goes and write it there.
fn save_report(tx: &mut Tx) {
    let mut options = crate::files::options("diagnostics-export");
    options.file_name = Some("sumiya-report.txt".into());
    tx.save_file(
        options.filter("TXT", &["txt"]),
        |ui: &mut Ui, result, _| match result {
            Ok(Some(path)) => {
                let app = ui.app.clone();
                let work = async move {
                    let text = app.technical_report().await?;
                    app.save_text(path, text).await
                };
                ui.act(work, |ui, (), _| {
                    ui.overlays()
                        .toast(NoticeLevel::Success, t("diagnostics-saved"))
                });
            }
            Ok(None) => {}
            Err(e) => tracing::warn!("save dialog: {e:?}"),
        },
    );
}

// ── The database ─────────────────────────────────────────────────────────────────────
fn check(ui: &mut Ui) {
    let app = ui.app.clone();
    ui.act(
        async move { app.check_database().await },
        |ui, health, _| {
            if health.ok {
                ui.overlays()
                    .toast(NoticeLevel::Success, t("diagnostics-database-ok"));
            }
            screen(ui, |s, _| {
                (s.machine.health, s.machine.checked) = (Some(health), true)
            });
        },
    );
}
fn compact(ui: &mut Ui) {
    let app = ui.app.clone();
    ui.act(
        async move { app.compact_database().await },
        |ui, freed, _| {
            ui.overlays().toast(
                NoticeLevel::Success,
                t_args("cache-cleared", &[("size", &bytes(freed))]),
            );
            screen(ui, |s, ui| {
                let ctx = s.ctx.clone();
                s.machine.checked = false;
                s.machine.load_health(ui, &ctx);
            });
        },
    );
}
pub fn database(s: &SettingsScreen, ui: &Ui) -> El {
    let busy = ui.app.task(TaskKind::Database).is_some();
    let mut block = col()
        .w_full()
        .child(heading(t("diagnostics-database"), None));
    let Some(x) = &s.machine.health else {
        return block.child(skeleton());
    };
    if s.machine.checked && !x.ok {
        block = block.child(el().w_full().pt(12.).child(note(
            "database-bad",
            &icons::WARNING,
            t("diagnostics-database-bad"),
            None,
        )));
        for problem in x.problems.iter().take(8) {
            block = block.child(
                label(problem.clone(), mono(12.), p().danger)
                    .w_full()
                    .wrap_anywhere()
                    .pt(6.),
            );
        }
    }
    let mut tables: Vec<_> = x.tables.iter().filter(|t| t.rows > 0).collect();
    tables.sort_by_key(|t| std::cmp::Reverse(t.rows));
    let rows: Vec<String> = tables
        .iter()
        .take(6)
        .map(|t| format!("{} {}", t.name, number(t.rows as f64)))
        .collect();
    let folder = ui.app.paths().root().to_owned();
    block = block
        .child(fact(
            t("diagnostics-database-size"),
            format!("{} + {}", bytes(x.bytes), bytes(x.wal_bytes)),
        ))
        .child(fact(t("diagnostics-database-free"), bytes(x.free_bytes)))
        .child(fact(t("diagnostics-database-rows"), rows.join(", ")))
        .child(fact(
            "SQLite".into(),
            t_args(
                "diagnostics-database-schema",
                &[("sqlite", x.sqlite), ("schema", &x.schema.to_string())],
            ),
        ));
    block.child(
        row()
            .w_full()
            .py(14.)
            .gaps(8., 8.)
            .flex_wrap()
            .child(
                button("database-check", t("diagnostics-database-check"))
                    .glyph(&icons::PULSE)
                    .busy(busy)
                    .on(|ui, _| check(ui)),
            )
            .child(
                button("database-compact", t("diagnostics-database-compact"))
                    .quiet()
                    .disabled(busy || x.free_bytes == 0)
                    .on(|ui, _| compact(ui)),
            )
            .child(
                button("database-folder", t("open-folder"))
                    .quiet()
                    .glyph(&icons::OPEN)
                    .on(move |ui, tx| {
                        crate::screens::downloads::space::open_folder(ui, tx, &folder);
                    }),
            ),
    )
}

// ── The logs ─────────────────────────────────────────────────────────────────────────
const CUTS: [u8; 3] = [0, 1, 4];
fn wanted(lines: &[LogLine], least: u8) -> impl Iterator<Item = &LogLine> {
    lines.iter().filter(move |l| l.level <= least)
}
pub fn logs(s: &SettingsScreen, width: f32) -> El {
    let c = p();
    let m = &s.machine;
    let least = m.least.unwrap_or(4);
    let names = [t("log-only-errors"), t("log-only-warnings"), t("all")];
    let current = CUTS.iter().position(|l| *l == least);
    let tools = row()
        .w_full()
        .py(12.)
        .gaps(8., 8.)
        .center_y()
        .flex_wrap()
        .child(segmented("log-least", &names, current, 88., |ui, i| {
            screen(ui, |s, _| {
                (s.machine.least, s.machine.drawn) = (Some(CUTS[i]), DRAWN)
            });
        }))
        .child(el().grow(1.))
        .child(tool(
            "logs-refresh",
            &icons::REFRESH,
            t("refresh"),
            |ui, _| {
                screen(ui, |s, ui| {
                    let ctx = s.ctx.clone();
                    s.machine.load_logs(ui, &ctx);
                });
            },
        ))
        .child(tool(
            "logs-copy",
            &icons::COPY,
            t("log-copy"),
            move |ui, tx| {
                let mut text = String::new();
                if let Some(lines) = ui
                    .screen::<SettingsScreen>()
                    .and_then(|s| s.machine.logs.as_ref())
                {
                    // Oldest first, as in the file.
                    let picked: Vec<&str> = wanted(lines, least).map(|l| l.raw.as_str()).collect();
                    text = picked.into_iter().rev().collect::<Vec<_>>().join("\n");
                }
                tx.copy(text);
                ui.overlays().toast(NoticeLevel::Success, t("copied"));
            },
        ))
        .child(tool(
            "logs-folder",
            &icons::OPEN,
            t("diagnostics-open-logs"),
            |ui, tx| {
                let folder = ui.app.paths().logs();
                crate::screens::downloads::space::open_folder(ui, tx, &folder);
            },
        ));
    let block = col().w_full().child(tools);
    let Some(lines) = &m.logs else {
        return block.child(skeleton());
    };
    let total = wanted(lines, least).count();
    if total == 0 {
        return block.child(label(t("log-nothing"), body(13., 480.), c.ink3).py(12.));
    }
    let narrow = width < 560.;
    let mut list = col()
        .key("logs")
        .role("log")
        .label(t("diagnostics-logs"))
        .w_full()
        .border_sides([1., 0., 0., 0.], c.line);
    for (i, l) in wanted(lines, least).take(m.drawn).enumerate() {
        let (mark, ink, name) = match l.level {
            0 => (&icons::WARNING, c.danger, "log-word-error"),
            1 => (&icons::WARNING, c.accent_ink, "log-word-warning"),
            _ => (&icons::INFO, c.ink3, "log-word-info"),
        };
        let at = l.at.map(sumiya_i18n::date_time).unwrap_or_default();
        let head = row()
            .gap(8.)
            .center_y()
            .child(icon(mark, 13.).color(ink).label(t(name)))
            .child(label(at, figures(12.5, 480.), c.ink3).nowrap());
        let ink = if l.level < 2 { c.ink } else { c.ink2 };
        let text = col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(1.)
            .child(
                label(
                    l.text.clone(),
                    mono(12.).lh((17. * frame().text).round()),
                    ink,
                )
                .selectable(true)
                .w_full()
                .wrap_anywhere(),
            )
            .children(
                (!l.part.is_empty()).then(|| label(l.part.clone(), mono(11.), c.ink3).truncate()),
            );
        let line = if narrow {
            col().gap(4.).child(head).child(text)
        } else {
            row().gap(14.).items_start().child(head.w(168.)).child(text)
        };
        list = list.child(
            line.key(format!("log-{i}"))
                .w_full()
                .py(7.)
                .border_sides([0., 0., 1., 0.], c.line),
        );
    }
    let more = (total > m.drawn).then(|| {
        el().pt(12.).child(
            button(
                "logs-more",
                t_args("log-more", &[("count", &(total - m.drawn).to_string())]),
            )
            .quiet()
            .on(|ui, _| {
                screen(ui, |s, _| s.machine.drawn += 4 * DRAWN);
            }),
        )
    });
    block.child(list).children(more)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_measure_has_a_name() {
        for tag in ["it", "en"] {
            let _turn = crate::speak(tag);
            for (name, _) in metrics::snapshot().timings {
                assert!(!metric_name(name).starts_with("metric-"), "{tag}: {name}");
            }
        }
    }
    #[test]
    fn times_are_short() {
        let _turn = crate::speak("it");
        assert_eq!(millis(1.234), "1,2 ms");
        assert_eq!(millis(123.4), "123 ms");
    }
    #[test]
    fn hits_are_counted_only_when_there_were_some() {
        let mut now = metrics::snapshot();
        now.counters = vec![("cache.ram.hit", 0), ("cache.ram.miss", 0)];
        assert_eq!(hit_rate(&now, "ram"), None);
        now.counters = vec![("cache.ram.hit", 3), ("cache.ram.miss", 1)];
        assert_eq!(hit_rate(&now, "ram"), Some(0.75));
    }
    #[test]
    fn lines_are_chosen_by_how_serious_they_are() {
        let line = |level| LogLine {
            at: None,
            level,
            text: String::new(),
            part: String::new(),
            raw: String::new(),
        };
        let lines: Vec<LogLine> = [0, 1, 2, 4, 1].map(line).into();
        assert_eq!(CUTS.map(|l| wanted(&lines, l).count()), [1, 3, 5]);
    }
}
