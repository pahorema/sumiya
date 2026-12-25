//! What the machine allows right now: battery, connection, someone at the keyboard.
use crate::App;
use std::{
    sync::{MutexGuard, PoisonError},
    time::Duration,
};
use sumiya_core::{Ctl, Event, Notice, NoticeLevel, Priority, Settings};
use sumiya_downloads::Hold;
use sumiya_platform::{Connection, NetworkWatch, Power, PowerWatch};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    pub power: Power,
    pub connection: Connection,
}

enum News {
    Power(Power),
    Connection(Connection),
}

/// No reading yet is different from a reading of "offline". In particular, the
/// command line runs without watches and can still make an explicit request.
#[derive(Default)]
pub(crate) struct Machine {
    power: Option<Power>,
    connection: Option<Connection>,
}

impl Machine {
    /// Keep all readings for the interface. Only wake jobs for changes to their policy.
    fn record(&mut self, item: News) -> bool {
        match item {
            News::Power(p) => self
                .power
                .replace(p)
                .is_none_or(|old| old.on_battery != p.on_battery || old.saver != p.saver),
            News::Connection(c) => self.connection.replace(c) != Some(c),
        }
    }

    fn saving(&self, settings: &Settings) -> bool {
        settings.power.always_save
            || settings.power.save_on_battery && self.power.is_some_and(|p| p.on_battery || p.saver)
    }

    fn hold(&self, settings: &Settings) -> Option<Hold> {
        // Do not start a queued chapter before both watches have answered.
        let (Some(power), Some(connection)) = (self.power, self.connection) else {
            return Some(Hold::Offline);
        };
        if !connection.online || settings.network.offline {
            Some(Hold::Offline)
        } else if power.on_battery && self.saving(settings) {
            Some(Hold::Battery)
        } else if connection.metered {
            Some(Hold::Metered)
        } else {
            None
        }
    }
}

impl App {
    fn condition_state(&self) -> MutexGuard<'_, Machine> {
        self.0
            .conditions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Cheap: the last readings from the system.
    pub fn conditions(&self) -> Conditions {
        let machine = self.condition_state();
        Conditions {
            power: machine.power.unwrap_or_default(),
            connection: machine.connection.unwrap_or_default(),
        }
    }
    /// Work nobody is waiting for should be put off.
    pub fn is_saving(&self) -> bool {
        self.condition_state().saving(&self.settings())
    }
    /// No request can leave the computer, by choice or for lack of a network.
    pub fn is_offline(&self) -> bool {
        self.settings().network.offline
            || self.condition_state().connection.is_some_and(|c| !c.online)
    }
    pub(crate) fn background_network(&self) -> bool {
        !self.settings().network.offline
            && self
                .condition_state()
                .connection
                .is_some_and(|c| c.online && !c.metered)
    }
    pub(crate) fn automatic_updates_allowed(&self) -> bool {
        let settings = self.settings();
        let machine = self.condition_state();
        settings.updates.library_hours > 0
            && machine.hold(&settings).is_none()
            && !machine.saving(&settings)
    }
    /// Nobody touched keyboard or mouse for that long.
    pub fn is_idle(&self, since: Duration) -> bool {
        sumiya_platform::idle_time().is_some_and(|t| t >= since)
    }

