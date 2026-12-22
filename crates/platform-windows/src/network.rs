//! Whether there is a connection, and whether it costs money.
use crate::sys::Win;
use serde::Serialize;
use sumiya_core::Result;
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkCostType, NetworkInformation, NetworkStatusChangedEventHandler,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Connection {
    pub online: bool,
    /// Traffic is paid for or limited: a phone, a data plan, or a network the user marked.
    pub metered: bool,
}

/// Takes a few milliseconds: not for the interface thread.
pub fn connection() -> Connection {
    // Without a connection there is no profile, which Windows reports as an error.
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else {
        return Connection::default();
    };
    let online = profile
        .GetNetworkConnectivityLevel()
        .is_ok_and(|level| level == NetworkConnectivityLevel::InternetAccess);
    let metered = profile.GetConnectionCost().is_ok_and(|cost| {
        let kind = cost.NetworkCostType().unwrap_or(NetworkCostType::Unknown);
        matches!(kind, NetworkCostType::Fixed | NetworkCostType::Variable)
            || cost.Roaming().unwrap_or(false)
            || cost.OverDataLimit().unwrap_or(false)
    });
    Connection { online, metered }
}

/// Reports changes for as long as it lives.
pub struct NetworkWatch(i64);
impl NetworkWatch {
    /// `changed` runs on a thread of Windows, possibly several times for one change.
    pub fn new(changed: impl Fn(Connection) + Send + 'static) -> Result<Self> {
        let handler = NetworkStatusChangedEventHandler::new(move |_| {
            changed(connection());
            Ok(())
        });
        NetworkInformation::NetworkStatusChanged(&handler)
            .note("network notifications")
            .map(Self)
    }
}
impl Drop for NetworkWatch {
    fn drop(&mut self) {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(self.0);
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
        drop(NetworkWatch::new(|_| ()).unwrap());
    }
}
