//! Goals: so many pages, minutes or chapters in a day, a week or a year.
use super::{StatisticsScreen, screen};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
};
use rune::TextEdit;
use sumiya_i18n::{number, t, t_args};
use sumiya_library::{Goal, GoalPeriod, GoalProgress, GoalUnit};

const UNITS: [GoalUnit; 3] = [GoalUnit::Pages, GoalUnit::Minutes, GoalUnit::Chapters];
const PERIODS: [GoalPeriod; 3] = [GoalPeriod::Day, GoalPeriod::Week, GoalPeriod::Year];

fn unit(u: GoalUnit) -> &'static str {
    match u {
        GoalUnit::Pages => "pages",
        GoalUnit::Minutes => "goal-minutes",
        GoalUnit::Chapters => "chapters",
    }
}
fn period(p: GoalPeriod) -> &'static str {
    match p {
        GoalPeriod::Day => "goal-day",
        GoalPeriod::Week => "goal-week",
        GoalPeriod::Year => "goal-year",
    }
}
/// `20 pagine al giorno`
fn name(goal: &Goal) -> String {
    let amount = match goal.unit {
        GoalUnit::Pages => t_args("pages-count", &[("count", &goal.target.to_string())]),
        GoalUnit::Minutes => t_args("minutes-count", &[("count", &goal.target.to_string())]),
        GoalUnit::Chapters => t_args("chapters-count", &[("count", &goal.target.to_string())]),
    };
    t_args(period(goal.period), &[("amount", &amount)])
}

/// Save the goals with one of them replaced, added or taken away.
fn save(ui: &mut Ui, old: Option<Goal>, new: Option<Goal>) {
    let mut list: Vec<Goal> = ui
        .screen::<StatisticsScreen>()
        .and_then(|s| s.data.as_ref())
        .map(|d| d.goals.iter().map(|g| g.goal).collect())
        .unwrap_or_default();
    list.retain(|g| Some((g.unit, g.period)) != old.map(|o| (o.unit, o.period)));
    list.extend(new);
    let app = ui.app.clone();
    ui.act(
        async move { app.query(move |library| library.set_goals(&list)).await },
        |ui, (), _| {
            screen(ui, |s, _| s.stale = true);
        },
    );
}

