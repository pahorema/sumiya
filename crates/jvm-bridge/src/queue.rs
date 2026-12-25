//! Who may talk to a worker next: the page on screen before everything else.
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use sumiya_core::{Ctl, Error, Priority, Result, Urgency};
use tokio::sync::oneshot;

/// Requests a worker handles at once. OkHttp opens five connections to one site.
const TOGETHER: usize = 6;
/// Of these, how many may be requests nobody is staring at.
const RELAXED: usize = 4;

struct Waiter {
    urgency: Urgency,
    serial: u64,
    go: oneshot::Sender<Turn>,
}
#[derive(Default)]
struct State {
    waiting: Vec<Waiter>,
    serial: u64,
    running: usize,
    relaxed: usize,
}
#[derive(Clone, Default)]
pub(crate) struct Queue(Arc<Mutex<State>>);

/// Permission to run one request. Dropping it lets the next one in.
pub(crate) struct Turn {
    queue: Option<Queue>,
    relaxed: bool,
}

fn relaxed(p: Priority) -> bool {
    p > Priority::Adjacent
}

impl Queue {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn turn(&self, ctl: &Ctl) -> Result<Turn> {
        ctl.check()?;
        let (go, mut called) = oneshot::channel();
        {
            let mut state = self.state();
            state.serial += 1;
            let serial = state.serial;
            state.waiting.push(Waiter {
                urgency: ctl.urgency.clone(),
                serial,
                go,
            });
        }
        self.advance();
        loop {
            tokio::select! {
                biased;
                () = ctl.cancel.cancelled() => return Err(Error::cancelled()),
                turn = &mut called => return turn.map_err(|_| Error::cancelled()),
                // A waiting request may have become urgent in the meantime.
                () = tokio::time::sleep(Duration::from_millis(50)) => self.advance(),
            }
        }
    }

    fn advance(&self) {
        loop {
            let mut state = self.state();
            state.waiting.retain(|w| !w.go.is_closed());
            let next = state
                .waiting
                .iter()
                .enumerate()
                .min_by_key(|(_, w)| (w.urgency.get(), w.serial))
                .map(|(i, w)| (i, relaxed(w.urgency.get())));
            let Some((at, relaxed)) = next else { return };
            if state.running >= TOGETHER || (relaxed && state.relaxed >= RELAXED) {
                return;
            }
            let waiter = state.waiting.swap_remove(at);
            state.running += 1;
            state.relaxed += usize::from(relaxed);
            drop(state);
            let turn = Turn {
                queue: Some(self.clone()),
                relaxed,
            };
            if let Err(mut turn) = waiter.go.send(turn) {
                // It left just now. Give the place back here, not by dropping the turn,
                // which would come back into this function.
                turn.queue = None;
                self.release(relaxed);
            }
        }
    }
    fn release(&self, relaxed: bool) {
        let mut state = self.state();
        state.running -= 1;
        state.relaxed -= usize::from(relaxed);
    }

    /// Requests being answered and waiting.
    pub fn load(&self) -> (usize, usize) {
        let state = self.state();
        (state.running, state.waiting.len())
    }
    pub fn is_idle(&self) -> bool {
        self.load() == (0, 0)
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(queue) = self.queue.take() {
            queue.release(self.relaxed);
            queue.advance();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancellation_wins_over_a_turn_granted_before_the_next_poll() {
        let queue = Queue::default();
        let ctl = Ctl::new(Priority::Background);
        let mut held = Vec::new();
        for _ in 0..RELAXED {
            held.push(queue.turn(&ctl).await.unwrap());
        }
        let mut waiting = std::pin::pin!(queue.turn(&ctl));
        tokio::select! {
            biased;
            _ = &mut waiting => panic!("a background place was not free"),
            () = std::future::ready(()) => {}
        }
        ctl.cancel.cancel();
        drop(held);
        assert!(waiting.await.is_err_and(|e| e.is_cancelled()));
        assert!(queue.is_idle());
    }

    #[tokio::test]
    async fn urgent_requests_overtake() {
        let queue = Queue::default();
        let mut held = Vec::new();
        for _ in 0..RELAXED {
            held.push(queue.turn(&Ctl::new(Priority::Background)).await.unwrap());
        }
        let order = Arc::new(Mutex::new(Vec::new()));
        let ask = |name: &'static str, ctl: Ctl| {
            let (queue, order) = (queue.clone(), order.clone());
            tokio::spawn(async move {
                let turn = queue.turn(&ctl).await?;
                order.lock().unwrap().push(name);
                drop(turn);
                Ok::<_, Error>(())
            })
        };
        let background = ask("download", Ctl::new(Priority::Background));
        let ahead = Ctl::new(Priority::Prefetch);
        let prefetch = ask("page ahead", ahead.clone());
        let left = Ctl::new(Priority::Background);
        let gone = ask("given up", left.clone());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(queue.load(), (RELAXED, 3));
        // There is always room for the page on screen.
        ask("page", Ctl::new(Priority::Visible))
            .await
            .unwrap()
            .unwrap();
        left.cancel.cancel();
        assert!(gone.await.unwrap().is_err());
        // The page ahead becomes the page on screen.
        ahead.urgency.raise(Priority::Visible);
        prefetch.await.unwrap().unwrap();
        assert!(!background.is_finished());
        drop(held);
        background.await.unwrap().unwrap();
        assert_eq!(*order.lock().unwrap(), ["page", "page ahead", "download"]);
        assert!(queue.is_idle());
    }
}
