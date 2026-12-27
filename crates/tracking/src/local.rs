//! The reader's side of a tracked title, as the database knows it, and the comparison
//! of the two sides.
use crate::model::{Change, Conflict, ConflictField, Entry, ScoreScale, Service};
use sumiya_core::{Day, MangaId, ReadingState, Result, Timestamp, TrackingSettings};
use sumiya_database::{Connection, OptionalExtension, Transaction, params};

/// What reading here amounts to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Here {
    pub state: ReadingState,
    pub progress: u32,
    pub volumes: u32,
    pub score: Option<u8>,
    pub started: Option<Day>,
    pub finished: Option<Day>,
}

/// Progress is the number of the furthest chapter read. Titles whose chapters carry no
/// numbers count them instead.
pub(crate) fn here(db: &Connection, manga: MangaId) -> Result<Option<Here>> {
    let row = db
        .prepare_cached("SELECT state,rating FROM manga WHERE id=?")?
        .query_row([manga.0], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))
        .optional()?;
    let Some((state, score)) = row else {
        return Ok(None);
    };
    let mut out = db
        .prepare_cached(
            "SELECT max(CASE WHEN finished THEN number END),coalesce(sum(finished),0),
                coalesce((SELECT max(v.volume) FROM chapter v WHERE v.manga=?1 AND v.finished AND NOT EXISTS(
                    SELECT 1 FROM chapter u WHERE u.manga=?1 AND u.volume=v.volume AND NOT u.finished)),0),
                min(visited),max(CASE WHEN finished THEN visited END)
             FROM chapter WHERE manga=?1",
        )?
        .query_row([manga.0], |r| {
            let furthest: Option<f64> = r.get(0)?;
            let count: u32 = r.get(1)?;
            let day = |t: Option<i64>| t.filter(|t| *t > 0).map(|t| Timestamp(t).day(0));
            Ok(Here {
                progress: furthest.map_or(count, |n| n.clamp(0., 100_000.) as u32),
                volumes: r.get::<_, f64>(2)?.clamp(0., 10_000.) as u32,
                started: day(r.get(3)?),
                finished: day(r.get(4)?),
                ..Here::default()
            })
        })?;
    out.state = ReadingState::from_code(state);
    out.score = score;
    if out.state != ReadingState::Completed {
        out.finished = None;
    }
    Ok(Some(out))
}

/// What to do so that both sides agree.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Agreement {
    /// For the service.
    pub send: Change,
    /// For the library: chapters read up to this number, the state, the score.
    pub read_to: Option<u32>,
    /// Progress of this edition when it differs from the service's.
    pub local_progress: Option<u32>,
    pub state: Option<ReadingState>,
    pub score: Option<Option<u8>>,
    pub conflicts: Vec<Conflict>,
}

