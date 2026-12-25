//! Which chapters the list of a title shows, and in what order. Pure.
use std::collections::BTreeSet;
use sumiya_core::{Chapter, text::fold};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    /// The chapters of a volume follow; without a number, those outside any volume.
    Volume {
        number: Option<f64>,
        count: usize,
        unread: usize,
    },
    /// A place in the list of chapters.
    Chapter(usize),
    /// So many whole numbers nobody has here.
    Gap(u32),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Show {
    #[default]
    All,
    Unread,
    Saved,
    Marked,
}
impl Show {
    pub const ALL: [Self; 4] = [Self::All, Self::Unread, Self::Saved, Self::Marked];
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub text: String,
    pub show: Show,
    /// Only what this group released.
    pub group: Option<String>,
    /// Groups the reader does not want to see, unless one is asked for by name.
    pub hidden: Vec<String>,
    pub oldest_first: bool,
}

/// The groups that worked on a title.
pub fn groups(list: &[Chapter]) -> Vec<String> {
    let names: BTreeSet<&str> = list.iter().filter_map(|c| c.scanlator.as_deref()).collect();
    names.into_iter().map(str::to_owned).collect()
}
/// `3`, `3.5`, or nothing.
pub fn figure(number: Option<f64>) -> String {
    number.map_or_else(String::new, sumiya_i18n::number)
}

impl Look {
    pub fn hides(&self, c: &Chapter) -> bool {
        c.scanlator
            .as_ref()
            .is_some_and(|g| self.hidden.contains(g) && self.group.as_ref() != Some(g))
    }
}

fn fits(c: &Chapter, look: &Look, words: &[&str]) -> bool {
    let shown = match look.show {
        Show::All => true,
        Show::Unread => !c.finished,
        Show::Saved => c.offline,
        Show::Marked => c.bookmark,
    };
    if !shown
        || look
            .group
            .as_ref()
            .is_some_and(|g| c.scanlator.as_ref() != Some(g))
    {
        return false;
    }
    if words.is_empty() {
        return true;
    }
    let name = fold(&format!(
        "{} {}",
        c.title,
        c.scanlator.as_deref().unwrap_or_default()
    ));
    words.iter().all(|w| {
        name.contains(w)
            || c.number.is_some_and(|n| {
                (w.parse::<f64>() == Ok(n) && n.to_string() == *w)
                    || (w.contains([',', '.', '−']) && figure(Some(n)) == *w)
            })
    })
}

