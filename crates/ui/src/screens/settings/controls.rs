//! Controls bound to one value of the settings. A change applies at once.
use crate::{
    Ui,
    kit::{Range, *},
};
use sumiya_core::Settings;
use sumiya_i18n::{Named, t};

/// The name of a setting's control, from the name of the setting.
pub(super) fn key(id: &str) -> String {
    format!("set-{}", id.replace(['.', '_'], "-"))
}
pub fn title(id: &str) -> Cow<'static, str> {
    t(&key(id))
}
pub fn hint(id: &str) -> Cow<'static, str> {
    t(&format!("{}-hint", key(id)))
}

pub fn flag(id: &str, on: bool, set: fn(&mut Settings, bool)) -> El {
    switch(key(id), title(id), on, move |ui, on| {
        ui.change(|s| set(s, on))
    })
}
/// Every value of a choice: side by side when they fit, in a list otherwise.
pub fn choice<T: Named + PartialEq>(ui: &Ui, id: &str, now: T, set: fn(&mut Settings, T)) -> El {
    named(
        ui,
        id,
        T::CHOICES.iter().map(|v| (*v, v.name())).collect(),
        now,
        move |ui, v| ui.change(|s| set(s, v)),
    )
}
pub fn named<T: Copy + PartialEq + 'static>(
    ui: &Ui,
    id: &str,
    options: Vec<(T, Cow<'static, str>)>,
    now: T,
    set: impl Fn(&mut Ui, T) + Clone + 'static,
) -> El {
    let current = options.iter().position(|(v, _)| *v == now);
    let widest = options
        .iter()
        .map(|(_, n)| n.chars().count())
        .max()
        .unwrap_or(0) as f32;
    let each = (widest * 7.3 + 28.).max(56.);
    let values: Vec<T> = options.iter().map(|(v, _)| *v).collect();
    let names: Vec<Cow<'static, str>> = options.into_iter().map(|(_, n)| n).collect();
    let pick = move |ui: &mut Ui, i: usize| set(ui, values[i]);
    let available = if frame().phone() {
        room() - 2. * gutter(room())
    } else {
        super::CONTROL
    };
    if each * names.len() as f32 * frame().text <= available {
        segmented(&key(id), &names, current, each, pick)
    } else {
        let width = (widest * 7.4 + 46.).clamp(150., 300.) * frame().text.min(1.3);
        let choice = select(ui, &key(id), title(id), names, current, width, pick);
        if frame().phone() {
            choice.w_full()
        } else {
            choice
        }
    }
}
/// A few sensible amounts. One that was chosen elsewhere is listed too.
pub fn amounts<T: Copy + PartialOrd + 'static>(
    ui: &Ui,
    id: &str,
    list: &[T],
    now: T,
    tell: impl Fn(T) -> String,
    set: fn(&mut Settings, T),
) -> El {
    let mut values = list.to_vec();
    if !values.contains(&now) {
        let at = values.iter().position(|v| *v > now).unwrap_or(values.len());
        values.insert(at, now);
    }
    let names = values.iter().map(|v| Cow::Owned(tell(*v))).collect();
    let current = values.iter().position(|v| *v == now);
    select(
        ui,
        &key(id),
        title(id),
        names,
        current,
        176. * frame().text.min(1.3),
        move |ui, i| {
            let v = values[i];
            ui.change(|s| set(s, v));
        },
    )
}
/// A slider with its value beside it.
pub fn slide(
    id: &str,
    now: f32,
    range: Range,
    tell: impl Fn(f32) -> String,
    set: fn(&mut Settings, f32),
) -> El {
    row()
        .gap(14.)
        .center_y()
        .child(label(tell(now), figures(14.5, 560.), p().ink2).nowrap())
        .child(slider(
            &key(id),
            title(id),
            now,
            range,
            200.,
            move |ui, v| ui.change(|s| set(s, v)),
        ))
}
/// A small whole number.
pub fn count(
    id: &str,
    now: u32,
    (least, most): (u32, u32),
    tell: impl Fn(u32) -> String,
    set: fn(&mut Settings, u32),
) -> El {
    let step = |to: u32| move |ui: &mut Ui| ui.change(|s| set(s, to));
    stepper(
        &key(id),
        title(id),
        tell(now),
        (now > least).then(|| step(now - 1)),
        (now < most).then(|| step(now + 1)),
    )
}

/// Minutes of the day in steps of half an hour.
fn hour(minute: u16) -> String {
    sumiya_i18n::t_args(
        "format-time",
        &[
            ("hour", &(minute / 60).to_string()),
            ("minute", &format!("{:02}", minute % 60)),
        ],
    )
}
/// Off, or between two moments of the day.
pub fn schedule(
    ui: &Ui,
    id: &'static str,
    now: Option<(u16, u16)>,
    set: fn(&mut Settings, Option<(u16, u16)>),
) -> El {
    let on = now.is_some();
    let mut line = row().gaps(6., 10.).center_y().flex_wrap().justify_end();
    let clock = touch(92., 46. + 44. * frame().text);
    if let Some((from, to)) = now {
        let names: Vec<Cow<'static, str>> = (0..48).map(|n| Cow::Owned(hour(n * 30))).collect();
        let place = |m: u16| Some(usize::from(m / 30).min(47));
        line = line
            .child(select(
                ui,
                &format!("{}-from", key(id)),
                t("schedule-from"),
                names.clone(),
                place(from),
                clock,
                move |ui, i| {
                    ui.change(|s| set(s, Some((i as u16 * 30, to))));
                },
            ))
            .child(label("–", body(14., 500.), p().ink3))
            .child(select(
                ui,
                &format!("{}-to", key(id)),
                t("schedule-to"),
                names,
                place(to),
                clock,
                move |ui, i| {
                    ui.change(|s| set(s, Some((from, i as u16 * 30))));
                },
            ));
    }
    line.child(switch(key(id), title(id), on, move |ui, on| {
        ui.change(|s| set(s, on.then_some((60, 420))))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_follow_the_settings() {
        assert_eq!(key("appearance.text_scale"), "set-appearance-text-scale");
        let _turn = crate::speak("it");
        assert_eq!(hour(90), "1:30");
        assert_eq!(title("network.offline"), "Modalità offline");
        assert!(!hint("network.offline").is_empty());
    }
}
