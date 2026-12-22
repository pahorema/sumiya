//! What the machine allows right now: battery, connection, someone at the keyboard.
use crate::App;
use std::{sync::PoisonError, time::Duration};
use sumiya_core::{Ctl, Event, Notice, NoticeLevel, Priority};
use sumiya_downloads::Hold;
use sumiya_platform::{Connection, NetworkWatch, Power, PowerWatch};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    pub power: Power,
    pub connection: Connection,
}

impl App {
    /// Cheap: the last thing Windows said.
    pub fn conditions(&self) -> Conditions {
        *self
            .0
            .conditions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
    /// Work nobody is waiting for should be put off.
    pub fn is_saving(&self) -> bool {
        let (power, settings) = (self.conditions().power, self.settings());
        settings.power.always_save
            || settings.power.save_on_battery && (power.on_battery || power.saver)
    }
    /// No request can leave the computer, by choice or for lack of a network.
    pub fn is_offline(&self) -> bool {
        self.settings().network.offline || !self.conditions().connection.online
    }
    /// Nobody touched keyboard or mouse for that long.
    pub fn is_idle(&self, since: Duration) -> bool {
        sumiya_platform::idle_time().is_some_and(|t| t >= since)
    }

    pub(crate) fn watch_conditions(&self) {
        let app = self.clone();
        self.exec().service("conditions", move |stop| async move {
            enum News {
                Power(Power),
                Connection(Connection),
            }
            let (send, mut news) = tokio::sync::mpsc::unbounded_channel();
            // Asking takes a few milliseconds, and the watches live on this task.
            let (first, second) = (send.clone(), send);
            let watches = app
                .exec()
                .disk(&Ctl::new(Priority::Visible), move || {
                    let _ = second.send(News::Connection(sumiya_platform::connection()));
                    let power = PowerWatch::new(move |p| drop(first.send(News::Power(p))));
                    let network =
                        NetworkWatch::new(move |c| drop(second.send(News::Connection(c))));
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
            let mut known = false;
            loop {
                let item = tokio::select! {
                    () = stop.cancelled() => break,
                    item = news.recv() => item,
                };
                let Some(item) = item else {
                    stop.cancelled().await;
                    break;
                };
                let before = app.conditions();
                {
                    let mut now = app
                        .0
                        .conditions
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    match item {
                        News::Power(p) => now.power = p,
                        News::Connection(c) => now.connection = c,
                    }
                }
                let now = app.conditions();
                if known
                    && before.connection.online != now.connection.online
                    && !app.settings().network.offline
                {
                    let (level, key) = if now.connection.online {
                        (NoticeLevel::Info, "notice-online")
                    } else {
                        (NoticeLevel::Warning, "notice-offline")
                    };
                    app.exec().emit(Event::Notice(Notice::new(level, key)));
                    if now.connection.online
                        && let Err(e) = app.tracking().reconnected().await
                    {
                        tracing::warn!("trackers: {e:#}");
                    }
                }
                known |= now.connection != Connection::default();
                if before != now {
                    app.conditions_changed();
                }
            }
            // Dropping them waits for callbacks of Windows: not on a thread of the runtime.
            let _ = tokio::task::spawn_blocking(move || drop(watches)).await;
        });
    }
    /// Also after a change of the settings that decide what to do with them.
    pub(crate) fn conditions_changed(&self) {
        let now = self.conditions();
        self.downloads()
            .hold(if self.is_saving() && now.power.on_battery {
                Some(Hold::Battery)
            } else if now.connection.metered {
                Some(Hold::Metered)
            } else {
                None
            });
        self.0.changed.notify_waiters();
    }
}
