//! Several requests for the same thing share one piece of work.
use std::{
    collections::HashMap,
    future::Future,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{CancellationToken, Ctl, Error, Priority, Result, Urgency};
use tokio::sync::watch;

struct Entry<V> {
    result: watch::Receiver<Option<Result<V>>>,
    cancel: CancellationToken,
    urgency: Urgency,
    waiting: usize,
    serial: u64,
}
struct Table<K, V> {
    entries: HashMap<K, Entry<V>>,
    serial: u64,
}

/// The work is cancelled only once every request for it has gone away, and becomes as
/// urgent as the most urgent of them.
pub struct Flights<K, V> {
    table: Arc<Mutex<Table<K, V>>>,
    runtime: tokio::runtime::Handle,
}
impl<K, V> Clone for Flights<K, V> {
    fn clone(&self) -> Self {
        Self {
            table: self.table.clone(),
            runtime: self.runtime.clone(),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<K, V> Flights<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + Sync + 'static,
{
    pub fn new(runtime: tokio::runtime::Handle) -> Self {
        Self {
            table: Arc::new(Mutex::new(Table {
                entries: HashMap::new(),
                serial: 0,
            })),
            runtime,
        }
    }

    /// `start` runs only if no equal request is in the air.
    pub async fn run<F, Fut>(&self, key: K, ctl: &Ctl, start: F) -> Result<V>
    where
        F: FnOnce(Ctl) -> Fut,
        Fut: Future<Output = Result<V>> + Send + 'static,
    {
        ctl.check()?;
        let mut priority = ctl.priority();
        let (mut result, seat, urgency, launch) = {
            let mut table = lock(&self.table);
            let existing = table
                .entries
                .get_mut(&key)
                .filter(|e| !e.cancel.is_cancelled());
            let (result, serial, urgency, launch) = match existing {
                Some(entry) => {
                    entry.waiting += 1;
                    (
                        entry.result.clone(),
                        entry.serial,
                        entry.urgency.clone(),
                        None,
                    )
                }
                None => {
                    table.serial += 1;
                    let serial = table.serial;
                    let (tx, rx) = watch::channel(None);
                    let mut inner = Ctl::new(priority);
                    inner.timeout = ctl.timeout;
                    table.entries.insert(
                        key.clone(),
                        Entry {
                            result: rx.clone(),
                            cancel: inner.cancel.clone(),
                            urgency: inner.urgency.clone(),
                            waiting: 1,
                            serial,
                        },
                    );
                    (rx, serial, inner.urgency.clone(), Some((inner, tx)))
                }
            };
            let seat = Seat {
                table: self.table.clone(),
                key,
                serial,
                worker: false,
            };
            (result, seat, urgency, launch)
        };
        if let Some((inner, tx)) = launch {
            // Neither constructing the future nor waking its callers belongs under
            // the table lock. Retire this generation even on panic or runtime exit.
            let worker = Seat {
                table: self.table.clone(),
                key: seat.key.clone(),
                serial: seat.serial,
                worker: true,
            };
            let work = start(inner);
            self.runtime.spawn(async move {
                let value = work.await;
                drop(worker);
                let _ = tx.send(Some(value));
            });
        } else {
            urgency.raise(priority);
            drop(start);
        }
        loop {
            tokio::select! {
                biased;
                value = result.wait_for(Option::is_some) => return match value {
                    Ok(v) => v.clone().unwrap_or_else(|| Err(Error::cancelled())),
                    Err(_) => Err(Error::cancelled()),
                },
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                next = ctl.urgency.raised(priority), if priority != Priority::Visible => {
                    priority = next;
                    urgency.raise(next);
                }
            }
        }
    }

    pub fn len(&self) -> usize {
        lock(&self.table).entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

struct Seat<K: Eq + Hash, V> {
    table: Arc<Mutex<Table<K, V>>>,
    key: K,
    serial: u64,
    worker: bool,
}
impl<K: Eq + Hash, V> Drop for Seat<K, V> {
    fn drop(&mut self) {
        let mut table = lock(&self.table);
        let Some(entry) = table
            .entries
            .get_mut(&self.key)
            .filter(|e| e.serial == self.serial)
        else {
            return;
        };
        if !self.worker {
            entry.waiting -= 1;
            if entry.waiting != 0 {
                return;
            }
        }
        let removed = table.entries.remove(&self.key);
        drop(table);
        if !self.worker
            && let Some(entry) = removed
        {
            entry.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pool;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    #[tokio::test]
    async fn one_piece_of_work_for_equal_requests() {
        let flights: Flights<u32, u32> = Flights::new(tokio::runtime::Handle::current());
        let runs = Arc::new(AtomicUsize::new(0));
        let seen = Arc::new(Mutex::new(None));
        let ask = |priority| {
            let (flights, runs, seen) = (flights.clone(), runs.clone(), seen.clone());
            async move {
                flights
                    .run(9, &Ctl::new(priority), |ctl| async move {
                        runs.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(40)).await;
                        *lock(&seen) = Some(ctl.priority());
                        Ok(81)
                    })
                    .await
            }
        };
        let (a, b) = tokio::join!(ask(Priority::Prefetch), ask(Priority::Visible));
        assert_eq!((a.unwrap(), b.unwrap()), (81, 81));
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        assert_eq!(*lock(&seen), Some(Priority::Visible));
        assert!(flights.is_empty());
    }

    #[tokio::test]
    async fn a_late_promotion_reaches_the_shared_worker() {
        let pool = Arc::new(Pool::new("test", 2).unwrap());
        let (hold, gate) = std::sync::mpsc::channel::<()>();
        let (started, busy) = tokio::sync::oneshot::channel();
        pool.post(&Ctl::new(Priority::Background), move || {
            started.send(()).unwrap();
            let _ = gate.recv();
        })
        .unwrap();
        busy.await.unwrap();
        let flights: Flights<u32, u32> = Flights::new(tokio::runtime::Handle::current());
        let first = flights.clone();
        let worker = pool.clone();
        let (queued, waiting) = tokio::sync::oneshot::channel();
        let leader = tokio::spawn(async move {
            first
                .run(1, &Ctl::new(Priority::Background), |inner| async move {
                    let request = worker.run(&inner, || 7);
                    tokio::pin!(request);
                    tokio::select! {
                        biased;
                        _ = &mut request => panic!("reserved worker took background work"),
                        () = std::future::ready(()) => {}
                    }
                    queued.send(()).unwrap();
                    request.await
                })
                .await
        });
        waiting.await.unwrap();
        let page = Ctl::new(Priority::Prefetch);
        let join = flights.run(1, &page, |_| async { panic!("duplicate work") });
        tokio::pin!(join);
        tokio::select! {
            biased;
            _ = &mut join => panic!("background work was blocked"),
            () = std::future::ready(()) => {}
        }
        page.urgency.raise(Priority::Visible);
        let result = tokio::time::timeout(Duration::from_secs(2), join).await;
        assert_eq!(result.unwrap().unwrap(), 7);
        assert_eq!(leader.await.unwrap().unwrap(), 7);
        drop(hold);
    }

    #[tokio::test]
    async fn failed_start_does_not_poison_a_retry() {
        let flights: Flights<u32, u32> = Flights::new(tokio::runtime::Handle::current());
        let first = flights.clone();
        let failed = tokio::spawn(async move {
            first
                .run(
                    1,
                    &Ctl::new(Priority::Visible),
                    |_| -> std::future::Ready<Result<u32>> { panic!("could not construct work") },
                )
                .await
        });
        assert!(failed.await.unwrap_err().is_panic());
        let retry = flights
            .run(1, &Ctl::new(Priority::Visible), |_| async { Ok(7) })
            .await;
        assert_eq!(retry.unwrap(), 7);
    }

    #[tokio::test]
    async fn cancelled_only_when_everyone_left() {
        let flights: Flights<&str, ()> = Flights::new(tokio::runtime::Handle::current());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (first, second) = (Ctl::new(Priority::Visible), Ctl::new(Priority::Visible));
        let ask = |ctl: Ctl| {
            let (flights, tx) = (flights.clone(), tx.clone());
            tokio::spawn(async move {
                flights
                    .run("page", &ctl, |inner| async move {
                        inner.cancel.cancelled().await;
                        let _ = tx.send(());
                        Err(Error::cancelled())
                    })
                    .await
            })
        };
        let (a, b) = (ask(first.clone()), ask(second.clone()));
        tokio::time::sleep(Duration::from_millis(20)).await;
        first.cancel.cancel();
        assert!(a.await.unwrap().unwrap_err().is_cancelled());
        assert!(rx.try_recv().is_err());
        second.cancel.cancel();
        assert!(b.await.unwrap().is_err());
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap();
        assert!(flights.is_empty());
    }
}
