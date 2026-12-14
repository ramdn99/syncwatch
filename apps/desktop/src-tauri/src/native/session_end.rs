//! Windows logoff, restart or shutdown while hosting a room (ADR 0017).
//!
//! Windows first asks every window whether it may end the session (`WM_QUERYENDSESSION`) and
//! only then ends the processes (`WM_ENDSESSION`, where tao exits the process at once). On the
//! question the room is handed to the next host, so its frames can leave in the time between
//! the two messages. Best effort: if Windows ends SyncWatch first, the members take over
//! automatically after the grace period, as after a crash.

#[cfg(windows)]
mod imp {
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{WM_NCDESTROY, WM_QUERYENDSESSION};

    const SUBCLASS_ID: usize = 0x5357_5345; // "SWSE"
    type Hook = Box<dyn Fn() + Send + Sync>;
    static ON_END: OnceLock<Hook> = OnceLock::new();

    unsafe extern "system" fn session_proc(
        h: HWND,
        msg: u32,
        wp: WPARAM,
        lp: LPARAM,
        _id: usize,
        _refdata: usize,
    ) -> LRESULT {
        if msg == WM_QUERYENDSESSION
            && let Some(f) = ON_END.get()
        {
            f();
        }
        if msg == WM_NCDESTROY {
            // SAFETY: removing our own subclass from the window it was set on.
            unsafe {
                let _ = RemoveWindowSubclass(h, Some(session_proc), SUBCLASS_ID);
            }
        }
        // SAFETY: the default handling (Windows may end the session: TRUE).
        unsafe { DefSubclassProc(h, msg, wp, lp) }
    }

    /// Calls `on_end` (it must not block) when Windows is about to end the session.
    pub fn watch(main: HWND, on_end: impl Fn() + Send + Sync + 'static) {
        if ON_END.set(Box::new(on_end)).is_err() {
            return;
        }
        // SAFETY: a valid top-level window of this process; no reference data.
        unsafe {
            let _ = SetWindowSubclass(main, Some(session_proc), SUBCLASS_ID, 0);
        }
    }
}

#[cfg(windows)]
pub use imp::watch;
