use super::{
    activity::{self, Listener, Signal},
    sys::java,
};
use crate::Connection;
use sumiya_core::Result;

pub fn connection() -> Connection {
    // Without an answer a request is worth a try.
    let said = java::number("network", &[]).unwrap_or(1);
    Connection {
        online: said & 1 != 0,
        metered: said & 2 != 0,
    }
}

pub struct Watch {
    _listener: Listener,
}
impl Watch {
    pub fn new(changed: impl Fn(Connection) + Send + 'static) -> Result<Self> {
        // One change at a time, in the order they happen.
        let changed = std::sync::Mutex::new((changed, None));
        let look = move || {
            let mut state = changed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = connection();
            if state.1.replace(now) != Some(now) {
                (state.0)(now);
            }
        };
        let look = std::sync::Arc::new(look);
        let hear = look.clone();
        let listener = activity::listen(move |signal| {
            if signal == Signal::Network {
                hear();
            }
        });
        look();
        Ok(Self {
            _listener: listener,
        })
    }
}
