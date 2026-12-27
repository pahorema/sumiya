//! Looking for new chapters of the titles in the library.
use crate::{Library, row};
use futures_util::{StreamExt, stream};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use sumiya_core::{
    ChapterId, Ctl, Error, ErrorKind, Event, MangaId, Publication, ReadingState, Result,
    SourceGateway, SourceId, SourceManga, Timestamp, UpdateSettings, ensure,
};
use sumiya_database::{Connection, params};

/// Which titles to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateScope {
    /// What the settings ask for, and not before its time. For the scheduler.
    Due,
    /// What the settings ask for, now.
    Library,
    Category(String),
    /// Exactly these, whatever the settings say.
    Titles(Vec<MangaId>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueTitle {
    pub manga: MangaId,
    pub source: SourceId,
    pub title: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChapters {
    pub manga: MangaId,
    pub title: String,
    /// Newest first.
    pub chapters: Vec<ChapterId>,
}
#[derive(Clone, Debug, Default)]
pub struct UpdateReport {
    pub checked: u32,
    /// Successful lookups, including titles without new chapters. A cancelled
    /// update must not clear problems for titles it never reached.
    pub checked_titles: Vec<MangaId>,
    pub new: Vec<NewChapters>,
    pub failed: Vec<(DueTitle, Error)>,
    /// Titles whose source is not installed, turned off, or stopped answering.
    pub skipped: Vec<DueTitle>,
    /// Stopped before the end.
    pub cancelled: bool,
}
impl UpdateReport {
    pub fn found(&self) -> u32 {
        self.new.iter().map(|n| n.chapters.len() as u32).sum()
    }
}
/// How hard to press the sources.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdatePace {
    /// Sources asked at the same time. Titles of one source always go one by one.
    pub sources: usize,
    /// Between two titles of one source.
    pub pause: Duration,
    /// Failures in a row after which a source is left alone.
    pub patience: u32,
}
impl Default for UpdatePace {
    fn default() -> Self {
        Self {
            sources: 6,
            pause: Duration::from_millis(400),
            patience: 5,
        }
    }
}

fn plan(
    db: &Connection,
    scope: &UpdateScope,
    settings: &UpdateSettings,
    now: Timestamp,
) -> Result<Vec<DueTitle>> {
    let due = |r: &sumiya_database::Row<'_>| {
        Ok(DueTitle {
            manga: MangaId(r.get(0)?),
            source: SourceId(r.get(1)?),
            title: r.get(2)?,
        })
    };
    if let UpdateScope::Titles(ids) = scope {
        return row::collect(
            db,
            "SELECT id,source,title FROM manga WHERE source!=0 AND id IN (SELECT value FROM json_each(?))
             ORDER BY coalesce(refreshed,0),id",
            [row::manga_ids(ids)],
            due,
        );
    }
    let category = match scope {
        UpdateScope::Category(name) => Some(name.as_str()),
        _ => None,
    };
    // A little early is fine: the scheduler does not wake up on the second.
    let before = match scope {
        UpdateScope::Due => now.0 - i64::from(settings.library_hours) * 3600 + 600,
        _ => i64::MAX,
    };
    row::collect(
        db,
        "SELECT m.id,m.source,m.title FROM manga m JOIN manga_stat t ON t.manga=m.id
         WHERE m.source!=0 AND m.favorite=1
           AND (?1 IS NULL OR m.id IN (SELECT manga FROM membership WHERE name=?1))
           AND coalesce(m.refreshed,0)<=?2
           AND NOT (?3 AND t.total>0 AND m.publication IN (?4,?5))
           AND NOT (?6 AND t.unread>0)
           AND NOT (?7 AND m.state!=?8)
           AND m.state!=?9
         ORDER BY coalesce(m.refreshed,0),m.id",
        params![
            category,
            before,
            settings.skip_completed,
            Publication::Completed.code(),
            Publication::Cancelled.code(),
            settings.skip_unread,
            settings.only_reading,
            ReadingState::Reading.code(),
            ReadingState::Dropped.code()
        ],
        due,
    )
}

struct Lock(Library);
impl Drop for Lock {
    fn drop(&mut self) {
        self.0.0.updating.store(false, Ordering::Release);
    }
}

