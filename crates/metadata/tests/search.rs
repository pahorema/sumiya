//! Searching many sources at once, and grouping what the library holds.
mod common;
use common::*;
use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use sumiya_core::{
    Ctl, Error, ErrorKind, Feed, Field, PageArrival, Result, SourceChapter, SourceDetails,
    SourceGateway, SourceId, SourceInfo, SourceManga, SourcePage,
};
use sumiya_metadata::{GlobalSearch, GlobalUpdate, SearchOptions, SourceState, group_library};

#[derive(Default)]
struct Sites {
    running: AtomicU32,
    peak: AtomicU32,
    asked: Mutex<Vec<i64>>,
}
#[async_trait::async_trait]
impl SourceGateway for Sites {
    fn sources(&self) -> Result<Vec<SourceInfo>> {
        let mut list: Vec<_> = (1..=12)
            .map(|n| source_info(n, ["en", "it", "all"][n as usize % 3]))
            .collect();
        list[7].favorite = true;
        list[8].enabled = false;
        Ok(list)
    }
    async fn list(&self, source: SourceId, feed: &Feed, _: u32, _: &Ctl) -> Result<SourcePage> {
        self.asked.lock().unwrap().push(source.0);
        self.peak.fetch_max(
            self.running.fetch_add(1, Ordering::SeqCst) + 1,
            Ordering::SeqCst,
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
        self.running.fetch_sub(1, Ordering::SeqCst);
        let Feed::Search { query, .. } = feed else {
            unreachable!()
        };
        match source.0 {
            2 => return Err(Error::new(ErrorKind::Challenge, "are you human?")),
            4 => std::future::pending().await,
            _ => {}
        }
        let item = |title: String| SourceManga {
            url: format!("/{title}"),
            title,
            ..SourceManga::default()
        };
        Ok(SourcePage {
            items: vec![
                item(query.to_uppercase()),
                item(format!("{query} Gaiden")),
                item(format!("Only here {source}")),
            ],
            more: source.0 == 1,
        })
    }
    async fn details(&self, _: SourceId, _: &SourceManga, _: &Ctl) -> Result<SourceDetails> {
        Ok(SourceDetails::default())
    }
    async fn pages(
        &self,
        _: SourceId,
        _: &SourceChapter,
        _: u32,
        _: u32,
        _: &Path,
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
fn state(update: &GlobalUpdate, id: i64) -> &SourceState {
    &update
        .sources
        .iter()
        .find(|s| s.source.0 == id)
        .unwrap()
        .state
}

#[test]
fn results_come_together_as_they_arrive() {
    let p = Profile::new();
    let sites = Arc::new(Sites::default());
    let options = SearchOptions {
        at_once: 3,
        timeout: Duration::from_secs(3),
        ..SearchOptions::new(" naruto ")
    };
    let seen = Mutex::new(Vec::new());
    let search = GlobalSearch::new(sites.clone());
    let end = p
        .exec
        .block_on(search.run(
            &options,
            &|u| {
                seen.lock()
                    .unwrap()
                    .push((u.done(), u.works.len(), u.finished))
            },
            &ctl(),
        ))
        .unwrap();
    assert!(end.finished);
    assert_eq!(
        (end.sources.len(), end.sources[0].source),
        (11, SourceId(8))
    );
    assert_eq!(
        (end.works[0].title.as_str(), end.works[0].sources()),
        ("NARUTO", 9)
    );
    assert_eq!(
        (end.works[1].title.as_str(), end.works[1].sources()),
        ("naruto Gaiden", 9)
    );
    assert_eq!(end.works.len(), 11);
    assert!(matches!(
        state(&end, 1),
        SourceState::Done {
            found: 3,
            more: true,
            ..
        }
    ));
    assert!(matches!(state(&end, 2), SourceState::Failed(e) if e.kind() == ErrorKind::Challenge));
    assert!(matches!(state(&end, 4), SourceState::Failed(e) if e.kind() == ErrorKind::Timeout));
    assert!(sites.peak.load(Ordering::SeqCst) <= 3);
    let seen = seen.into_inner().unwrap();
    assert_eq!(
        (seen[0], *seen.last().unwrap()),
        ((0, 0, false), (11, 11, true))
    );
    assert!(
        seen.len() >= 12
            && seen
                .windows(2)
                .all(|w| w[0].0 <= w[1].0 && w[0].1 <= w[1].1)
    );
}

#[test]
fn filters_choose_the_sources() {
    let p = Profile::new();
    let ask = |change: fn(&mut SearchOptions)| {
        let sites = Arc::new(Sites::default());
        let mut options = SearchOptions {
            timeout: Duration::from_millis(50),
            ..SearchOptions::new("x")
        };
        change(&mut options);
        p.exec
            .block_on(GlobalSearch::new(sites.clone()).run(&options, &|_| {}, &ctl()))
            .unwrap();
        let mut asked = sites.asked.lock().unwrap().clone();
        asked.sort_unstable();
        asked
    };
    assert_eq!(
        ask(|o| o.languages = vec!["it".into()]),
        [1, 2, 4, 5, 7, 8, 10, 11]
    );
    assert_eq!(ask(|o| o.only_favourites = true), [8]);
    assert_eq!(ask(|o| o.only = Some(vec![SourceId(3), SourceId(9)])), [3]);
    assert_eq!(ask(|o| o.query = "  ".into()), Vec::<i64>::new());
}

#[test]
fn a_search_can_be_stopped() {
    let p = Profile::new();
    let ctl = ctl();
    let cancel = ctl.cancel.clone();
    let options = SearchOptions {
        at_once: 1,
        ..SearchOptions::new("naruto")
    };
    let search = GlobalSearch::new(Arc::new(Sites::default()));
    let end = p
        .exec
        .block_on(search.run(
            &options,
            &move |u| {
                if u.done() == 1 {
                    cancel.cancel();
                }
            },
            &ctl,
        ))
        .unwrap();
    assert!(!end.finished && !end.works.is_empty());
    assert!(
        end.sources
            .iter()
            .filter(|s| s.state == SourceState::Stopped)
            .count()
            >= 9
    );
}

#[test]
fn the_library_finds_its_own_editions() {
    let p = Profile::new();
    let a = p.title(1, "Shoujo Kakumei Utena", Some("Saitou Chiho"));
    let b = p.title(2, "Shōjo Kakumei Utena", Some("Chiho Saito"));
    let color = p.title(3, "Shoujo Kakumei Utena (Colored)", None);
    let one = p.title(1, "Monster", Some("Naoki Urasawa"));
    let two = p.title(2, "Monster", Some("Alan Moore"));
    assert_eq!(group_library(&p.lib).unwrap(), 1);
    assert_eq!(group_library(&p.lib).unwrap(), 0);
    let work = p.lib.manga(a).unwrap().work;
    assert!(work.is_some() && p.lib.manga(b).unwrap().work == work);
    for id in [color, one, two] {
        assert_eq!(p.lib.manga(id).unwrap().work, None);
    }
    // What the reader separates stays separate.
    p.lib.separate_edition(b).unwrap();
    assert_eq!(group_library(&p.lib).unwrap(), 0);
}