pub(super) fn block(goals: &[GoalProgress], width: f32) -> El {
    let c = p();
    let mut list = col().w_full().gap(4.);
    for (i, g) in goals.iter().enumerate() {
        let goal = g.goal;
        let done = g.fraction >= 1.;
        let title = name(&goal);
        let state = if done {
            t("goal-reached").into_owned()
        } else {
            t_args(
                "of-total",
                &[
                    ("done", &number(g.done.into())),
                    ("total", &number(goal.target.into())),
                ],
            )
        };
        let key = format!("goal-{i}");
        list = list.child(
            col()
                .key(key.clone())
                .role("button")
                .label(format!("{title}, {state}"))
                .help(t("goal-edit"))
                .min_h(touch(0., 48.))
                .press(c.press)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .py(9.)
                .gap(8.)
                .hover_group()
                .child(
                    row()
                        .w_full()
                        .gap(9.)
                        .center_y()
                        .children(done.then(|| icon(&icons::CHECK, 16.).color(c.accent_ink)))
                        .child(label(title, body(13.5, 580.), c.ink).wrap().shrink())
                        .child(el().grow(1.))
                        .child(
                            label(
                                state,
                                figures(14.5, 540.),
                                if done { c.accent_ink } else { c.ink2 },
                            )
                            .nowrap(),
                        ),
                )
                .child(meter_with(g.fraction, 5., c.accent))
                .on_press(move |ui: &mut Ui, tx: &mut Tx| Edit::open(ui, tx, Some(goal))),
        );
    }
    if goals.is_empty() {
        list = list.child(
            label(
                t("goal-none"),
                body(13., 450.).lh((19. * frame().text).round()),
                c.ink3,
            )
            .w_full()
            .wrap()
            .pb(8.),
        );
    }
    let room = goals.len() < UNITS.len() * PERIODS.len();
    let add = room.then(|| {
        button("goal-add", t("goal-add"))
            .quiet()
            .glyph(&icons::PLUS)
            .on(|ui, tx| Edit::open(ui, tx, None))
    });
    super::block("statistics-goals", None, add, width, list)
}
struct Edit {
    old: Option<Goal>,
    unit: usize,
    period: usize,
    target: TextEdit,
}
impl Edit {
    fn open(ui: &mut Ui, tx: &mut Tx, old: Option<Goal>) {
        let place = |goal: &Goal| {
            (
                UNITS.iter().position(|u| *u == goal.unit).unwrap_or(0),
                PERIODS.iter().position(|p| *p == goal.period).unwrap_or(0),
            )
        };
        let (unit, period) = old.as_ref().map_or((0, 0), place);
        let target = old.map_or(20, |g| g.target).to_string();
        ui.overlays().show(Self {
            old,
            unit,
            period,
            target: TextEdit::new(&target),
        });
        tx.focus_when_shown("goal-target", false);
    }
    fn goal(&self) -> Option<Goal> {
        let digits: String = self
            .target
            .text
            .chars()
            .filter(|c| !c.is_whitespace() && !matches!(c, '.' | ','))
            .collect();
        let target = digits
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=1_000_000).contains(n))?;
        Some(Goal {
            unit: UNITS[self.unit],
            period: PERIODS[self.period],
            target,
        })
    }
}
fn submit(ui: &mut Ui) {
    let Some(d) = ui.overlays().dialog_mut::<Edit>() else {
        return;
    };
    let (Some(goal), old) = (d.goal(), d.old) else {
        return;
    };
    ui.overlays().close_dialog();
    save(ui, old, Some(goal));
}
impl Dialog for Edit {
    fn view(&self, ui: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let units: Vec<_> = UNITS.iter().map(|u| t(unit(*u))).collect();
        let names = [
            t("goal-every-day"),
            t("goal-every-week"),
            t("goal-every-year"),
        ];
        let with = |set: fn(&mut Self, usize)| {
            move |ui: &mut Ui, i: usize| {
                if let Some(d) = ui.overlays().dialog_mut::<Self>() {
                    set(d, i);
                }
            }
        };
        let taken = self.goal().is_some_and(|new| {
            let same = |g: &Goal| (g.unit, g.period) == (new.unit, new.period);
            !self.old.as_ref().is_some_and(same)
                && ui
                    .screen::<StatisticsScreen>()
                    .and_then(|s| s.data.as_ref())
                    .is_some_and(|d| d.goals.iter().any(|g| same(&g.goal)))
        });
        let mut content = col()
            .w_full()
            .gap(14.)
            .child(
                row().w_full().child(field(
                    Field {
                        key: "goal-target",
                        glyph: None,
                        hint: t("goal-amount"),
                        edit: &self.target,
                    }
                    .keyboard(rune::InputMode::Numeric, rune::EnterKeyHint::Done),
                    |ui: &mut Ui| ui.overlays().dialog_mut::<Self>().map(|d| &mut d.target),
                    |_, _| {},
                    |ui, _| submit(ui),
                )),
            )
            .child(segmented(
                "goal-unit",
                &units,
                Some(self.unit),
                dialog_segment(120., units.len()),
                with(|d, i| d.unit = i),
            ))
            .child(segmented(
                "goal-period",
                &names,
                Some(self.period),
                dialog_segment(120., names.len()),
                with(|d, i| d.period = i),
            ));
        if self.goal().is_none() {
            content = content.child(
                label(t("goal-needs-number"), body(12.5, 480.), c.danger)
                    .w_full()
                    .wrap(),
            );
        } else if taken {
            content = content.child(
                label(t("goal-replaces"), body(12.5, 450.), c.ink3)
                    .w_full()
                    .wrap(),
            );
        }
        let mut actions = Vec::new();
        if let Some(old) = self.old {
            actions.push(
                button("goal-remove", t("remove"))
                    .danger()
                    .on(move |ui, _| {
                        ui.overlays().close_dialog();
                        save(ui, Some(old), None);
                    }),
            );
        }
        let title = t(if self.old.is_some() {
            "goal-edit"
        } else {
            "goal-add"
        });
        let save = button("goal-save", t("save"))
            .primary()
            .disabled(self.goal().is_none())
            .on(|ui, _| submit(ui));
        if frame().mobile {
            return crate::overlay::form("goal", title, content.children(actions), Some(save));
        }
        actions.push(button("dismiss", t("cancel")).quiet().on(|ui, _| {
            ui.dismiss();
        }));
        actions.push(save);
        dialog("goal", title, 420., content, actions)
    }
}
