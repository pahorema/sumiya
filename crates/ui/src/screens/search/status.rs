//! How each source is doing with the search: who answered, who is slow, who failed.
use super::{SLOW, SearchScreen, Side, screen};
use crate::{
    Ui,
    kit::*,
    screens::online::web::{language, ways_out},
};
use sumiya_i18n::{t, t_args};
use sumiya_metadata::{SourceState, SourceStatus};
use sumiya_services::online::progress;

impl SearchScreen {
    fn is_slow(&self, s: &SourceStatus) -> bool {
        s.state == SourceState::Running
            && self
                .since
                .get(&s.source)
                .is_some_and(|t| t.elapsed() >= SLOW)
    }
    pub(super) fn toggle_status(ui: &mut Ui, _: &mut Tx) {
        screen(ui, |s, _| {
            s.side = if s.side == Some(Side::Status) {
                None
            } else {
                Some(Side::Status)
            };
            s.open = None;
        });
    }
    /// One line about all of them, over the results.
    pub(super) fn progress_line(&self) -> Option<El> {
        let c = p();
        if !self.asked || self.statuses.is_empty() {
            return None;
        }
        let (done, total) = progress(&self.statuses);
        let failed = self
            .statuses
            .iter()
            .filter(|s| matches!(s.state, SourceState::Failed(_)))
            .count();
        let slow = self.statuses.iter().filter(|s| self.is_slow(s)).count();
        let stopped = self
            .statuses
            .iter()
            .filter(|s| s.state == SourceState::Stopped)
            .count();
        let mut words = if self.searching || stopped > 0 {
            t_args(
                "search-running",
                &[
                    ("done", &(done - stopped).to_string()),
                    ("total", &total.to_string()),
                ],
            )
        } else {
            t_args("search-finished", &[("count", &total.to_string())])
        };
        if failed > 0 {
            words = format!(
                "{words} · {}",
                t_args("search-failed-count", &[("count", &failed.to_string())])
            );
        }
        if slow > 0 {
            words = format!(
                "{words} · {}",
                t_args("search-slow-count", &[("count", &slow.to_string())])
            );
        }
        let open = self.side == Some(Side::Status);
        let toggle = Self::toggle_status;
        if frame().phone() {
            return Some(
                row()
                    .key("search-progress")
                    .w_full()
                    .gap(6.)
                    .center_y()
                    .child(
                        label(words, body(12.5, 500.), c.ink2)
                            .grow(1.)
                            .shrink()
                            .wrap()
                            .live_region(rune::LiveRegion::Polite),
                    )
                    .children(self.searching.then(|| {
                        tool("search-stop", &icons::CLOSE, t("stop"), |ui, _| {
                            screen(ui, |s, _| s.stop())
                        })
                    }))
                    .child(
                        tool("search-sources", &icons::SOURCES, t("nav-sources"), toggle)
                            .expanded(open),
                    ),
            );
        }
        let mut line = row()
            .key("search-progress")
            .w_full()
            .min_h((36. * frame().text).round())
            .gap(12.)
            .center_y()
            .child(
                label(words, body(12.5, 500.), c.ink2)
                    .shrink()
                    .truncate()
                    .live_region(rune::LiveRegion::Polite),
            );
        if self.searching {
            line = line
                .child(
                    el().grow(1.)
                        .min_w(40.)
                        .max_w(260.)
                        .child(meter((done - stopped) as f32 / total as f32)),
                )
                .child(
                    button("search-stop", t("stop"))
                        .quiet()
                        .on(|ui, _| screen(ui, |s, _| s.stop())),
                );
        }
        Some(
            line.child(el().grow(1.)).child(
                button("search-sources", t("nav-sources"))
                    .quiet()
                    .glyph(&icons::SOURCES)
                    .on(toggle)
                    .expanded(open),
            ),
        )
    }
    /// Every source on a line of its own.
    pub(super) fn status_panel(&self) -> El {
        let mut list: Vec<&SourceStatus> = self.statuses.iter().collect();
        // What needs attention first, then who is still working, then the rest as asked.
        list.sort_by_key(|s| match s.state {
            SourceState::Failed(_) => 0,
            SourceState::Running => 1,
            SourceState::Done { found, .. } if found > 0 => 2,
            SourceState::Done { .. } => 4,
            SourceState::Waiting | SourceState::Stopped => 3,
        });
        col()
            .w_full()
            .px(18.)
            .pb(24.)
            .children(list.into_iter().map(|s| self.status_row(s)))
    }
    fn status_row(&self, s: &SourceStatus) -> El {
        let c = p();
        let id = s.source;
        let info = self.sources.iter().find(|i| i.id == id);
        let slow = self.is_slow(s);
        let (glyph, words, ink) = match &s.state {
            SourceState::Waiting => (
                el().size(15., 15.).child(
                    el().absolute(4.5, 4.5)
                        .size(6., 6.)
                        .radius(3.)
                        .fill(c.line_strong),
                ),
                t("search-waiting").into_owned(),
                c.ink3,
            ),
            SourceState::Running => (
                spinner(15., c.accent_ink),
                t(if slow { "search-slow" } else { "search-asking" }).into_owned(),
                c.ink2,
            ),
            SourceState::Done { found, more, took } => {
                let mut words = t_args("results-count", &[("count", &found.to_string())]);
                if *more {
                    words.push('+');
                }
                (
                    icon(&icons::CHECK, 15.).color(if *found > 0 { c.success } else { c.ink3 }),
                    format!(
                        "{words} · {}",
                        crate::screens::online::health::latency(took.as_millis().min(60_000) as u32)
                    ),
                    c.ink3,
                )
            }
            SourceState::Failed(e) => (
                icon(&icons::WARNING, 15.).color(c.danger),
                sumiya_i18n::error(e),
                c.ink2,
            ),
            SourceState::Stopped => (
                icon(&icons::PAUSE, 15.).color(c.ink3),
                t("search-stopped").into_owned(),
                c.ink3,
            ),
        };
        let mut block = col()
            .key(format!("status-{id}"))
            .w_full()
            .py(9.)
            .gap(8.)
            .border_sides([0., 0., 1., 0.], c.line);
        let mut line = row()
            .w_full()
            .gap(11.)
            .items_start()
            .child(el().pt(2.).child(glyph))
            .child(
                col()
                    .grow(1.)
                    .shrink()
                    .min_w(0.)
                    .gap(2.)
                    .child(
                        row()
                            .w_full()
                            .gap(8.)
                            .center_y()
                            .child(
                                label(s.name.clone(), body(13., 580.), c.ink)
                                    .shrink()
                                    .truncate(),
                            )
                            .child(language(&s.language)),
                    )
                    .child(
                        label(words, body(12., 460.).lh((17. * frame().text).round()), ink)
                            .w_full()
                            .wrap(),
                    ),
            );
        if matches!(s.state, SourceState::Done { found, .. } if found > 0) {
            line = line.child(tool(
                format!("status-{id}-open"),
                &icons::OPEN,
                t_args("search-in-source", &[("source", &s.name)]),
                move |ui, tx| {
                    let query = ui
                        .screen::<Self>()
                        .map(|s| s.query.clone())
                        .unwrap_or_default();
                    crate::screens::source::open(ui, tx, id, &query);
                },
            ));
        }
        if s.state == SourceState::Stopped {
            line = line.child(tool(
                format!("status-{id}-again"),
                &icons::REFRESH,
                t("retry"),
                move |ui, _| screen(ui, |s, ui| s.ask_again(ui, id)),
            ));
        }
        block = block.child(line);
        if let (SourceState::Failed(e), Some(info)) = (&s.state, info) {
            let ways = ways_out(e, info, false, move |ui, _| {
                screen(ui, |s, ui| s.ask_again(ui, id))
            });
            let ways = ways
                .into_iter()
                .enumerate()
                .map(|(i, b)| b.key(format!("status-{id}-way-{i}")).max_w_full());
            block = block.child(
                row()
                    .w_full()
                    .pl(26.)
                    .gaps(6., 6.)
                    .flex_wrap()
                    .children(ways),
            );
        }
        block
    }
}
