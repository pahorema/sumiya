//! The application outside its windows: notification area, taskbar, jump list, links and
//! files handed over by the system or by a second start.
use crate::{At, Reading, Route, Ui, state::MAIN};
use rune::{
    AppHandle, Tx,
    jump_list::{JumpItem, JumpList, set_jump_list},
    tray::{Tray, TrayError, TrayEvent, TrayIcon, TrayItem, TraySpec},
};
use sumiya_core::{CloseAction, Event};
use sumiya_downloads::{Control, Hold, Target};
use sumiya_i18n::{t, t_args};
use sumiya_platform::{Launch, Progress, Request, Taskbar};

/// The icon at the sizes the taskbar asks for, from 100 to 300 percent.
const ICONS: [&[u8]; 5] = [
    include_bytes!("../../app/assets/sumiya-16.png"),
    include_bytes!("../../app/assets/sumiya-20.png"),
    include_bytes!("../../app/assets/sumiya-24.png"),
    include_bytes!("../../app/assets/sumiya-32.png"),
    include_bytes!("../../app/assets/sumiya-48.png"),
];
/// Titles in the jump list.
const RECENT: usize = 6;

#[derive(Default)]
pub struct Desktop {
    pub(crate) handle: Option<AppHandle<Ui>>,
    /// The last look at the queue has not come back yet.
    busy: bool,
    tray: Option<Tray>,
    taskbar: Taskbar,
    /// The tray's menu offers to resume rather than to pause.
    paused: bool,
    jump: Option<JumpList>,
    /// Serialize desktop entry writes. A later privacy change must win over a slow query.
    jump_busy: bool,
    jump_again: bool,
}

/// Outside Windows, the application icon offers shortcuts in place of a jump list.
#[cfg(not(windows))]
async fn on_icon(app: &sumiya_services::App, recent: &[sumiya_core::MangaSummary]) {
    let mut tasks = vec![
        (t("jump-resume").into_owned(), Launch::Resume),
        (t("jump-library").into_owned(), Launch::Library),
        (t("jump-downloads").into_owned(), Launch::Downloads),
    ];
    tasks.extend(
        recent
            .iter()
            .map(|title| (title.title.clone(), Launch::Manga(title.id))),
    );
    let ctl = sumiya_core::Ctl::new(sumiya_core::Priority::Background);
    let done = app
        .exec()
        .disk(&ctl, move || {
            sumiya_platform::Shell::new(sumiya_services::program()?).set_tasks(&tasks)
        })
        .await;
    if let Err(e) = done {
        tracing::warn!("actions of the icon: {e:#}");
    }
}

fn tray_icon() -> Result<TrayIcon, TrayError> {
    let mut all = ICONS.iter().map(|png| TrayIcon::from_png(png));
    let first = all.next().unwrap_or(Err(TrayError::Unsupported))?;
    all.try_fold(first, |icon, next| Ok(icon.with_representation(next?)))
}
fn tray_menu(paused: bool) -> Vec<TrayItem> {
    let item = |id: &str, key: &'static str| TrayItem::action(id, t(key).into_owned());
    vec![
        item("open", "tray-open"),
        item("resume", "jump-resume"),
        TrayItem::Separator,
        if paused {
            item("go-on", "tray-resume")
        } else {
            item("pause", "tray-pause")
        },
        TrayItem::Separator,
        item("quit", "tray-quit"),
    ]
}

