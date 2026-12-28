//! Worker threads for processor-bound and blocking work, most urgent job first.
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::Instant,
};
use sumiya_core::{CancellationToken, Ctl, Error, ErrorKind, Priority, Result, Urgency};
use sumiya_diagnostics::{Counter, Gauge, Metric};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, TryAcquireError, oneshot};

type Work = Box<dyn FnOnce() + Send>;

pub(super) struct Job {
    urgency: Urgency,
    serial: u64,
    cancel: CancellationToken,
    queued: Instant,
    work: Work,
}
#[derive(Default)]
struct State {
    // Queues hold at most a few hundred jobs and priorities can change while they
    // wait, so the next job is found by looking at all of them.
    jobs: Vec<Job>,
    serial: u64,
    /// Running jobs that nobody is staring at.
    relaxed: usize,
    running: usize,
    closed: bool,
}
struct Shared {
    name: &'static str,
    state: Mutex<State>,
    wake: Condvar,
    #[cfg(test)]
    reserved: tokio::sync::Notify,
    /// Most threads that work below [`Priority::Adjacent`] may take at once, so a page
    /// turn always finds a free one.
    relaxed_limit: usize,
    /// Room in the queue for each priority. Waiting for room is the backpressure.
    room: [Arc<Semaphore>; 5],
}
impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How full a pool is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct PoolStats {
    pub threads: usize,
    pub running: usize,
    /// Waiting jobs by priority, most urgent first.
    pub queued: [usize; 5],
}

pub struct Pool {
    shared: Arc<Shared>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    size: usize,
}

/// Dropping a future (for example, losing a select) also withdraws its job. Do not
/// cancel the caller's token: other work may still need it.
struct Pending<'a> {
    pool: &'a Pool,
    serial: Option<u64>,
}
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let Some(serial) = self.serial else { return };
        let mut state = self.pool.shared.state();
        if let Some(index) = state.jobs.iter().position(|job| job.serial == serial) {
            let job = state.jobs.swap_remove(index);
            drop(state);
            Gauge::JobsQueued.add(-1);
            Counter::JobsCancelled.add(1);
            drop(job);
        }
    }
}

fn relaxed(priority: Priority) -> bool {
    priority > Priority::Adjacent
}

impl Pool {
    pub fn new(name: &'static str, size: usize) -> Result<Self> {
        let size = size.max(1);
        let shared = Arc::new(Shared {
            name,
            state: Mutex::default(),
            wake: Condvar::new(),
            #[cfg(test)]
            reserved: tokio::sync::Notify::new(),
            relaxed_limit: if size > 2 {
                size - size.div_ceil(4)
            } else {
                size.max(2) - 1
            },
            room: [1024, 256, 128, 256, 512].map(|n| Arc::new(Semaphore::new(n))),
        });
        // If a later spawn fails the pool will still close the threads already started.
        let mut pool = Self {
            shared,
            threads: Mutex::new(Vec::with_capacity(size)),
            size,
        };
        let threads = pool
            .threads
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        for n in 0..size {
            let shared = pool.shared.clone();
            threads.push(
                std::thread::Builder::new()
                    .name(format!("{name}-{n}"))
                    .spawn(move || work(&shared))?,
            );
        }
        Ok(pool)
    }

    fn try_room(
        &self,
        priority: Priority,
    ) -> std::result::Result<OwnedSemaphorePermit, TryAcquireError> {
        let room = &self.shared.room[priority as usize];
        match room.clone().try_acquire_owned() {
            Err(TryAcquireError::NoPermits) => {
                // Posted jobs have no waiter to withdraw them on cancellation.
                self.sweep();
                room.clone().try_acquire_owned()
            }
            result => result,
        }
    }

