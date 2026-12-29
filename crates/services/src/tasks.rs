//! Long work the reader started and may leave alone: the page that started it can close
//! and find it again later.
use crate::App;
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use sumiya_core::{CancellationToken, Ctl, Error, ErrorKind, Event, Priority, Result};
use sumiya_downloads::Step;

/// One of each kind runs at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TaskKind {
    /// Saved chapters on their way to another folder.
    Move,
    Export,
    /// Every page of the saved chapters is looked at.
    Verify,
    Repair,
    /// Saved pages are written again in a smaller format.
    Compress,
    /// The list of a tracker comes into the library.
    TrackerImport,
    /// The database is checked or made smaller.
    Database,
    /// Everything a backup holds is written down, or read back.
    Backup,
    /// Saved pages are made better.
    Enhance,
    /// The graphics card is measured.
    Calibrate,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Task {
    pub kind: TaskKind,
    pub done: u32,
    /// Zero while nobody knows how much there is.
    pub total: u32,
}
impl Task {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            self.done as f32 / self.total as f32
        }
    }
}
struct Running {
    task: Task,
    cancel: CancellationToken,
    told: Instant,
}
#[derive(Default)]
pub(crate) struct Tasks(Mutex<Vec<Running>>);
impl Tasks {
    fn list(&self) -> std::sync::MutexGuard<'_, Vec<Running>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Takes the task off the list however its work ends.
struct Ticket(App, TaskKind);
impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.tasks_now().list().retain(|r| r.task.kind != self.1);
        self.0.exec().emit(Event::Task);
    }
}

impl App {
    /// What is running right now. Cheap: views call it.
    pub fn task(&self, kind: TaskKind) -> Option<Task> {
        self.tasks_now()
            .list()
            .iter()
            .find(|r| r.task.kind == kind)
            .map(|r| r.task)
    }
    pub fn stop_task(&self, kind: TaskKind) {
        if let Some(r) = self.tasks_now().list().iter().find(|r| r.task.kind == kind) {
            r.cancel.cancel();
        }
    }
    /// Run something under a name. It gets a way to stop and a way to say how far it is.
    pub(crate) async fn run_task<T, F>(
        &self,
        kind: TaskKind,
        work: impl FnOnce(Ctl, Step) -> F,
    ) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        let cancel = self.exec().stopping().child_token();
        {
            let tasks = self.tasks_now();
            let mut list = tasks.list();
            if list.iter().any(|r| r.task.kind == kind) {
                return Err(Error::new(
                    ErrorKind::Busy,
                    format!("{kind:?} is already running"),
                ));
            }
            let task = Task {
                kind,
                done: 0,
                total: 0,
            };
            list.push(Running {
                task,
                cancel: cancel.clone(),
                told: Instant::now(),
            });
        }
        let _ticket = Ticket(self.clone(), kind);
        // A disk worker can outlive its future. Retire its progress callback before
        // the ticket releases this name for another task.
        let _retire = cancel.clone().drop_guard();
        self.exec().emit(Event::Task);
        let app = self.clone();
        let ctl = Ctl::new(Priority::Background).cancel_with(cancel.clone());
        let step: Step = Arc::new(move |done, total| {
            let mut list = app.tasks_now().list();
            if cancel.is_cancelled() {
                return;
            }
            let Some(r) = list.iter_mut().find(|r| r.task.kind == kind) else {
                return;
            };
            r.task.done = done;
            r.task.total = total;
            // Ten times a second is enough for a bar.
            if done == total || r.told.elapsed() >= Duration::from_millis(100) {
                r.told = Instant::now();
                drop(list);
                app.exec().emit(Event::Task);
            }
        });
        work(ctl, step).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Bench;

    #[test]
    fn a_late_worker_cannot_finish_the_next_tasks_progress_bar() {
        let b = Bench::new(0);
        let app = &b.app;
        b.run(async {
            let old = app
                .run_task(TaskKind::Backup, |_, step| async move { Ok(step) })
                .await?;
            app.run_task(TaskKind::Backup, |_, step| async move {
                step(1, 4);
                old(8, 8);
                assert_eq!(app.task(TaskKind::Backup).unwrap().fraction(), 0.25);
                Ok(())
            })
            .await
        })
        .unwrap();
    }
    #[test]
    fn one_of_a_kind_seen_from_anywhere_and_stopped() {
        let b = Bench::new(1);
        let app = b.app.clone();
        b.run(async {
            assert_eq!(app.task(TaskKind::Verify), None);
            let seen = app.clone();
            app.run_task(TaskKind::Verify, |ctl, step| async move {
                step(3, 12);
                let now = seen.task(TaskKind::Verify).unwrap();
                assert_eq!((now.done, now.total, now.fraction()), (3, 12, 0.25));
                let again = seen
                    .run_task(TaskKind::Verify, |_, _| async { Ok(()) })
                    .await;
                assert_eq!(again.unwrap_err().kind(), ErrorKind::Busy);
                assert!(
                    seen.run_task(TaskKind::Export, |_, _| async { Ok(()) })
                        .await
                        .is_ok()
                );
                assert!(ctl.check().is_ok());
                seen.stop_task(TaskKind::Verify);
                assert!(ctl.check().is_err());
                Ok(())
            })
            .await?;
            assert_eq!(app.task(TaskKind::Verify), None);
            Ok(())
        })
        .unwrap();
    }
}
