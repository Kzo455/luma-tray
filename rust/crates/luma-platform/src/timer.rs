//! Safe wrappers around Win32 `SetTimer` and `KillTimer`.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// Start or replace a window timer.
pub fn set_timer(hwnd: HWND, id: usize, elapse_ms: u32) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: Valid window handle and no timer proc callback.
    unsafe { SetTimer(Some(hwnd), id, elapse_ms, None) != 0 }
}

/// Stop a window timer.
pub fn kill_timer(hwnd: HWND, id: usize) {
    if !hwnd.is_invalid() {
        // SAFETY: Valid window handle; ignoring errors if timer was not active.
        unsafe {
            let _ = KillTimer(Some(hwnd), id);
        }
    }
}
