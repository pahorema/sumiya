use crate::pad::{PadBattery, Raw};
use std::{ffi::c_void, sync::Arc};
use windows::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
            CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
            CM_NOTIFY_FILTER_0, CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            CM_Register_Notification, CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
        },
        HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
    },
    Foundation::ERROR_SUCCESS,
    UI::Input::XboxController::{
        BATTERY_DEVTYPE_GAMEPAD, BATTERY_LEVEL_EMPTY, BATTERY_LEVEL_LOW, BATTERY_LEVEL_MEDIUM,
        BATTERY_TYPE_ALKALINE, BATTERY_TYPE_NIMH, BATTERY_TYPE_WIRED, XINPUT_BATTERY_INFORMATION,
        XINPUT_STATE, XInputGetBatteryInformation, XInputGetState,
    },
};

/// The state of the controller in one of the four places, if there is one.
pub fn read(slot: u32) -> Option<Raw> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: `state` is live; a place out of range is refused.
    let code = unsafe { XInputGetState(slot, &mut state) };
    let pad = state.Gamepad;
    (code == ERROR_SUCCESS.0).then_some(Raw {
        buttons: pad.wButtons.0,
        triggers: (pad.bLeftTrigger, pad.bRightTrigger),
        left: (pad.sThumbLX, pad.sThumbLY),
        right: (pad.sThumbRX, pad.sThumbRY),
    })
}

pub fn battery(slot: u32) -> PadBattery {
    let mut info = XINPUT_BATTERY_INFORMATION::default();
    // SAFETY: `info` is live; a place out of range is refused.
    let code = unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut info) };
    if code != ERROR_SUCCESS.0 {
        return PadBattery::Unknown;
    }
    match (info.BatteryType, info.BatteryLevel) {
        (BATTERY_TYPE_WIRED, _) => PadBattery::Wired,
        (BATTERY_TYPE_ALKALINE | BATTERY_TYPE_NIMH, level) => match level {
            BATTERY_LEVEL_EMPTY => PadBattery::Empty,
            BATTERY_LEVEL_LOW => PadBattery::Low,
            BATTERY_LEVEL_MEDIUM => PadBattery::Medium,
            _ => PadBattery::Full,
        },
        _ => PadBattery::Unknown,
    }
}

type Changed = dyn Fn() + Send + Sync;

/// Calls back when an input device is plugged in or taken away.
pub struct Devices {
    handle: HCMNOTIFICATION,
    // Boxed so that its address, given to Windows, stays the same.
    _changed: Box<Arc<Changed>>,
}
// SAFETY: the handle is a plain registration, valid on any thread.
unsafe impl Send for Devices {}
// SAFETY: nothing is reachable through a shared reference.
unsafe impl Sync for Devices {}

unsafe extern "system" fn device_changed(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    let moved = action == CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL
        || action == CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL;
    if moved && !context.is_null() {
        // SAFETY: `context` is the box owned by `Devices`, which unregisters, waiting for
        // running calls, before it frees it.
        let changed = unsafe { &*context.cast::<Arc<Changed>>() };
        // A panic must not cross into Windows.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| changed()));
    }
    ERROR_SUCCESS.0
}

impl Devices {
    pub fn watch(changed: Arc<Changed>) -> Option<Self> {
        let changed = Box::new(changed);
        let filter = CM_NOTIFY_FILTER {
            cbSize: super::size::<CM_NOTIFY_FILTER>(),
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            u: CM_NOTIFY_FILTER_0 {
                DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                    ClassGuid: GUID_DEVINTERFACE_HID,
                },
            },
            ..Default::default()
        };
        let mut handle = HCMNOTIFICATION::default();
        // SAFETY: the filter is copied during the call; the context lives as long as the
        // registration.
        let code = unsafe {
            CM_Register_Notification(
                &filter,
                Some((&raw const *changed).cast()),
                Some(device_changed),
                &mut handle,
            )
        };
        (code == CR_SUCCESS).then_some(Self {
            handle,
            _changed: changed,
        })
    }
}
impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: a registration made by `watch`, given back once and never from inside
        // the callback, which does not own the value.
        unsafe { CM_Unregister_Notification(self.handle) };
    }
}