/// `list` comes newest first, as the library keeps it.
pub fn arrange(list: &[Chapter], look: &Look) -> Vec<Row> {
    let needle = fold(look.text.trim());
    let words: Vec<&str> = needle.split_whitespace().collect();
    let key = |v: Option<f64>| v.map(f64::to_bits);
    let mut shown = Vec::new();
    let mut volumes = BTreeSet::new();
    let mut previous = None;
    let mut contiguous = true;
    let mut split = false;
    for (i, c) in list.iter().enumerate().filter(|(_, c)| !look.hides(c)) {
        // A volume in one file is its own heading. Some sources list one
        // group's chapters after another's; then volumes are not contiguous.
        let volume = key(c.volume);
        if previous == Some(volume) {
            split = true;
        } else {
            contiguous &= volumes.insert(volume);
            previous = Some(volume);
        }
        if fits(c, look, &words) {
            shown.push(i);
        }
    }
    if look.oldest_first {
        shown.reverse();
    }
    let headed = split && volumes.len() > 1 && contiguous;
    let whole = look.show == Show::All && look.group.is_none() && words.is_empty();
    let mut known = None;
    let mut rows = Vec::with_capacity(shown.len());
    for (n, i) in shown.iter().enumerate() {
        let c = &list[*i];
        let before = n.checked_sub(1).map(|n| &list[shown[n]]);
        if whole && let Some((a, b)) = before.and_then(|b| b.number).zip(c.number) {
            let (low, high) = (a.min(b).floor() as i64, a.max(b).floor() as i64);
            // A restart of the numbers is not a hole.
            let rising = (a < b) == look.oldest_first;
            if rising && (2..=500).contains(&high.abs_diff(low)) {
                let known = known.get_or_insert_with(|| {
                    shown
                        .iter()
                        .filter_map(|i| list[*i].number)
                        .map(|n| n.floor() as i64)
                        .collect::<BTreeSet<_>>()
                });
                let missing = (low + 1..high).filter(|n| !known.contains(n)).count();
                if missing > 0 {
                    rows.push(Row::Gap(missing as u32));
                }
            }
        }
        if headed && before.is_none_or(|b| key(b.volume) != key(c.volume)) {
            let same = shown[n..]
                .iter()
                .take_while(|j| key(list[**j].volume) == key(c.volume));
            let (count, unread) = same.fold((0, 0), |(n, u), j| {
                (n + 1, u + usize::from(!list[*j].finished))
            });
            rows.push(Row::Volume {
                number: c.volume,
                count,
                unread,
            });
        }
        rows.push(Row::Chapter(*i));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Newest first, from the oldest first.
    fn list(numbers: &[(f64, Option<f64>)]) -> Vec<Chapter> {
        numbers
            .iter()
            .rev()
            .map(|(n, volume)| Chapter {
                title: format!("Ch. {n}"),
                number: Some(*n),
                volume: *volume,
                ..Chapter::default()
            })
            .collect()
    }
    #[test]
    fn volumes_of_one_chapter_have_no_heading() {
        let all = list(&[(1., Some(1.)), (2., Some(2.)), (3., Some(3.))]);
        assert_eq!(
            arrange(&all, &Look::default()),
            [Row::Chapter(0), Row::Chapter(1), Row::Chapter(2)]
        );
    }
    #[test]
    fn volumes_have_headings_and_holes_are_told() {
        let mut all = list(&[
            (1., Some(1.)),
            (2., Some(1.)),
            (5., Some(2.)),
            (5.5, Some(2.)),
            (6., None),
        ]);
        all[3].finished = true;
        let rows = arrange(
            &all,
            &Look {
                oldest_first: true,
                ..Look::default()
            },
        );
        assert_eq!(
            rows,
            [
                Row::Volume {
                    number: Some(1.),
                    count: 2,
                    unread: 1
                },
                Row::Chapter(4),
                Row::Chapter(3),
                Row::Gap(2),
                Row::Volume {
                    number: Some(2.),
                    count: 2,
                    unread: 2
                },
                Row::Chapter(2),
                Row::Chapter(1),
                Row::Volume {
                    number: None,
                    count: 1,
                    unread: 1
                },
                Row::Chapter(0),
            ]
        );
        let newest = arrange(&all, &Look::default());
        assert_eq!(
            newest.iter().filter(|r| matches!(r, Row::Gap(2))).count(),
            1
        );
        let unread = arrange(
            &all,
            &Look {
                show: Show::Unread,
                ..Look::default()
            },
        );
        assert!(
            !unread.contains(&Row::Chapter(3)) && !unread.iter().any(|r| matches!(r, Row::Gap(_)))
        );
    }
    #[test]
    fn volume_counts_follow_the_visible_releases_in_both_orders() {
        let mut all = list(&[
            (1., Some(1.)),
            (2., Some(1.)),
            (3., Some(2.)),
            (4., Some(2.)),
        ]);
        all[0].scanlator = Some("Hidden".into());
        all[1].bookmark = true;
        all[1].finished = true;
        all[2].bookmark = true;
        let mut look = Look {
            hidden: vec!["Hidden".into()],
            show: Show::Marked,
            ..Look::default()
        };
        let v1 = Row::Volume {
            number: Some(1.),
            count: 1,
            unread: 1,
        };
        let v2 = Row::Volume {
            number: Some(2.),
            count: 1,
            unread: 0,
        };
        assert_eq!(
            arrange(&all, &look),
            [v2, Row::Chapter(1), v1, Row::Chapter(2)]
        );
        look.oldest_first = true;
        assert_eq!(
            arrange(&all, &look),
            [v1, Row::Chapter(2), v2, Row::Chapter(1)]
        );
    }
    #[test]
    fn extreme_chapter_numbers_do_not_create_overflowing_gaps() {
        let all = list(&[(-1e30, None), (1e30, None)]);
        assert_eq!(
            arrange(&all, &Look::default()),
            [Row::Chapter(0), Row::Chapter(1)]
        );
    }
    #[test]
    fn a_formatted_chapter_number_can_be_pasted_into_search() {
        let all = [Chapter {
            number: Some(1234.5),
            ..Chapter::default()
        }];
        let look = Look {
            text: figure(all[0].number),
            ..Look::default()
        };
        assert_eq!(arrange(&all, &look), [Row::Chapter(0)]);
    }
    #[test]
    fn numbers_that_start_again_are_not_holes() {
        let all = list(&[(1., None), (2., None), (9., None), (1., None), (2., None)]);
        let gaps = |look: &Look| {
            arrange(&all, look)
                .iter()
                .filter(|r| matches!(r, Row::Gap(_)))
                .count()
        };
        assert_eq!(gaps(&Look::default()), 1);
        assert_eq!(
            gaps(&Look {
                oldest_first: true,
                ..Look::default()
            }),
            1
        );
    }
    #[test]
    fn scattered_volumes_get_no_headings() {
        let all = list(&[
            (1., Some(1.)),
            (2., Some(2.)),
            (1., Some(1.)),
            (2., Some(2.)),
        ]);
        assert!(
            !arrange(&all, &Look::default())
                .iter()
                .any(|r| matches!(r, Row::Volume { .. }))
        );
    }
    #[test]
    fn text_finds_names_numbers_and_groups() {
        let mut all = list(&[(1., None), (12., None), (112., None)]);
        all[1].scanlator = Some("Città".into());
        let find = |text: &str| {
            arrange(
                &all,
                &Look {
                    text: text.into(),
                    ..Look::default()
                },
            )
        };
        assert_eq!(find("citta"), [Row::Chapter(1)]);
        assert_eq!(find("ch. 112"), [Row::Chapter(0)]);
        assert_eq!(
            find(" 1 "),
            arrange(
                &all,
                &Look {
                    text: "1".into(),
                    ..Look::default()
                }
            )
        );
        assert_eq!(groups(&all), ["Città"]);
    }
    proptest! {
        #[test]
        fn every_chapter_that_fits_is_there_once(
            numbers in proptest::collection::vec((0u32..40, proptest::option::of(0u32..4), any::<bool>()), 0..60), oldest_first: bool, unread: bool
        ) {
            let all: Vec<Chapter> = numbers.iter().map(|(n, v, finished)| Chapter {
                number: Some(f64::from(*n) / 2.), volume: v.map(f64::from), finished: *finished, ..Chapter::default()
            }).collect();
            let show = if unread { Show::Unread } else { Show::All };
            let rows = arrange(&all, &Look { oldest_first, show, ..Look::default() });
            let mut seen: Vec<usize> = rows.iter().filter_map(|r| if let Row::Chapter(i) = r { Some(*i) } else { None }).collect();
            if oldest_first { seen.reverse(); }
            let wanted: Vec<usize> = (0..all.len()).filter(|i| !unread || !all[*i].finished).collect();
            prop_assert_eq!(seen, wanted);
        }
    }
}