impl Ui {
    /// Bring everything outside the window in line with the settings.
    pub fn desktop_setup(&mut self) {
        if self.headless {
            return;
        }
        let wanted =
            crate::system::HAS_WINDOWS && self.settings().windows.close == CloseAction::Tray;
        if wanted && self.desktop.tray.is_none() {
            let Some(handle) = self.desktop.handle.clone() else {
                return;
            };
            let icon = tray_icon();
            let made = icon.and_then(|icon| {
                let spec = TraySpec::new("sumiya", "Sumiya", icon)
                    .tooltip("Sumiya")
                    .menu(tray_menu(self.desktop.paused));
                Tray::new(spec, move |event| {
                    // Reaches the interface even while no window is open.
                    handle.update(move |ui, tx| ui.tray_event(&event, tx));
                })
            });
            match made {
                Ok(tray) => self.desktop.tray = Some(tray),
                Err(e) => tracing::warn!("notification area: {e:?}"),
            }
        } else if !wanted {
            self.desktop.tray = None;
        }
        if let Some(tray) = &self.desktop.tray {
            tray.set_menu(tray_menu(self.desktop.paused));
        }
        if !self.settings().windows.taskbar_progress {
            self.desktop.taskbar.set(Progress::None);
        }
        self.refresh_jump_list();
    }
    fn tray_event(&mut self, event: &TrayEvent, tx: &mut Tx) {
        match event {
            TrayEvent::Activate { .. } => self.come_forward(tx),
            TrayEvent::Menu(id) => match id.as_str() {
                "open" => self.come_forward(tx),
                "resume" => self.launch(Launch::Resume, tx, false),
                "pause" => self.pause_downloads(true),
                "go-on" => self.pause_downloads(false),
                "quit" => tx.quit(),
                _ => {}
            },
            _ => {}
        }
    }
    fn pause_downloads(&mut self, pause: bool) {
        let app = self.app.clone();
        let action = if pause {
            Control::Pause
        } else {
            Control::ResumePaused
        };
        self.act(
            async move { app.downloads().control(Target::All, action).await },
            |_, _, _| {},
        );
    }
    /// Show the main window again, or bring it to the front.
    pub fn come_forward(&mut self, tx: &mut Tx) {
        self.enter(Some(MAIN));
        if self.window().open {
            tx.focus_window(MAIN);
        } else if let Some(handle) = &self.desktop.handle {
            handle.open();
            self.window_mut().open = true;
            self.with_current(|screen, ui| screen.shown(ui));
        }
    }
    pub fn opened(&mut self) {
        self.window_mut().open = true;
        self.desktop_setup();
    }
    /// The main window closed. The application goes on in the notification area or in
    /// its other windows, or ends.
    pub fn closed(&mut self, tx: &mut Tx) {
        self.enter(Some(MAIN));
        self.hide_window();
        self.app.close_books();
        self.quit_if_alone(tx);
    }
    pub fn quit_if_alone(&mut self, tx: &mut Tx) {
        // Some desktops have no place for the icon, and do not say so when it is made.
        let tray = self.desktop.tray.as_ref();
        let icon = tray.is_some_and(|tray| tray.host_shown() != Some(false));
        if !icon && !self.windows.values().any(|w| w.open) {
            tx.quit();
        }
    }

    pub(crate) fn desktop_event(&mut self, event: &Event) {
        if self.headless {
            return;
        }
        match event {
            Event::Settings => self.desktop_setup(),
            Event::Queue | Event::Download(_) => self.refresh_downloads(),
            Event::Chapters(..) | Event::Library => self.refresh_jump_list(),
            _ => {}
        }
    }

    fn refresh_downloads(&mut self) {
        let wanted = crate::system::HAS_WINDOWS && self.settings().windows.taskbar_progress;
        if (!wanted && self.desktop.tray.is_none()) || self.desktop.busy {
            return;
        }
        self.desktop.busy = true;
        let app = self.app.clone();
        let desk = self.application_desk();
        self.app.exec().spawn(async move {
            // Pages arrive many times a second; the bar moves twice.
            app.pause_for(std::time::Duration::from_millis(500)).await;
            let progress = app.downloads().progress().await;
            desk.put(move |ui, _| {
                ui.desktop.busy = false;
                let Ok(progress) = progress else { return };
                let all = progress.all;
                let paused = all.active + all.queued == 0 && all.paused > 0;
                let shown =
                    if !ui.settings().windows.taskbar_progress || all.active + all.queued == 0 {
                        Progress::None
                    } else if matches!(progress.hold, Some(Hold::Space)) {
                        Progress::Failed(1000)
                    } else {
                        Progress::running(u64::from(all.pages_done), u64::from(all.pages))
                    };
                ui.desktop.taskbar.set(shown);
                if let Some(tray) = &ui.desktop.tray {
                    let tip = if all.active + all.queued > 0 {
                        t_args(
                            "tray-downloading",
                            &[("count", &(all.active + all.queued).to_string())],
                        )
                    } else {
                        "Sumiya".to_owned()
                    };
                    tray.set_tooltip(tip);
                    if paused != ui.desktop.paused {
                        tray.set_menu(tray_menu(paused));
                    }
                }
                ui.desktop.paused = paused;
            });
        });
    }

