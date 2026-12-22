//! The queue as lines: what is on its way in its order, then what failed, then what is done.
//! Chapters of one title that follow each other stand under that title.
use std::collections::HashMap;
use sumiya_core::{ChapterId, Download, DownloadState, MangaId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Waiting,
    Failed,
    Done,
}
impl Part {
    fn of(state: DownloadState) -> Self {
        match state {
            DownloadState::Failed => Self::Failed,
            DownloadState::Done => Self::Done,
            _ => Self::Waiting,
        }
    }
}
/// A run of chapters, named after its first one: it keeps its state while others move.
pub type RunKey = (Part, MangaId, ChapterId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Head(Part, usize),
    /// Places in the list of jobs.
    Title {
        key: RunKey,
        jobs: Vec<usize>,
        open: bool,
    },
    Job(usize),
}

/// Runs this long are shown whole from the start.
const SHORT: usize = 5;

/// `shut` says which finished parts are folded away, `open` what the reader opened or
/// closed by hand.
pub fn arrange(list: &[Download], done_open: bool, open: &HashMap<RunKey, bool>) -> Vec<Line> {
    let mut out = Vec::new();
    for part in [Part::Waiting, Part::Failed, Part::Done] {
        let jobs: Vec<usize> = (0..list.len())
            .filter(|i| Part::of(list[*i].state) == part)
            .collect();
        if jobs.is_empty() {
            continue;
        }
        out.push(Line::Head(part, jobs.len()));
        if part == Part::Done && !done_open {
            continue;
        }
        let mut runs: Vec<(MangaId, Vec<usize>)> = Vec::new();
        for i in jobs {
            let id = list[i].manga;
            // The order only matters for what still has to come.
            let run = if part == Part::Waiting {
                runs.last_mut().filter(|r| r.0 == id)
            } else {
                runs.iter_mut().find(|r| r.0 == id)
            };
            match run {
                Some((_, jobs)) => jobs.push(i),
                None => runs.push((id, vec![i])),
            }
        }
        for (id, jobs) in runs {
            let key = (part, id, list[jobs[0]].chapter);
            let usual = part != Part::Done && jobs.len() <= SHORT;
            let open = open.get(&key).copied().unwrap_or(usual);
            out.push(Line::Title {
                key,
                jobs: jobs.clone(),
                open,
            });
            if open {
                out.extend(jobs.into_iter().map(Line::Job));
            }
        }
    }
    out
}

