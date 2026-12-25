#![windows_subsystem = "windows"]

//! LumaTray binary entry point: single-instance mutex, COM init, and message loop.

use luma_platform::com::ComInitGuard;
use luma_platform::elevation::{create_single_instance_mutex, relaunch_elevated};
use luma_platform::msg::WM_APP_SHOW_FLYOUT;
use luma_platform::wide::to_wide_null;
use luma_tray::app::{AppController, HOST_CLASS_NAME, HOST_WINDOW_TITLE};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HINSTANCE, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{ReleaseMutex, Sleep};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW,
};

const MUTEX_NAME: &str = r"Local\LumaTray_SingleInstance_Mutex";

fn acquire_single_instance_mutex() -> (HANDLE, bool, bool) {
    let is_elevated_relaunch = std::env::args().any(|a| a.contains("--elevated-relaunch"));
    let (mut h_mutex, mut already_exists, mut access_denied) =
        create_single_instance_mutex(MUTEX_NAME);

    if is_elevated_relaunch && (already_exists || access_denied) {
        for _ in 0..60 {
            if !(already_exists || access_denied) {
                break;
            }
            if !h_mutex.is_invalid() {
                // SAFETY: `h_mutex` is a valid handle returned by `create_single_instance_mutex`.
                unsafe {
                    let _ = CloseHandle(h_mutex);
                }
            }
            // SAFETY: `Sleep` has no preconditions.
            unsafe { Sleep(50) };
            let next = create_single_instance_mutex(MUTEX_NAME);
            h_mutex = next.0;
            already_exists = next.1;
            access_denied = next.2;
        }
    }

    (h_mutex, already_exists, access_denied)
}

fn wake_existing_instance() {
    let cls_w = to_wide_null(HOST_CLASS_NAME);
    let title_w = to_wide_null(HOST_WINDOW_TITLE);
    // SAFETY: Both strings are null-terminated UTF-16 buffers valid for the call.
    if let Ok(existing) = unsafe { FindWindowW(PCWSTR(cls_w.as_ptr()), PCWSTR(title_w.as_ptr())) }
        && !existing.is_invalid()
    {
        let mut pid: u32 = 0;
        // SAFETY: `existing` is a valid window handle returned by `FindWindowW`.
        unsafe {
            GetWindowThreadProcessId(existing, Some(&mut pid));
            if pid != 0 {
                let _ = AllowSetForegroundWindow(pid);
            }
            let _ = PostMessageW(Some(existing), WM_APP_SHOW_FLYOUT, WPARAM(0), LPARAM(0));
        }
    }
}

fn main() {
    let (h_mutex, already_exists, access_denied) = acquire_single_instance_mutex();

    if already_exists || (h_mutex.is_invalid() && access_denied) {
        wake_existing_instance();
        if !h_mutex.is_invalid() {
            // SAFETY: `h_mutex` is valid and no longer needed before returning.
            unsafe {
                let _ = CloseHandle(h_mutex);
            }
        }
        return;
    }

    let _com_init = ComInitGuard::apartment_threaded();

    // SAFETY: `GetModuleHandleW(None)` retrieves the current executable's module handle.
    let h_inst = HINSTANCE(unsafe { GetModuleHandleW(None) }.unwrap_or_default().0);
    let mut mutex_holder = h_mutex;
    let mutex_ptr: *mut HANDLE = &mut mutex_holder;

    let mut app = Box::new(AppController::new());
    app.set_elevate_callback(Box::new(move || {
        if !relaunch_elevated("--elevated-relaunch") {
            return false;
        }
        // SAFETY: `mutex_ptr` outlives `app` in `main()` and is only accessed on the UI thread.
        unsafe {
            let h = *mutex_ptr;
            if !h.is_invalid() {
                let _ = ReleaseMutex(h);
                let _ = CloseHandle(h);
                *mutex_ptr = HANDLE::default();
            }
        }
        true
    }));

    let mut _exit_code = 0;
    // SAFETY: `app` is heap-allocated (`Box`) and remains at a stable address until
    // `shutdown()` completes below; `h_inst` is the current module handle.
    if unsafe { app.initialize(h_inst) } {
        _exit_code = app.run_message_loop();
    }
    app.shutdown();
    drop(app);

    if !mutex_holder.is_invalid() {
        // SAFETY: Releasing and closing the single-instance mutex owned by `main()`.
        unsafe {
            let _ = ReleaseMutex(mutex_holder);
            let _ = CloseHandle(mutex_holder);
        }
    }
}