    /// Run `f` on this pool. Returns early when the request is cancelled: a job still
    /// waiting is dropped, a running one finishes and its result is thrown away.
    pub async fn run<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        ctl.check()?;
        let mut priority = ctl.priority();
        let permit = loop {
            match self.try_room(priority) {
                Ok(permit) => break permit,
                Err(TryAcquireError::Closed) => return Err(closed()),
                Err(TryAcquireError::NoPermits) => {}
            }
            let room = self.shared.room[priority as usize].clone();
            tokio::select! {
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                permit = room.acquire_owned() => break permit.map_err(|_| closed())?,
                next = ctl.urgency.raised(priority), if priority != Priority::Visible => priority = next,
            }
        };
        let (tx, mut rx) = oneshot::channel();
        let name = self.shared.name;
        let serial = self.push(
            ctl,
            Box::new(move || {
                let _permit = permit;
                // A dropped sender means the queue discarded the job, not that it ran.
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|panic| {
                        log_panic(name, &*panic);
                        Error::new(ErrorKind::Internal, "pool job panicked")
                    });
                let _ = tx.send(result);
            }),
        )?;
        let mut pending = Pending {
            pool: self,
            serial: Some(serial),
        };
        loop {
            tokio::select! {
                biased;
                value = &mut rx => {
                    pending.serial = None;
                    return value.unwrap_or_else(|_| Err(Error::cancelled()));
                }
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                next = ctl.urgency.raised(priority), if relaxed(priority) => {
                    priority = next;
                    // A thread reserved for page turns can now take the job.
                    if !relaxed(priority) {
                        self.nudge();
                    }
                }
            }
        }
    }

    /// Hand in a job without waiting for it. Fails at once when the queue of its
    /// priority is full.
    pub fn post(&self, ctl: &Ctl, f: impl FnOnce() + Send + 'static) -> Result<()> {
        ctl.check()?;
        let permit = self.try_room(ctl.priority()).map_err(|error| match error {
            TryAcquireError::Closed => closed(),
            TryAcquireError::NoPermits => {
                Error::new(ErrorKind::Busy, format!("{} queue full", self.shared.name))
            }
        })?;
        self.push(
            ctl,
            Box::new(move || {
                let _permit = permit;
                f();
            }),
        )
        .map(|_| ())
    }

    fn push(&self, ctl: &Ctl, work: Work) -> Result<u64> {
        let mut state = self.shared.state();
        if state.closed {
            return Err(closed());
        }
        state.serial += 1;
        let serial = state.serial;
        state.jobs.push(Job {
            urgency: ctl.urgency.clone(),
            serial,
            cancel: ctl.cancel.clone(),
            queued: Instant::now(),
            work,
        });
        Gauge::JobsQueued.add(1);
        drop(state);
        // The limit on background jobs is shared: every idle worker is eligible alike.
        self.shared.wake.notify_one();
        Ok(serial)
    }

    /// Drop waiting jobs nobody wants any more.
    fn sweep(&self) {
        let mut state = self.shared.state();
        let before = state.jobs.len();
        let gone: Vec<Job> = state
            .jobs
            .extract_if(.., |j| j.cancel.is_cancelled())
            .collect();
        let count = before - state.jobs.len();
        drop(state);
        drop(gone);
        Gauge::JobsQueued.add(-(count as i64));
        Counter::JobsCancelled.add(count as u64);
    }

    /// Let the workers look again, after the urgency of a waiting job changed.
    pub fn nudge(&self) {
        // Synchronise with the scan and wait below. Otherwise the only wake-up can
        // fall between a thread seeing no eligible job and going to sleep.
        if !self.shared.state().jobs.is_empty() {
            self.shared.wake.notify_all();
        }
    }

    pub fn stats(&self) -> PoolStats {
        let state = self.shared.state();
        let mut queued = [0; 5];
        for job in &state.jobs {
            queued[job.urgency.get() as usize] += 1;
        }
        PoolStats {
            threads: self.size,
            running: state.running,
            queued,
        }
    }

    /// Forget waiting jobs, let running ones finish, end the threads.
    pub fn close(&self) {
        drop(self.stop());
        self.join();
    }

    pub(super) fn stop(&self) -> Vec<Job> {
        let mut state = self.shared.state();
        state.closed = true;
        let waiting = std::mem::take(&mut state.jobs);
        drop(state);
        Gauge::JobsQueued.add(-(waiting.len() as i64));
        for room in &self.shared.room {
            room.close();
        }
        self.shared.wake.notify_all();
        waiting
    }

    pub(super) fn join(&self) {
        let threads =
            std::mem::take(&mut *self.threads.lock().unwrap_or_else(PoisonError::into_inner));
        for thread in threads {
            if thread.thread().id() != std::thread::current().id() {
                let _ = thread.join();
            }
        }
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.close();
    }
}