/// Compare both sides with the entry they agreed on last time, `base`. Whoever changed
/// a value wins. When both did, the furthest progress wins, while states and scores
/// are left for the reader to choose; until then, those in `pending` are not touched.
pub(crate) fn agree(
    here: &Here,
    there: Option<&Entry>,
    base: Option<&Entry>,
    local_progress: Option<u32>,
    pending: &[Conflict],
    scale: ScoreScale,
    settings: &TrackingSettings,
) -> Agreement {
    let waits = |field| pending.iter().any(|c| c.field == field);
    let mut out = Agreement {
        local_progress,
        ..Agreement::default()
    };
    let remote = there.cloned().unwrap_or_default();
    // A completed copy here describes the first read, not the new one on the
    // service. Do not fast-forward a reread to the end of the book.
    let rereading = remote.rereading && here.state == ReadingState::Completed;
    if settings.progress && rereading {
        out.local_progress = (here.progress != remote.progress).then_some(here.progress);
    } else if settings.progress {
        let moved_there = base.is_none_or(|b| b.progress != remote.progress);
        let moved_here = base.is_none_or(|b| local_progress.unwrap_or(b.progress) != here.progress);
        out.local_progress = None;
        if here.progress != remote.progress
            && !moved_here
            && there.is_some()
            && (here.progress > remote.progress || !moved_there)
        {
            out.local_progress = Some(here.progress);
        } else if here.progress > remote.progress
            || here.progress < remote.progress && !moved_there && here.progress > 0
        {
            out.send.progress = Some(here.progress);
        } else if here.progress < remote.progress && moved_there {
            out.read_to = Some(remote.progress);
        }
        if here.volumes > remote.volumes {
            out.send.volumes = Some(here.volumes);
        }
    }
    if settings.states {
        let asked = waits(ConflictField::State);
        let here_changed = asked || base.is_none_or(|b| b.state != here.state);
        let there_changed = asked || base.is_none_or(|b| b.state != remote.state);
        if here.state == remote.state || rereading {
        } else if here.state == ReadingState::Unset {
            if there_changed {
                out.state = Some(remote.state);
            }
        } else if remote.state == ReadingState::Unset {
            out.send.state = Some(here.state);
        } else {
            match (here_changed, there_changed) {
                (true, true) => out.conflicts.push(Conflict {
                    link: None,
                    title: String::new(),
                    field: ConflictField::State,
                    here: here.state.code(),
                    there: remote.state.code(),
                }),
                (false, true) => out.state = Some(remote.state),
                _ => out.send.state = Some(here.state),
            }
        }
    }
    // An entry has to say something about where the reader stands.
    if there.is_none() && out.send.state.is_none() {
        // Infer it only from progress we are already allowed to send.
        out.send.state = Some(if out.send.progress.is_some() {
            ReadingState::Reading
        } else {
            ReadingState::Planned
        });
    }
    if settings.scores && !scale.same(here.score, remote.score) {
        let asked = waits(ConflictField::Score);
        let here_changed = asked || base.is_none_or(|b| !scale.same(b.score, here.score));
        let there_changed = asked || base.is_none_or(|b| !scale.same(b.score, remote.score));
        let first = base.is_none();
        match (here_changed, there_changed) {
            (true, true) if first && here.score.is_none() => out.score = Some(remote.score),
            (true, true) if first && remote.score.is_none() => {
                out.send.score = Some(here.score.unwrap_or(0));
            }
            (true, true) => out.conflicts.push(Conflict {
                link: None,
                title: String::new(),
                field: ConflictField::Score,
                here: here.score.map_or(0, i64::from),
                there: remote.score.map_or(0, i64::from),
            }),
            (false, true) => out.score = Some(remote.score),
            _ => out.send.score = Some(here.score.unwrap_or(0)),
        }
    }
    if settings.dates && !rereading {
        // Dates on the service may have been set by hand: only gaps are filled.
        if remote.started.is_none() && here.progress > 0 {
            out.send.started = here.started;
        }
        if remote.finished.is_none() && here.state == ReadingState::Completed {
            out.send.finished = here.finished;
        }
    }
    out
}

pub(crate) struct Base {
    pub entry: Entry,
    pub local_progress: Option<u32>,
}

pub(crate) fn base(db: &Connection, manga: MangaId, service: Service) -> Result<Option<Base>> {
    Ok(db
        .prepare_cached(
            "SELECT entry,state,progress,volumes,score,started,completed,private,local_progress FROM tracking
             WHERE manga=? AND service=? AND synced IS NOT NULL",
        )?
        .query_row(params![manga.0, service.as_str()], |r| Ok(Base {
            entry: entry(r)?,
            local_progress: r.get(8)?,
        }))
        .optional()?)
}
/// Columns: entry, state, progress, volumes, score, started, completed, private.
pub(crate) fn entry(
    r: &sumiya_database::Row<'_>,
) -> std::result::Result<Entry, sumiya_database::rusqlite::Error> {
    let day = |t: Option<i64>| t.map(|t| Timestamp(t).day(0));
    Ok(Entry {
        id: r.get(0)?,
        state: ReadingState::from_code(r.get(1)?),
        progress: r.get::<_, f64>(2)? as u32,
        volumes: r.get(3)?,
        score: r.get(4)?,
        started: day(r.get(5)?),
        finished: day(r.get(6)?),
        private: r.get(7)?,
        rereading: false,
        updated: None,
    })
}
pub(crate) fn remember(
    tx: &Transaction<'_>,
    manga: MangaId,
    service: Service,
    entry: &Entry,
    agreed: &Agreement,
    now: Timestamp,
) -> Result<()> {
    // Following an entry can only finish the chapters actually available
    // from this source, not necessarily every chapter up to `read_to`.
    let local_progress = if agreed.read_to.is_some() {
        here(tx, manga)?
            .map(|h| h.progress)
            .filter(|p| *p != entry.progress)
    } else {
        agreed.local_progress
    };
    let moment = |d: Option<Day>| d.map(|d| d.start(0).0);
    let conflict = (!agreed.conflicts.is_empty())
        .then(|| serde_json::to_string(&agreed.conflicts))
        .transpose()?;
    tx.prepare_cached(
        "UPDATE tracking SET entry=coalesce(?3,entry),state=?4,progress=?5,volumes=?6,score=?7,started=?8,completed=?9,
            private=?10,conflict=?11,synced=?12,local_progress=?13 WHERE manga=?1 AND service=?2",
    )?
    .execute(params![
        manga.0,
        service.as_str(),
        entry.id,
        entry.state.code(),
        entry.progress,
        entry.volumes,
        entry.score,
        moment(entry.started),
        moment(entry.finished),
        entry.private,
        conflict,
        now.0,
        local_progress
    ])?;
    Ok(())
}

