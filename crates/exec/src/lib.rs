//! How work gets done: one shared Tokio runtime, one pool for the processor, one for
//! the disk, one place that knows how to stop.
#![forbid(unsafe_code)]

mod bus;
mod flight;
mod pool;

pub use bus::{Bus, Subscription};
pub use flight::Flights;
pub use pool::{Pool, PoolStats};

use std::{
    future::Future,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{CancellationToken, Ctl, Event, Result};
use tokio::{runtime::Runtime, task::JoinHandle};
use tokio_util::task::TaskTracker;

#[derive(Clone, Copy, Debug)]
pub struct ExecConfig {
    pub async_threads: usize,
    pub cpu_threads: usize,
    pub disk_threads: usize,
}
impl Default for ExecConfig {
    fn default() -> Self {
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        Self {
            async_threads: (cores / 4).clamp(2, 4),
            // The interface thread and the GPU host thread keep a core each.
            cpu_threads: cores.saturating_sub(2).clamp(2, 16),
            disk_threads: 4,
        }
    }
}

struct Inner {
    runtime: Mutex<Option<Runtime>>,
    handle: tokio::runtime::Handle,
    cpu: Pool,
    disk: Pool,
    bus: Bus,
    stop: CancellationToken,
    services: TaskTracker,
    /// Those that have not ended, by name.
    alive: Mutex<Vec<&'static str>>,
    /// Work that must reach its end before the process does, such as a write.
    vital: TaskTracker,
}

/// Cheap to clone; every service holds one.
#[derive(Clone)]
pub struct Exec(Arc<Inner>);

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct ExecStats {
    pub cpu: PoolStats,
    pub disk: PoolStats,
    pub tasks: usize,
    pub services: usize,
    pub async_threads: usize,
}

impl Exec {
    pub fn new(config: ExecConfig) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(config.async_threads.max(1))
            .max_blocking_threads(16)
            .thread_name("async")
            .enable_all()
            .build()?;
        Ok(Self(Arc::new(Inner {
            handle: runtime.handle().clone(),
            runtime: Mutex::new(Some(runtime)),
            cpu: Pool::new("cpu", config.cpu_threads)?,
            disk: Pool::new("disk", config.disk_threads)?,
            bus: Bus::default(),
            stop: CancellationToken::new(),
            services: TaskTracker::new(),
            alive: Mutex::default(),
            vital: TaskTracker::new(),
        })))
    }

    fn alive(&self) -> MutexGuard<'_, Vec<&'static str>> {
        self.0.alive.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn handle(&self) -> &tokio::runtime::Handle {
        &self.0.handle
    }
    pub fn bus(&self) -> &Bus {
        &self.0.bus
    }
    pub fn emit(&self, event: Event) {
        self.0.bus.emit(event);
    }
    /// Returns when the system asks the program to end: at the end of a session on Linux, or
    /// `Ctrl+C` in its terminal. On Windows the window hears of it.
    #[cfg(unix)]
    pub async fn told_to_end() -> Result<()> {
        use tokio::signal::unix::{SignalKind, signal};
        let [mut end, mut interrupt, mut hangup] = [
            signal(SignalKind::terminate())?,
            signal(SignalKind::interrupt())?,
            signal(SignalKind::hangup())?,
        ];
        tokio::select! {
            _ = end.recv() => {}
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
        }
        Ok(())
    }
    /// Cancelled when the application is closing.
    pub fn stopping(&self) -> &CancellationToken {
        &self.0.stop
    }

    /// Start something nobody needs to wait for.
    pub fn spawn<F>(&self, work: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.handle.spawn(work)
    }
    /// Start a task that lives as long as the application. It receives a token that
    /// says when to leave, and shutdown waits for it.
    pub fn service<F, Fut>(&self, name: &'static str, start: F)
    where
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let work = start(self.0.stop.clone());
        let me = self.clone();
        self.alive().push(name);
        self.0.services.spawn_on(
            async move {
                work.await;
                let mut alive = me.alive();
                if let Some(at) = alive.iter().position(|n| *n == name) {
                    alive.swap_remove(at);
                }
                drop(alive);
                tracing::debug!(service = name, "service ended");
            },
            &self.0.handle,
        );
    }
    /// Start work that shutdown must not cut short: saving progress, closing a file.
    pub fn vital<F>(&self, work: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.0.vital.spawn_on(work, &self.0.handle)
    }

    /// Decoding, resampling, hashing, compressing.
    pub async fn cpu<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.0.cpu.run(ctl, f).await?
    }
    /// Files and SQLite.
    pub async fn disk<T: Send + 'static>(
        &self,
        ctl: &Ctl,
        f: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.0.disk.run(ctl, f).await?
    }
    pub fn cpu_pool(&self) -> &Pool {
        &self.0.cpu
    }
    pub fn disk_pool(&self) -> &Pool {
        &self.0.disk
    }
    pub fn flights<K, V>(&self) -> Flights<K, V>
    where
        K: Eq + std::hash::Hash + Clone + Send + 'static,
        V: Clone + Send + Sync + 'static,
    {
        Flights::new(self.0.handle.clone())
    }

    /// Wait for a future from a thread that is not part of the runtime: the command
    /// line, tests, the end of `main`. Never from the interface.
    pub fn block_on<F: Future>(&self, work: F) -> F::Output {
        self.0.handle.block_on(work)
    }

    pub fn stats(&self) -> ExecStats {
        ExecStats {
            cpu: self.0.cpu.stats(),
            disk: self.0.disk.stats(),
            tasks: self.0.handle.metrics().num_alive_tasks(),
            services: self.0.services.len(),
            async_threads: self.0.handle.metrics().num_workers(),
        }
    }

    /// Ask every service to leave, let vital work finish, then stop the threads.
    /// Returns whether everything ended within the limit.
    pub fn shutdown(&self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        self.0.stop.cancel();
        self.0.services.close();
        self.0.vital.close();
        let inner = self.0.clone();
        let clean = self.0.handle.block_on(async move {
            tokio::time::timeout(limit, async {
                inner.services.wait().await;
                inner.vital.wait().await;
            })
            .await
            .is_ok()
        });
        // A job can be waiting for something that will not come any more, the interface for
        // one. It may keep its thread, not the whole process.
        let inner = self.0.clone();
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            inner.cpu.close();
            inner.disk.close();
            let _ = tell.send(());
        });
        let left = until.saturating_duration_since(Instant::now());
        let idle = told.recv_timeout(left.max(Duration::from_millis(500)));
        if idle.is_err() {
            let (cpu, disk) = (self.0.cpu.stats(), self.0.disk.stats());
            tracing::warn!(?cpu, ?disk, "some jobs did not end in time");
        }
        let runtime = self
            .0
            .runtime
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(runtime) = runtime {
            runtime.shutdown_timeout(Duration::from_millis(500));
        }
        if !clean {
            tracing::warn!(services = ?self.alive(), "some services did not end in time");
        }
        clean && idle.is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use sumiya_core::Priority;

    #[test]
    fn a_job_that_never_ends_does_not_hold_the_exit() {
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 1,
            disk_threads: 1,
        })
        .unwrap();
        let (hold, wait) = std::sync::mpsc::channel::<()>();
        let (tell, begun) = std::sync::mpsc::channel();
        let other = exec.clone();
        exec.spawn(async move {
            let job = move || {
                let _ = tell.send(());
                let _ = wait.recv();
                Ok(())
            };
            let _ = other.cpu(&Ctl::new(Priority::Visible), job).await;
        });
        begun.recv().unwrap();
        let start = Instant::now();
        assert!(!exec.shutdown(Duration::from_millis(300)));
        assert!(start.elapsed() < Duration::from_secs(4));
        drop(hold);
    }

    #[test]
    fn shutdown_lets_vital_work_finish() {
        let exec = Exec::new(ExecConfig {
            async_threads: 2,
            cpu_threads: 2,
            disk_threads: 1,
        })
        .unwrap();
        let saved = Arc::new(AtomicBool::new(false));
        let flag = saved.clone();
        exec.vital(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            flag.store(true, Ordering::SeqCst);
        });
        let left = Arc::new(AtomicBool::new(false));
        let flag = left.clone();
        exec.service("test", |stop| async move {
            stop.cancelled().await;
            flag.store(true, Ordering::SeqCst);
        });
        let sum = exec.block_on(exec.cpu(&Ctl::new(Priority::Visible), || Ok(2 + 2)));
        assert_eq!(sum.unwrap(), 4);
        assert!(exec.shutdown(Duration::from_secs(5)));
        assert!(saved.load(Ordering::SeqCst) && left.load(Ordering::SeqCst));
    }
}
