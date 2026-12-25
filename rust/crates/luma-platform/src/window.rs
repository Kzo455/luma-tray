//! Win32 window class registration and wndproc trampoline dispatching to `WindowHandler`.

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, LoadIconW, RegisterClassExW,
    SetWindowLongPtrW, WM_NCCREATE, WNDCLASSEXW,
};
use windows::core::PCWSTR;

use crate::error::PlatformError;
use crate::wide::to_wide_null;

/// Trait implemented by Rust window controllers receiving Win32 messages via `wndproc_trampoline`.
pub trait WindowHandler {
    fn handle_message(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
}

/// Register a Win32 window class, treating `ERROR_CLASS_ALREADY_EXISTS` as success.
pub fn register_window_class(
    h_inst: HINSTANCE,
    class_name: &str,
    wnd_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    icon_id: Option<u16>,
) -> Result<(), PlatformError> {
    let class_name_w = to_wide_null(class_name);
    let h_icon = icon_id
        .and_then(|id| {
            // SAFETY: Integer resource ID cast for `LoadIconW`.
            unsafe { LoadIconW(Some(h_inst), PCWSTR(id as usize as *const u16)) }.ok()
        })
        .unwrap_or_default();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wnd_proc),
        hInstance: h_inst,
        hIcon: h_icon,
        lpszClassName: PCWSTR(class_name_w.as_ptr()),
        ..Default::default()
    };

    // SAFETY: `class_name_w` lives for the duration of `RegisterClassExW`.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        // SAFETY: `GetLastError` is always safe to call immediately after a failing Win32 call.
        let err = unsafe { GetLastError() };
        if err != ERROR_CLASS_ALREADY_EXISTS {
            return Err(PlatformError::Window(format!(
                "RegisterClassExW failed for {class_name}: code {}",
                err.0
            )));
        }
    }
    Ok(())
}

/// Generic `WndProc` trampoline storing `*mut T` in `GWLP_USERDATA` on `WM_NCCREATE`.
///
/// # Safety
/// `lpCreateParams` passed to `CreateWindowExW` must be a valid `*mut T` that outlives
/// all messages dispatched to `hwnd` (or is cleared in `WM_NCDESTROY`).
pub unsafe extern "system" fn wndproc_trampoline<T: WindowHandler>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr: *mut T = if msg == WM_NCCREATE {
        // SAFETY: Windows guarantees `lparam` points to a valid `CREATESTRUCTW` during `WM_NCCREATE`.
        let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        let p = cs.lpCreateParams as *mut T;
        // SAFETY: `hwnd` is valid during `WM_NCCREATE` and `p` matches the caller contract.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, p as isize) };
        p
    } else {
        // SAFETY: Retrieves the pointer previously stored in `GWLP_USERDATA` for this window.
        unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut T }
    };

    if !ptr.is_null() {
        // SAFETY: Pointer stored on `WM_NCCREATE` and valid for window lifetime.
        return unsafe { (*ptr).handle_message(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: Standard fallback message handler for valid Win32 window messages.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