/// Bring the library to what the other side says. Returns the chapters that changed.
pub(crate) fn follow(
    tx: &Transaction<'_>,
    manga: MangaId,
    agreed: &Agreement,
) -> Result<Vec<sumiya_core::ChapterId>> {
    let mut read = Vec::new();
    if let Some(to) = agreed.read_to {
        // Chapters without a number stay as they are: nobody knows whether they count.
        read = tx
            .prepare_cached(
                "UPDATE chapter SET finished=1 WHERE manga=? AND NOT finished AND number IS NOT NULL AND number<?+1 RETURNING id",
            )?
            .query_map(params![manga.0, to], |r| Ok(sumiya_core::ChapterId(r.get(0)?)))?
            .collect::<sumiya_database::rusqlite::Result<_>>()?;
    }
    if let Some(state) = agreed.state {
        tx.execute(
            "UPDATE manga SET state=? WHERE id=?",
            params![state.code(), manga.0],
        )?;
    }
    if let Some(score) = agreed.score {
        tx.execute(
            "UPDATE manga SET rating=? WHERE id=?",
            params![score, manga.0],
        )?;
    }
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ReadingState as R;
    use proptest::prelude::*;

    fn at(state: R, progress: u32, score: Option<u8>) -> Here {
        Here {
            state,
            progress,
            score,
            ..Here::default()
        }
    }
    fn entry(state: R, progress: u32, score: Option<u8>) -> Entry {
        Entry {
            state,
            progress,
            score,
            ..Entry::default()
        }
    }
    fn run(here: &Here, there: Option<&Entry>, base: Option<&Entry>) -> Agreement {
        agree(
            here,
            there,
            base,
            None,
            &[],
            ScoreScale::Ten,
            &TrackingSettings::default(),
        )
    }

    #[test]
    fn whoever_changed_wins() {
        let base = entry(R::Reading, 5, Some(70));
        // Only here.
        let a = run(&at(R::Completed, 9, Some(90)), Some(&base), Some(&base));
        assert_eq!(
            (a.send.progress, a.send.state, a.send.score),
            (Some(9), Some(R::Completed), Some(90))
        );
        assert!(a.conflicts.is_empty() && a.read_to.is_none());
        // Only there.
        let a = run(
            &at(R::Reading, 5, Some(70)),
            Some(&entry(R::Paused, 8, None)),
            Some(&base),
        );
        assert_eq!(
            (a.read_to, a.state, a.score),
            (Some(8), Some(R::Paused), Some(None))
        );
        assert!(a.send.is_empty());
        // Chapters marked unread on purpose stay unread.
        let a = run(&at(R::Reading, 3, Some(70)), Some(&base), Some(&base));
        assert_eq!((a.send.progress, a.read_to), (Some(3), None));
    }
    #[test]
    fn both_changed() {
        let base = entry(R::Reading, 5, Some(70));
        let there = entry(R::Dropped, 7, Some(20));
        let a = run(&at(R::Completed, 9, Some(90)), Some(&there), Some(&base));
        assert_eq!((a.send.progress, a.read_to), (Some(9), None));
        assert_eq!(
            (a.send.state, a.state, a.send.score, a.score),
            (None, None, None, None)
        );
        assert_eq!(a.conflicts.len(), 2);
        // Until the reader has chosen, the last known entry already holds their side.
        let waiting = agree(
            &at(R::Completed, 9, Some(90)),
            Some(&there),
            Some(&there),
            None,
            &a.conflicts,
            ScoreScale::Ten,
            &TrackingSettings::default(),
        );
        assert_eq!(waiting.conflicts, a.conflicts);
        assert_eq!(waiting.send.state, None);
        let a = run(&at(R::Reading, 6, Some(70)), Some(&there), Some(&base));
        assert_eq!(
            (a.read_to, a.state, a.score),
            (Some(7), Some(R::Dropped), Some(Some(20)))
        );
    }
    #[test]
    fn the_first_meeting() {
        let a = run(&at(R::Unset, 4, None), None, None);
        assert_eq!((a.send.state, a.send.progress), (Some(R::Reading), Some(4)));
        let a = run(&at(R::Unset, 0, None), None, None);
        assert_eq!(a.send.state, Some(R::Planned));
        let a = run(
            &at(R::Unset, 0, None),
            Some(&entry(R::Reading, 12, Some(80))),
            None,
        );
        assert_eq!(
            (a.state, a.read_to, a.score),
            (Some(R::Reading), Some(12), Some(Some(80)))
        );
        assert!(a.send.is_empty() && a.conflicts.is_empty());
        let a = run(
            &at(R::Planned, 0, Some(70)),
            Some(&entry(R::Planned, 0, Some(72))),
            None,
        );
        assert_eq!(a, Agreement::default());
    }
    #[test]
    fn only_what_the_reader_allows_is_sent() {
        let nothing = TrackingSettings {
            progress: false,
            scores: false,
            states: false,
            dates: false,
            ..TrackingSettings::default()
        };
        let base = entry(R::Reading, 1, None);
        let a = agree(
            &at(R::Completed, 9, Some(90)),
            Some(&base),
            Some(&base),
            None,
            &[],
            ScoreScale::Hundred,
            &nothing,
        );
        assert_eq!(a, Agreement::default());
    }
    #[test]
    fn creating_an_entry_does_not_disclose_a_hidden_state() {
        let mut settings = TrackingSettings {
            states: false,
            progress: false,
            ..TrackingSettings::default()
        };
        let here = at(R::Dropped, 5, None);
        let send = |settings: &TrackingSettings| {
            agree(&here, None, None, None, &[], ScoreScale::Ten, settings).send
        };
        let hidden = send(&settings);
        assert_eq!((hidden.state, hidden.progress), (Some(R::Planned), None));
        settings.progress = true;
        let visible = send(&settings);
        assert_eq!(
            (visible.state, visible.progress),
            (Some(R::Reading), Some(5))
        );
    }

    #[test]
    fn a_completed_book_does_not_finish_a_reread() {
        let mut here = at(R::Completed, 70, Some(90));
        here.volumes = 9;
        here.finished = Some(Day(20_000));
        let base = entry(R::Completed, 70, Some(70));
        let mut there = entry(R::Reading, 3, Some(70));
        there.rereading = true;
        let a = run(&here, Some(&there), Some(&base));
        assert_eq!(
            a.send,
            Change {
                score: Some(90),
                ..Change::default()
            }
        );
        assert!(a.state.is_none() && a.conflicts.is_empty());
    }

    proptest! {
        /// After one exchange both sides agree, except where the reader must choose.
        #[test]
        fn one_exchange_is_enough(
            s in proptest::array::uniform3(0..6i64), p in proptest::array::uniform3(0..30u32),
            c in proptest::array::uniform3(proptest::option::of(1..=100u8)), known in any::<bool>()
        ) {
            let mut here = at(R::from_code(s[0]), p[0], c[0]);
            let mut there = entry(R::from_code(s[1]), p[1], c[1]);
            let base = known.then(|| entry(R::from_code(s[2]), p[2], c[2]));
            let a = run(&here, Some(&there), base.as_ref());
            a.send.apply(&mut there);
            if let Some(n) = a.read_to { here.progress = n; }
            if let Some(v) = a.state { here.state = v; }
            if let Some(v) = a.score { here.score = v; }
            let asked = |f| a.conflicts.iter().any(|c| c.field == f);
            prop_assert!(here.progress == there.progress || here.progress == 0 ||
                (a.local_progress == Some(here.progress) && here.progress > there.progress &&
                 base.as_ref().is_some_and(|b| b.progress == here.progress)));
            prop_assert!(asked(ConflictField::Score) || ScoreScale::Ten.same(here.score, there.score));
            prop_assert!(asked(ConflictField::State) || here.state == there.state || here.state == R::Unset);
            // A second look finds nothing more to do.
            if a.conflicts.is_empty() {
                let again = agree(&here, Some(&there), Some(&there), a.local_progress, &[], ScoreScale::Ten, &TrackingSettings::default());
                prop_assert!(again.send.is_empty() && again.read_to.is_none(), "{again:?}");
            }
        }
    }
}
