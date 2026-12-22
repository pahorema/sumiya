use super::shell::Apartment;
use crate::Progress;
use windows::{
    Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            ITaskbarList3, TBPF_ERROR, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL,
            TBPF_PAUSED, TaskbarList,
        },
    },
    core::Result,
};

/// The shell's taskbar object. Stays on the thread that made it.
pub struct Button {
    list: ITaskbarList3,
    // Dropped after the object above.
    _com: Apartment,
}
impl Button {
    pub fn new() -> Result<Self> {
        let com = Apartment::enter()?;
        // SAFETY: a COM object made on this thread and initialised before any other call.
        let list = unsafe {
            let list: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
            list.HrInit()?;
            list
        };
        Ok(Self { list, _com: com })
    }
    /// Draw `progress` on the button of the main window. Does nothing without a window.
    pub fn show(&self, progress: Progress) -> Result<()> {
        let Some(window) = super::process::main_window() else {
            return Ok(());
        };
        let (state, permille) = match progress {
            Progress::None => (TBPF_NOPROGRESS, None),
            Progress::Busy => (TBPF_INDETERMINATE, None),
            Progress::Running(done) => (TBPF_NORMAL, Some(done)),
            Progress::Paused(done) => (TBPF_PAUSED, Some(done)),
            Progress::Failed(done) => (TBPF_ERROR, Some(done)),
        };
        // SAFETY: a window that closed meanwhile makes the calls fail.
        unsafe {
            if let Some(done) = permille {
                self.list
                    .SetProgressValue(window, u64::from(done.min(1000)), 1000)?;
            }
            self.list.SetProgressState(window, state)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
        },
        core::w,
    };

    #[test]
    #[ignore = "opens a small window for a second"]
    fn every_state_is_accepted_for_a_real_window() {
        let button = Button::new().unwrap();
        // SAFETY: a plain window of a class Windows defines, closed below by its thread.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("Sumiya, prova"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                100,
                100,
                320,
                120,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        assert_eq!(crate::os::sys::process::main_window(), Some(window));
        std::thread::sleep(std::time::Duration::from_millis(400));
        for progress in [
            Progress::Busy,
            Progress::Running(250),
            Progress::Paused(500),
            Progress::Failed(1000),
            Progress::None,
        ] {
            button.show(progress).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        // SAFETY: made above, on this thread.
        unsafe { DestroyWindow(window) }.unwrap();
        assert_eq!(crate::os::sys::process::main_window(), None);
        button.show(Progress::Running(10)).unwrap();
    }
}
