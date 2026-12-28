//! What the news and the history have in common: days, and under each day the titles with
//! everything that happened to them.
use crate::{Route, Ui, kit::*};
use rune::{GrowthSpec, Key, KeyEvent};
use std::{collections::HashSet, ops::Range as Span, rc::Rc};
use sumiya_core::{Day, MangaId};
use sumiya_i18n::{t, t_args};

/// Entries asked for at a time.
pub const PAGE: u32 = 120;
pub const MAX: f32 = 1180.;

/// One line of the page. Numbers are places in the list of entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Day(Day, Vec<usize>),
    /// A title and its entries of that day, the latest first.
    Title {
        entries: Vec<usize>,
        open: bool,
    },
    /// An entry on its own line under its title.
    Entry(usize),
}

/// Days in the order they come; inside a day each title once, where its latest entry is.
pub fn arrange(list: &[(Day, MangaId)], open: &HashSet<(Day, MangaId)>) -> Vec<Line> {
    let mut out = Vec::new();
    let mut from = 0;
    while from < list.len() {
        let day = list[from].0;
        let to = from + list[from..].iter().take_while(|e| e.0 == day).count();
        out.push(Line::Day(day, (from..to).collect()));
        let mut titles: Vec<(MangaId, Vec<usize>)> = Vec::new();
        let mut places = std::collections::HashMap::new();
        for (i, (_, id)) in list.iter().enumerate().take(to).skip(from) {
            let at = *places.entry(*id).or_insert_with(|| {
                titles.push((*id, Vec::new()));
                titles.len() - 1
            });
            titles[at].1.push(i);
        }
        for (id, entries) in titles {
            let open = entries.len() > 1 && open.contains(&(day, id));
            let inside: Vec<usize> = if open { entries.clone() } else { Vec::new() };
            out.push(Line::Title { entries, open });
            out.extend(inside.into_iter().map(Line::Entry));
        }
        from = to;
    }
    out
}

/// `Oggi`, `ieri`, `lunedì 21 dicembre`, and the year when it is another one.
pub fn day_name(day: Day, today: Day) -> String {
    match today.0 - day.0 {
        0 => t("history-today").into_owned(),
        1 => t("history-yesterday").into_owned(),
        _ if day.civil().0 == today.civil().0 => capital(&sumiya_i18n::weekday_date(day)),
        _ => sumiya_i18n::day(day),
    }
}
/// Names of days and months are written small in some languages, but not at the start.
pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// `21 – 27 dicembre 2026`, with as much of the first day as it takes.
pub fn days(from: Day, to: Day) -> String {
    let ((y, m, first), (y2, m2, last)) = (from.civil(), to.civil());
    if from == to {
        return sumiya_i18n::day(from);
    }
    if y != y2 {
        return span(&sumiya_i18n::day(from), &sumiya_i18n::day(to));
    }
    let month = |m: u32| sumiya_i18n::month_name(m);
    let first = if m == m2 {
        first.to_string()
    } else {
        t_args(
            "format-day-month",
            &[("day", &first.to_string()), ("month", &month(m))],
        )
    };
    let last = t_args(
        "format-day-month",
        &[("day", &last.to_string()), ("month", &month(m2))],
    );
    format!("{} {y}", span(&first, &last))
}

pub fn title_height() -> f32 {
    (dense(78., 68., 54.) * frame().text)
        .round()
        .max(touch(0., 68.))
}
pub fn entry_height() -> f32 {
    (dense(44., 38., 32.) * frame().text)
        .round()
        .max(touch(0., 48.))
}
pub fn day_height() -> f32 {
    let height = (dense(52., 46., 38.) * frame().text)
        .round()
        .max(touch(0., 56.));
    if frame().phone() {
        height.max((35. * frame().text).ceil() + 12.)
    } else {
        height
    }
}

