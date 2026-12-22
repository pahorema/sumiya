//! How sources are doing. Requests only add to a sum in memory; the sum is written once
//! a second at most.
use crate::{Extensions, lock};
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use sumiya_core::{Ctl, Error, ErrorKind, Event, Priority, Result, SourceId, Timestamp};
use sumiya_database::params;

/// The weight of a new measurement in the average.
const NEW: f64 = 0.2;

#[derive(Default)]
pub(crate) struct Health {
    pending: Mutex<HashMap<SourceId, Change>>,
    writing: AtomicBool,
}
#[derive(Default)]
struct Change {
    success: Option<Timestamp>,
    failure: Option<(Timestamp, &'static str)>,
    successes: u32,
    failures: u32,
    latencies: Vec<f64>,
}

/// Whether a failure says something about the source, not about us or the reader.
fn telling(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Cancelled
            | ErrorKind::Offline
            | ErrorKind::Component
            | ErrorKind::Busy
            | ErrorKind::Invalid
            | ErrorKind::NotFound
            | ErrorKind::Integrity
            | ErrorKind::Load
            | ErrorKind::Storage
            | ErrorKind::Database
            | ErrorKind::Internal
    )
}

impl Extensions {
    /// `time` only for requests whose duration is comparable.
    pub(crate) fn note_result(
        &self,
        source: SourceId,
        error: Option<&Error>,
        time: Option<Duration>,
    ) {
        if error.is_some_and(|e| !telling(e.kind())) {
            return;
        }
        {
            let mut pending = lock(&self.0.health.pending);
            let change = pending.entry(source).or_default();
            match error {
                None => {
                    change.success = Some(Timestamp::now());
                    change.successes += 1;
                    change
                        .latencies
                        .extend(time.map(|t| t.as_secs_f64() * 1000.));
                }
                Some(e) => {
                    change.failure = Some((Timestamp::now(), e.message_key()));
                    change.failures += 1;
                }
            }
        }
        if self.0.health.writing.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        self.0.exec.vital(async move {
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
                () = this.0.exec.stopping().cancelled() => {}
            }
            this.0.health.writing.store(false, Ordering::SeqCst);
            let changes = std::mem::take(&mut *lock(&this.0.health.pending));
            let ids: Vec<SourceId> = changes.keys().copied().collect();
            let ctl = Ctl::new(Priority::Background);
            match this.disk(&ctl, move |this| this.keep(&changes)).await {
                Ok(()) => {
                    for id in ids {
                        this.0.exec.emit(Event::SourceHealth(id));
                    }
                }
                Err(e) => tracing::warn!("health of sources not saved: {e:#}"),
            }
        });
    }

    fn keep(&self, changes: &HashMap<SourceId, Change>) -> Result<()> {
        self.0.db.write(|tx| {
            for (source, change) in changes {
                tx.prepare_cached("INSERT OR IGNORE INTO source_state(source) VALUES(?)")?
                    .execute([source.get()])?;
                let old: Option<f64> = tx
                    .prepare_cached("SELECT latency_ms FROM source_state WHERE source=?")?
                    .query_row([source.get()], |r| r.get(0))?;
                let latency = change
                    .latencies
                    .iter()
                    .fold(old, |now, ms| {
                        Some(now.map_or(*ms, |now| now + (ms - now) * NEW))
                    })
                    .map(|ms| ms.round() as i64);
                tx.prepare_cached(
                    "UPDATE source_state SET last_success=coalesce(?2,last_success),
                     last_failure=coalesce(?3,last_failure),last_error=coalesce(?4,last_error),
                     latency_ms=?5,successes=successes+?6,failures=failures+?7 WHERE source=?1",
                )?
                .execute(params![
                    source.get(),
                    change.success.map(Timestamp::get),
                    change.failure.map(|f| f.0.get()),
                    change.failure.map(|f| f.1),
                    latency,
                    change.successes,
                    change.failures
                ])?;
            }
            Ok(())
        })
    }
}
