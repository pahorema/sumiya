//! What still has to reach the trackers.
use crate::{App, TaskKind};
use sumiya_core::{MangaId, Result};
use sumiya_tracking::{Change, ImportReport, Service};

/// A change made here that a service has not confirmed yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    pub manga: MangaId,
    pub service: Service,
    pub title: String,
    pub change: Change,
    /// Why the last attempt failed.
    pub error: Option<String>,
}

impl App {
    pub async fn unsent_changes(&self) -> Result<Vec<Unsent>> {
        let titles = self
            .query(|library| {
                library.database().read(|db| {
                    let mut stmt = db.prepare_cached(
                        "SELECT DISTINCT q.manga,m.title FROM track_queue q JOIN manga m ON m.id=q.manga
                         ORDER BY m.sort_key LIMIT 500",
                    )?;
                    let rows = stmt.query_map([], |r| Ok((MangaId(r.get(0)?), r.get::<_, String>(1)?)))?;
                    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
                })
            })
            .await?;
        let mut out = Vec::new();
        for (manga, title) in titles {
            for link in self.tracking().links(manga).await? {
                if let Some(change) = link.waiting {
                    out.push(Unsent {
                        manga,
                        service: link.service,
                        title: title.clone(),
                        change,
                        error: link.error,
                    });
                }
            }
        }
        Ok(out)
    }
    /// Bring the list kept on a service into the library.
    pub async fn import_list(&self, service: Service) -> Result<ImportReport> {
        let app = self.clone();
        self.run_task(TaskKind::TrackerImport, |ctl, _| async move {
            app.tracking().import(service, &ctl).await
        })
        .await
    }
}