    pub(crate) fn watch_conditions(&self) {
        self.conditions_changed();
        let app = self.clone();
        self.exec().service("conditions", move |stop| async move {
            let (send, mut news) = tokio::sync::mpsc::unbounded_channel();
            // Register before sampling so a change during startup cannot be missed.
            let watches = app
                .exec()
                .disk(&Ctl::new(Priority::Visible), move || {
                    let first = send.clone();
                    let power = PowerWatch::new(move |p| drop(first.send(News::Power(p))));
                    if power.is_err() {
                        let _ = send.send(News::Power(sumiya_platform::power()));
                    }
                    let second = send.clone();
                    let network =
                        NetworkWatch::new(move |c| drop(second.send(News::Connection(c))));
                    if network.is_err() {
                        let _ = send.send(News::Connection(sumiya_platform::connection()));
                    }
                    Ok((power, network))
                })
                .await;
            if let Ok((power, network)) = &watches {
                for e in [power.as_ref().err(), network.as_ref().err()]
                    .into_iter()
                    .flatten()
                {
                    tracing::warn!("following the machine: {e:#}");
                }
            }
            loop {
                let item = tokio::select! {
                    () = stop.cancelled() => break,
                    item = news.recv() => item,
                };
                let Some(item) = item else {
                    stop.cancelled().await;
                    break;
                };
                let transition = {
                    let mut machine = app.condition_state();
                    let before = machine.connection;
                    if !machine.record(item) {
                        continue;
                    }
                    before.zip(machine.connection)
                };
                app.conditions_changed();
                if let Some((before, now)) = transition
                    && before.online != now.online
                    && !app.settings().network.offline
                {
                    let (level, key) = if now.online {
                        (NoticeLevel::Info, "notice-online")
                    } else {
                        (NoticeLevel::Warning, "notice-offline")
                    };
                    app.exec().emit(Event::Notice(Notice::new(level, key)));
                    if now.online
                        && let Err(e) = app.tracking().reconnected().await
                    {
                        tracing::warn!("trackers: {e:#}");
                    }
                }
            }
            // Dropping them waits for callbacks of Windows: not on a thread of the runtime.
            let _ = tokio::task::spawn_blocking(move || drop(watches)).await;
        });
    }
    /// Also after a change of the settings that decide what to do with them.
    pub(crate) fn conditions_changed(&self) {
        self.downloads()
            .hold(self.condition_state().hold(&self.settings()));
        self.0.changed.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_waits_for_both_readings_and_never_forces_an_offline_link() {
        let mut machine = Machine::default();
        let mut settings = Settings::default();
        let mut link = Connection {
            online: true,
            metered: true,
        };
        machine.record(News::Connection(link));
        assert_eq!(machine.hold(&settings), Some(Hold::Offline));
        machine.record(News::Power(Power::default()));
        assert_eq!(machine.hold(&settings), Some(Hold::Metered));
        link.metered = false;
        machine.record(News::Connection(link));
        assert_eq!(machine.hold(&settings), None);
        machine.record(News::Power(Power {
            on_battery: true,
            ..Power::default()
        }));
        assert_eq!(machine.hold(&settings), Some(Hold::Battery));
        settings.power.save_on_battery = false;
        assert_eq!(machine.hold(&settings), None);
        machine.record(News::Connection(Connection::default()));
        assert_eq!(machine.hold(&settings), Some(Hold::Offline));
    }

    #[test]
    fn metering_and_energy_saving_defer_automatic_not_manual_updates() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings_here(|s| s.updates.library_hours = 12);
        app.condition_state().record(News::Power(Power::default()));
        let mut link = Connection {
            online: true,
            metered: true,
        };
        app.condition_state().record(News::Connection(link));
        assert!(!app.automatic_updates_allowed() && !app.background_network());
        assert!(!app.is_offline());
        link.metered = false;
        app.condition_state().record(News::Connection(link));
        assert!(app.automatic_updates_allowed() && app.background_network());
        app.condition_state().record(News::Power(Power {
            on_battery: true,
            ..Power::default()
        }));
        assert!(!app.automatic_updates_allowed() && !app.is_offline());
        app.change_settings_here(|s| s.power.save_on_battery = false);
        assert!(app.automatic_updates_allowed());
        app.change_settings_here(|s| s.power.always_save = true);
        assert!(!app.automatic_updates_allowed());
        app.shutdown();
    }

    #[test]
    fn charge_changes_are_visible_without_waking_background_jobs() {
        let mut machine = Machine::default();
        let mut power = Power {
            on_battery: true,
            battery: Some(50),
            ..Power::default()
        };
        assert!(machine.record(News::Power(power)));
        power.battery = Some(49);
        power.seconds_left = Some(900);
        assert!(!machine.record(News::Power(power)));
        assert_eq!(machine.power, Some(power));
        power.on_battery = false;
        assert!(machine.record(News::Power(power)));
    }
}