fn closed() -> Error {
    Error::cancelled().context("shutting down")
}

fn log_panic(pool: &str, panic: &dyn std::any::Any) {
    let message = panic
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string payload");
    tracing::error!(pool, "a job panicked: {message}");
}

fn work(shared: &Shared) {
    loop {
        let (job, easy) = {
            let mut state = shared.state();
            loop {
                if state.closed {
                    return;
                }
                let full = state.relaxed >= shared.relaxed_limit;
                let next = state
                    .jobs
                    .iter()
                    .enumerate()
                    .map(|(i, j)| (j.urgency.get(), j.serial, i))
                    .filter(|(p, _, _)| !(full && relaxed(*p)))
                    .min();
                if let Some((priority, _, i)) = next {
                    let job = state.jobs.swap_remove(i);
                    let easy = relaxed(priority);
                    state.running += 1;
                    state.relaxed += usize::from(easy);
                    break (job, easy);
                }
                #[cfg(test)]
                if full && !state.jobs.is_empty() {
                    shared.reserved.notify_one();
                }
                state = shared
                    .wake
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        Gauge::JobsQueued.add(-1);
        if job.cancel.is_cancelled() {
            Counter::JobsCancelled.add(1);
            drop(job.work);
        } else {
            Metric::PoolWait.record(job.queued.elapsed());
            Gauge::JobsRunning.add(1);
            // A decoder that panics on a hostile file costs one page, not a thread.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Ctl::in_job(job.cancel, job.work);
            }));
            Gauge::JobsRunning.add(-1);
            if let Err(panic) = outcome {
                log_panic(shared.name, &*panic);
            }
            Counter::JobsDone.add(1);
        }
        let mut state = shared.state();
        state.running -= 1;
        state.relaxed -= usize::from(easy);
        // This worker looks again, including for any job the released slot now allows.
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[tokio::test]
    async fn urgent_work_overtakes_and_can_be_promoted() {
        let pool = Arc::new(Pool::new("test", 1).unwrap());
        let (hold, gate) = mpsc::channel::<()>();
        let first = Ctl::new(Priority::Visible);
        pool.post(&first, move || {
            let _ = gate.recv();
        })
        .unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let ctls: Vec<(&str, Ctl)> = vec![
            ("background", Ctl::new(Priority::Background)),
            ("promoted", Ctl::new(Priority::Prefetch)),
            ("adjacent", Ctl::new(Priority::Adjacent)),
            ("dropped", Ctl::new(Priority::Visible)),
        ];
        for (name, ctl) in &ctls {
            let (order, name) = (order.clone(), *name);
            pool.post(ctl, move || order.lock().unwrap().push(name))
                .unwrap();
        }
        ctls[1].1.urgency.raise(Priority::Visible);
        ctls[3].1.cancel.cancel();
        drop(hold);
        pool.run(&Ctl::new(Priority::Background), || ())
            .await
            .unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            ["promoted", "adjacent", "background"]
        );
    }

    #[tokio::test]
    async fn background_work_leaves_a_thread_free() {
        let pool = Pool::new("test", 4).unwrap();
        let (hold, gate) = mpsc::channel::<()>();
        let gate = Arc::new(Mutex::new(gate));
        for _ in 0..12 {
            let gate = gate.clone();
            pool.post(&Ctl::new(Priority::Background), move || {
                let _ = gate.lock().unwrap().recv();
            })
            .unwrap();
        }
        let ctl = Ctl::new(Priority::Visible);
        let quick = pool.run(&ctl, || 7);
        let value = tokio::time::timeout(Duration::from_secs(5), quick).await;
        assert_eq!(value.unwrap().unwrap(), 7);
        drop(hold);
    }

    #[tokio::test]
    async fn a_promotion_wakes_the_reserved_worker_without_another_submission() {
        let pool = Pool::new("test", 2).unwrap();
        let (hold, gate) = mpsc::channel::<()>();
        let (started, ready) = oneshot::channel();
        pool.post(&Ctl::new(Priority::Background), move || {
            started.send(()).unwrap();
            let _ = gate.recv();
        })
        .unwrap();
        ready.await.unwrap();
        let page = Ctl::new(Priority::Prefetch);
        let delivery = pool.run(&page, || 47);
        let (result, ()) = tokio::time::timeout(Duration::from_secs(2), async {
            tokio::join!(delivery, async {
                pool.shared.reserved.notified().await;
                // The worker has left its scan and entered the wait.
                drop(pool.shared.state());
                page.urgency.raise(Priority::Visible);
            })
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap(), 47);
        drop(hold);
    }

    #[tokio::test]
    async fn dropping_a_waiter_withdraws_its_queued_job() {
        let pool = Pool::new("test", 1).unwrap();
        let ctl = Ctl::new(Priority::Visible);
        let (hold, gate) = mpsc::channel::<()>();
        pool.post(&ctl, move || {
            let _ = gate.recv();
        })
        .unwrap();
        let (send, ran) = mpsc::channel();
        tokio::select! {
            biased;
            _ = pool.run(&ctl, move || send.send(())) => panic!("worker was busy"),
            () = std::future::ready(()) => {}
        }
        assert_eq!(ran.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        drop(hold);
        assert_eq!(pool.run(&ctl, || 7).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn a_page_turn_escapes_a_full_prefetch_queue() {
        let pool = Pool::new("test", 2).unwrap();
        let (hold, gate) = mpsc::channel::<()>();
        let ahead = Ctl::new(Priority::Prefetch);
        pool.post(&ahead, move || {
            let _ = gate.recv();
        })
        .unwrap();
        while pool.post(&ahead, || ()).is_ok() {}
        let page = Ctl::new(Priority::Prefetch);
        let request = pool.run(&page, || 7);
        tokio::pin!(request);
        tokio::select! {
            biased;
            _ = &mut request => panic!("prefetch queue was full"),
            () = std::future::ready(()) => {}
        }
        page.urgency.raise(Priority::Visible);
        let value = tokio::time::timeout(Duration::from_secs(2), request).await;
        assert_eq!(value.unwrap().unwrap(), 7);
        ahead.cancel.cancel();
        pool.post(&Ctl::new(Priority::Prefetch), || ()).unwrap();
        drop(hold);
    }

    #[tokio::test]
    async fn a_panicking_job_reports_failure_without_losing_the_worker() {
        let pool = Pool::new("test", 1).unwrap();
        let ctl = Ctl::new(Priority::Visible);
        ctl.cancel.cancel();
        assert!(pool.run(&ctl, || 1).await.unwrap_err().is_cancelled());
        let ctl = Ctl::new(Priority::Visible);
        let failed = tokio::time::timeout(
            Duration::from_secs(2),
            pool.run(&ctl, || panic!("bad file")),
        )
        .await
        .unwrap();
        assert_eq!(failed.unwrap_err().kind(), ErrorKind::Internal);
        assert_eq!(
            pool.run(&Ctl::new(Priority::Visible), || 2).await.unwrap(),
            2
        );
        pool.close();
        assert!(pool.run(&Ctl::new(Priority::Visible), || 3).await.is_err());
    }
}
