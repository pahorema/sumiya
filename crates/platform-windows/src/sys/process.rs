use std::time::Duration;
use windows::{
    Win32::{
        Foundation::{
            FILETIME, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HWND, LPARAM, SetHandleInformation,
        },
        System::{
            Console::{
                FreeConsole, GetConsoleProcessList, GetStdHandle, STD_ERROR_HANDLE,
                STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
            },
            SystemInformation::GetSystemTimePreciseAsFileTime,
            Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessTimes},
        },
        UI::{
            Shell::SetCurrentProcessExplicitAppUserModelID,
            WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GWL_EXSTYLE, GetWindow, GetWindowLongW,
                GetWindowThreadProcessId, IsWindowVisible, MB_ICONERROR, MB_SETFOREGROUND,
                MessageBoxW, WS_EX_TOOLWINDOW,
            },
        },
    },
    core::{BOOL, HSTRING, Result},
};

fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}

/// Time since Windows created this process, before any of our code ran.
pub fn age() -> Result<Duration> {
    let (mut created, mut other) = (FILETIME::default(), [FILETIME::default(); 3]);
    let [exit, kernel, user] = &mut other;
    // SAFETY: the pseudo handle is always valid and the four times are live.
    let now = unsafe {
        GetProcessTimes(GetCurrentProcess(), &mut created, exit, kernel, user)?;
        GetSystemTimePreciseAsFileTime()
    };
    let gone = ticks(now).saturating_sub(ticks(created));
    Ok(Duration::from_nanos(gone.saturating_mul(100)))
}

/// A plain error box, for when there is no window to say it in. Waits for the reader.
pub fn alert(text: &str) {
    let (text, title) = (HSTRING::from(text), HSTRING::from("Sumiya"));
    // SAFETY: both strings live until the call returns, and no owner window is given.
    unsafe {
        MessageBoxW(None, &text, &title, MB_ICONERROR | MB_SETFOREGROUND);
    }
}

/// Write to the console of whoever started this process, if there is one.
/// How many programs share the console of this one: none without a console.
pub fn on_console() -> u32 {
    let mut ids = [0; 8];
    // SAFETY: the list is live for the call, which is told its length.
    unsafe { GetConsoleProcessList(&mut ids) }
}
/// Processes started from now on do not hold the pipes this one was given: whoever reads
/// them would wait for those processes too.
pub fn keep_pipes() {
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: the handle belongs to the process and is only marked, not closed.
        let _ = unsafe {
            GetStdHandle(which)
                .and_then(|h| SetHandleInformation(h, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0)))
        };
    }
}
pub fn leave_console() {
    // SAFETY: no pointers; without a console it only fails.
    let _ = unsafe { FreeConsole() };
}

pub fn identify(app_id: &str) -> Result<()> {
    // SAFETY: the string is live for the call, which copies it.
    unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(app_id)) }
}

/// The window of this process that has a button in the taskbar.
pub fn main_window() -> Option<HWND> {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the option `main_window` keeps alive while it enumerates. The
        // other calls accept any window, even one closed meanwhile.
        unsafe {
            let mut owner = 0;
            GetWindowThreadProcessId(window, Some(&mut owner));
            let ours = owner == GetCurrentProcessId()
                && IsWindowVisible(window).as_bool()
                && GetWindow(window, GW_OWNER).is_err()
                && GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0;
            if ours {
                *(found.0 as *mut Option<HWND>) = Some(window);
            }
            BOOL::from(!ours)
        }
    }
    let mut found: Option<HWND> = None;
    // SAFETY: the callback runs only during this call. Stopping early is reported as an
    // error, which says nothing.
    let _ = unsafe { EnumWindows(Some(look), LPARAM((&raw mut found) as isize)) };
    found
}
