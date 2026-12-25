//! Whether there is a connection, and whether it costs money.
use crate::os;
use serde::Serialize;
use sumiya_core::Result;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Connection {
    pub online: bool,
    /// Traffic is paid for or limited: a phone, a data plan, or a network the user marked.
    pub metered: bool,
}

/// Takes a few milliseconds: not for the interface thread.
pub fn connection() -> Connection {
    os::network::connection()
}

/// Reports changes for as long as it lives.
pub struct NetworkWatch {
    _watch: os::network::Watch,
}
impl NetworkWatch {
    /// Reports the current connection after registration, then any changes.
    /// The first call may happen before this returns; subsequent calls run off-thread.
    pub fn new(changed: impl Fn(Connection) + Send + 'static) -> Result<Self> {
        os::network::Watch::new(changed).map(|watch| Self { _watch: watch })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_can_be_asked_and_watched() {
        let started = std::time::Instant::now();
        let now = connection();
        println!("{now:?} in {:?}", started.elapsed());
        let (send, receive) = std::sync::mpsc::channel();
        let _watch = NetworkWatch::new(move |connection| {
            let _ = send.send(connection);
        })
        .unwrap();
        receive
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
    }
}