/// The heading over a day. It stays in view while its titles pass under it.
pub fn day_line(
    day: Day,
    today: Day,
    tail: impl Into<Cow<'static, str>>,
    action: Option<El>,
) -> El {
    let c = p();
    let name = day_name(day, today);
    let mut style = display(17., 620.);
    let phone = frame().phone();
    if phone {
        // Keep the day and count on two lines, even for the longest weekdays.
        let width = room() - gutter(MAX) * 2. - if action.is_some() { 60. } else { 0. };
        let natural = rune::text::measure(&name, &[], style, None).0;
        if natural > width {
            style = display((17. * (width - 1.) / natural).floor(), 620.);
        }
    }
    let heading = label(name, style, c.ink).role("heading").level(2).nowrap();
    let count = label(tail, body(12.5, 450.), c.ink3);
    let line = row()
        .w_full()
        .h(day_height())
        .pb(8.)
        .gap(12.)
        .items_end()
        .fill(c.bg)
        .border_sides([0., 0., 1., 0.], c.line_strong)
        .hover_group();
    let line = if phone {
        line.child(col().grow(1.).shrink().gap(2.).child(heading).child(count))
    } else {
        line.child(heading)
            .child(count.truncate().shrink())
            .child(el().grow(1.))
    };
    line.children(action.map(|a| {
        row()
            .h(touch(20., 48.))
            .center_y()
            .group_opacity(if frame().hover { 0. } else { 1. }, 1.)
            .child(a)
    }))
}

