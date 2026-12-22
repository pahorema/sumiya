use super::sys::Win;
use crate::Connection;
use sumiya_core::Result;
use windows::Networking::Connectivity::{
    NetworkConnectivityLevel, NetworkCostType, NetworkInformation, NetworkStatusChangedEventHandler,
};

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

pub struct Watch(i64);
impl Watch {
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
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = NetworkInformation::RemoveNetworkStatusChanged(self.0);
    }
}