impl Library {
    /// The titles an update would look at now, longest unchecked first.
    pub fn update_plan(
        &self,
        scope: &UpdateScope,
        settings: &UpdateSettings,
    ) -> Result<Vec<DueTitle>> {
        if *scope == UpdateScope::Due && settings.library_hours == 0 {
            return Ok(Vec::new());
        }
        self.read(|db| plan(db, scope, settings, Timestamp::now()))
    }
    pub fn is_updating(&self) -> bool {
        self.0.updating.load(Ordering::Acquire)
    }

    /// Ask the sources for new chapters. One update runs at a time; a second one fails
    /// with [`ErrorKind::Busy`]. A title that fails does not stop the others, and
    /// cancelling keeps what was already found.
    /// `resume` waits out a temporary offline state; `release` runs before the next
    /// request to the same source, as soon as the new chapters are committed.
    pub async fn run_update<W: Future<Output = bool>, Q: Future<Output = ()>>(
        &self,
        gateway: Arc<dyn SourceGateway>,
        scope: UpdateScope,
        pace: UpdatePace,
        ctl: &Ctl,
        resume: impl Fn() -> W,
        release: impl Fn(MangaId, &[ChapterId]) -> Q,
    ) -> Result<UpdateReport> {
        ensure!(
            !self.0.updating.swap(true, Ordering::AcqRel),
            Busy,
            "an update is already running"
        );
        let _lock = Lock(self.clone());
        let exec = self.exec().clone();
        let library = self.clone();
        let (plan, offline) = exec
            .disk(ctl, move || {
                let settings = library.0.db.settings()?;
                Ok((
                    library.update_plan(&scope, &settings.updates)?,
                    settings.network.offline,
                ))
            })
            .await?;
        if offline {
            return Err(Error::new(ErrorKind::Offline, "offline mode is on"));
        }
        let total = plan.len() as u32;
        let mut report = UpdateReport::default();
        let mut by_source: HashMap<SourceId, Vec<DueTitle>> = HashMap::new();
        let sources = gateway.sources()?;
        for due in plan {
            if sources.iter().any(|s| s.id == due.source && s.enabled) {
                by_source.entry(due.source).or_default().push(due);
            } else {
                report.skipped.push(due);
            }
        }
        let done = AtomicU32::new(report.skipped.len() as u32);
        let found = AtomicU32::new(0);
        let announce = || {
            self.emit(Event::LibraryUpdate {
                done: done.load(Ordering::Relaxed),
                total,
                found: found.load(Ordering::Relaxed),
            });
        };
        if total > 0 {
            announce();
        }
        let mut queues: Vec<Vec<DueTitle>> = by_source.into_values().collect();
        // The longest queue decides when everything ends, so it starts first.
        queues.sort_by_key(|q| (std::cmp::Reverse(q.len()), q[0].source));
        let mut parts = stream::iter(queues.into_iter().map(|queue| {
            let (gateway, done, found, announce) = (&gateway, &done, &found, &announce);
            let (resume, release) = (&resume, &release);
            async move {
                let mut part = UpdateReport::default();
                let mut failures = 0;
                let mut queue = queue.into_iter();
                while let Some(due) = queue.next() {
                    if ctl.cancel.is_cancelled() {
                        part.cancelled = true;
                        break;
                    }
                    let result = loop {
                        let result = self.update_title(gateway.as_ref(), &due, ctl).await;
                        if result.as_ref().is_err_and(|e| e.kind() == ErrorKind::Offline) {
                            tokio::select! {
                                () = ctl.cancel.cancelled() => break Err(Error::cancelled()),
                                again = resume() => if again { continue; }
                            }
                        }
                        break result;
                    };
                    match result {
                        Ok(chapters) => {
                            failures = 0;
                            part.checked_titles.push(due.manga);
                            if !chapters.is_empty() {
                                found.fetch_add(chapters.len() as u32, Ordering::Relaxed);
                                release(due.manga, &chapters).await;
                                part.new.push(NewChapters { manga: due.manga, title: due.title, chapters });
                            }
                        }
                        Err(e) if e.is_cancelled() => {
                            part.cancelled = true;
                            break;
                        }
                        Err(e) => {
                            tracing::warn!(title = %due.manga, source = %due.source, "update: {e:#}");
                            // A title that is gone says nothing about the source.
                            failures = if e.kind() == ErrorKind::NotFound { 0 } else { failures + 1 };
                            let stop = failures >= pace.patience
                                || matches!(e.kind(), ErrorKind::Challenge | ErrorKind::RateLimited | ErrorKind::Offline);
                            part.failed.push((due, e));
                            if stop {
                                part.skipped.extend(queue.by_ref());
                                done.fetch_add(part.skipped.len() as u32, Ordering::Relaxed);
                            }
                        }
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                    announce();
                    if queue.len() > 0 && !pace.pause.is_zero() {
                        tokio::select! {
                            () = tokio::time::sleep(pace.pause) => {}
                            () = ctl.cancel.cancelled() => {}
                        }
                    }
                }
                part
            }
        }))
        .buffer_unordered(pace.sources.max(1));
        while let Some(part) = parts.next().await {
            report.checked_titles.extend(part.checked_titles);
            report.new.extend(part.new);
            report.failed.extend(part.failed);
            report.skipped.extend(part.skipped);
            report.cancelled |= part.cancelled;
        }
        drop(parts);
        report.checked = report.checked_titles.len() as u32;
        report.new.sort_by(|a, b| a.title.cmp(&b.title));
        if report.found() > 0 {
            self.emit(Event::Library);
        }
        // Everyone who shows a bar learns that it is over.
        self.emit(Event::LibraryUpdate {
            done: total,
            total,
            found: report.found(),
        });
        Ok(report)
    }

    /// Refresh one title from its source. Returns the chapters that are news.
    pub async fn update_title(
        &self,
        gateway: &dyn SourceGateway,
        due: &DueTitle,
        ctl: &Ctl,
    ) -> Result<Vec<ChapterId>> {
        let exec = self.exec().clone();
        let (library, id) = (self.clone(), due.manga);
        let manga = exec.disk(ctl, move || library.manga(id)).await?;
        let details = gateway
            .details(due.source, &SourceManga::from(&manga), ctl)
            .await?;
        // Once the write starts, keep its result even if the update is stopped.
        ctl.check()?;
        let library = self.clone();
        let change = exec
            .disk(&Ctl::new(ctl.priority()), move || {
                library.upsert_details(id, &details)
            })
            .await?;
        Ok(change.released)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Mark, testing::*};
    use std::sync::Mutex;
    use sumiya_core::{
        CancellationToken, Feed, Field, PageArrival, Priority, SourceChapter, SourceDetails,
        SourceInfo, SourcePage,
    };

    #[derive(Default)]
    struct Site {
        /// Running requests by source, and the most there ever were.
        running: Mutex<HashMap<i64, u32>>,
        peak: AtomicU32,
        asked: Mutex<Vec<String>>,
        stop: Option<(CancellationToken, usize)>,
        offline_once: bool,
    }
    #[async_trait::async_trait]
    impl SourceGateway for Site {
        fn sources(&self) -> Result<Vec<SourceInfo>> {
            Ok(vec![info(7, "en"), info(8, "it")])
        }
        async fn list(&self, _: SourceId, _: &Feed, _: u32, _: &Ctl) -> Result<SourcePage> {
            Ok(SourcePage::default())
        }
        async fn details(
            &self,
            source: SourceId,
            manga: &SourceManga,
            ctl: &Ctl,
        ) -> Result<SourceDetails> {
            ctl.check()?;
            {
                let mut running = self.running.lock().unwrap();
                *running.entry(source.0).or_default() += 1;
                self.peak.fetch_max(running[&source.0], Ordering::SeqCst);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
            *self.running.lock().unwrap().get_mut(&source.0).unwrap() -= 1;
            let mut asked = self.asked.lock().unwrap();
            asked.push(manga.url.clone());
            if self.offline_once && asked.len() == 1 {
                return Err(Error::new(ErrorKind::Offline, "window hidden"));
            }
            if let Some((stop, after)) = &self.stop
                && asked.len() == *after
            {
                stop.cancel();
            }
            drop(asked);
            if manga.url.contains("bad") {
                return Err(Error::new(ErrorKind::Network, "no answer"));
            }
            Ok(SourceDetails {
                manga: manga.clone(),
                chapters: vec![chapter("/2", "Ch. 2", 2.), chapter("/1", "Ch. 1", 1.)],
            })
        }
        async fn pages(
            &self,
            _: SourceId,
            _: &SourceChapter,
            _: u32,
            _: u32,
            _: &std::path::Path,
            _: &(dyn Fn(PageArrival) + Send + Sync),
            _: &Ctl,
        ) -> Result<u32> {
            Ok(0)
        }
        async fn cover(&self, _: SourceId, _: &str, _: &Ctl) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        async fn filters(&self, _: SourceId, _: &Ctl) -> Result<Vec<Field>> {
            Ok(Vec::new())
        }
    }
    const FAST: UpdatePace = UpdatePace {
        sources: 4,
        pause: Duration::ZERO,
        patience: 2,
    };

    fn run(t: &Fixture, site: Arc<Site>, scope: UpdateScope, ctl: &Ctl) -> UpdateReport {
        t.exec
            .block_on(
                t.lib
                    .run_update(site, scope, FAST, ctl, || async { false }, |_, _| async {}),
            )
            .unwrap()
    }

    #[test]
    fn the_plan_follows_the_settings() {
        let t = Fixture::new();
        let ids: Vec<_> = (0..6)
            .map(|n| t.title_at(&format!("/{n}"), &format!("T{n}"), &["1"]))
            .collect();
        let all = |change: fn(&mut UpdateSettings)| {
            let mut s = UpdateSettings {
                skip_completed: false,
                ..UpdateSettings::default()
            };
            change(&mut s);
            let mut plan: Vec<_> = t
                .lib
                .update_plan(&UpdateScope::Library, &s)
                .unwrap()
                .iter()
                .map(|d| d.manga)
                .collect();
            plan.sort_unstable();
            plan
        };
        t.lib
            .edit(
                ids[0],
                vec![crate::FieldEdit::Publication(Publication::Completed)],
            )
            .unwrap();
        t.lib
            .edit(
                ids[5],
                vec![crate::FieldEdit::Publication(Publication::Finished)],
            )
            .unwrap();
        t.lib.set_state(&[ids[1]], ReadingState::Reading).unwrap();
        t.lib.set_state(&[ids[2]], ReadingState::Dropped).unwrap();
        t.lib.set_favorite(&[ids[3]], false).unwrap();
        let c = t.lib.chapters(ids[4]).unwrap();
        t.lib.mark(&[c[0].id], Mark::Read).unwrap();
        assert_eq!(all(|_| {}), [ids[0], ids[1], ids[4], ids[5]]);
        assert_eq!(all(|s| s.skip_completed = true), [ids[1], ids[4], ids[5]]);
        assert_eq!(all(|s| s.only_reading = true), [ids[1]]);
        assert_eq!(all(|s| s.skip_unread = true), [ids[4]]);
        let due = |hours| {
            let s = UpdateSettings {
                library_hours: hours,
                ..UpdateSettings::default()
            };
            t.lib.update_plan(&UpdateScope::Due, &s).unwrap().len()
        };
        assert_eq!((due(0), due(12)), (0, 0));
        t.lib
            .database()
            .write(|tx| {
                row::execute(
                    tx,
                    "UPDATE manga SET refreshed=refreshed-13*3600 WHERE id=?",
                    &[&ids[5].0],
                )
            })
            .unwrap();
        assert_eq!((due(12), due(24)), (1, 0));
        t.lib.set_category(&[ids[5]], "Weekend", true).unwrap();
        let settings = UpdateSettings::default();
        assert_eq!(
            t.lib
                .update_plan(&UpdateScope::Category("weekend".into()), &settings)
                .unwrap()
                .len(),
            1
        );
        let chosen = UpdateScope::Titles(vec![ids[2], ids[3]]);
        assert_eq!(t.lib.update_plan(&chosen, &settings).unwrap().len(), 2);
    }

    #[test]
    fn a_temporary_pause_retries_the_same_title_before_going_on() {
        let t = Fixture::new();
        t.title_at("/a", "A", &["1"]);
        t.title_at("/b", "B", &["1"]);
        let site = Arc::new(Site {
            offline_once: true,
            ..Site::default()
        });
        let report = t
            .exec
            .block_on(t.lib.run_update(
                site.clone(),
                UpdateScope::Library,
                FAST,
                &Ctl::new(Priority::Visible),
                || async { true },
                |_, _| async {},
            ))
            .unwrap();
        assert_eq!(report.checked, 2);
        assert_eq!(*site.asked.lock().unwrap(), ["/a", "/a", "/b"]);
    }

    #[test]
    fn each_release_is_handled_before_asking_for_another_title() {
        let t = Fixture::new();
        let first = t.title_at("/a", "A", &["1"]);
        let second = t.title_at("/b", "B", &["1"]);
        let site = Arc::new(Site::default());
        let releases = Mutex::new(Vec::new());
        t.exec
            .block_on(t.lib.run_update(
                site.clone(),
                UpdateScope::Library,
                FAST,
                &Ctl::new(Priority::Visible),
                || async { false },
                |id, _| {
                    releases
                        .lock()
                        .unwrap()
                        .push((id, site.asked.lock().unwrap().len()));
                    std::future::ready(())
                },
            ))
            .unwrap();
        assert_eq!(*releases.lock().unwrap(), [(first, 1), (second, 2)]);
    }

    #[test]
    fn one_title_at_a_time_per_source() {
        let t = Fixture::new();
        for n in 0..5 {
            t.title_of(7, &format!("/a{n}"), &format!("A{n}"), &["1"]);
            t.title_of(8, &format!("/b{n}"), &format!("B{n}"), &["1"]);
        }
        // Not installed, as this gateway sees it.
        t.title_of(9, "/c", "C", &["1"]);
        t.events();
        let site = Arc::new(Site::default());
        let report = run(
            &t,
            site.clone(),
            UpdateScope::Library,
            &Ctl::new(Priority::Background),
        );
        assert_eq!(
            (report.checked, report.found(), report.skipped.len()),
            (10, 10, 1)
        );
        assert!(report.failed.is_empty() && !report.cancelled);
        assert_eq!(site.peak.load(Ordering::SeqCst), 1);
        assert_eq!(t.lib.unseen_releases().unwrap(), 10);
        let events = t.events();
        assert!(events.contains(&Event::Library));
        assert_eq!(
            events.last(),
            Some(&Event::LibraryUpdate {
                done: 11,
                total: 11,
                found: 10
            })
        );
        assert!(!t.lib.is_updating());
        let again = run(
            &t,
            site,
            UpdateScope::Library,
            &Ctl::new(Priority::Background),
        );
        assert_eq!((again.checked, again.found()), (10, 0));
    }

    #[test]
    fn a_dead_source_is_left_alone_and_the_rest_goes_on() {
        let t = Fixture::new();
        for n in 0..6 {
            t.title_of(7, &format!("/bad{n}"), &format!("A{n}"), &["1"]);
        }
        t.title_of(8, "/fine", "B", &["1"]);
        let report = run(
            &t,
            Arc::new(Site::default()),
            UpdateScope::Library,
            &Ctl::new(Priority::Background),
        );
        assert_eq!(
            (report.checked, report.failed.len(), report.skipped.len()),
            (1, 2, 4)
        );
        assert_eq!(report.failed[0].1.kind(), ErrorKind::Network);
        t.settings(|s| s.network.offline = true);
        let site = Arc::new(Site::default());
        let e = t
            .exec
            .block_on(t.lib.run_update(
                site.clone(),
                UpdateScope::Library,
                FAST,
                &Ctl::new(Priority::Background),
                || async { false },
                |_, _| async {},
            ))
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Offline);
        assert!(site.asked.lock().unwrap().is_empty() && !t.lib.is_updating());
    }

    #[test]
    fn stopping_keeps_what_was_found() {
        let t = Fixture::new();
        for n in 0..5 {
            t.title_of(7, &format!("/a{n}"), &format!("A{n}"), &["1"]);
        }
        for after in [1, 2] {
            let ctl = Ctl::new(Priority::Background);
            let site = Arc::new(Site {
                stop: Some((ctl.cancel.clone(), after)),
                ..Site::default()
            });
            let report = run(&t, site.clone(), UpdateScope::Library, &ctl);
            assert!(report.cancelled);
            assert_eq!(site.asked.lock().unwrap().len(), after);
            assert_eq!(report.checked as usize, after - 1);
            let found: Vec<_> = report.new.iter().map(|title| title.manga).collect();
            assert_eq!(report.checked_titles, found);
        }
    }
}