/// The chapters in their new order once `moved` are put before `target`; nothing when
/// that changes nothing.
pub fn reorder(
    order: &[ChapterId],
    moved: &[ChapterId],
    target: ChapterId,
) -> Option<Vec<ChapterId>> {
    let carried: Vec<ChapterId> = order
        .iter()
        .copied()
        .filter(|c| moved.contains(c))
        .collect();
    // Dropped on one of themselves: before the first one that stays after it.
    let from = order.iter().position(|c| *c == target)?;
    let before = order[from..].iter().copied().find(|c| !moved.contains(c));
    let mut out: Vec<ChapterId> = order
        .iter()
        .copied()
        .filter(|c| !moved.contains(c))
        .collect();
    let at = before
        .and_then(|b| out.iter().position(|c| *c == b))
        .unwrap_or(out.len());
    out.splice(at..at, carried);
    (out != order).then_some(out)
}
/// One place up or down among the others.
pub fn nudge(order: &[ChapterId], moved: &[ChapterId], down: bool) -> Option<Vec<ChapterId>> {
    let places: Vec<usize> = (0..order.len())
        .filter(|i| moved.contains(&order[*i]))
        .collect();
    let (first, last) = (*places.first()?, *places.last()?);
    let target = if down {
        order.get(last + 2).copied()
    } else {
        Some(order[first.checked_sub(1)?])
    };
    match target {
        Some(target) => reorder(order, moved, target),
        // Past the last one.
        None => {
            let mut out: Vec<ChapterId> = order
                .iter()
                .copied()
                .filter(|c| !moved.contains(c))
                .collect();
            out.extend(order.iter().copied().filter(|c| moved.contains(c)));
            (out != order).then_some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sumiya_core::SourceId;

    fn job(chapter: i64, manga: i64, state: DownloadState) -> Download {
        Download {
            chapter: ChapterId(chapter),
            manga: MangaId(manga),
            source: SourceId(1),
            title: String::new(),
            chapter_title: String::new(),
            state,
            priority: 0,
            attempts: 0,
            ready: None,
            completed: 0,
            pages: None,
            bytes: 0,
            upscale: false,
            error: None,
            progress: 0,
        }
    }
    fn ids(list: &[i64]) -> Vec<ChapterId> {
        list.iter().copied().map(ChapterId).collect()
    }

    #[test]
    fn titles_come_back_when_the_order_says_so() {
        use DownloadState::*;
        let list = [
            job(1, 1, Active),
            job(2, 1, Paused),
            job(3, 2, Queued),
            job(4, 1, Queued),
            job(5, 1, Failed),
            job(6, 3, Done),
            job(7, 1, Done),
            job(8, 3, Done),
        ];
        let lines = arrange(&list, false, &HashMap::new());
        let runs: Vec<_> = lines
            .iter()
            .filter_map(|l| {
                if let Line::Title { key, jobs, .. } = l {
                    Some((key.0, key.1.0, jobs.len()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            runs,
            [
                (Part::Waiting, 1, 2),
                (Part::Waiting, 2, 1),
                (Part::Waiting, 1, 1),
                (Part::Failed, 1, 1)
            ]
        );
        assert_eq!(lines.last(), Some(&Line::Head(Part::Done, 3)));
        let all = arrange(&list, true, &HashMap::new());
        // Done chapters of a title are together, and folded until asked for.
        assert_eq!(
            all[all.len() - 2..],
            [
                Line::Title {
                    key: (Part::Done, MangaId(3), ChapterId(6)),
                    jobs: vec![5, 7],
                    open: false
                },
                Line::Title {
                    key: (Part::Done, MangaId(1), ChapterId(7)),
                    jobs: vec![6],
                    open: false
                },
            ]
        );
    }
    #[test]
    fn moving_about() {
        let order = ids(&[1, 2, 3, 4, 5]);
        assert_eq!(
            reorder(&order, &ids(&[4, 5]), ChapterId(2)),
            Some(ids(&[1, 4, 5, 2, 3]))
        );
        assert_eq!(
            reorder(&order, &ids(&[1]), ChapterId(4)),
            Some(ids(&[2, 3, 1, 4, 5]))
        );
        // Dropped where they are.
        assert_eq!(reorder(&order, &ids(&[2, 3]), ChapterId(3)), None);
        assert_eq!(nudge(&order, &ids(&[2]), true), Some(ids(&[1, 3, 2, 4, 5])));
        assert_eq!(
            nudge(&order, &ids(&[2, 3]), false),
            Some(ids(&[2, 3, 1, 4, 5]))
        );
        assert_eq!(nudge(&order, &ids(&[4]), true), Some(ids(&[1, 2, 3, 5, 4])));
        assert_eq!(nudge(&order, &ids(&[5]), true), None);
        assert_eq!(nudge(&order, &ids(&[1]), false), None);
    }
    proptest! {
        #[test]
        fn nothing_is_lost_on_the_way(n in 1usize..12, moved in prop::collection::vec(0i64..12, 0..6), target in 0i64..12) {
            let order: Vec<ChapterId> = (0..n as i64).map(ChapterId).collect();
            let moved = ids(&moved);
            if let Some(mut out) = reorder(&order, &moved, ChapterId(target)) {
                prop_assert_ne!(&out, &order);
                out.sort_unstable();
                prop_assert_eq!(out, order);
            }
        }
    }
}
