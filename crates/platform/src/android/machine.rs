use super::sys::java;
pub use crate::kernel::{memory, physical_cores, process_memory};
use crate::{Adapter, Display, kernel};
use sumiya_core::Result;

/// A number made up at the first start and kept beside the profile. Other applications
/// cannot read it.
pub fn installation() -> Option<String> {
    let id = java::texts("installation", &[]).ok()?.into_iter().next()?;
    (id.len() == 32).then_some(id)
}
/// Android gives every application a user of its own.
pub fn user() -> String {
    rustix::process::getuid().as_raw().to_string()
}
pub fn cpu_name() -> Option<String> {
    let name = java::texts("processor", &[]).ok()?.into_iter().next()?;
    (!name.is_empty()).then_some(name)
}

pub fn graphics() -> Result<(Vec<Adapter>, Vec<Display>)> {
    let adapters = kernel::adapters();
    let name = adapters.first().map(|a| a.name.clone()).unwrap_or_default();
    let screen = java::texts("screen", &[])
        .ok()
        .and_then(|s| display(&s, name));
    Ok((adapters, screen.into_iter().collect()))
}
/// Name, width, height, refresh rate, pixels per point, whether HDR is on, its brightness.
fn display(said: &[String], adapter: String) -> Option<Display> {
    let [device, width, height, refresh, scale, hdr, peak] = said else {
        return None;
    };
    Some(Display {
        device: device.clone(),
        adapter,
        x: 0,
        y: 0,
        width: width.parse().ok()?,
        height: height.parse().ok()?,
        refresh_hz: refresh.parse::<f32>().ok()?.round() as u32,
        scale: scale.parse().ok()?,
        primary: true,
        bits: if hdr == "1" { 10 } else { 8 },
        hdr: hdr == "1",
        peak_nits: peak.parse().unwrap_or(0.),
    })
}
