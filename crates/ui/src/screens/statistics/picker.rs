//! Two days on a calendar: where the statistics begin and where they end.
use super::{StatisticsScreen, period::Period, screen};
use crate::{
    Ui,
    kit::*,
    overlay::{Dialog, dialog},
    screens::feed,
};
use sumiya_core::Day;
use sumiya_i18n::{t, t_args, weekday_short};

struct Picker {
    /// The month on show.
    month: Day,
    today: Day,
    from: Day,
    to: Day,
    /// The next day pressed ends the stretch.
    ending: bool,
}
pub fn open(ui: &mut Ui) {
    let Some(s) = ui.screen::<StatisticsScreen>() else {
        return;
    };
    let today = s.today;
    let (from, to) = match s.data.as_ref() {
        Some(data) => s.span(data),
        None => (s.period.from, s.period.to),
    };
    let to = to.min(today).max(from);
    let (y, m, _) = to.civil();
    ui.overlays().show(Picker {
        month: Day::from_civil(y, m, 1),
        today,
        from,
        to,
        ending: false,
    });
}
fn with(ui: &mut Ui, set: impl FnOnce(&mut Picker)) {
    if let Some(d) = ui.overlays().dialog_mut::<Picker>() {
        set(d);
    }
}
impl Picker {
    fn press(&mut self, day: Day) {
        if self.ending {
            (self.from, self.to) = (self.from.min(day), self.from.max(day));
        } else {
            (self.from, self.to) = (day, day);
        }
        self.ending = !self.ending;
    }
    fn turn(&mut self, by: i32) {
        let (y, m, _) = self.month.civil();
        let n = y * 12 + m as i32 - 1 + by;
        self.month = Day::from_civil(n.div_euclid(12), n.rem_euclid(12) as u32 + 1, 1);
    }
}
impl Dialog for Picker {
    fn view(&self, _: &Ui, _: &mut Cx<Ui>) -> El {
        let c = p();
        let side = if frame().mobile {
            ((frame().w - 16.) / 7.).floor().min(48.)
        } else {
            (40. * frame().text).round().min(48.)
        };
        let monday = self.month.plus(-(self.month.weekday() as i32));
        let month = self.month.civil().1;
        let head = row()
            .w(side * 7.)
            .center_y()
            .child(
                label(
                    feed::capital(&sumiya_i18n::month_year(self.month)),
                    display(17., 600.),
                    c.ink,
                )
                .shrink()
                .wrap(),
            )
            .child(el().grow(1.))
            .child(tool(
                "picker-year-back",
                &icons::BACK,
                t("picker-year-before"),
                |ui, _| with(ui, |d| d.turn(-12)),
            ))
            .child(tool("picker-back", &icons::PREV, t("previous"), |ui, _| {
                with(ui, |d| d.turn(-1))
            }))
            .child(tool("picker-ahead", &icons::NEXT, t("next"), |ui, _| {
                with(ui, |d| d.turn(1))
            }));
        let mut names = row().a11y_hidden();
        for n in 0..7 {
            names = names.child(row().size(side, 24.).center().child(label(
                weekday_short(n),
                figures(12.5, 480.),
                c.ink3,
            )));
        }
        let mut grid = col().key("picker-days").directional_focus();
        for week in 0..6 {
            let mut line = row();
            for n in 0..7 {
                let day = monday.plus(week * 7 + n);
                let inside = day.civil().1 == month;
                let later = day > self.today;
                let end = day == self.from || day == self.to;
                let between = self.from <= day && day <= self.to;
                let ink = if end {
                    c.on_accent
                } else if inside {
                    c.ink
                } else {
                    c.ink3
                };
                let mut face = row()
                    .key(format!("pick-{}", day.0))
                    .role("button")
                    .label(sumiya_i18n::day(day))
                    .checked(between)
                    .focusable(!later)
                    .disabled(later)
                    .size(side, touch(side - 4., 48.))
                    .press(c.press)
                    .center()
                    .fill(if end {
                        c.accent
                    } else if between {
                        c.accent_soft
                    } else {
                        Color::TRANSPARENT
                    })
                    .radius(if end { 3. } else { 0. })
                    .child(label(
                        day.civil().2.to_string(),
                        figures(15., if end { 680. } else { 500. }),
                        ink,
                    ));
                face = if later {
                    face.opacity(0.35)
                } else {
                    face.hover(c.hover)
                        .cursor(Cursor::Pointer)
                        .on_press(move |ui: &mut Ui| with(ui, |d| d.press(day)))
                };
                line = line.child(face);
            }
            grid = grid.child(line);
        }
        let quick = |key: &'static str, days: i32| {
            chip(
                key,
                t_args("statistics-last-days", &[("count", &days.to_string())]),
                false,
                move |ui, _| {
                    with(ui, |d| {
                        (d.from, d.to, d.ending) = (d.today.plus(1 - days), d.today, false);
                        let (y, m, _) = d.today.civil();
                        d.month = Day::from_civil(y, m, 1);
                    });
                },
            )
        };
        let content = col()
            .w_full()
            .gap(12.)
            .items_center()
            .child(
                row()
                    .w_full()
                    .gaps(6., 6.)
                    .flex_wrap()
                    .child(quick("last-7", 7))
                    .child(quick("last-30", 30))
                    .child(quick("last-90", 90))
                    .child(quick("last-365", 365)),
            )
            .child(head)
            .child(col().child(names).child(grid))
            .child(
                label(
                    if self.ending {
                        t("picker-end").into_owned()
                    } else {
                        feed::days(self.from, self.to)
                    },
                    body(13., 540.),
                    c.ink2,
                )
                .shrink()
                .wrap()
                .live_region(rune::LiveRegion::Polite),
            );
        let apply = button("period-show", t("apply")).primary().on(|ui, _| {
            let Some((from, to)) = ui.overlays().dialog_mut::<Self>().map(|d| (d.from, d.to))
            else {
                return;
            };
            ui.overlays().close_dialog();
            screen(ui, |s, ui| s.set(ui, Period::custom(from, to)));
        });
        let title = t("statistics-custom-title");
        if frame().mobile {
            return crate::overlay::form("period", title, content, Some(apply));
        }
        dialog(
            "period",
            title,
            side * 7. + 60.,
            content,
            vec![
                button("dismiss", t("cancel")).quiet().on(|ui, _| {
                    ui.dismiss();
                }),
                apply,
            ],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_presses_in_any_order_make_a_stretch() {
        let day = Day::from_civil(2026, 1, 15);
        let mut d = Picker {
            month: Day::from_civil(2026, 1, 1),
            today: day,
            from: day,
            to: day,
            ending: false,
        };
        d.press(day.plus(-2));
        assert!(d.ending);
        d.press(day.plus(-9));
        assert_eq!(
            (d.from, d.to, d.ending),
            (day.plus(-9), day.plus(-2), false)
        );
        d.press(day);
        assert_eq!((d.from, d.to), (day, day));
        d.turn(-1);
        assert_eq!(d.month, Day::from_civil(2025, 12, 1));
        d.turn(12);
        assert_eq!(d.month, Day::from_civil(2026, 12, 1));
    }
}
