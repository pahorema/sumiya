//! The queue as lines: what is on its way in its order, then what failed, then what is done.
//! Chapters of one title that follow each other stand under that title.
use std::collections::{HashMap, HashSet};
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
impl Line {
    pub fn indices(&self) -> &[usize] {
        match self {
            Self::Head(..) => &[],
            Self::Title { jobs, .. } => jobs,
            Self::Job(i) => std::slice::from_ref(i),
        }
    }
}

/// Runs this long are shown whole from the start.
const SHORT: usize = 5;

/// `done_open` shows the completed titles; `open` records individual folds.
pub fn arrange(list: &[Download], done_open: bool, open: &HashMap<RunKey, bool>) -> Vec<Line> {
    let mut out = Vec::new();
    for part in [Part::Waiting, Part::Failed, Part::Done] {
        let mut runs: Vec<(MangaId, Vec<usize>)> = Vec::new();
        let mut places = HashMap::new();
        let mut count = 0;
        for (i, job) in list.iter().enumerate() {
            if Part::of(job.state) != part {
                continue;
            }
            count += 1;
            if part == Part::Done && !done_open {
                continue;
            }
            // Waiting chapters keep their order. The others meet at the first
            // appearance of their title, even when they were far apart.
            let id = job.manga;
            let at = if part == Part::Waiting {
                if runs.last().is_none_or(|r| r.0 != id) {
                    runs.push((id, Vec::new()));
                }
                runs.len() - 1
            } else {
                *places.entry(id).or_insert_with(|| {
                    runs.push((id, Vec::new()));
                    runs.len() - 1
                })
            };
            runs[at].1.push(i);
        }
        if count == 0 {
            continue;
        }
        out.push(Line::Head(part, count));
        for (id, jobs) in runs {
            let key = (part, id, list[jobs[0]].chapter);
            let usual = part != Part::Done && jobs.len() <= SHORT;
            let open = open.get(&key).copied().unwrap_or(usual);
            let children = if open { jobs.clone() } else { Vec::new() };
            out.push(Line::Title { key, jobs, open });
            out.extend(children.into_iter().map(Line::Job));
        }
    }
    out
}

/// A shift-selection follows the screen, not the database priority of failed jobs.
/// Count a folded title once, just as when it is open and shows its children.
pub fn chapter_order(lines: &[Line], jobs: &[Download]) -> Vec<ChapterId> {
    lines
        .iter()
        .flat_map(|line| match line {
            Line::Title { jobs, .. } => jobs.as_slice(),
            _ => &[],
        })
        .map(|i| jobs[*i].chapter)
        .collect()
}

/// The chapters in their new order once `moved` are put before `target`; nothing when
/// that changes nothing.
pub fn reorder(
    order: &[ChapterId],
    moved: &[ChapterId],
    target: ChapterId,
) -> Option<Vec<ChapterId>> {
    let at = order.iter().position(|c| *c == target)?;
    insert(order, &moved.iter().copied().collect(), at)
}

fn insert(order: &[ChapterId], moved: &HashSet<ChapterId>, at: usize) -> Option<Vec<ChapterId>> {
    // Emit the carried chapters together in queue order, skipping their old places.
    let stays = |id: &&ChapterId| !moved.contains(*id);
    let mut out = Vec::<ChapterId>::with_capacity(order.len());
    out.extend(order[..at].iter().filter(stays));
    out.extend(order.iter().filter(|id| moved.contains(*id)));
    out.extend(order[at..].iter().filter(stays));
    (out != order).then_some(out)
}
/// One place up or down among the others.
pub fn nudge(order: &[ChapterId], moved: &[ChapterId], down: bool) -> Option<Vec<ChapterId>> {
    let moved: HashSet<_> = moved.iter().copied().collect();
    let at = if down {
        (order.iter().rposition(|c| moved.contains(c))? + 2).min(order.len())
    } else {
        order
            .iter()
            .position(|c| moved.contains(c))?
            .checked_sub(1)?
    };
    insert(order, &moved, at)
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
    fn ranges_skip_unrelated_failures_and_follow_regrouped_titles() {
        use DownloadState::*;
        let jobs = [
            job(1, 1, Queued),
            job(2, 2, Failed),
            job(3, 1, Paused),
            job(4, 3, Failed),
            job(5, 2, Failed),
            job(6, 1, Done),
        ];
        let open = HashMap::from([((Part::Waiting, MangaId(1), ChapterId(1)), false)]);
        let lines = arrange(&jobs, false, &open);
        assert_eq!(chapter_order(&lines, &jobs), ids(&[1, 3, 2, 5, 4]));
        let lines = arrange(&jobs, true, &HashMap::new());
        assert_eq!(chapter_order(&lines, &jobs), ids(&[1, 3, 2, 5, 4, 6]));
    }
    #[test]
    fn mixed_selection_resumes_only_paused_jobs_and_counts_only_cancellable_jobs() {
        use super::super::ACTIONS;
        use DownloadState::*;
        let mut waiting = job(6, 1, Queued);
        waiting.ready = Some(sumiya_core::Timestamp(500));
        let jobs = [
            job(1, 1, Active),
            job(2, 1, Paused),
            job(3, 1, Failed),
            job(4, 1, Done),
            job(5, 1, Queued),
            waiting,
        ];
        let targets = |key| {
            ACTIONS
                .iter()
                .find(|action| action.key == key)
                .unwrap()
                .targets(jobs.iter())
        };
        assert_eq!(targets("resume"), ids(&[2]));
        assert_eq!(targets("retry"), ids(&[3, 6]));
        assert_eq!(targets("pause"), ids(&[1, 5, 6]));
        assert_eq!(targets("top"), ids(&[2, 5, 6]));
        assert_eq!(targets("cancel"), ids(&[1, 2, 3, 5, 6]));
        assert_eq!(targets("clear"), ids(&[4]));
    }

    #[test]
    fn short_backoff_shows_time_until_retry_not_relative_past() {
        use super::super::retry_notice;
        use sumiya_core::Timestamp;
        let mut queued = job(1, 1, DownloadState::Queued);
        queued.ready = Some(Timestamp(105));
        let text = retry_notice(&queued, Timestamp(100)).unwrap();
        assert!(text.contains(&sumiya_i18n::duration(5)));
        assert_eq!(retry_notice(&queued, Timestamp(105)), None);
        assert_eq!(retry_notice(&queued, Timestamp(106)), None);
    }

    #[test]
    fn old_failure_rows_never_expose_technical_details_or_unfilled_arguments() {
        use super::super::why;
        use sumiya_i18n::t;
        assert_eq!(
            why(Some("error-offline\ntechnical detail")),
            t("error-offline")
        );
        assert_eq!(why(Some("error-source-down\nHTTP 500")), t("error-network"));
        assert_eq!(
            why(Some("failed to open /private/file")),
            t("error-internal")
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