/// What a line about a title shows.
pub struct TitleLine<'a> {
    pub key: String,
    pub id: MangaId,
    pub revision: i64,
    pub title: &'a str,
    pub detail: String,
    pub spoken: String,
    /// Something the reader has not looked at yet.
    pub fresh: bool,
    pub dim: bool,
    pub chosen: bool,
}
/// Cover, title and what happened. The caller adds the rest at the end of the line.
pub fn title_line(ui: &Ui, line: TitleLine<'_>) -> El {
    let c = p();
    let tall = (title_height() - 12.).min(touch(f32::INFINITY, 72.));
    let wide = (tall * 0.7).round().max(touch(0., 48.));
    let id = line.id;
    let mut face = row()
        .key(line.key)
        .role("button")
        .label(line.spoken)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(title_height())
        .pl(touch(10., 6.))
        .pr(touch(6., 0.))
        .gap(touch(14., 8.))
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .fill(if line.chosen {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .hover(c.hover)
        .press(c.press)
        .hover_group();
    if line.fresh {
        face = face.child(
            el().absolute(0., (title_height() - 24.) / 2.)
                .size(3., 24.)
                .fill(c.accent)
                .a11y_hidden(),
        );
    }
    let art = cover(
        ui.covers.get(id, line.revision, wide),
        line.title,
        wide,
        tall,
    );
    face.child(
        el().key("cover")
            .role("link")
            .label(format!("{}: {}", t("title-open"), line.title))
            .press_scale(0.96)
            .help(t("title-open"))
            .size(wide, tall)
            .radius(3.)
            .cursor(Cursor::Pointer)
            .opacity(if line.dim { 0.6 } else { 1. })
            .child(art)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| open(ui, tx, Route::Manga(id))),
    )
    .child(
        col()
            .grow(1.)
            .shrink()
            .min_w(0.)
            .gap(4.)
            .child(
                label(
                    line.title.to_owned(),
                    body(14., 600.),
                    if line.dim { c.ink2 } else { c.ink },
                )
                .truncate()
                .help_when_truncated(line.title.to_owned()),
            )
            .child(label(line.detail, body(12.5, 450.), c.ink3).truncate()),
    )
}
/// A chapter under its title.
pub fn entry_line(
    key: String,
    name: String,
    spoken: String,
    fresh: bool,
    dim: bool,
    chosen: bool,
) -> El {
    let c = p();
    let inset = touch(24., 14.) + ((title_height() - 12.) * 0.7).round();
    let mut face = row()
        .key(key)
        .role("button")
        .label(spoken)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(entry_height())
        .pl(inset)
        .pr(touch(6., 0.))
        .gap(touch(14., 8.))
        .center_y()
        .border_sides([0., 0., 1., 0.], c.line)
        .fill(if chosen {
            c.accent_soft
        } else {
            Color::TRANSPARENT
        })
        .hover(c.hover)
        .press(c.press)
        .hover_group();
    if fresh {
        face = face.child(
            el().absolute(inset - 13., (entry_height() - 6.) / 2.)
                .size(6., 6.)
                .radius(3.)
                .fill(c.accent)
                .a11y_hidden(),
        );
    }
    face.child(
        label(
            name.clone(),
            body(13., 520.),
            if dim { c.ink3 } else { c.ink },
        )
        .grow(1.)
        .shrink()
        .truncate()
        .help_when_truncated(name),
    )
}
/// Opens and closes the entries of a title.
pub fn fold(key: String, open: bool, press: impl Fn(&mut Ui, &mut Tx) + 'static) -> El {
    tool(
        key,
        &icons::DOWN,
        t(if open { "less" } else { "feed-show-chapters" }),
        press,
    )
    .expanded(open)
    .rotate(if open { std::f32::consts::PI } else { 0. })
    .motion(rune::tok::motion::SNAP)
}
/// A place at the end of a line, always as wide, so that lines form columns.
pub fn cell(width: f32, content: El) -> El {
    row()
        .w((width * frame().text).round())
        .justify_end()
        .center_y()
        .child(content)
}
pub fn quiet(text: impl Into<Cow<'static, str>>) -> El {
    label(text, figures(13.5, 480.), p().ink3).nowrap()
}

/// Open here, or in a tab behind with Ctrl.
pub fn open(ui: &mut Ui, tx: &Tx, route: Route) {
    if tx.mods().cmd {
        ui.open_tab(route, false);
    } else {
        ui.go(route);
    }
}

/// The lines in a virtual list, day headings sticking to the top.
pub fn list(
    lines: &Rc<Vec<Line>>,
    version: u64,
    key: impl Fn(&Ui, &Line, usize) -> String + 'static,
    build: impl Fn(&Ui, &Line, usize) -> El + 'static,
    seen: impl Fn(&mut Ui, Span<usize>) -> bool + 'static,
) -> El {
    let heads: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| matches!(l, Line::Day(..)))
        .map(|(i, _)| i)
        .collect();
    let (keys, rows, heights) = (lines.clone(), lines.clone(), lines.clone());
    let sizes = (day_height(), title_height(), entry_height());
    let pins = Pins::new(!heads.is_empty());
    pins.group(col())
        .key("feed")
        .role("list")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            lines.len(),
            sizes.1,
            // The key given here takes the place of the one the line has.
            move |ui: &Ui, i| {
                Cow::Owned(
                    keys.get(i)
                        .map_or_else(|| format!("line-{i}"), |l| key(ui, l, i)),
                )
            },
            move |ui: &Ui, i| {
                rows.get(i).map_or_else(el, |l| {
                    let row = build(ui, l, i);
                    if matches!(l, Line::Day(..)) {
                        pins.pin(row, 0.)
                    } else {
                        pins.row(row)
                    }
                })
            },
        )
        .virtual_rows_version(version)
        .virtual_row_heights(move |_: &Ui, i| match heights.get(i) {
            Some(Line::Day(..)) => sizes.0,
            Some(Line::Entry(_)) => sizes.2,
            _ => sizes.1,
        })
        .virtual_row_heights_version((
            version,
            sizes.0.to_bits(),
            sizes.1.to_bits(),
            sizes.2.to_bits(),
        ))
        .virtual_sticky_headers(heads)
        .on_visible_rows(move |ui: &mut Ui, r: Span<usize>| seen(ui, r))
}

