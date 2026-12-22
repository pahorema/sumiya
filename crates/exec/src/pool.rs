//! Worker threads for processor-bound and blocking work, most urgent job first.
use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::JoinHandle,
    time::Instant,
};
use sumiya_core::{CancellationToken, Ctl, Error, ErrorKind, Priority, Result, Urgency};
use sumiya_diagnostics::{Counter, Gauge, Metric};
use tokio::sync::{Semaphore, oneshot};

type Work = Box<dyn FnOnce() + Send>;

struct Job {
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
            relaxed_limit: if size > 2 {
                size - size.div_ceil(4)
            } else {
                size.max(2) - 1
            },
            room: [1024, 256, 128, 256, 512].map(|n| Arc::new(Semaphore::new(n))),
        });
        let mut threads = Vec::with_capacity(size);
        for n in 0..size {
            let shared = shared.clone();
            threads.push(
                std::thread::Builder::new()
                    .name(format!("{name}-{n}"))
                    .spawn(move || work(&shared))?,
            );
        }
        Ok(Self {
            shared,
            threads: Mutex::new(threads),
            size,
        })
    }

    /// Run `f` on this pool. Returns early when the request is cancelled: a job still
    /// waiting is dropped, a running one finishes and its result is thrown away.
    pub async fn run<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T> {
        ctl.check()?;
        let room = self.shared.room[ctl.priority() as usize].clone();
        let permit = tokio::select! {
            permit = room.acquire_owned() => permit.map_err(|_| closed())?,
            () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
        };
        let (tx, rx) = oneshot::channel();
        self.push(
            ctl,
            Box::new(move || {
                let _permit = permit;
                let _ = tx.send(f());
            }),
        )?;
        tokio::select! {
            biased;
            value = rx => value.map_err(|_| Error::cancelled()),
            () = ctl.cancel.cancelled() => {
                self.sweep();
                Err(Error::cancelled())
            }
        }
    }

    /// Hand in a job without waiting for it. Fails at once when the queue of its
    /// priority is full.
    pub fn post(&self, ctl: &Ctl, f: impl FnOnce() + Send + 'static) -> Result<()> {
        ctl.check()?;
        let permit = self.shared.room[ctl.priority() as usize]
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::new(ErrorKind::Busy, format!("{} queue full", self.shared.name)))?;
        self.push(
            ctl,
            Box::new(move || {
                let _permit = permit;
                f();
            }),
        )
    }

    fn push(&self, ctl: &Ctl, work: Work) -> Result<()> {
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
        drop(state);
        Gauge::JobsQueued.add(1);
        // A thread that may not take this job must not swallow the only wake-up.
        self.shared.wake.notify_all();
        Ok(())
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
        self.shared.wake.notify_all();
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
        let mut state = self.shared.state();
        state.closed = true;
        let waiting = std::mem::take(&mut state.jobs);
        drop(state);
        Gauge::JobsQueued.add(-(waiting.len() as i64));
        drop(waiting);
        for room in &self.shared.room {
            room.close();
        }
        self.shared.wake.notify_all();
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
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job.work));
            Gauge::JobsRunning.add(-1);
            if outcome.is_err() {
                tracing::error!(pool = shared.name, "a job panicked");
            }
            Counter::JobsDone.add(1);
        }
        let mut state = shared.state();
        state.running -= 1;
        state.relaxed -= usize::from(easy);
        drop(state);
        if easy {
            shared.wake.notify_all();
        }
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
    async fn cancelled_and_panicking_jobs() {
        let pool = Pool::new("test", 1).unwrap();
        let ctl = Ctl::new(Priority::Visible);
        ctl.cancel.cancel();
        assert!(pool.run(&ctl, || 1).await.unwrap_err().is_cancelled());
        let failed = pool
            .run(&Ctl::new(Priority::Visible), || panic!("bad file"))
            .await;
        assert!(failed.is_err());
        assert_eq!(
            pool.run(&Ctl::new(Priority::Visible), || 2).await.unwrap(),
            2
        );
        pool.close();
        assert!(pool.run(&Ctl::new(Priority::Visible), || 3).await.is_err());
    }
}
