use super::{size, text};
use crate::{Adapter, Display};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError},
        Graphics::{
            Dxgi::{
                Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, CreateDXGIFactory1,
                DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
                DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1, IDXGIOutput6,
            },
            Gdi::{
                DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, HMONITOR,
                MONITORINFO,
            },
        },
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            SystemInformation::{
                GetLogicalProcessorInformationEx, GlobalMemoryStatusEx, MEMORYSTATUSEX,
                RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
            },
            Threading::GetCurrentProcess,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                GetDpiForMonitor, MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::MONITORINFOF_PRIMARY,
        },
    },
    core::{Interface, PCWSTR, Result},
};

/// Bytes of memory installed and free.
pub fn memory() -> Result<(u64, u64)> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size::<MEMORYSTATUSEX>(),
        ..Default::default()
    };
    // SAFETY: `status` is a live structure that states its own size.
    unsafe { GlobalMemoryStatusEx(&mut status) }?;
    Ok((status.ullTotalPhys, status.ullAvailPhys))
}

/// Bytes this process keeps in memory, and bytes only it uses.
pub fn process_memory() -> Option<(u64, u64)> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size::<PROCESS_MEMORY_COUNTERS_EX>(),
        ..Default::default()
    };
    // SAFETY: the extended structure starts like the plain one, and `cb` tells which it is.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast(),
            size::<PROCESS_MEMORY_COUNTERS_EX>(),
        )
    };
    ok.as_bool()
        .then_some((counters.WorkingSetSize as u64, counters.PrivateUsage as u64))
}

pub fn physical_cores() -> Option<usize> {
    let mut length = 0;
    // SAFETY: without a buffer the call only reports the length it needs.
    let first =
        unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut length) };
    // SAFETY: reads this thread's last error.
    if first.is_ok() || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }
    // Eight byte alignment, as the records need.
    let mut buffer = vec![0u64; (length as usize).div_ceil(8)];
    // SAFETY: the buffer is aligned and holds at least `length` bytes.
    unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buffer.as_mut_ptr().cast()),
            &mut length,
        )
    }
    .ok()?;
    let bytes = (length as usize).min(buffer.len() * 8);
    let header = std::mem::offset_of!(SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX, Anonymous);
    let (mut at, mut cores) = (0, 0);
    while at + header <= bytes {
        // SAFETY: the relation and the size of the record lie inside the buffer, checked
        // above; records are aligned to eight bytes.
        let step = unsafe {
            let record = buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            (&raw const (*record).Size).read()
        } as usize;
        if step < header {
            break;
        }
        cores += 1;
        at += step;
    }
    (cores > 0).then_some(cores)
}

/// Graphics adapters and the screens attached to them.
pub fn graphics() -> Result<(Vec<Adapter>, Vec<Display>)> {
    let _aware = PerMonitor::enter();
    let (mut adapters, mut displays) = (Vec::new(), Vec::new());
    // SAFETY: COM calls on interfaces owned by this function; every structure passed out
    // is live for the call. Enumerations end with an error.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for index in 0..16 {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            let desc = adapter.GetDesc1()?;
            let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() {
                // An adapter that cannot tell reports nothing, as zeroes.
                let _ =
                    adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory);
            }
            let name = text(&desc.Description);
            for output in 0..16 {
                let Ok(output) = adapter.EnumOutputs(output) else {
                    break;
                };
                let Ok(output) = output.cast::<IDXGIOutput6>() else {
                    continue;
                };
                let screen = output.GetDesc1()?;
                if !screen.AttachedToDesktop.as_bool() {
                    continue;
                }
                let area = screen.DesktopCoordinates;
                displays.push(Display {
                    device: text(&screen.DeviceName),
                    adapter: name.clone(),
                    x: area.left,
                    y: area.top,
                    width: (area.right - area.left).unsigned_abs(),
                    height: (area.bottom - area.top).unsigned_abs(),
                    refresh_hz: refresh(&screen.DeviceName),
                    scale: scale(screen.Monitor),
                    primary: primary(screen.Monitor),
                    bits: screen.BitsPerColor,
                    hdr: screen.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
                    peak_nits: screen.MaxLuminance,
                });
            }
            adapters.push(Adapter {
                name,
                vendor: desc.VendorId,
                device: desc.DeviceId,
                luid: (i64::from(desc.AdapterLuid.HighPart) << 32)
                    | i64::from(desc.AdapterLuid.LowPart),
                dedicated: desc.DedicatedVideoMemory as u64,
                shared: desc.SharedSystemMemory as u64,
                budget: memory.Budget,
                used: memory.CurrentUsage,
                software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            });
        }
    }
    Ok((adapters, displays))
}

fn refresh(device: &[u16; 32]) -> u32 {
    let mut mode = DEVMODEW {
        dmSize: size::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let mut name = [0u16; 33];
    name[..32].copy_from_slice(device);
    // SAFETY: `name` ends with a zero and `mode` states its own size.
    let ok =
        unsafe { EnumDisplaySettingsW(PCWSTR(name.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
    // Zero and one both mean "whatever the hardware does".
    if ok.as_bool() && mode.dmDisplayFrequency > 1 {
        mode.dmDisplayFrequency
    } else {
        0
    }
}
fn scale(monitor: HMONITOR) -> f32 {
    let (mut x, mut y) = (0, 0);
    // SAFETY: a stale handle makes the call fail; both numbers are live.
    let ok = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if ok.is_ok() && x > 0 {
        x as f32 / 96.
    } else {
        1.
    }
}
fn primary(monitor: HMONITOR) -> bool {
    let mut info = MONITORINFO {
        cbSize: size::<MONITORINFO>(),
        ..Default::default()
    };
    // SAFETY: a stale handle makes the call fail; `info` states its own size.
    unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
        && info.dwFlags & MONITORINFOF_PRIMARY != 0
}

/// Real pixels and real scales for this thread, whatever the process declared.
struct PerMonitor(DPI_AWARENESS_CONTEXT);
impl PerMonitor {
    fn enter() -> Self {
        // SAFETY: a predefined context, for this thread only.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}
impl Drop for PerMonitor {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: gives back the context `enter` replaced.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}
