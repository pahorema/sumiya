//! What a Wayland desktop tells everyone: its screens, and when nobody uses it.
use crate::Display;
use std::{
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{
        wl_output::{self, WlOutput},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
    },
};
use wayland_protocols::{
    ext::idle_notify::v1::client::{
        ext_idle_notification_v1::{self, ExtIdleNotificationV1},
        ext_idle_notifier_v1::ExtIdleNotifierV1,
    },
    wp::color_management::v1::client::{
        wp_color_management_output_v1::{self, WpColorManagementOutputV1},
        wp_color_manager_v1::{self, TransferFunction, WpColorManagerV1},
        wp_image_description_info_v1::{self, WpImageDescriptionInfoV1},
        wp_image_description_v1::{self, WpImageDescriptionV1},
    },
    xdg::xdg_output::zv1::client::{
        zxdg_output_manager_v1::ZxdgOutputManagerV1,
        zxdg_output_v1::{self, ZxdgOutputV1},
    },
};

/// Outputs and seats a desktop can have before we stop counting.
const MOST: usize = 16;

fn socket() -> Option<PathBuf> {
    let name = std::env::var_os("WAYLAND_DISPLAY").filter(|name| !name.is_empty())?;
    // An absolute name stands on its own.
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default()).join(name))
}
/// The session is one of Wayland.
pub fn is_here() -> bool {
    socket().is_some_and(|socket| socket.exists())
}
/// A connection of our own. `WAYLAND_SOCKET`, which works once, is left to the windows.
fn connect() -> Option<Connection> {
    Connection::from_socket(UnixStream::connect(socket()?).ok()?).ok()
}
/// Every object of a kind the desktop announces, at the version we know at most.
fn each<I, D>(globals: &GlobalList, queue: &QueueHandle<D>, newest: u32) -> Vec<I>
where
    I: Proxy + 'static,
    D: Dispatch<I, usize> + 'static,
{
    let list = globals.contents().clone_list();
    let found = list
        .iter()
        .filter(|global| global.interface == I::interface().name);
    found
        .take(MOST)
        .enumerate()
        .map(|(at, global)| {
            let version = global.version.min(newest);
            globals.registry().bind(global.name, version, queue, at)
        })
        .collect()
}

// ── Screens ──

#[derive(Default)]
struct Screen {
    name: String,
    /// Where it stands and how large it looks, in the units of windows.
    place: Option<(i32, i32)>,
    size: Option<(i32, i32)>,
    pixels: (i32, i32),
    /// Thousandths of a hertz.
    refresh: i32,
    scale: i32,
    turned: bool,
    /// Candles per square metre: of plain white, and of the brightest point.
    white: u32,
    peak: u32,
    pq: bool,
}
#[derive(Default)]
struct Screens(Vec<Screen>);

/// The screens, or nothing outside Wayland.
pub fn screens(adapter: &str) -> Option<Vec<Display>> {
    let connection = connect()?;
    let (globals, mut queue): (_, EventQueue<Screens>) = registry_queue_init(&connection).ok()?;
    let handle = queue.handle();
    let outputs: Vec<WlOutput> = each(&globals, &handle, 4);
    let mut state = Screens(outputs.iter().map(|_| Screen::default()).collect());
    if let Ok(manager) = globals.bind::<ZxdgOutputManagerV1, _, _>(&handle, 1..=3, ()) {
        for (at, output) in outputs.iter().enumerate() {
            manager.get_xdg_output(output, &handle, at);
        }
    }
    if let Ok(manager) = globals.bind::<WpColorManagerV1, _, _>(&handle, 1..=2, ()) {
        for (at, output) in outputs.iter().enumerate() {
            manager
                .get_output(output, &handle, at)
                .get_image_description(&handle, at);
        }
    }
    // The answers to the requests, then the descriptions asked for when those came.
    for _ in 0..3 {
        queue.roundtrip(&mut state).ok()?;
    }
    Some(finish(state.0, adapter))
}

