use std::{ffi::c_void, sync::Arc, time::Duration};
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HANDLE},
        System::{
            Power::{
                DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, GetSystemPowerStatus, HPOWERNOTIFY,
                POWERBROADCAST_SETTING, PowerSettingRegisterNotification,
                PowerSettingUnregisterNotification, SYSTEM_POWER_STATUS,
            },
            SystemInformation::GetTickCount,
            SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING},
            Threading::{
                GetCurrentThread, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
                ProcessPowerThrottling, SetProcessInformation, SetThreadInformation,
                THREAD_POWER_THROTTLING_CURRENT_VERSION, THREAD_POWER_THROTTLING_EXECUTION_SPEED,
                THREAD_POWER_THROTTLING_STATE, ThreadPowerThrottling,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
            WindowsAndMessaging::{DEVICE_NOTIFY_CALLBACK, PBT_POWERSETTINGCHANGE},
        },
    },
    core::{GUID, Result},
};

/// Windows 11 energy saver: 0 off, 1 standard, 2 high savings. Declared in `winnt.h`,
/// missing from the metadata the `windows` crate is made from.
const ENERGY_SAVER: GUID = GUID::from_u128(0x550e8400_e29b_41d4_a716_446655440000);

pub fn status() -> Result<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: fills a live structure.
    unsafe { GetSystemPowerStatus(&mut status) }?;
    Ok(status)
}

/// Time since the last key, click or movement anywhere in the session.
pub fn idle() -> Option<Duration> {
    let mut info = LASTINPUTINFO {
        cbSize: super::size::<LASTINPUTINFO>(),
        dwTime: 0,
    };
    // SAFETY: `info` is live and states its own size.
    let known = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    // SAFETY: no arguments. The counter wraps every 49 days, and so does the subtraction.
    let now = unsafe { GetTickCount() };
    known.then(|| Duration::from_millis(u64::from(now.wrapping_sub(info.dwTime))))
}

/// Let Windows run this thread on the most frugal cores and clocks.
pub fn throttle_thread(on: bool) -> Result<()> {
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on {
            THREAD_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    // SAFETY: the structure matches the information class and its size is given.
    unsafe {
        SetThreadInformation(
            GetCurrentThread(),
            ThreadPowerThrottling,
            (&raw const state).cast(),
            super::size::<THREAD_POWER_THROTTLING_STATE>(),
        )
    }
}

pub fn throttle_process(process: HANDLE, on: bool) -> Result<()> {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if on {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    // SAFETY: the structure matches the information class and its size is given. A handle
    // that is not a process makes the call fail.
    unsafe {
        SetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&raw const state).cast(),
            super::size::<PROCESS_POWER_THROTTLING_STATE>(),
        )
    }
}

/// Told that something changed; `Some` carries the level of the energy saver.
pub type Changed = dyn Fn(Option<u32>) + Send + Sync;

/// Calls back whenever the power supply, the battery or the energy saver changes.
pub struct Watch {
    handles: Vec<HPOWERNOTIFY>,
    // Boxed so that its address, given to Windows, stays the same.
    _changed: Box<Arc<Changed>>,
}
// SAFETY: the handles are plain registrations, valid on any thread.
unsafe impl Send for Watch {}
// SAFETY: nothing is reachable through a shared reference.
unsafe impl Sync for Watch {}

unsafe extern "system" fn power_changed(
    context: *const c_void,
    kind: u32,
    setting: *const c_void,
) -> u32 {
    if kind == PBT_POWERSETTINGCHANGE && !context.is_null() && !setting.is_null() {
        // SAFETY: `context` is the box owned by the `Watch`, which unregisters, waiting for
        // running calls, before it frees it. `setting` is the record Windows describes,
        // alive for this call; its data is read only when it is a whole number.
        let (changed, level) = unsafe {
            let changed = &*context.cast::<Arc<Changed>>();
            let setting = setting.cast::<POWERBROADCAST_SETTING>();
            let id = (&raw const (*setting).PowerSetting).read_unaligned();
            let length = (&raw const (*setting).DataLength).read_unaligned();
            let level = (id == ENERGY_SAVER && length >= 4)
                .then(|| (&raw const (*setting).Data).cast::<u32>().read_unaligned());
            (changed, level)
        };
        // A panic must not cross into Windows.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| changed(level)));
    }
    ERROR_SUCCESS.0
}

impl Watch {
    pub fn new(changed: Arc<Changed>) -> Result<Self> {
        let mut watch = Self {
            handles: Vec::new(),
            _changed: Box::new(changed),
        };
        let subscription = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_changed),
            Context: (&raw const *watch._changed).cast_mut().cast(),
        };
        for setting in [
            GUID_ACDC_POWER_SOURCE,
            GUID_BATTERY_PERCENTAGE_REMAINING,
            ENERGY_SAVER,
        ] {
            let mut handle = std::ptr::null_mut();
            // SAFETY: with this flag the recipient is a pointer to the subscription, copied
            // during the call. Its context lives as long as the registration.
            unsafe {
                PowerSettingRegisterNotification(
                    &setting,
                    DEVICE_NOTIFY_CALLBACK,
                    HANDLE((&raw const subscription).cast_mut().cast()),
                    &mut handle,
                )
            }
            .ok()?;
            watch.handles.push(HPOWERNOTIFY(handle as isize));
        }
        Ok(watch)
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            // SAFETY: a registration made by `new`, given back once.
            let _ = unsafe { PowerSettingUnregisterNotification(handle) };
        }
    }
}