    pub(crate) fn refresh_jump_list(&mut self) {
        if self.desktop.jump_busy {
            self.desktop.jump_again = true;
            return;
        }
        self.desktop.jump_busy = true;
        let settings = self.settings();
        let private = settings.privacy.incognito || !settings.windows.jump_list;
        let app = self.app.clone();
        let desk = self.application_desk();
        self.app.exec().spawn(async move {
            let recent = if private {
                Vec::new()
            } else {
                app.quick_titles(String::new(), RECENT)
                    .await
                    .unwrap_or_default()
            };
            #[cfg(not(windows))]
            {
                let settings = app.settings();
                if settings.privacy.incognito || !settings.windows.jump_list {
                    on_icon(&app, &[]).await;
                } else {
                    on_icon(&app, &recent).await;
                }
            }
            desk.put(move |ui, _| {
                ui.desktop.jump_busy = false;
                if std::mem::take(&mut ui.desktop.jump_again) {
                    return ui.refresh_jump_list();
                }
                let link = |launch: Launch| launch.link().unwrap_or_default();
                let list = JumpList::new()
                    .task(JumpItem::new(t("jump-resume"), link(Launch::Resume)))
                    .task(JumpItem::new(t("jump-library"), link(Launch::Library)))
                    .task(JumpItem::new(t("jump-downloads"), link(Launch::Downloads)))
                    .category(
                        t("jump-recent"),
                        recent
                            .iter()
                            .map(|title| JumpItem::new(&title.title, link(Launch::Manga(title.id))))
                            .collect(),
                    );
                if ui.desktop.jump.as_ref() != Some(&list) {
                    set_jump_list(list.clone());
                    ui.desktop.jump = Some(list);
                }
            });
        });
    }

    /// The command line of a later start: files, links of the jump list or of a
    /// notification, or nothing but the wish to see the window.
    pub fn requested(&mut self, request: Request, tx: &mut Tx) {
        if request.launches.is_empty() {
            if request.new_window {
                crate::shell::open_window(self, tx, Route::Home);
            } else {
                self.come_forward(tx);
            }
        }
        for launch in request.launches {
            self.launch(launch, tx, request.new_window);
        }
    }
    pub(crate) fn launch(&mut self, launch: Launch, tx: &mut Tx, new_window: bool) {
        let show = move |ui: &mut Ui, route, tx: &mut Tx| {
            if new_window {
                crate::shell::open_window(ui, tx, route);
            } else {
                ui.come_forward(tx);
                // A link to a place is the same as its button at the bottom of a phone.
                if crate::shell::primary(&route) {
                    ui.start(route);
                } else {
                    ui.go(route);
                }
            }
        };
        let route = match launch {
            Launch::Save(chapters) => {
                let app = self.app.clone();
                self.act(
                    async move { app.downloads().now(chapters, false).await },
                    |_, _, _| {},
                );
                return;
            }
            Launch::MarkRead(chapters) => {
                let app = self.app.clone();
                self.act(
                    async move { app.mark_read(chapters, true).await },
                    |_, (), _| {},
                );
                return;
            }
            Launch::PauseDownloads => return self.pause_downloads(true),
            // Sign-in pages answer on a local address; a browser may still bring us back.
            Launch::Callback { .. } => return self.come_forward(tx),
            Launch::Home => Route::Home,
            Launch::Library => Route::Library,
            Launch::Updates => Route::Updates,
            Launch::Downloads => Route::Downloads,
            Launch::Settings(None) => Route::Settings(None),
            Launch::Settings(Some(name)) => {
                let Some(section) = crate::screens::sections().find(|&s| s == name) else {
                    return;
                };
                Route::Settings(Some(section))
            }
            Launch::Manga(id) => Route::Manga(id),
            Launch::Chapter(chapter) => Route::Read(Reading {
                chapter,
                at: At::Resume,
            }),
            Launch::Resume => {
                let app = self.app.clone();
                return self.act(
                    async move { app.resume_last().await },
                    move |ui, chapter, tx| {
                        let route = chapter.map_or(Route::Library, |chapter| {
                            Route::Read(Reading {
                                chapter,
                                at: At::Resume,
                            })
                        });
                        show(ui, route, tx);
                    },
                );
            }
            Launch::Open(path) => {
                if !new_window {
                    self.come_forward(tx);
                    return crate::files::open_path(self, path);
                }
                let app = self.app.clone();
                return self.act(
                    async move { app.open_path(path).await },
                    move |ui, reading, tx| {
                        show(ui, Route::Read(reading.into()), tx);
                    },
                );
            }
        };
        show(self, route, tx);
    }
}