fn finish(screens: Vec<Screen>, adapter: &str) -> Vec<Display> {
    // Wayland does not say which one is the first. It is the one everything starts from.
    let first = screens
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| {
            let (x, y) = s.place.unwrap_or_default();
            (x.unsigned_abs().saturating_add(y.unsigned_abs()), x, y)
        })
        .map(|(at, _)| at);
    screens
        .into_iter()
        .enumerate()
        .filter(|(_, s)| s.pixels.0 > 0 && s.pixels.1 > 0)
        .map(|(at, s)| {
            let (width, height) = if s.turned {
                (s.pixels.1, s.pixels.0)
            } else {
                s.pixels
            };
            let scale = match s.size {
                Some((wide, _)) if wide > 0 => width as f32 / wide as f32,
                _ => s.scale as f32,
            };
            let (x, y) = s.place.unwrap_or_default();
            // Brighter than white is what high dynamic range means.
            let hdr = s.pq || s.white > 0 && s.peak > s.white;
            Display {
                device: s.name,
                adapter: adapter.to_owned(),
                x,
                y,
                width: width.unsigned_abs(),
                height: height.unsigned_abs(),
                refresh_hz: ((s.refresh + 500) / 1000).unsigned_abs(),
                scale: scale.max(1.),
                primary: Some(at) == first,
                bits: if hdr { 10 } else { 8 },
                hdr,
                peak_nits: s.peak as f32,
            }
        })
        .collect()
}

