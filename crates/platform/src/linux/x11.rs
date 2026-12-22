//! The same as `wayland`, for sessions of X11.
use crate::Display;
use std::time::Duration;
use x11rb::{
    connection::Connection,
    protocol::{
        randr::{ConnectionExt as _, ModeFlag},
        screensaver::ConnectionExt as _,
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

fn connect() -> Option<(RustConnection, u32)> {
    std::env::var_os("DISPLAY").filter(|name| !name.is_empty())?;
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    Some((connection, root))
}

pub fn screens(adapter: &str) -> Option<Vec<Display>> {
    let (connection, root) = connect()?;
    let depth = connection
        .setup()
        .roots
        .iter()
        .find(|screen| screen.root == root)?
        .root_depth;
    // Everything on the screen has one scale here.
    let scale = x11rb::resource_manager::new_from_default(&connection)
        .ok()
        .and_then(|all| all.get_value::<f32>("Xft.dpi", "Xft.Dpi").ok().flatten())
        .map_or(1., |dpi| dpi / 96.);
    let resources = connection
        .randr_get_screen_resources_current(root)
        .ok()?
        .reply()
        .ok()?;
    let refresh = |output: u32| -> Option<u32> {
        let time = resources.config_timestamp;
        let output = connection.randr_get_output_info(output, time).ok()?;
        let crtc = output.reply().ok()?.crtc;
        let mode = connection.randr_get_crtc_info(crtc, time).ok()?;
        let mode = mode.reply().ok()?.mode;
        let mode = resources.modes.iter().find(|m| m.id == mode)?;
        let mut lines = f64::from(mode.vtotal);
        if mode.mode_flags.contains(ModeFlag::DOUBLE_SCAN) {
            lines *= 2.;
        }
        if mode.mode_flags.contains(ModeFlag::INTERLACE) {
            lines /= 2.;
        }
        let dots = f64::from(mode.htotal) * lines;
        (dots > 0.).then(|| (f64::from(mode.dot_clock) / dots).round() as u32)
    };
    let monitors = connection
        .randr_get_monitors(root, true)
        .ok()?
        .reply()
        .ok()?
        .monitors;
    let any = monitors.iter().any(|m| m.primary);
    let screens = monitors.iter().enumerate().map(|(at, m)| Display {
        device: connection
            .get_atom_name(m.name)
            .ok()
            .and_then(|name| name.reply().ok())
            .map(|name| String::from_utf8_lossy(&name.name).into_owned())
            .unwrap_or_default(),
        adapter: adapter.to_owned(),
        x: m.x.into(),
        y: m.y.into(),
        width: m.width.into(),
        height: m.height.into(),
        refresh_hz: m.outputs.iter().find_map(|o| refresh(*o)).unwrap_or(0),
        scale: scale.max(1.),
        primary: if any { m.primary } else { at == 0 },
        bits: if depth == 30 { 10 } else { 8 },
        hdr: false,
        peak_nits: 0.,
    });
    Some(screens.collect())
}

pub struct Idle {
    connection: RustConnection,
    root: u32,
}
impl Idle {
    pub fn new() -> Option<Self> {
        let (connection, root) = connect()?;
        let idle = Self { connection, root };
        idle.time().map(|_| idle)
    }
    pub fn time(&self) -> Option<Duration> {
        let info = self.connection.screensaver_query_info(self.root).ok()?;
        let info = info.reply().ok()?;
        Some(Duration::from_millis(info.ms_since_user_input.into()))
    }
}
