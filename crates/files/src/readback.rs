//! A seekable descriptor can still lead to a cloud process. Even a single read
//! may never return. Only the descriptor worker, not a disk job, can be stranded.
use std::{
    io::{self, ErrorKind},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use sumiya_core::{CancellationToken, Ctl};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
const LIMIT: usize = 8;
const PERIOD: Duration = Duration::from_millis(50);

struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(super) fn check() -> io::Result<()> {
    if Ctl::job_cancelled() {
        return Err(ErrorKind::ConnectionAborted.into());
    }
    Ok(())
}

pub(super) fn run<T: Send + 'static>(
    limit: Duration,
    read: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    check()?;
    ACTIVE
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < LIMIT).then_some(n + 1)
        })
        .map_err(|_| io::Error::new(ErrorKind::TimedOut, "document readers busy"))?;
    let slot = Slot;
    let deadline = Instant::now() + limit;
    let cancel = CancellationToken::new();
    let _stop = cancel.clone().drop_guard();
    let (send, receive) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("document-readback".into())
        .spawn(move || {
            let _slot = slot;
            let _ = send.send(Ctl::in_job(cancel, read));
        })?;
    loop {
        check()?;
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or(ErrorKind::TimedOut)?;
        match receive.recv_timeout(left.min(PERIOD)) {
            Ok(result) => {
                check()?;
                return result;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other("document reader stopped"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_ignoring_the_deadline_cannot_keep_the_disk_worker() {
        let (release, stalled) = mpsc::channel();
        let (send, done) = mpsc::channel();
        let result = run(Duration::from_millis(20), move || {
            let released = stalled.recv_timeout(Duration::from_secs(2)).is_ok();
            send.send((released, check().unwrap_err().kind())).unwrap();
            Ok(())
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::TimedOut);
        release.send(()).unwrap();
        assert_eq!(
            done.recv_timeout(Duration::from_secs(2)).unwrap(),
            (true, ErrorKind::ConnectionAborted)
        );
    }
}
