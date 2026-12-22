//! Several requests for the same thing share one piece of work.
use std::{
    collections::HashMap,
    future::Future,
    hash::Hash,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use sumiya_core::{CancellationToken, Ctl, Error, Result, Urgency};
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
        let (mut result, _seat) = {
            let mut table = lock(&self.table);
            let existing = table
                .entries
                .get_mut(&key)
                .filter(|e| !e.cancel.is_cancelled())
                .map(|entry| {
                    entry.waiting += 1;
                    entry.urgency.raise(ctl.priority());
                    (entry.result.clone(), entry.serial)
                });
            let (result, serial) = match existing {
                Some(found) => found,
                None => {
                    table.serial += 1;
                    let serial = table.serial;
                    let (tx, rx) = watch::channel(None);
                    let inner = Ctl::new(ctl.priority());
                    let inner = match ctl.timeout {
                        Some(limit) => inner.timeout(limit),
                        None => inner,
                    };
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
                    let work = start(inner);
                    let (shared, name) = (self.table.clone(), key.clone());
                    self.runtime.spawn(async move {
                        let value = work.await;
                        let mut table = lock(&shared);
                        if table.entries.get(&name).is_some_and(|e| e.serial == serial) {
                            table.entries.remove(&name);
                        }
                        drop(table);
                        let _ = tx.send(Some(value));
                    });
                    (rx, serial)
                }
            };
            let seat = Seat {
                table: self.table.clone(),
                key,
                serial,
            };
            (result, seat)
        };
        tokio::select! {
            biased;
            value = result.wait_for(Option::is_some) => match value {
                Ok(v) => v.clone().unwrap_or_else(|| Err(Error::cancelled())),
                Err(_) => Err(Error::cancelled()),
            },
            () = ctl.cancel.cancelled() => Err(Error::cancelled()),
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
}
impl<K: Eq + Hash, V> Drop for Seat<K, V> {
    fn drop(&mut self) {
        let mut table = lock(&self.table);
        if let Some(entry) = table.entries.get_mut(&self.key)
            && entry.serial == self.serial
        {
            entry.waiting -= 1;
            if entry.waiting == 0 {
                entry.cancel.cancel();
                table.entries.remove(&self.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };
    use sumiya_core::Priority;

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