impl Dispatch<WlRegistry, GlobalListContents> for Screens {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlOutput, usize> for Screens {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_output::{Event, Mode, Transform};
        let Some(screen) = state.0.get_mut(*at) else {
            return;
        };
        match event {
            Event::Geometry {
                x, y, transform, ..
            } => {
                screen.place.get_or_insert((x, y));
                screen.turned = matches!(
                    transform,
                    WEnum::Value(
                        Transform::_90
                            | Transform::_270
                            | Transform::Flipped90
                            | Transform::Flipped270
                    )
                );
            }
            Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                refresh,
            } if flags.contains(Mode::Current) => {
                (screen.pixels, screen.refresh) = ((width, height), refresh);
            }
            Event::Scale { factor } => screen.scale = factor,
            Event::Name { name } => screen.name = name,
            _ => {}
        }
    }
}
impl Dispatch<ZxdgOutputV1, usize> for Screens {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zxdg_output_v1::Event;
        let Some(screen) = state.0.get_mut(*at) else {
            return;
        };
        match event {
            Event::LogicalPosition { x, y } => screen.place = Some((x, y)),
            Event::LogicalSize { width, height } => screen.size = Some((width, height)),
            Event::Name { name } => screen.name = name,
            _ => {}
        }
    }
}
impl Dispatch<WpImageDescriptionV1, usize> for Screens {
    fn event(
        _: &mut Self,
        description: &WpImageDescriptionV1,
        event: wp_image_description_v1::Event,
        at: &usize,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        use wp_image_description_v1::Event;
        if matches!(event, Event::Ready { .. } | Event::Ready2 { .. }) {
            description.get_information(queue, *at);
        }
    }
}
impl Dispatch<WpImageDescriptionInfoV1, usize> for Screens {
    fn event(
        state: &mut Self,
        _: &WpImageDescriptionInfoV1,
        event: wp_image_description_info_v1::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wp_image_description_info_v1::Event;
        let Some(screen) = state.0.get_mut(*at) else {
            return;
        };
        match event {
            Event::TfNamed { tf } => {
                screen.pq = tf == WEnum::Value(TransferFunction::St2084Pq);
            }
            Event::Luminances { reference_lum, .. } => screen.white = reference_lum,
            Event::TargetLuminance { max_lum, .. } => screen.peak = max_lum,
            _ => {}
        }
    }
}
impl Dispatch<WpColorManagerV1, ()> for Screens {
    fn event(
        _: &mut Self,
        _: &WpColorManagerV1,
        _: wp_color_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WpColorManagementOutputV1, usize> for Screens {
    fn event(
        _: &mut Self,
        _: &WpColorManagementOutputV1,
        _: wp_color_management_output_v1::Event,
        _: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Screens: ignore ZxdgOutputManagerV1);

// ── Idle time ──

/// The desktop speaks up after this long without a key or a movement. Nobody asks about
/// less.
const SHORTEST: Duration = Duration::from_secs(60);

/// When each seat was last seen in use, if it is not in use now.
type Rest = Arc<Mutex<Vec<Option<Instant>>>>;

pub struct Idle(Rest);
struct Seats(Rest);
impl Seats {
    fn set(&self, at: usize, since: Option<Instant>) {
        let mut seats = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seat) = seats.get_mut(at) {
            *seat = since;
        }
    }
}

impl Idle {
    /// Listens on a thread that sleeps until the desktop has something to say. `None` when
    /// this desktop never does.
    pub fn new() -> Option<Self> {
        let connection = connect()?;
        let (globals, mut queue): (_, EventQueue<Seats>) = registry_queue_init(&connection).ok()?;
        let handle = queue.handle();
        let notifier: ExtIdleNotifierV1 = globals.bind(&handle, 1..=2, ()).ok()?;
        let seats: Vec<WlSeat> = each(&globals, &handle, 1);
        if seats.is_empty() {
            return None;
        }
        let rest: Rest = Arc::new(Mutex::new(vec![None; seats.len()]));
        let after = SHORTEST.as_millis() as u32;
        for (at, seat) in seats.iter().enumerate() {
            if notifier.version() >= 2 {
                // Counts people only, and not a video that keeps the screen on.
                notifier.get_input_idle_notification(after, seat, &handle, at);
            } else {
                notifier.get_idle_notification(after, seat, &handle, at);
            }
        }
        let mut state = Seats(rest.clone());
        queue.roundtrip(&mut state).ok()?;
        std::thread::Builder::new()
            .name("idle".into())
            .spawn(move || {
                // Ends together with the desktop.
                while queue.blocking_dispatch(&mut state).is_ok() {}
                for at in 0..seats.len() {
                    state.set(at, None);
                }
            })
            .ok()?;
        Some(Self(rest))
    }
    /// Zero while someone is there, or left less than a minute ago.
    pub fn time(&self) -> Duration {
        let seats = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let times = seats.iter().map(|since| {
            since.map_or(Duration::ZERO, |since| {
                since.elapsed().saturating_add(SHORTEST)
            })
        });
        times.min().unwrap_or_default()
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for Seats {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<WlSeat, usize> for Seats {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wl_seat::Event,
        _: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<ExtIdleNotificationV1, usize> for Seats {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use ext_idle_notification_v1::Event;
        match event {
            Event::Idled => state.set(*at, Some(Instant::now())),
            Event::Resumed => state.set(*at, None),
            _ => {}
        }
    }
}
delegate_noop!(Seats: ignore ExtIdleNotifierV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_are_put_together() {
        let screens = vec![
            Screen {
                name: "DP-1".into(),
                place: Some((1512, 0)),
                size: Some((1080, 1920)),
                pixels: (3840, 2160),
                refresh: 143_981,
                scale: 2,
                turned: true,
                white: 203,
                peak: 1000,
                pq: false,
            },
            Screen {
                name: "eDP-1".into(),
                place: Some((0, 0)),
                size: Some((1512, 982)),
                pixels: (2268, 1473),
                refresh: 60_000,
                scale: 2,
                white: 200,
                peak: 200,
                ..Screen::default()
            },
            // Switched off.
            Screen::default(),
        ];
        let made = finish(screens, "Card");
        assert_eq!(made.len(), 2);
        let (tall, own) = (&made[0], &made[1]);
        assert_eq!((tall.width, tall.height), (2160, 3840));
        assert_eq!((tall.refresh_hz, tall.scale, tall.hdr), (144, 2., true));
        assert_eq!((own.refresh_hz, own.scale, own.hdr), (60, 1.5, false));
        assert!(own.primary && !tall.primary);
    }
    #[test]
    fn idle_seats() {
        let idle = Idle(Arc::new(Mutex::new(vec![None, Some(Instant::now())])));
        assert_eq!(idle.time(), Duration::ZERO, "someone is at the other one");
        *idle.0.lock().unwrap() = vec![Some(Instant::now())];
        assert!(idle.time() >= SHORTEST);
    }
}
