//! One GUI per user session: starting a second one shows the first one's
//! window instead. A named event marks the running instance; a later start
//! sets it.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};

const NAME: &str = r"Local\TelehandRunnerGui";
/// How long a start after an update waits for the old instance to exit.
const EXIT_WAIT: Duration = Duration::from_secs(15);

/// Requests from later starts to show the window.
pub struct ShowRequests(usize);

/// Claims the single instance. `None`: another instance runs, and has been
/// asked to show its window. With `after_update`, the running instance is the
/// one being replaced, which is about to exit: wait for it instead.
pub fn claim(after_update: bool) -> Option<ShowRequests> {
    let name = crate::wide(NAME);
    let deadline = Instant::now() + EXIT_WAIT;
    loop {
        // SAFETY: a null-terminated name and no security attributes.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        // SAFETY: called right after CreateEventW.
        if event.is_null() || unsafe { GetLastError() } != ERROR_ALREADY_EXISTS {
            // A null event (it could not be created) never signals: run
            // without the single-instance check rather than not at all.
            return Some(ShowRequests(event as usize));
        }
        if after_update && Instant::now() < deadline {
            // SAFETY: the handle was just opened.
            unsafe { CloseHandle(event) };
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        // SAFETY: the handle was just opened. The running instance may bring
        // its window to the front, as this one was just started by the user.
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(event);
            CloseHandle(event);
        }
        return None;
    }
}

impl ShowRequests {
    /// Calls `show`, on a thread of its own, each time a later start asks.
    pub fn listen(self, show: impl Fn() + Send + 'static) {
        std::thread::spawn(move || {
            let event = self.0 as HANDLE;
            if event.is_null() {
                return;
            }
            // SAFETY: the event stays open until the process exits.
            while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
                show();
            }
        });
    }
}