/// Up and down between the lines that can be pressed. `keys` are theirs, nothing for a
/// heading.
pub fn step(keys: &[Option<String>], e: &KeyEvent, tx: &mut Tx) -> bool {
    let here = tx.focused().and_then(|f| {
        f.rsplit('/')
            .find_map(|part| keys.iter().position(|k| k.as_deref() == Some(part)))
    });
    let next = |from: isize, by: isize| {
        let mut i = from;
        while (0..keys.len() as isize).contains(&i) {
            if keys[i as usize].is_some() {
                return Some(i as usize);
            }
            i += by;
        }
        None
    };
    let last = keys.len() as isize - 1;
    let to = match (&e.key, here) {
        (Key::Down, Some(i)) => next(i as isize + 1, 1),
        (Key::Up, Some(i)) => next(i as isize - 1, -1),
        (Key::Down, None) | (Key::Home, _) => next(0, 1),
        (Key::PageDown, Some(i)) => next((i as isize + 10).min(last), 1).or_else(|| next(last, -1)),
        (Key::PageUp, Some(i)) => next((i as isize - 10).max(0), -1).or_else(|| next(0, 1)),
        (Key::End, _) => next(last, -1),
        _ => return false,
    };
    if let Some(key) = to.and_then(|i| keys[i].clone()) {
        tx.scroll_into_view(key.clone());
        tx.focus_when_shown(key, true);
    }
    true
}
/// The line that has the keyboard.
pub fn focused(keys: &[Option<String>], tx: &Tx) -> Option<usize> {
    tx.focused()?
        .rsplit('/')
        .find_map(|part| keys.iter().position(|k| k.as_deref() == Some(part)))
}

/// `Cap. 5 – Cap. 8` for several, the name for one.
pub fn span(first: &str, last: &str) -> String {
    if first == last {
        first.to_owned()
    } else {
        t_args("feed-span", &[("first", first), ("last", last)])
    }
}

