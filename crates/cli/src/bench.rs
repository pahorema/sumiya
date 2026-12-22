//! Times of what the application does most, as the services see them: no window, the real
//! database, the real files.
use serde_json::{Value, json};
use std::{future::Future, time::Instant};
use sumiya_core::{Ctl, Feed, LibraryQuery, PageId, Priority, Result, text};
use sumiya_services::{App, decode_picture, reading::PageBytes};

fn summary(mut times: Vec<f64>) -> Value {
    times.sort_by(f64::total_cmp);
    let at = |share: f64| times[((times.len() - 1) as f64 * share).round() as usize];
    let round = |v: f64| (v * 1000.).round() / 1000.;
    json!({
        "rounds": times.len(), "median": round(at(0.5)), "p95": round(at(0.95)),
        "p99": round(at(0.99)), "max": round(at(1.)),
    })
}
async fn time<F: Future<Output = Result<()>>>(
    rounds: u32,
    mut work: impl FnMut(u32) -> F,
) -> Result<Value> {
    let mut times = Vec::with_capacity(rounds as usize);
    for n in 0..rounds {
        let start = Instant::now();
        work(n).await?;
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    Ok(summary(times))
}

/// Milliseconds for each step. Steps the profile has nothing for are left out.
pub async fn run(app: &App, rounds: u32) -> Result<Value> {
    let ctl = Ctl::new(Priority::Visible);
    let titles = app.query(|l| l.summaries(&LibraryQuery::default())).await?;
    let mut out = serde_json::Map::new();
    out.insert("titles".into(), titles.len().into());
    out.insert(
        "library".into(),
        time(rounds, |_| async {
            app.query(|l| l.summaries(&LibraryQuery::default()))
                .await
                .map(drop)
        })
        .await?,
    );
    // Words of real titles, cut as they would be while typing.
    let words: Vec<String> = titles
        .iter()
        .filter_map(|m| m.title.split_whitespace().max_by_key(|w| w.len()))
        .map(|w| text::fold(w).chars().take(5).collect())
        .take(64)
        .collect();
    if !words.is_empty() {
        out.insert(
            "search".into(),
            time(rounds, |n| {
                let word = words[n as usize % words.len()].clone();
                async move { app.query(move |l| l.search(&word, 20)).await.map(drop) }
            })
            .await?,
        );
        let ids: Vec<_> = titles.iter().map(|m| m.id).collect();
        out.insert(
            "title".into(),
            time(rounds, |n| {
                let id = ids[n as usize % ids.len()];
                async move { app.query(move |l| l.get(id)).await.map(drop) }
            })
            .await?,
        );
    }
    let here = app
        .query(|l| {
            l.database().read(|db| {
                Ok(db
                    .prepare("SELECT id,pages FROM chapter WHERE offline AND pages>0 LIMIT 20")?
                    .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?)))?
                    .collect::<std::result::Result<Vec<_>, _>>()?)
            })
        })
        .await?;
    if !here.is_empty() {
        let pages: Vec<PageId> = here
            .iter()
            .flat_map(|(c, n)| (0..*n).map(|i| PageId::new((*c).into(), i)))
            .collect();
        out.insert(
            "open_chapter".into(),
            time(rounds, |n| {
                let id = pages[n as usize * 7 % pages.len()].chapter;
                let ctl = &ctl;
                async move { app.open_chapter(id, ctl).await.map(drop) }
            })
            .await?,
        );
        out.insert(
            "page_bytes".into(),
            time(rounds, |n| {
                let page = pages[n as usize * 13 % pages.len()];
                let ctl = &ctl;
                async move { app.bytes(page, ctl).await.map(drop) }
            })
            .await?,
        );
        out.insert(
            "decode".into(),
            time(rounds.min(60), |n| {
                let page = pages[n as usize % pages.len()];
                let ctl = &ctl;
                async move {
                    let bytes = app.bytes(page, ctl).await?;
                    app.exec()
                        .cpu(ctl, move || decode_picture(&bytes))
                        .await
                        .map(drop)
                }
            })
            .await?,
        );
    }
    if let Some(source) = app.sources().await?.into_iter().find(|s| s.enabled) {
        let ctl = &ctl;
        // The first request starts the extension; the others find it running.
        let start = Instant::now();
        if app
            .gateway()
            .list(source.id, &Feed::Popular, 1, ctl)
            .await
            .is_ok()
        {
            out.insert(
                "source_first".into(),
                json!((start.elapsed().as_secs_f64() * 1000.).round()),
            );
            out.insert(
                "source_filters".into(),
                time(rounds.min(30), |_| async {
                    app.gateway().filters(source.id, ctl).await.map(drop)
                })
                .await?,
            );
        }
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn percentiles_are_ordered() {
        let v = summary((1..=100).rev().map(f64::from).collect());
        assert_eq!(
            (v["median"].as_f64(), v["max"].as_f64()),
            (Some(51.), Some(100.))
        );
        assert_eq!(v["p95"].as_f64(), Some(95.));
    }
}
