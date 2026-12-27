use super::sys::Win;
use crate::Connection;
use std::sync::{Arc, Mutex, PoisonError};
use sumiya_core::Result;
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkCostType, NetworkInformation, NetworkStatusChangedEventHandler,
};

pub fn connection() -> Connection {
    // Without a connection there is no profile, which Windows reports as an error.
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else {
        return Connection::default();
    };
    // A network that blocks the page Windows checks with looks local, and is not. Constrained
    // is the page of a hotel that wants a password.
    let online = profile.GetNetworkConnectivityLevel().is_ok_and(|level| {
        level == NetworkConnectivityLevel::InternetAccess
            || level == NetworkConnectivityLevel::LocalAccess
    });
    let metered = profile.GetConnectionCost().is_ok_and(|cost| {
        let kind = cost.NetworkCostType().unwrap_or(NetworkCostType::Unknown);
        matches!(kind, NetworkCostType::Fixed | NetworkCostType::Variable)
            || cost.Roaming().unwrap_or(false)
            || cost.OverDataLimit().unwrap_or(false)
    });
    Connection { online, metered }
}

pub struct Watch(i64);
impl Watch {
    pub fn new(changed: impl Fn(Connection) + Send + 'static) -> Result<Self> {
        // Serialise the initial reading with callbacks: an older, slower lookup must
        // not overwrite the state of a network we have just switched to.
        let changed = Arc::new(Mutex::new(changed));
        let listener = changed.clone();
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            let report = listener.lock().unwrap_or_else(PoisonError::into_inner);
            report(connection());
            Ok(())
        });
        let watch =
            Self(NetworkInformation::NetworkStatusChanged(&handler).note("network notifications")?);
        let report = changed.lock().unwrap_or_else(PoisonError::into_inner);
        report(connection());
        Ok(watch)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(self.0);
    }
}