/// The last line while the next entries are on their way.
pub fn more(loading: bool) -> El {
    let c = p();
    let line = row().key("feed-more").w_full().h(56.).center();
    if loading {
        line.child(spinner(18., c.ink3))
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn a_pinned_day_follows_the_heading_keeps_its_menu_and_leaves_the_focused_row_visible() {
        use rune::{
            Runtime,
            TouchPhase::{Ended, Moved, Started},
        };
        crate::test_window(Route::Settings(None), |w| {
            let ui = Ui::new(w.state.app.clone(), Route::Settings(None), true);
            let mut w = Runtime::new(
                ui,
                |ui, cx| {
                    phone_frame(ui, cx);
                    let entries: Vec<_> = (0..20)
                        .map(|n| (Day(if n < 8 { 2 } else { 1 }), MangaId(n + 1)))
                        .collect();
                    let lines = Rc::new(arrange(&entries, &HashSet::new()));
                    let list = list(
                        &lines,
                        1,
                        |_, _, i| format!("line-{i}"),
                        |_, line, i| match line {
                            Line::Day(day, _) => day_line(
                                *day,
                                Day(2),
                                "",
                                Some(tool(
                                    format!("menu-{i}"),
                                    &icons::MORE,
                                    t("more"),
                                    |ui, _| ui.window_mut().dropping = true,
                                )),
                            ),
                            _ => el().w_full().h(title_height()).focusable(true),
                        },
                        |_, _| false,
                    );
                    Sheet::new(
                        t("nav-history"),
                        page_scroll("days", &Place::default(), list, day_height()),
                    )
                    .bar([el().size(180., 48.)])
                    .build()
                },
                (915., 412.),
                rune::Env::new(true, 1.),
            );
            w.set_system_text_scale(1.6);
            w.frame(0.);
            w.frame(1. / 60.);
            let rect = |w: &Runtime<Ui>, key: &str| {
                w.elements()
                    .into_iter()
                    .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .rect
            };
            let height = rect(&w, "header")[3];
            let line = rect(&w, "line-1")[3];
            let viewport = rect(&w, "days");
            w.update(move |_, tx| tx.scroll_to_instant("days", 0., 4. * line));
            w.frame(1. / 60.);
            let start = rect(&w, "line-4")[1];
            for (phase, y, t) in [
                (Started, 300., 0.),
                (Moved, 196., 0.1),
                (Moved, 238., 0.2),
                (Moved, 300., 0.3),
                (Ended, 300., 0.6),
            ] {
                w.touch(1, phase, 190., y, t);
                w.frame(1. / 60.);
                let toolbar = rect(&w, "toolbar");
                let heading = rect(&w, "header")[1];
                assert_eq!(rect(&w, "days"), viewport);
                assert_eq!(rect(&w, "line-0")[1], toolbar[1] + toolbar[3]);
                assert!((rect(&w, "line-4")[1] - (start + y - 300.)).abs() < 0.1);
                if y == 196. {
                    assert_eq!(heading, -height);
                }
                if y == 238. {
                    assert!(heading > -height && heading < 0.);
                }
                if y == 300. {
                    assert_eq!(heading, 0.);
                }
            }
            w.update(|_, tx| {
                tx.scroll_into_view("line-4");
                tx.focus_when_shown("line-4", true);
            });
            for _ in 0..4 {
                w.frame(1. / 60.);
            }
            let day = rect(&w, "line-0");
            assert!(
                w.elements()
                    .iter()
                    .any(|e| e.focused && e.key.as_deref() == Some("line-4"))
            );
            assert!(rect(&w, "line-4")[1] >= day[1] + day[3] - 0.1);
            let (x, y) = w.find("menu-0").unwrap();
            w.touch(2, Started, x, y, 1.);
            w.touch(2, Ended, x, y, 1.05);
            w.frame(1. / 60.);
            assert!(w.state.window().dropping);
            // The next day pushes its predecessor up, without a gap or overlap.
            w.update(move |_, tx| {
                tx.blur();
                tx.scroll_to_instant("days", 0., 8. * line + day[3] * 0.5);
            });
            w.frame(1. / 60.);
            let first = rect(&w, "line-0");
            let second = rect(&w, "line-9");
            assert!(first[1] < day[1] && second[1] > day[1]);
            assert!((first[1] + first[3] - second[1]).abs() < 0.1);
        });
    }

    #[test]
    fn titles_stand_once_a_day() {
        let (a, b) = (MangaId(1), MangaId(2));
        let list = [(Day(5), a), (Day(5), b), (Day(5), a), (Day(4), a)];
        let shut = arrange(&list, &HashSet::new());
        assert_eq!(
            shut,
            [
                Line::Day(Day(5), vec![0, 1, 2]),
                Line::Title {
                    entries: vec![0, 2],
                    open: false
                },
                Line::Title {
                    entries: vec![1],
                    open: false
                },
                Line::Day(Day(4), vec![3]),
                Line::Title {
                    entries: vec![3],
                    open: false
                },
            ]
        );
        // One entry has nothing to open.
        let open = arrange(&list, &HashSet::from([(Day(5), a), (Day(4), a)]));
        assert_eq!(open.len(), 7);
        assert_eq!(open[2..4], [Line::Entry(0), Line::Entry(2)]);
        assert_eq!(
            open[1],
            Line::Title {
                entries: vec![0, 2],
                open: true
            }
        );
    }
    #[test]
    fn days_have_names() {
        let _turn = crate::speak("it");
        let today = Day::from_civil(2026, 12, 21);
        assert_eq!(day_name(today, today), "Oggi");
        assert_eq!(day_name(today.plus(-1), today), "Ieri");
        assert_eq!(day_name(today.plus(-3), today), "Venerdì 18 dicembre");
        assert_eq!(day_name(today.plus(-400), today), "16 novembre 2025");
    }
    proptest! {
        #[test]
        fn every_entry_is_somewhere_once(mut list in prop::collection::vec((0i32..6, 0i64..5), 0..60)) {
            list.sort_by_key(|e| -e.0);
            let list: Vec<_> = list.into_iter().map(|(d, m)| (Day(d), MangaId(m))).collect();
            let lines = arrange(&list, &HashSet::new());
            let mut seen: Vec<usize> =
                lines.iter().flat_map(|l| if let Line::Title { entries, .. } = l { entries.clone() } else { vec![] }).collect();
            seen.sort_unstable();
            prop_assert_eq!(seen, (0..list.len()).collect::<Vec<_>>());
            prop_assert!(lines.iter().filter(|l| matches!(l, Line::Day(..))).count() <= 6);
        }
    }
}
