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

    pub(crate) fn is_away(&self) -> bool {
        self.0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .away
            .is_some()
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn set_away(&self, away: bool) -> bool {
        let mut settings = self
            .0
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if settings.away.is_some() == away {
            return false;
        }
        settings.set_away(away);
        drop(settings);
        self.configure_extensions();
        self.conditions_changed();
        true
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn download_service(&self) -> bool {
        self.0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .foreground
    }

    /// Automatic starts require a visible window.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn set_download_service(&self, running: bool) -> bool {
        self.download_service_state(running, false)
    }

    /// The person can also start the service from a notification, without a window.
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn download_service_state(&self, running: bool, from_notice: bool) -> bool {
        let mut settings = self
            .0
            .settings
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if settings.foreground == running || (running && !from_notice && settings.away.is_some()) {
            return false;
        }
        settings.foreground = running;
        let away = settings.away.is_some();
        drop(settings);
        if away {
            self.configure_extensions();
            self.conditions_changed();
        }
        true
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
        self.condition_state()
            .saving(&crate::read(&self.0.settings))
    }
    /// No request can leave the computer, by choice or for lack of a network.
    pub fn is_offline(&self) -> bool {
        crate::read(&self.0.settings).network.offline
            || self.condition_state().connection.is_some_and(|c| !c.online)
    }
    pub(crate) fn background_network(&self) -> bool {
        !crate::read(&self.0.settings).network.offline
            && self
                .condition_state()
                .connection
                .is_some_and(|c| c.online && !c.metered)
    }
    pub(crate) fn automatic_updates_allowed(&self) -> bool {
        let settings = crate::read(&self.0.settings);
        let machine = self.condition_state();
        settings.updates.library_hours > 0
            && machine.hold(&settings).is_none()
            && !machine.saving(&settings)
    }
    /// Nobody touched keyboard or mouse for that long.
    pub async fn is_idle(&self, since: Duration) -> bool {
        self.exec()
            .disk(&Ctl::new(Priority::Background), move || {
                Ok(sumiya_platform::idle_time().is_some_and(|t| t >= since))
            })
            .await
            .unwrap_or(false)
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
                let (transition, power_changed) = {
                    let mut machine = app.condition_state();
                    let before = machine.connection;
                    let power_changed = machine.power.is_some() && matches!(item, News::Power(_));
                    if !machine.record(item) {
                        continue;
                    }
                    (before.zip(machine.connection), power_changed)
                };
                app.conditions_changed();
                if cfg!(target_os = "android") && power_changed {
                    // Reevaluate automatic enhancement and its explanation on screen.
                    app.exec().emit(Event::Settings);
                }
                if let Some((before, now)) = transition
                    && before.online != now.online
                    && !crate::read(&app.0.settings).network.offline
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
            // Dropping the watches can wait for system callbacks: keep it off the runtime.
            let _ = tokio::task::spawn_blocking(move || drop(watches)).await;
        });
    }
    /// Also after a change of the settings that decide what to do with them.
    pub(crate) fn conditions_changed(&self) {
        let machine = self.condition_state();
        let settings = self
            .0
            .settings
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let away = settings.away.is_some();
        let hold = if away && !settings.foreground {
            Some(Hold::Away)
        } else {
            machine.hold(&settings.now)
        };
        self.downloads().apply_hold(hold, away);
        drop(settings);
        drop(machine);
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
    fn going_away_defers_network_jobs_and_preparation_without_changing_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings_here(|s| {
            s.updates.library_hours = 12;
            s.upscaling.on_battery = true;
        });
        app.condition_state().record(News::Power(Power::default()));
        app.condition_state().record(News::Connection(Connection {
            online: true,
            metered: false,
        }));
        assert!(app.set_away(true));
        assert!(app.is_saving() && app.is_offline());
        assert!(!app.automatic_updates_allowed() && !app.background_network());
        assert!(!app.may_enhance());
        assert!(!app.settings().network.offline);
        app.change_settings(|s| s.library.start_home = !s.library.start_home);
        assert!(app.is_offline());
        assert!(app.set_away(false));
        assert!(app.automatic_updates_allowed() && app.background_network());
        assert!(app.may_enhance() && !app.is_offline());
        app.shutdown();
        assert!(!app.database().settings().unwrap().network.offline);
    }

    #[test]
    fn a_download_button_can_keep_the_queue_online_but_not_automatic_work() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::open_quietly(sumiya_core::Paths::single(dir.path())).unwrap();
        app.change_settings_here(|s| s.updates.library_hours = 12);
        app.condition_state().record(News::Power(Power::default()));
        app.condition_state().record(News::Connection(Connection {
            online: true,
            metered: false,
        }));
        let offline = || app.0.settings.read().unwrap().downloads().network.offline;
        assert!(app.set_download_service(true));
        // Activity.onStop can come alone, or after Rune already hid its window.
        assert!(app.set_away(true));
        assert!(!app.set_away(true));
        assert!(app.download_service() && !offline());
        assert!(app.extensions().http().is_offline());
        assert!(app.is_saving() && app.is_offline());
        assert!(!app.automatic_updates_allowed() && !app.background_network());
        assert!(!app.may_enhance());
        app.change_settings(|s| s.network.offline = true);
        assert!(offline());
        app.change_settings(|s| s.network.offline = false);
        assert!(!offline());
        assert!(app.set_download_service(false));
        assert!(offline());
        assert!(!app.set_download_service(true));
        assert!(app.download_service_state(true, true));
        assert!(!offline());
        assert!(app.is_offline() && !app.automatic_updates_allowed());
        assert!(app.set_download_service(false));
        assert!(offline());
        assert!(app.set_away(false));
        assert!(!app.set_away(false));
        assert!(!offline() && !app.extensions().http().is_offline());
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
