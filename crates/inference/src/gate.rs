//! Calls into the graphics driver that are under way.
//!
//! Windows cannot end a process while one of its threads is inside a driver that is
//! starting up: the process stays around for minutes, without a window and without an
//! owner. So whoever leaves closes the gate first, and waits for those inside.
use std::{
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use sumiya_core::{Error, Result};

#[derive(Default)]
struct State {
    inside: usize,
    closed: bool,
}
#[derive(Default)]
pub(crate) struct Gate {
    state: Mutex<State>,
    left: Condvar,
}
pub(crate) struct Inside<'a>(&'a Gate);

impl Gate {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Held for as long as the call lasts. Refused once the gate is closed.
    pub fn enter(&self) -> Result<Inside<'_>> {
        let mut state = self.state();
        if state.closed {
            return Err(Error::cancelled());
        }
        state.inside += 1;
        Ok(Inside(self))
    }
    /// Let nobody else in and wait for those inside. False if some are still there.
    pub fn close(&self, limit: Duration) -> bool {
        let mut state = self.state();
        state.closed = true;
        let (state, _) = self
            .left
            .wait_timeout_while(state, limit, |s| s.inside > 0)
            .unwrap_or_else(PoisonError::into_inner);
        state.inside == 0
    }
}
impl Drop for Inside<'_> {
    fn drop(&mut self) {
        self.0.state().inside -= 1;
        self.0.left.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Instant};

    #[test]
    fn leaving_waits_for_those_inside() {
        let gate = Arc::new(Gate::default());
        let other = gate.clone();
        let (tell, told) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _inside = other.enter().unwrap();
            tell.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(80));
        });
        told.recv().unwrap();
        assert!(!gate.close(Duration::from_millis(5)));
        let start = Instant::now();
        assert!(gate.close(Duration::from_secs(5)));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(gate.enter().is_err());
        worker.join().unwrap();
    }
}
