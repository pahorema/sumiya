//! The queue as rows of the database. One statement claims a job, so any number of
//! workers, windows and processes can share it.
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use sumiya_core::{
    ChapterId, Download, DownloadState, Error, ErrorKind, MangaId, Result, SourceId, Timestamp,
    ensure,
};
use sumiya_database::{Connection, OptionalExtension, Transaction, params, rusqlite, types::Value};

/// A worker that does not renew its claim for this long has died.
pub(crate) const LEASE: i64 = 45;
const MAX_ENQUEUE: usize = 20_000;

/// Which chapters to save. Chapters already saved are always left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pick {
    Chapters(Vec<ChapterId>),
    /// Every chapter whose number lies in this range, both ends included.
    Range {
        manga: MangaId,
        from: f64,
        to: f64,
    },
    Volume {
        manga: MangaId,
        volume: f64,
    },
    /// The whole title. Failed and paused chapters start again.
    Title(MangaId),
    /// Whatever is neither saved nor in the queue already.
    Missing(MangaId),
    Unread(MangaId),
    /// The first unread chapters after the last one read, one per number.
    NextUnread {
        manga: MangaId,
        count: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    /// Before everything else: "download now".
    Top,
    #[default]
    Bottom,
}

/// Which jobs a control applies to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Chapters(Vec<ChapterId>),
    Title(MangaId),
    Source(SourceId),
    All,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Control {
    Pause,
    /// Also gives failed chapters another chance.
    Resume,
    /// Leave the queue. Pages already here stay as cache.
    Cancel,
    Top,
    Bottom,
    /// Forget finished jobs. The chapters stay saved.
    ClearDone,
    /// Resume only paused chapters, leaving failures and retry times alone.
    ResumePaused,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Claim {
    pub chapter: ChapterId,
    pub manga: MangaId,
    pub upscale: bool,
    pub attempts: u32,
    pub completed: u32,
    pub bytes: u64,
}

impl Target {
    /// A condition on `download` with one parameter.
    fn filter(&self) -> (&'static str, Value) {
        match self {
            Self::Chapters(ids) => (
                "chapter IN (SELECT value FROM json_each(?1))",
                Value::Text(json(ids)),
            ),
            Self::Title(id) => (
                "chapter IN (SELECT id FROM chapter WHERE manga=?1)",
                Value::Integer(id.0),
            ),
            Self::Source(id) => (
                "chapter IN (SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=?1)",
                Value::Integer(id.0),
            ),
            Self::All => ("?1=1", Value::Integer(1)),
        }
    }
}
fn json(ids: &[ChapterId]) -> String {
    serde_json::to_string(ids).expect("chapter IDs are integers")
}

/// The chapters a [`Pick`] means, first to be read first.
pub(crate) fn select(db: &Connection, pick: &Pick) -> Result<Vec<ChapterId>> {
    let run = |filter: &str, manga: MangaId, a: f64, b: f64| -> Result<Vec<ChapterId>> {
        let sql = format!(
            "SELECT id FROM chapter WHERE manga=?1 AND NOT offline AND ({filter}) AND ?2 IS NOT NULL AND ?3 IS NOT NULL
             ORDER BY position DESC,id LIMIT {MAX_ENQUEUE}"
        );
        Ok(db
            .prepare_cached(&sql)?
            .query_map(params![manga.0, a, b], |r| Ok(ChapterId(r.get(0)?)))?
            .collect::<rusqlite::Result<_>>()?)
    };
    Ok(match pick {
        Pick::Chapters(ids) => {
            ensure!(ids.len() <= MAX_ENQUEUE, Invalid, "{} chapters", ids.len());
            let saved: HashSet<i64> = db
                .prepare_cached(
                    "SELECT id FROM chapter WHERE id IN (SELECT value FROM json_each(?)) AND NOT offline",
                )?
                .query_map([json(ids)], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let mut out: Vec<ChapterId> = Vec::new();
            let mut seen = HashSet::new();
            for id in ids {
                if saved.contains(&id.0) && seen.insert(*id) {
                    out.push(*id);
                }
            }
            out
        }
        Pick::Range { manga, from, to } => {
            ensure!(from.is_finite() && to.is_finite(), Invalid, "chapter range");
            run(
                "number BETWEEN ?2 AND ?3",
                *manga,
                from.min(*to),
                from.max(*to),
            )?
        }
        Pick::Volume { manga, volume } => {
            ensure!(volume.is_finite(), Invalid, "volume number");
            run("volume=?2", *manga, *volume, 0.)?
        }
        Pick::Title(manga) | Pick::Missing(manga) => run("NOT hidden", *manga, 0., 0.)?,
        Pick::Unread(manga) => run("NOT hidden AND NOT finished", *manga, 0., 0.)?,
        Pick::NextUnread { manga, count } => next_unread(db, *manga, *count, false)?,
    })
}

/// The next `count` unread chapters after the last one read, one per number, from the
/// group the reader has been following when there is a choice. Those already saved
/// count towards the total only when `counting_saved`.
pub(crate) fn next_unread(
    db: &Connection,
    manga: MangaId,
    count: u32,
    counting_saved: bool,
) -> Result<Vec<ChapterId>> {
    struct Row {
        id: ChapterId,
        number: Option<f64>,
        group: Option<String>,
        finished: bool,
        offline: bool,
        visited: Option<i64>,
        skipped: bool,
    }
    let rows: Vec<Row> = db
        .prepare_cached(
            "SELECT id,number,scanlator,finished,offline,visited,hidden
             FROM chapter WHERE manga=? ORDER BY position DESC,id",
        )?
        .query_map([manga.0], |r| {
            Ok(Row {
                id: ChapterId(r.get(0)?),
                number: r.get(1)?,
                group: r.get(2)?,
                finished: r.get(3)?,
                offline: r.get(4)?,
                visited: r.get(5)?,
                skipped: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let last = rows.iter().rposition(|r| r.finished);
    let group = rows
        .iter()
        .filter(|r| r.visited.is_some())
        .max_by_key(|r| r.visited)
        .and_then(|r| r.group.clone());
    let read: Vec<f64> = rows
        .iter()
        .filter(|r| r.finished)
        .filter_map(|r| r.number)
        .collect();
    let mut chosen: Vec<&Row> = Vec::new();
    for row in &rows[last.map_or(0, |n| n + 1)..] {
        if row.skipped || row.number.is_some_and(|n| read.contains(&n)) {
            continue;
        }
        let twin = chosen
            .iter()
            .position(|c| c.number.is_some() && c.number == row.number);
        match twin {
            // A copy already on disk wins, then the usual group.
            Some(at) => {
                let better = |r: &Row| (r.offline, r.group.is_some() && r.group == group);
                if better(row) > better(chosen[at]) {
                    chosen[at] = row;
                }
            }
            None => chosen.push(row),
        }
    }
    let wanted = count as usize;
    Ok(if counting_saved {
        chosen
            .iter()
            .take(wanted)
            .filter(|r| !r.offline)
            .map(|r| r.id)
            .collect()
    } else {
        chosen
            .iter()
            .filter(|r| !r.offline)
            .take(wanted)
            .map(|r| r.id)
            .collect()
    })
}

/// Put chapters in the queue in the given order. `restart` also revives paused and
/// failed ones. Returns how many rows changed.
pub(crate) fn insert(
    tx: &Transaction<'_>,
    chapters: &[ChapterId],
    place: Place,
    upscale: bool,
    restart: bool,
) -> Result<usize> {
    if chapters.is_empty() {
        return Ok(0);
    }
    let (low, high): (i64, i64) = tx.query_row(
        "SELECT coalesce(min(priority),0),coalesce(max(priority),0) FROM download WHERE state!='done'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let count = chapters.len() as i64;
    let first = match place {
        Place::Top => high + count,
        Place::Bottom => low - 1,
    };
    // Something the reader asked for by name also moves when it is waiting already.
    let conflict = if restart {
        "DO UPDATE SET state='queued',priority=excluded.priority,upscale=excluded.upscale,attempts=0,ready=excluded.ready,
            owner=NULL,lease=NULL,message=NULL,completed=CASE state WHEN 'done' THEN 0 ELSE completed END,
            bytes=CASE state WHEN 'done' THEN 0 ELSE bytes END,finished=NULL
         WHERE state!='active' AND (state!='queued' OR excluded.priority>priority)"
    } else {
        // A finished job whose chapter was deleted since does not stand in the way.
        "DO UPDATE SET state='queued',priority=excluded.priority,upscale=excluded.upscale,attempts=0,ready=excluded.ready,
            owner=NULL,lease=NULL,message=NULL,completed=0,bytes=0,finished=NULL WHERE state='done'"
    };
    let sql = format!(
        "INSERT INTO download(chapter,state,priority,upscale,added,ready)
         SELECT c.id,'queued',?2,?3,unixepoch(),coalesce((
            SELECT CAST(value AS INTEGER) FROM setting
            WHERE key='downloads/wait/'||m.source AND CAST(value AS INTEGER)>unixepoch()
         ),0) FROM chapter c JOIN manga m ON m.id=c.manga
         WHERE c.id=?1 AND NOT c.offline AND m.source!=0 ON CONFLICT(chapter) {conflict}"
    );
    let mut stmt = tx.prepare_cached(&sql)?;
    let mut changed = 0;
    for (n, chapter) in chapters.iter().enumerate() {
        changed += stmt.execute(params![chapter.0, first - n as i64, upscale])?;
    }
    Ok(changed)
}

/// Take the next job allowed by the limits, or one whose worker died. A paused
/// chapter can already be queued again while its old local worker is unwinding.
pub(crate) fn claim(
    tx: &Transaction<'_>,
    owner: &str,
    workers: u32,
    per_source: u32,
    now: Timestamp,
    running: &[ChapterId],
) -> Result<Option<Claim>> {
    let exclude = (!running.is_empty()).then(|| json(running));
    // On waking from sleep, our own jobs may not have renewed their leases yet.
    tx.prepare_cached(
        "UPDATE download SET state='queued',lease=NULL,owner=NULL WHERE state='active' AND lease<?1
         AND (?2 IS NULL OR chapter NOT IN (SELECT value FROM json_each(?2)))",
    )?
    .execute(params![now.0, exclude])?;
    let found = tx
        .prepare_cached(
            "WITH busy AS MATERIALIZED (
                SELECT m.source FROM download b JOIN chapter c ON c.id=b.chapter JOIN manga m ON m.id=c.manga
                WHERE b.state='active'
             )
             UPDATE download SET state='active',owner=?1,lease=?2+?5,message=NULL,ready=0
             WHERE chapter=(SELECT q.chapter FROM download q JOIN chapter c ON c.id=q.chapter JOIN manga m ON m.id=c.manga
                WHERE q.state='queued' AND q.ready<=?2 AND (SELECT count(*) FROM busy)<?3
                AND (?6 IS NULL OR q.chapter NOT IN (SELECT value FROM json_each(?6)))
                AND m.source NOT IN (SELECT source FROM busy GROUP BY source HAVING count(*)>=?4)
                ORDER BY q.priority DESC,q.chapter LIMIT 1)
             RETURNING chapter,(SELECT manga FROM chapter WHERE id=download.chapter),upscale,attempts,completed,bytes",
        )?
        .query_row(params![owner, now.0, workers, per_source, LEASE, exclude], |r| {
            Ok(Claim {
                chapter: ChapterId(r.get(0)?),
                manga: MangaId(r.get(1)?),
                upscale: r.get(2)?,
                attempts: r.get(3)?,
                completed: r.get(4)?,
                bytes: r.get::<_, i64>(5)? as u64,
            })
        })
        .optional()?;
    Ok(found)
}

/// Keep a claim alive and save its progress. False when the job is no longer ours.
pub(crate) fn renew(
    tx: &Transaction<'_>,
    chapter: ChapterId,
    owner: &str,
    completed: u32,
    bytes: u64,
    now: Timestamp,
) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "UPDATE download SET lease=?3+?6,completed=?4,bytes=?5 WHERE chapter=?1 AND owner=?2 AND state='active'",
        )?
        .execute(params![
            chapter.0,
            owner,
            now.0,
            completed,
            bytes as i64,
            LEASE
        ])?
        == 1)
}

/// How a job ended.
pub(crate) enum Outcome<'a> {
    Done,
    /// Interrupted through no fault of its own: back in line, nothing counted.
    Released,
    Failed(&'a Error),
}
/// Four waits between five consecutive failures.
const WAITS: [i64; 4] = [5, 30, 300, 1800];

fn wait(error: &Error, failures: u32) -> i64 {
    let step = (failures as usize).min(WAITS.len() - 1);
    if error.kind() != ErrorKind::RateLimited {
        return WAITS[step];
    }
    let retry_after = error
        .args()
        .iter()
        .find(|(name, _)| *name == "seconds")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .unwrap_or_default();
    retry_after.max([60, 120, 300, 1800][step])
}
/// Whether the same request may work later without the reader doing anything.
fn worth_retrying(kind: ErrorKind) -> bool {
    kind.is_transient() || matches!(kind, ErrorKind::Corrupt | ErrorKind::Conflict)
}

/// Returns the new state, or nothing when the reader took the job away meanwhile.
pub(crate) fn settle(
    tx: &Transaction<'_>,
    claim: &Claim,
    owner: &str,
    outcome: Outcome<'_>,
    (completed, bytes): (u32, u64),
    now: Timestamp,
) -> Result<Option<DownloadState>> {
    let failures = if completed > claim.completed {
        0
    } else {
        claim.attempts
    };
    let mut source_wait = None;
    let (state, attempts, ready, message) = match outcome {
        Outcome::Done => (DownloadState::Done, 0, 0, None),
        Outcome::Released => (DownloadState::Queued, claim.attempts, 0, None),
        Outcome::Failed(e) => {
            let again = worth_retrying(e.kind()) && (failures as usize) < WAITS.len();
            let ready = now.0.saturating_add(wait(e, failures));
            match e.kind() {
                ErrorKind::RateLimited => source_wait = Some((DownloadState::Queued, ready)),
                ErrorKind::Challenge => source_wait = Some((DownloadState::Paused, 0)),
                _ => {}
            }
            // The queue stores a key, not its formatting arguments.
            let key = if e.args().is_empty() {
                e.message_key()
            } else {
                e.kind().message_key()
            };
            let text = format!("{key}\n{e}");
            let text: String = text.chars().take(600).collect();
            if again {
                (DownloadState::Queued, failures + 1, ready, Some(text))
            } else {
                (DownloadState::Failed, failures + 1, 0, Some(text))
            }
        }
    };
    let changed = tx
        .prepare_cached(
            "UPDATE download SET state=?3,ready=?4,finished=CASE ?3 WHEN 'done' THEN ?5 END,message=?6,attempts=?7,
                owner=NULL,lease=NULL,completed=?8,bytes=?9
             WHERE chapter=?1 AND owner=?2 AND state='active'",
        )?
        .execute(params![
            claim.chapter.0,
            owner,
            state.as_str(),
            ready,
            now.0,
            message,
            attempts,
            completed,
            bytes as i64
        ])?;
    if changed == 1 && state == DownloadState::Done {
        tx.prepare_cached(
            "DELETE FROM setting WHERE key='downloads/wait/'||(SELECT source FROM manga WHERE id=?)"
        )?.execute([claim.manga.0])?;
    }
    if changed == 1
        && let Some((state, until)) = source_wait
    {
        let source: i64 = tx.query_row(
            "SELECT source FROM manga WHERE id=?",
            [claim.manga.0],
            |r| r.get(0),
        )?;
        if state == DownloadState::Queued {
            // The site's wait outlives the job that encountered it, even if the
            // reader removes it from the queue before new chapters arrive.
            tx.execute(
                "INSERT INTO setting(key,value) VALUES('downloads/wait/'||?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE CAST(value AS INTEGER)<?2",
                params![source, until],
            )?;
        }
        tx.execute(
            "UPDATE download SET state=?1,ready=max(ready,?2),
                message=CASE WHEN ?1='paused' THEN 'error-challenge' ELSE message END
             WHERE state='queued' AND chapter IN (
                SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=?3)",
            params![state.as_str(), until, source],
        )?;
    }
    Ok((changed == 1).then_some(state))
}

/// Only the site check, never the reader, set this pause. Retry the chapter
/// that met the challenge as well as the ones that were waiting behind it.
pub(crate) fn checked(tx: &Transaction<'_>, source: SourceId) -> Result<usize> {
    Ok(tx.execute(
        "UPDATE download SET state='queued',message=NULL
         WHERE ((state='paused' AND message='error-challenge')
            OR (state='failed' AND message LIKE 'error-challenge'||char(10)||'%'))
           AND chapter IN (SELECT c.id FROM chapter c JOIN manga m ON m.id=c.manga WHERE m.source=?)",
        [source.0],
    )?)
}

/// Apply a control and return the chapters it touched.
pub(crate) fn control(
    tx: &Transaction<'_>,
    target: &Target,
    control: Control,
) -> Result<Vec<ChapterId>> {
    let (filter, value) = target.filter();
    let sql = match control {
        Control::Pause => format!(
            "UPDATE download SET state='paused',owner=NULL,lease=NULL,message=NULL
             WHERE (state IN ('queued','active') OR (state='paused' AND message='error-challenge'))
               AND {filter} RETURNING chapter"
        ),
        Control::ResumePaused => format!(
            "UPDATE download SET state='queued',attempts=0,ready=0,message=NULL
             WHERE state='paused' AND {filter} RETURNING chapter"
        ),
        Control::Resume => format!(
            "UPDATE download SET state='queued',owner=NULL,lease=NULL,attempts=0,ready=0,message=NULL
             WHERE (state IN ('paused','failed') OR (state='queued' AND ready>0)) AND {filter} RETURNING chapter"
        ),
        Control::Cancel => {
            format!("DELETE FROM download WHERE state!='done' AND {filter} RETURNING chapter")
        }
        Control::ClearDone => {
            format!("DELETE FROM download WHERE state='done' AND {filter} RETURNING chapter")
        }
        Control::Top | Control::Bottom => {
            let touched: Vec<ChapterId> = tx
                .prepare(&format!(
                    "SELECT chapter FROM download WHERE state!='done' AND {filter} ORDER BY priority DESC,chapter"
                ))?
                .query_map([value], |r| Ok(ChapterId(r.get(0)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut order = order(tx)?;
            let moving: HashSet<_> = touched.iter().copied().collect();
            order.retain(|c| !moving.contains(c));
            let at = if control == Control::Top { 0 } else { order.len() };
            order.splice(at..at, touched.iter().copied());
            renumber(tx, &order)?;
            return Ok(touched);
        }
    };
    Ok(tx
        .prepare(&sql)?
        .query_map([value], |r| Ok(ChapterId(r.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn order(tx: &Transaction<'_>) -> Result<Vec<ChapterId>> {
    Ok(tx
        .prepare_cached(
            "SELECT chapter FROM download WHERE state!='done' ORDER BY priority DESC,chapter",
        )?
        .query_map([], |r| Ok(ChapterId(r.get(0)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
fn renumber(tx: &Transaction<'_>, order: &[ChapterId]) -> Result<()> {
    let mut stmt =
        tx.prepare_cached("UPDATE download SET priority=?2 WHERE chapter=?1 AND priority!=?2")?;
    for (n, chapter) in order.iter().enumerate() {
        stmt.execute(params![chapter.0, (order.len() - n) as i64])?;
    }
    Ok(())
}
/// Give the listed jobs the listed order. They share out the places they already hold,
/// so jobs that are not mentioned stay where they are.
pub(crate) fn arrange(tx: &Transaction<'_>, wanted: &[ChapterId]) -> Result<()> {
    let mut order = order(tx)?;
    let mut fixed: HashSet<_> = order.iter().copied().collect();
    let next: Vec<_> = wanted.iter().copied().filter(|c| fixed.remove(c)).collect();
    let moving = order.iter_mut().filter(|c| !fixed.contains(c));
    for (slot, chapter) in moving.zip(next) {
        *slot = chapter;
    }
    renumber(tx, &order)
}

/// Counts for the progress bar, without reading names, messages or entire jobs.
pub(crate) fn groups(db: &Connection) -> Result<(Vec<crate::progress::Group>, Option<Timestamp>)> {
    let mut statement = db.prepare_cached(
        "SELECT c.manga,q.state,CASE WHEN q.state='active' THEN q.chapter END AS active_id,
            count(*),count(c.pages),coalesce(sum(c.pages),0),coalesce(sum(min(q.completed,c.pages)),0),
            sum(q.bytes),sum(q.completed),sum(CASE WHEN q.completed>0 THEN q.bytes ELSE 0 END),min(q.ready),
            CASE WHEN q.state='active' AND q.owner GLOB (?1||'-*') THEN q.lease END
         FROM download q CROSS JOIN chapter c ON c.id=q.chapter
         GROUP BY c.manga,q.state,active_id
         ORDER BY q.state='done',CASE WHEN q.state='done' THEN -coalesce(max(q.finished),0) END,
            max(q.priority) DESC,min(q.chapter)",
    )?;
    let mut rows = statement.query([std::process::id()])?;
    let mut groups = Vec::new();
    let mut lease = None;
    while let Some(r) = rows.next()? {
        lease = lease.max(r.get::<_, Option<i64>>(11)?);
        groups.push(crate::progress::Group {
            manga: MangaId(r.get(0)?),
            state: r.get::<_, String>(1)?.parse()?,
            active: r.get::<_, Option<i64>>(2)?.map(ChapterId),
            count: r.get(3)?,
            known: r.get(4)?,
            pages: r.get(5)?,
            pages_done: r.get(6)?,
            bytes: r.get::<_, i64>(7)? as u64,
            completed: r.get::<_, i64>(8)? as u64,
            measured_bytes: r.get::<_, i64>(9)? as u64,
            ready: Timestamp(r.get::<_, i64>(10)?.max(0)),
        });
    }
    Ok((groups, lease.map(Timestamp)))
}

/// Every job, running and waiting ones first, in the order they will be done.
pub(crate) fn list(db: &Connection) -> Result<(Vec<Download>, Option<Timestamp>)> {
    let mut lease = None;
    let rows = db
        .prepare_cached(
            "SELECT q.chapter,c.manga,m.source,m.title,c.title,q.state,q.priority,q.attempts,q.ready,q.completed,
                c.pages,q.bytes,q.upscale,q.message,c.progress,
                CASE WHEN q.state='active' AND q.owner GLOB (?1||'-*') THEN q.lease END
             FROM download q JOIN chapter c ON c.id=q.chapter JOIN manga m ON m.id=c.manga
             ORDER BY q.state='done',CASE WHEN q.state='done' THEN -coalesce(q.finished,0) END,q.priority DESC,q.chapter",
        )?
        .query_map([std::process::id()], |r| {
            lease = lease.max(r.get::<_, Option<i64>>(15)?);
            let ready: i64 = r.get(8)?;
            Ok((
                r.get::<_, String>(5)?,
                Download {
                    chapter: ChapterId(r.get(0)?),
                    manga: MangaId(r.get(1)?),
                    source: SourceId(r.get(2)?),
                    title: r.get(3)?,
                    chapter_title: r.get(4)?,
                    state: DownloadState::Queued,
                    priority: r.get(6)?,
                    attempts: r.get(7)?,
                    ready: (ready > 0).then_some(Timestamp(ready)),
                    completed: r.get(9)?,
                    pages: r.get(10)?,
                    bytes: r.get::<_, i64>(11)? as u64,
                    upscale: r.get(12)?,
                    error: r.get(13)?,
                    progress: r.get(14)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let downloads = rows
        .into_iter()
        .map(|(state, mut row)| {
            row.state = state.parse()?;
            Ok(row)
        })
        .collect::<Result<_>>()?;
    Ok((downloads, lease.map(Timestamp)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use sumiya_database::Database;

    /// Title 1 of source 41 with chapters 1 to 4 (4 is the oldest), title 2 of source
    /// 42 with chapter 5.
    fn profile() -> (tempfile::TempDir, Database) {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        db.write(|tx| {
            tx.execute_batch(
                "INSERT INTO manga(id,package,source,url,title) VALUES(1,'a',41,'a','A'),(2,'b',42,'b','B'),(3,'local',0,'c:/x','L');
                 INSERT INTO chapter(id,manga,url,title,position,finished,offline,number,volume) VALUES
                    (1,1,'a','4',0,0,0,4,2),(2,1,'b','3',1,0,1,3,2),(3,1,'c','2',2,0,0,2,1),(4,1,'d','1',3,1,0,1,1),
                    (5,2,'e','1',0,0,0,1,NULL),(6,3,'c:/x','L',0,0,1,NULL,NULL);",
            )?;
            Ok(())
        })
        .unwrap();
        (dir, db)
    }
    fn ids(list: &[i64]) -> Vec<ChapterId> {
        list.iter().map(|n| ChapterId(*n)).collect()
    }
    fn add(db: &Database, pick: &Pick, place: Place) -> usize {
        let restart = !matches!(
            pick,
            Pick::Missing(_) | Pick::Unread(_) | Pick::NextUnread { .. }
        );
        let chapters = db.read(|c| select(c, pick)).unwrap();
        db.write(|tx| insert(tx, &chapters, place, false, restart))
            .unwrap()
    }
    fn next(db: &Database, owner: &str) -> Option<i64> {
        db.write(|tx| claim(tx, owner, 8, 1, Timestamp::now(), &[]))
            .unwrap()
            .map(|c| c.chapter.0)
    }
    fn act(db: &Database, target: Target, what: Control) -> Vec<i64> {
        let done = db.write(|tx| control(tx, &target, what)).unwrap();
        done.into_iter().map(|c| c.0).collect()
    }
    fn waiting(db: &Database) -> Vec<i64> {
        db.write(order).unwrap().into_iter().map(|c| c.0).collect()
    }

    #[test]
    fn picks() {
        let (_dir, db) = profile();
        let manga = MangaId(1);
        for (pick, expected) in [
            (Pick::Title(manga), vec![4, 3, 1]),
            (Pick::Unread(manga), vec![3, 1]),
            (
                Pick::Range {
                    manga,
                    from: 4.,
                    to: 1.5,
                },
                vec![3, 1],
            ),
            (Pick::Volume { manga, volume: 2. }, vec![1]),
            (Pick::NextUnread { manga, count: 1 }, vec![3]),
            (Pick::Chapters(ids(&[1, 2, 1, 4, 99])), vec![1, 4]),
        ] {
            assert_eq!(
                db.read(|c| select(c, &pick)).unwrap(),
                ids(&expected),
                "{pick:?}"
            );
        }
        // Local chapters have nothing to download.
        assert_eq!(add(&db, &Pick::Chapters(ids(&[6])), Place::Top), 0);
    }

    #[test]
    fn whole_title_downloads_skip_hidden_chapters() {
        let (_dir, db) = profile();
        db.write(|tx| Ok(tx.execute("UPDATE chapter SET hidden=1 WHERE id=3", [])?))
            .unwrap();
        let manga = MangaId(1);
        for (pick, expected) in [
            (Pick::Title(manga), vec![4, 1]),
            (Pick::Missing(manga), vec![4, 1]),
            (Pick::Unread(manga), vec![1]),
            (Pick::NextUnread { manga, count: 1 }, vec![1]),
        ] {
            assert_eq!(db.read(|c| select(c, &pick)).unwrap(), ids(&expected));
        }
    }

    #[test]
    fn one_group_per_number() {
        let (_dir, db) = profile();
        db.write(|tx| {
            tx.execute_batch(
                "DELETE FROM chapter;
                 INSERT INTO chapter(id,manga,url,position,number,scanlator,finished,visited,offline) VALUES
                    (10,1,'1x',9,1,'X',1,5,0),(11,1,'1y',8,1,'Y',0,NULL,0),
                    (12,1,'2x',7,2,'X',0,NULL,0),(13,1,'2y',6,2,'Y',0,NULL,0),
                    (14,1,'3y',5,3,'Y',0,NULL,1),(15,1,'3x',4,3,'X',0,NULL,0),
                    (16,1,'4z',3,4,'Z',0,NULL,0),(17,1,'extra',2,NULL,NULL,0,NULL,0),(18,1,'5x',1,5,'X',0,NULL,0);
                 INSERT INTO excluded_scanlator VALUES(1,'Z');",
            )?;
            Ok(())
        })
        .unwrap();
        let next = |count, saved| {
            db.read(|c| next_unread(c, MangaId(1), count, saved))
                .unwrap()
        };
        // 1 was read from another group, 3 is saved, 4 comes from a group left out.
        assert_eq!(next(3, false), ids(&[12, 17, 18]));
        // Keeping three ahead: 2, 3 (here already) and the extra.
        assert_eq!(next(3, true), ids(&[12, 17]));
    }

    #[test]
    fn unread_batch_and_controls_preserve_offline_files() {
        let (_dir, db) = profile();
        assert_eq!(add(&db, &Pick::Unread(MangaId(1)), Place::Bottom), 2);
        assert_eq!(next(&db, "first"), Some(3));
        act(&db, Target::All, Control::Pause);
        assert_eq!(add(&db, &Pick::Unread(MangaId(1)), Place::Bottom), 0);
        assert_eq!(next(&db, "second"), None);
        act(&db, Target::All, Control::Resume);
        assert_eq!(next(&db, "second"), Some(3));
        db.write(|tx| {
            tx.execute_batch("UPDATE download SET state='done',completed=3 WHERE chapter=3; UPDATE chapter SET offline=1,pages=3 WHERE id=3;")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(act(&db, Target::All, Control::ClearDone), [3]);
        assert_eq!(waiting(&db), [1]);
        let saved: i64 = db
            .read(|c| {
                Ok(c.query_row(
                    "SELECT count(*) FROM chapter WHERE offline AND manga=1",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(saved, 2);
    }

    #[test]
    fn queue_persists_and_serializes_a_source() {
        let (dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3, 5])), Place::Bottom);
        act(&db, Target::Chapters(ids(&[3])), Control::Top);
        act(&db, Target::Chapters(ids(&[5])), Control::Pause);
        let other = Database::open(&dir.path().join("reader.sqlite")).unwrap();
        assert_eq!(next(&other, "first"), Some(3));
        assert_eq!(next(&db, "second"), None);
        act(&db, Target::Source(SourceId(42)), Control::Resume);
        assert_eq!(next(&db, "second"), Some(5));
        // The worker called "first" has died.
        db.write(|tx| Ok(tx.execute("UPDATE download SET lease=0 WHERE owner='first'", [])?))
            .unwrap();
        assert_eq!(next(&db, "third"), Some(3));
        let late = db
            .write(|tx| renew(tx, ChapterId(3), "first", 9, 9, Timestamp::now()))
            .unwrap();
        assert!(!late);
        act(&db, Target::Title(MangaId(1)), Control::Cancel);
        assert_eq!(next(&other, "last"), None);
        add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom);
        assert_eq!(next(&other, "last"), Some(1));
    }

    #[test]
    fn resuming_does_not_replace_a_worker_that_is_still_stopping() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3])), Place::Bottom);
        let now = Timestamp::now();
        let take = |owner: &str, running: &[ChapterId]| {
            db.write(|tx| claim(tx, owner, 2, 2, now, running))
                .unwrap()
                .unwrap()
        };
        let old = take("old", &[]);
        act(&db, Target::Chapters(ids(&[1])), Control::Pause);
        act(&db, Target::Chapters(ids(&[1])), Control::Resume);
        assert_eq!(take("other", &[old.chapter]).chapter, ChapterId(3));
        let new = take("new", &[]);
        assert_eq!(old.chapter, new.chapter);
        db.write(|tx| renew(tx, new.chapter, "new", 2, 35, now))
            .unwrap();
        let late = db
            .write(|tx| settle(tx, &old, "old", Outcome::Done, (9, 800), now))
            .unwrap();
        assert_eq!(late, None);
        let row = db.read(list).unwrap().0.remove(0);
        assert_eq!(
            (row.state, row.completed, row.bytes),
            (DownloadState::Active, 2, 35)
        );
    }

    #[test]
    fn limits() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3, 4, 5])), Place::Bottom);
        let take = |workers, per_source| {
            db.write(|tx| claim(tx, "w", workers, per_source, Timestamp::now(), &[]))
                .unwrap()
                .map(|c| c.chapter.0)
        };
        assert_eq!(take(8, 2), Some(1));
        assert_eq!(take(8, 2), Some(3));
        // The third of the same source gives way to another source.
        assert_eq!(take(8, 2), Some(5));
        assert_eq!(take(3, 9), None);
        assert_eq!(take(4, 9), Some(4));
    }

    #[test]
    fn a_site_asking_for_a_pause_or_a_check_is_left_alone() {
        for kind in [ErrorKind::RateLimited, ErrorKind::Challenge] {
            let (_dir, db) = profile();
            add(&db, &Pick::Chapters(ids(&[1, 3, 5])), Place::Bottom);
            let take = |now| {
                db.write(|tx| claim(tx, "w", 3, 1, Timestamp(now), &[]))
                    .unwrap()
            };
            let first = take(100).unwrap();
            let e = Error::new(kind, "wait").arg("seconds", 120);
            db.write(|tx| settle(tx, &first, "w", Outcome::Failed(&e), (0, 0), Timestamp(100)))
                .unwrap();
            let free = take(101).unwrap();
            assert_eq!(free.chapter, ChapterId(5));
            db.write(|tx| settle(tx, &free, "w", Outcome::Done, (1, 10), Timestamp(102)))
                .unwrap();
            assert!(take(219).is_none());
            let other = db.read(list).unwrap().0.remove(1);
            assert_eq!((other.chapter, other.attempts), (ChapterId(3), 0));
            if kind == ErrorKind::RateLimited {
                assert_eq!(other.ready, Some(Timestamp(220)));
                assert_eq!(take(220).unwrap().chapter, first.chapter);
            } else {
                assert_eq!(other.state, DownloadState::Paused);
                assert!(take(10_000).is_none());
            }
        }
    }

    #[test]
    fn a_successful_check_releases_only_jobs_waiting_for_that_site() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3, 4, 5])), Place::Bottom);
        act(&db, Target::Chapters(ids(&[4])), Control::Pause);
        let now = Timestamp::now();
        let challenge = Error::new(ErrorKind::Challenge, "check");
        for _ in 0..2 {
            db.write(|tx| {
                let job = claim(tx, "w", 2, 1, now, &[])?.unwrap();
                settle(tx, &job, "w", Outcome::Failed(&challenge), (0, 0), now)
            })
            .unwrap();
        }
        let (rows, _) = db.read(list).unwrap();
        assert_eq!(rows[1].error.as_deref(), Some("error-challenge"));
        assert_eq!(db.write(|tx| checked(tx, SourceId(41))).unwrap(), 2);
        let (rows, _) = db.read(list).unwrap();
        assert_eq!(rows[0].state, DownloadState::Queued);
        assert_eq!(rows[1].state, DownloadState::Queued);
        assert!(rows[1].error.is_none());
        assert_eq!(rows[2].state, DownloadState::Paused);
        assert_eq!(rows[3].state, DownloadState::Failed);
    }

    #[test]
    fn a_sleeping_worker_keeps_its_job_when_another_worker_wakes_first() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3, 5])), Place::Bottom);
        let now = Timestamp(1);
        let later = Timestamp(LEASE + 2);
        db.write(|tx| {
            let mine = claim(tx, "asleep", 2, 1, now, &[])?.unwrap();
            let other = claim(tx, "awake", 2, 1, later, &[mine.chapter])?.unwrap();
            assert_eq!(other.chapter, ChapterId(5));
            assert!(renew(tx, mine.chapter, "asleep", 1, 10, later)?);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn automatic_additions_respect_a_site_wait_even_after_cancelling_the_original_job() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom);
        let now = Timestamp::now();
        let error = Error::new(ErrorKind::RateLimited, "wait").arg("seconds", 3600);
        db.write(|tx| {
            let job = claim(tx, "w", 2, 1, now, &[])?.unwrap();
            settle(tx, &job, "w", Outcome::Failed(&error), (0, 0), now)?;
            control(tx, &Target::All, Control::Cancel)?;
            insert(tx, &ids(&[3, 5]), Place::Bottom, false, false)?;
            assert_eq!(
                claim(tx, "w", 2, 1, now, &[])?.unwrap().chapter,
                ChapterId(5)
            );
            assert!(claim(tx, "w", 2, 1, now, &[])?.is_none());
            assert_eq!(list(tx)?.0[0].ready, Some(Timestamp(now.0 + 3600)));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_successful_retry_lifts_the_site_wait_for_new_chapters() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom);
        let now = Timestamp::now();
        db.write(|tx| {
            let job = claim(tx, "w", 1, 1, now, &[])?.unwrap();
            let error = Error::new(ErrorKind::RateLimited, "wait").arg("seconds", 80_000);
            settle(tx, &job, "w", Outcome::Failed(&error), (0, 0), now)?;
            control(tx, &Target::All, Control::Resume)?;
            let again = claim(tx, "w", 1, 1, now, &[])?.unwrap();
            settle(tx, &again, "w", Outcome::Done, (1, 20), now)?;
            insert(tx, &ids(&[3]), Place::Bottom, false, false)?;
            assert_eq!(
                claim(tx, "w", 1, 1, now, &[])?.unwrap().chapter,
                ChapterId(3)
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn resuming_paused_jobs_does_not_retry_failures_or_skip_waits() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1, 3, 5])), Place::Bottom);
        db.write(|tx| {
            Ok(tx.execute_batch(
                "UPDATE download SET state='failed' WHERE chapter=1;
             UPDATE download SET ready=500 WHERE chapter=3;
             UPDATE download SET state='paused' WHERE chapter=5;",
            )?)
        })
        .unwrap();
        assert_eq!(act(&db, Target::All, Control::ResumePaused), [5]);
        let (rows, _) = db.read(list).unwrap();
        assert_eq!(rows[0].state, DownloadState::Failed);
        assert_eq!(rows[1].ready, Some(Timestamp(500)));
        assert_eq!(rows[2].state, DownloadState::Queued);
    }

    #[test]
    fn interruptions_that_leave_more_pages_do_not_exhaust_the_retries() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom);
        let mut now = Timestamp(100);
        for pages in 1..=6 {
            let job = db
                .write(|tx| claim(tx, "w", 1, 1, now, &[]))
                .unwrap()
                .unwrap();
            let e = Error::new(ErrorKind::Network, "line dropped");
            let state = db
                .write(|tx| settle(tx, &job, "w", Outcome::Failed(&e), (pages, 90), now))
                .unwrap();
            assert_eq!(state, Some(DownloadState::Queued));
            now.0 += 5;
        }
        let job = db
            .write(|tx| claim(tx, "w", 1, 1, now, &[]))
            .unwrap()
            .unwrap();
        assert_eq!(job.completed, 6);
        assert_eq!(
            db.write(|tx| settle(tx, &job, "w", Outcome::Done, (7, 100), now))
                .unwrap(),
            Some(DownloadState::Done)
        );
    }

    #[test]
    fn failures_wait_longer_and_give_up() {
        let (_dir, db) = profile();
        add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom);
        let mut now = Timestamp::now();
        let e = Error::new(ErrorKind::Network, "no answer");
        let mut waits = Vec::new();
        loop {
            let job = db
                .write(|tx| claim(tx, "w", 1, 1, now, &[]))
                .unwrap()
                .unwrap();
            let state = db
                .write(|tx| settle(tx, &job, "w", Outcome::Failed(&e), (2, 120), now))
                .unwrap()
                .unwrap();
            if state == DownloadState::Failed {
                break;
            }
            let row = db.read(list).unwrap().0.remove(0);
            assert_eq!((row.completed, row.bytes), (2, 120));
            assert!(
                db.write(|tx| claim(tx, "w", 1, 1, now, &[]))
                    .unwrap()
                    .is_none()
            );
            waits.push(row.ready.unwrap().0 - now.0);
            now = row.ready.unwrap();
        }
        assert_eq!(waits, [5, 30, 300, 1800]);
        let row = db.read(list).unwrap().0.remove(0);
        assert_eq!(row.error.as_deref(), Some("error-network\nno answer"));
        assert_eq!(act(&db, Target::All, Control::Resume), [1]);
        // What will not change by waiting fails at once.
        let job = db
            .write(|tx| claim(tx, "w", 1, 1, now, &[]))
            .unwrap()
            .unwrap();
        assert_eq!(job.attempts, 0);
        let gone = Error::new(ErrorKind::NotFound, "gone")
            .key("error-file-missing")
            .arg("path", "/missing");
        let state = db
            .write(|tx| settle(tx, &job, "w", Outcome::Failed(&gone), (2, 120), now))
            .unwrap();
        assert_eq!(state, Some(DownloadState::Failed));
        let row = db.read(list).unwrap().0.remove(0);
        assert_eq!(row.error.as_deref(), Some("error-not-found\ngone"));
        // An interruption is not a failure.
        act(&db, Target::All, Control::Resume);
        let job = db
            .write(|tx| claim(tx, "w", 1, 1, now, &[]))
            .unwrap()
            .unwrap();
        db.write(|tx| {
            settle(
                tx,
                &job,
                "w",
                Outcome::Released,
                (job.completed, job.bytes),
                now,
            )
        })
        .unwrap();
        let row = db.read(list).unwrap().0.remove(0);
        assert_eq!((row.state, row.attempts), (DownloadState::Queued, 0));
    }

    #[test]
    fn asking_again() {
        let (_dir, db) = profile();
        add(&db, &Pick::Title(MangaId(1)), Place::Bottom);
        assert_eq!(waiting(&db), [4, 3, 1]);
        // "Download now" moves what is waiting already; asking politely does not.
        add(&db, &Pick::Chapters(ids(&[1])), Place::Top);
        assert_eq!(waiting(&db), [1, 4, 3]);
        assert_eq!(add(&db, &Pick::Chapters(ids(&[1])), Place::Bottom), 0);
        add(&db, &Pick::Chapters(ids(&[5])), Place::Top);
        assert_eq!(waiting(&db), [5, 1, 4, 3]);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]
        #[test]
        fn moving_never_loses_a_job(moves in proptest::collection::vec((0..4u8, proptest::sample::subsequence(vec![1i64, 3, 4, 5], 1..=4)), 1..8)) {
            let (_dir, db) = profile();
            add(&db, &Pick::Chapters(ids(&[1, 3, 4, 5])), Place::Bottom);
            let mut model = vec![1i64, 3, 4, 5];
            for (kind, chosen) in moves {
                match kind {
                    0 | 1 => {
                        let what = if kind == 0 { Control::Top } else { Control::Bottom };
                        act(&db, Target::Chapters(ids(&chosen)), what);
                        let (mut moved, rest): (Vec<i64>, Vec<i64>) = model.iter().partition(|c| chosen.contains(c));
                        model = if kind == 0 { moved.extend(rest); moved } else { [rest, moved].concat() };
                    }
                    _ => {
                        let mut wanted = chosen.clone();
                        if kind == 3 { wanted.reverse(); }
                        db.write(|tx| arrange(tx, &ids(&wanted))).unwrap();
                        let mut next = wanted.iter();
                        for slot in &mut model {
                            if chosen.contains(slot) { *slot = *next.next().unwrap(); }
                        }
                    }
                }
                prop_assert_eq!(waiting(&db), model.clone());
            }
        }
    }
}
