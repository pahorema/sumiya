//! Reading with a controller. The buttons do what keys do; the sticks move the page and
//! the triggers zoom for as long as they are held.
use super::{Reader, commands};
use crate::Ui;
use rune::Tx;
use std::sync::mpsc;
use sumiya_core::NoticeLevel;
use sumiya_i18n::t;
use sumiya_platform::pad::{PadBattery, PadButton, PadEvent, Pads, Sticks};

/// Pixels per second and per point of scale with a stick pushed all the way.
const SPEED: f64 = 1500.;

#[derive(Default)]
pub struct Pad {
    pads: Option<Pads>,
    pub(super) events: Option<mpsc::Receiver<PadEvent>>,
    /// Starting failed: once is enough.
    given_up: bool,
    active: bool,
    sticks: Sticks,
}
/// What a button asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    /// Forward or back in the book.
    Turn(bool),
    /// Along the page: across or down, and which way.
    Arrow(usize, bool),
    /// A command by name.
    Command(&'static str),
    Bars,
    Close,
}
fn wish(button: PadButton) -> Wish {
    match button {
        PadButton::A | PadButton::RightShoulder => Wish::Turn(true),
        PadButton::LeftShoulder => Wish::Turn(false),
        PadButton::Left => Wish::Arrow(0, false),
        PadButton::Right => Wish::Arrow(0, true),
        PadButton::Up => Wish::Arrow(1, false),
        PadButton::Down => Wish::Arrow(1, true),
        PadButton::B => Wish::Close,
        PadButton::X => Wish::Command("reader-bookmark"),
        PadButton::Y if crate::theme::is_mobile() => Wish::Bars,
        PadButton::Y => Wish::Command("reader-immersive"),
        PadButton::Start => Wish::Command("reader-options"),
        PadButton::Back => Wish::Command("reader-pages"),
        PadButton::LeftStick => Wish::Command("reader-zoom-reset"),
        PadButton::RightStick => Wish::Command("reader-guided"),
    }
}

impl Pad {
    /// Listen to controllers while the reader wants that.
    pub fn start(&mut self, ui: &Ui) {
        let wanted = ui.settings().reader.controller && !ui.headless;
        if !wanted {
            self.set_active(false);
            self.pads = None;
            self.events = None;
            return;
        }
        if self.pads.is_some() || self.given_up {
            return;
        }
        let (send, events) = mpsc::channel();
        let desk = ui.desk();
        match Pads::new(move |event| {
            if send.send(event).is_ok() {
                desk.wake();
            }
        }) {
            Ok(pads) => {
                self.active = ui.window().focused;
                pads.set_active(self.active);
                self.pads = Some(pads);
                self.events = Some(events);
            }
            Err(e) => {
                tracing::warn!("controllers: {e:#}");
                self.given_up = true;
            }
        }
    }
    pub fn set_active(&mut self, active: bool) {
        if let Some(pads) = &self.pads
            && active != self.active
        {
            pads.set_active(active);
        }
        self.active = active;
        if !active {
            self.sticks = Sticks::default();
        }
    }
}

impl Reader {
    /// What the controller did since the last frame. True when that changed the screen.
    pub(super) fn pad_tick(&mut self, ui: &mut Ui, tx: &mut Tx, dt: f64) -> bool {
        let mut dirty = false;
        let blocked = ui.window().overlays.busy();
        // Android can navigate a menu with the same keys that turn the pages.
        #[cfg(target_os = "android")]
        self.pad.set_active(self.focused && !blocked);
        if blocked {
            self.pad.sticks = Sticks::default();
        }
        while let Some(event) = self.pad.events.as_ref().and_then(|e| e.try_recv().ok()) {
            self.touch();
            match event {
                PadEvent::Pressed { button, repeat } => {
                    let wish = wish(button);
                    if repeat && !matches!(wish, Wish::Turn(_) | Wish::Arrow(..)) {
                        continue;
                    }
                    if blocked {
                        if wish == Wish::Close {
                            dirty |= ui.dismiss();
                        }
                        continue;
                    }
                    match wish {
                        Wish::Turn(forward) => self.turn_page(ui, tx, forward),
                        Wish::Arrow(axis, forward) => self.arrow(ui, tx, axis, forward),
                        Wish::Bars => self.toggle_bars(),
                        // Commands look for the reader in the state, where it is not
                        // while its own code runs.
                        Wish::Command(id) => ui.desk().put(move |ui, tx| {
                            if let Some(command) = commands::COMMANDS.iter().find(|c| c.id == id) {
                                (command.run)(ui, tx);
                            }
                        }),
                        Wish::Close => {
                            if !self.close_something(tx) && ui.can_go(false) {
                                ui.desk().put(|ui, _| ui.step(false));
                            }
                        }
                    }
                    dirty = true;
                }
                PadEvent::Moved(sticks) if !blocked => self.pad.sticks = sticks,
                PadEvent::Released(_) | PadEvent::Moved(_) => {}
                PadEvent::Connected(_) => {
                    ui.overlays()
                        .toast(NoticeLevel::Info, t("notice-controller-connected"));
                    dirty = true;
                }
                PadEvent::Disconnected => {
                    self.pad.sticks = Sticks::default();
                    ui.overlays()
                        .toast(NoticeLevel::Info, t("notice-controller-disconnected"));
                    dirty = true;
                }
                PadEvent::Battery(PadBattery::Empty | PadBattery::Low) => {
                    ui.overlays()
                        .toast(NoticeLevel::Warning, t("notice-controller-battery"));
                    dirty = true;
                }
                PadEvent::Battery(_) => {}
            }
        }
        let s = self.pad.sticks;
        if s.at_rest() {
            return dirty;
        }
        let dt = dt.min(0.05);
        let push = |a: f32, b: f32| f64::from(if a.abs() > b.abs() { a } else { b });
        let speed = SPEED * self.laid_for.get().scale * dt;
        // Squared: small movements for looking around, large ones for travelling.
        let curve = |v: f64| v * v.abs();
        let by = [
            curve(push(s.left.0, s.right.0)) * speed,
            -curve(push(s.left.1, s.right.1)) * speed,
        ];
        let zoom = f64::from(s.triggers.1 - s.triggers.0);
        let middle = self.middle();
        let camera = &mut self.stage.get_mut().camera;
        camera.pan(by);
        if zoom.abs() > 0.02 {
            self.guided.leave_frame();
            self.stage
                .get_mut()
                .camera
                .zoom_by((zoom * dt * 1.6).exp(), middle, false);
            self.zoomed(tx);
        }
        self.moving = true;
        tx.wake_after(std::time::Duration::ZERO);
        dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_command_of_the_pad_exists() {
        for button in [
            PadButton::Up,
            PadButton::Down,
            PadButton::Left,
            PadButton::Right,
            PadButton::Start,
            PadButton::Back,
            PadButton::LeftStick,
            PadButton::RightStick,
            PadButton::LeftShoulder,
            PadButton::RightShoulder,
            PadButton::A,
            PadButton::B,
            PadButton::X,
            PadButton::Y,
        ] {
            if let Wish::Command(id) = wish(button) {
                assert!(commands::COMMANDS.iter().any(|c| c.id == id), "{id}");
            }
        }
    }
}
