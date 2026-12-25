//! Tray icon hover tracking, low-level mouse hook, and raw mouse wheel fallback.
//!
//! Keeps `WheelDeltaAccumulator` parity exact so there is no double-stepping when
//! the unified global mouse hook is active.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::atomic::{AtomicPtr, Ordering};

use luma_platform::elevation::is_foreground_window_higher_integrity;
use luma_platform::msg::{WM_APP_TRAY_HOVER_CHECK, WM_APP_TRAY_WHEEL, hiword};
use luma_platform::timer::{kill_timer, set_timer};
use luma_platform::wide::to_wide_null;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, GetLastError, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{IsRectEmpty, PtInRect};
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RAWMOUSE, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, FindWindowW, GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos,
    GetSystemMetrics, GetWindowThreadProcessId, HC_ACTION, HHOOK, IsWindow, MSLLHOOKSTRUCT,
    PostMessageW, RI_MOUSE_WHEEL, SM_CXSMICON, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WindowFromPoint,
};

use super::{TrayIcon, get_wheel_delta_wparam, make_wparam, mul_div};

static HOOK_INSTANCE: AtomicPtr<TrayIcon> = AtomicPtr::new(std::ptr::null_mut());

impl TrayIcon {
    pub fn handle_timer(&mut self, timer_id: WPARAM) -> bool {
        if timer_id.0 != Self::HOVER_CHECK_TIMER_ID {
            return false;
        }
        if !self.hover_active || !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            self.stop_hover_tracking();
            return true;
        }

        let mut pt = POINT::default();
        // SAFETY: `pt` is valid writable memory.
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            self.stop_hover_tracking();
            return true;
        }

        if let Some(rect) = self.get_icon_rect() {
            // SAFETY: `rect` is a valid local `RECT`.
            if !unsafe { IsRectEmpty(&rect) }.as_bool() {
                self.hover_icon_rect = rect;
                self.using_fallback_rect = false;
                // SAFETY: `GetTickCount64` has no preconditions.
                self.last_rect_query_ms = unsafe { GetTickCount64() };
            } else if !self.using_fallback_rect {
                self.stop_hover_tracking();
                return true;
            }
        } else if !self.using_fallback_rect {
            self.stop_hover_tracking();
            return true;
        }

        // SAFETY: `self.hover_icon_rect` is a valid `RECT`.
        if !unsafe { PtInRect(&self.hover_icon_rect, pt) }.as_bool() {
            self.stop_hover_tracking();
            return true;
        }

        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut()
            && !cb(pt)
        {
            self.stop_hover_tracking();
            return true;
        }

        if !self.is_cursor_over_tray_window(pt) {
            self.stop_hover_tracking();
            return true;
        }

        true
    }

    pub fn set_wheel_step(&mut self, step: i32) {
        self.wheel_step = step.clamp(1, 50);
    }

    pub fn wheel_step(&self) -> i32 {
        self.wheel_step
    }

    pub fn handle_wheel_message(&mut self, wparam: WPARAM, step_override: i32) {
        let raw_delta = get_wheel_delta_wparam(wparam);
        let effective_step = if step_override > 0 {
            step_override.clamp(1, 50)
        } else {
            self.wheel_step
        };
        let brightness_delta = self.wheel_accumulator.accumulate(raw_delta, effective_step);
        if brightness_delta != 0
            && let Some(cb) = self.callbacks.on_mouse_wheel.as_mut()
        {
            cb(brightness_delta);
        }
    }

    pub fn handle_hover_check_message(&mut self) {
        self.hover_check_posted = false;
        if !self.hover_active || !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            self.stop_hover_tracking();
            return;
        }

        let mut pt = POINT::default();
        // SAFETY: `pt` is valid writable memory.
        if unsafe { GetCursorPos(&mut pt) }.is_err()
            || !self.should_intercept_wheel_at(pt)
            || !self.is_cursor_over_tray_window(pt)
        {
            self.stop_hover_tracking();
        }
    }

    pub fn handle_raw_mouse_data(
        &mut self,
        mouse: &RAWMOUSE,
        cursor_pt: POINT,
        foreground_higher_integrity: bool,
        check_tray_window: bool,
    ) -> bool {
        if !self.hover_active || self.in_context_menu || !self.added {
            return false;
        }
        if self.has_hover_hook() && !foreground_higher_integrity {
            return false;
        }
        // SAFETY: Reading the standard `usButtonFlags` union variant of `RAWMOUSE`.
        let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
        if (button_flags & (RI_MOUSE_WHEEL as u16)) == 0 {
            return false;
        }
        // SAFETY: Reading the standard `usButtonData` union variant of `RAWMOUSE`.
        let wheel_delta = unsafe { mouse.Anonymous.Anonymous.usButtonData } as i16 as i32;
        if wheel_delta == 0 {
            return false;
        }
        if !self.should_intercept_wheel_at(cursor_pt) {
            return false;
        }
        if check_tray_window && !self.is_cursor_over_tray_window(cursor_pt) {
            return false;
        }
        self.handle_wheel_message(make_wparam(0, wheel_delta as i16 as u16), 0);
        true
    }

    pub fn handle_raw_input(&mut self, lparam: LPARAM) -> bool {
        if !self.hover_active || self.in_context_menu || !self.added || lparam.0 == 0 {
            return false;
        }

        let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        let mut stack_raw = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        // SAFETY: `stack_raw` is valid writable memory matching `size`.
        let copied = unsafe {
            GetRawInputData(
                HRAWINPUT(lparam.0 as *mut _),
                RID_INPUT,
                Some((&mut stack_raw as *mut RAWINPUT).cast()),
                &mut size,
                header_size,
            )
        };

        let mut heap_buf: Vec<u8> = Vec::new();
        let raw: RAWINPUT = if copied != u32::MAX {
            if copied < header_size {
                return false;
            }
            stack_raw
        } else {
            // SAFETY: `GetLastError` has no preconditions.
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return false;
            }
            let mut required_size: u32 = 0;
            // SAFETY: Passing `None` queries the required buffer size into `required_size`.
            let rc = unsafe {
                GetRawInputData(
                    HRAWINPUT(lparam.0 as *mut _),
                    RID_INPUT,
                    None,
                    &mut required_size,
                    header_size,
                )
            };
            if rc != 0 || required_size < header_size {
                return false;
            }
            heap_buf.resize(required_size as usize, 0);
            // SAFETY: `heap_buf` was resized to exactly `required_size` bytes.
            let copied2 = unsafe {
                GetRawInputData(
                    HRAWINPUT(lparam.0 as *mut _),
                    RID_INPUT,
                    Some(heap_buf.as_mut_ptr().cast()),
                    &mut required_size,
                    header_size,
                )
            };
            if copied2 != required_size || heap_buf.len() < std::mem::size_of::<RAWINPUT>() {
                return false;
            }
            // SAFETY: Verified `heap_buf.len() >= size_of::<RAWINPUT>()`; unaligned read avoids UB.
            unsafe { std::ptr::read_unaligned(heap_buf.as_ptr().cast::<RAWINPUT>()) }
        };

        if raw.header.dwType != RIM_TYPEMOUSE.0 {
            return false;
        }
        // SAFETY: `raw.header.dwType == RIM_TYPEMOUSE` guarantees the `mouse` union variant.
        let mouse = unsafe { raw.data.mouse };
        // SAFETY: Reading the standard `usButtonFlags` union variant of `RAWMOUSE`.
        let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
        if (button_flags & (RI_MOUSE_WHEEL as u16)) == 0 {
            return false;
        }
        // SAFETY: Reading the standard `usButtonData` union variant of `RAWMOUSE`.
        let wheel_delta = unsafe { mouse.Anonymous.Anonymous.usButtonData } as i16 as i32;
        if wheel_delta == 0 {
            return false;
        }

        let has_hook = self.has_hover_hook();
        let higher_il = if has_hook {
            is_foreground_window_higher_integrity()
        } else {
            false
        };
        if has_hook && !higher_il {
            return false;
        }

        let mut cursor_pt = POINT::default();
        // SAFETY: `cursor_pt` is valid writable memory.
        if unsafe { GetCursorPos(&mut cursor_pt) }.is_err() {
            return false;
        }
        self.handle_raw_mouse_data(&mouse, cursor_pt, higher_il, true)
    }

    pub fn get_icon_rect_ref(&self) -> RECT {
        self.hover_icon_rect
    }

    pub fn is_hover_tracking(&self) -> bool {
        self.hover_active
    }

    pub fn has_hover_hook(&self) -> bool {
        !self.hover_hook.is_invalid()
            || self
                .callbacks
                .is_external_hover_hook_active
                .as_ref()
                .map(|f| f())
                .unwrap_or(false)
    }

    pub fn is_raw_mouse_sink_active(&self) -> bool {
        self.raw_mouse_sink_active
    }

    pub fn is_in_context_menu_for_test(&self) -> bool {
        self.in_context_menu
    }

    pub fn should_intercept_wheel_at(&mut self, screen_pt: POINT) -> bool {
        if !self.hover_active || self.in_context_menu || !self.added {
            return false;
        }
        // SAFETY: `self.hover_icon_rect` is a valid local `RECT`.
        if !unsafe { PtInRect(&self.hover_icon_rect, screen_pt) }.as_bool() {
            return false;
        }
        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut()
            && !cb(screen_pt)
        {
            return false;
        }
        true
    }

    pub fn handle_low_level_mouse_event(
        &mut self,
        n_code: i32,
        wparam: WPARAM,
        ms: &MSLLHOOKSTRUCT,
    ) -> bool {
        if n_code != HC_ACTION as i32 || !self.hover_active || self.in_context_menu || !self.added {
            return false;
        }
        let msg = wparam.0 as u32;
        if msg == WM_MOUSEWHEEL {
            if self.should_intercept_wheel_at(ms.pt) {
                let wheel_delta = hiword(ms.mouseData as usize) as i16 as i32;
                if wheel_delta != 0 && !self.hwnd.is_invalid() {
                    // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
                    let is_window = unsafe { IsWindow(Some(self.hwnd)) }.as_bool();
                    if is_window {
                        // SAFETY: Valid host window handle; posts coalesced tray wheel event.
                        unsafe {
                            let _ = PostMessageW(
                                Some(self.hwnd),
                                WM_APP_TRAY_WHEEL,
                                make_wparam(0, wheel_delta as i16 as u16),
                                LPARAM(0),
                            );
                        }
                        return true;
                    }
                }
            }
            return false;
        }
        if msg == WM_MOUSEMOVE
            && !self.should_intercept_wheel_at(ms.pt)
            && !self.hover_check_posted
            && !self.hwnd.is_invalid()
            // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            // SAFETY: Valid host window handle; posts coalesced hover re-check.
            if unsafe {
                PostMessageW(
                    Some(self.hwnd),
                    WM_APP_TRAY_HOVER_CHECK,
                    WPARAM(0),
                    LPARAM(0),
                )
            }
            .is_ok()
            {
                self.hover_check_posted = true;
            }
        }
        false
    }

    pub fn activate_hover_for_test(&mut self, icon_rect: RECT, using_fallback: bool) -> bool {
        // SAFETY: `icon_rect` is a valid local `RECT`.
        if self.hwnd.is_invalid() || unsafe { IsRectEmpty(&icon_rect) }.as_bool() {
            return false;
        }
        self.stop_hover_tracking();
        self.added = true;
        self.hover_icon_rect = icon_rect;
        self.using_fallback_rect = using_fallback;
        // SAFETY: `GetTickCount64` has no preconditions.
        self.last_rect_query_ms = unsafe { GetTickCount64() };
        self.hover_active = true;
        let has_hook = self.ensure_hover_hook();
        let has_raw_sink = self.ensure_raw_mouse_sink();
        if !has_hook && !has_raw_sink {
            self.stop_hover_tracking();
            return false;
        }
        if set_timer(
            self.hwnd,
            Self::HOVER_CHECK_TIMER_ID,
            Self::HOVER_CHECK_INTERVAL_MS,
        ) {
            self.hover_timer_active = true;
        }
        true
    }

    pub fn disable_hover_hook_for_test(&mut self) {
        if !self.hover_hook.is_invalid() {
            // SAFETY: Unhooks the hook handle owned by this `TrayIcon`.
            unsafe {
                let _ = UnhookWindowsHookEx(self.hover_hook);
            }
            self.hover_hook = HHOOK::default();
        }
        let self_ptr: *mut TrayIcon = self;
        let _ = HOOK_INSTANCE.compare_exchange(
            self_ptr,
            std::ptr::null_mut(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    pub fn is_non_tray_explorer_class(class_name: &str) -> bool {
        if class_name.is_empty() {
            return false;
        }
        class_name.eq_ignore_ascii_case("Progman")
            || class_name.eq_ignore_ascii_case("WorkerW")
            || class_name.eq_ignore_ascii_case("CabinetWClass")
            || class_name.eq_ignore_ascii_case("ExploreWClass")
            || class_name.eq_ignore_ascii_case("#32768")
            || class_name.eq_ignore_ascii_case("#32770")
            || class_name.eq_ignore_ascii_case("OperationStatusWindow")
            || class_name.eq_ignore_ascii_case("TaskListThumbnailWnd")
            || class_name.eq_ignore_ascii_case("MultitaskingViewFrame")
    }

    unsafe extern "system" fn low_level_mouse_proc(
        n_code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if n_code == HC_ACTION as i32 {
            let inst_ptr = HOOK_INSTANCE.load(Ordering::Acquire);
            if !inst_ptr.is_null() && lparam.0 != 0 {
                // SAFETY: During `HC_ACTION`, Win32 guarantees `lparam` points to a valid `MSLLHOOKSTRUCT`.
                let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
                // SAFETY: `HOOK_INSTANCE` is cleared in `stop_hover_tracking()` before `TrayIcon` drops.
                if unsafe { (*inst_ptr).handle_low_level_mouse_event(n_code, wparam, ms) } {
                    return LRESULT(1);
                }
            }
        }
        // SAFETY: Forwarding unhandled hook events to the next hook in chain.
        unsafe { CallNextHookEx(None, n_code, wparam, lparam) }
    }

    fn is_cursor_over_tray_window(&self, pt: POINT) -> bool {
        let taskbar_cls = to_wide_null("Shell_TrayWnd");
        // SAFETY: `taskbar_cls` is a null-terminated UTF-16 buffer valid for the call.
        let taskbar = unsafe { FindWindowW(PCWSTR(taskbar_cls.as_ptr()), None) };
        let Ok(taskbar) = taskbar else {
            return true;
        };
        if taskbar.is_invalid() {
            return true;
        }

        // SAFETY: `WindowFromPoint` takes a value `POINT`.
        let wnd_at_pt = unsafe { WindowFromPoint(pt) };
        if wnd_at_pt.is_invalid() {
            return false;
        }
        // SAFETY: `wnd_at_pt` was checked non-invalid.
        let root = unsafe { GetAncestor(wnd_at_pt, GA_ROOT) };
        let root = if root.is_invalid() { wnd_at_pt } else { root };

        let mut taskbar_pid: u32 = 0;
        let mut root_pid: u32 = 0;
        // SAFETY: Both `taskbar` and `root` are valid window handles; PID pointers are local stack vars.
        unsafe {
            GetWindowThreadProcessId(taskbar, Some(&mut taskbar_pid));
            GetWindowThreadProcessId(root, Some(&mut root_pid));
        }
        if taskbar_pid == 0 || root_pid != taskbar_pid {
            return false;
        }

        let mut cls_buf = [0u16; 128];
        // SAFETY: `root` is valid and `cls_buf` is a writable UTF-16 buffer.
        let len = unsafe { GetClassNameW(root, &mut cls_buf) };
        if len > 0 {
            let cls = OsString::from_wide(&cls_buf[..len as usize])
                .to_string_lossy()
                .into_owned();
            if Self::is_non_tray_explorer_class(&cls) {
                return false;
            }
        }
        true
    }

    pub(super) fn on_tray_mouse_move(&mut self) {
        if !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            return;
        }

        let mut cursor_pt = POINT::default();
        // SAFETY: `cursor_pt` is valid writable memory.
        if unsafe { GetCursorPos(&mut cursor_pt) }.is_err() {
            return;
        }

        // SAFETY: `GetTickCount64` has no preconditions.
        let now = unsafe { GetTickCount64() };
        // SAFETY: `self.hover_icon_rect` is a valid local `RECT`.
        let need_refresh = !self.hover_active
            || self.using_fallback_rect
            || !unsafe { PtInRect(&self.hover_icon_rect, cursor_pt) }.as_bool()
            || now.saturating_sub(self.last_rect_query_ms) >= 250;

        if need_refresh {
            let rect_opt = self.get_icon_rect();
            self.last_rect_query_ms = now;
            // SAFETY: `r` is a valid local `RECT`.
            let valid_rect = rect_opt.filter(|r| !unsafe { IsRectEmpty(r) }.as_bool());
            if let Some(rect) = valid_rect {
                // SAFETY: `rect` is a valid local `RECT`.
                if !unsafe { PtInRect(&rect, cursor_pt) }.as_bool() {
                    self.stop_hover_tracking();
                    return;
                }
                self.hover_icon_rect = rect;
                self.using_fallback_rect = false;
            } else {
                let dpi = if !self.hwnd.is_invalid() {
                    // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
                    if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                        // SAFETY: `self.hwnd` is a valid window handle verified by `IsWindow`.
                        unsafe { GetDpiForWindow(self.hwnd) }
                    } else {
                        96
                    }
                } else {
                    96
                };
                let scaled_half = mul_div(16, if dpi > 0 { dpi as i32 } else { 96 }, 96);
                // SAFETY: `GetSystemMetrics` has no preconditions.
                let sm_icon = unsafe { GetSystemMetrics(SM_CXSMICON) };
                let half = 16.max(scaled_half.max(sm_icon));
                self.hover_icon_rect = RECT {
                    left: cursor_pt.x - half,
                    top: cursor_pt.y - half,
                    right: cursor_pt.x + half,
                    bottom: cursor_pt.y + half,
                };
                self.using_fallback_rect = true;
            }
        }

        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut()
            && !cb(cursor_pt)
        {
            self.stop_hover_tracking();
            return;
        }

        if !self.is_cursor_over_tray_window(cursor_pt) {
            self.stop_hover_tracking();
            return;
        }

        self.hover_active = true;
        let has_hook = self.ensure_hover_hook();
        let has_raw_sink = self.ensure_raw_mouse_sink();
        if !has_hook && !has_raw_sink {
            self.stop_hover_tracking();
            return;
        }

        if !self.hover_timer_active
            && set_timer(
                self.hwnd,
                Self::HOVER_CHECK_TIMER_ID,
                Self::HOVER_CHECK_INTERVAL_MS,
            )
        {
            self.hover_timer_active = true;
        }
    }

    fn ensure_hover_hook(&mut self) -> bool {
        if let Some(cb) = self.callbacks.acquire_external_hover_hook.as_mut() {
            return cb();
        }
        if !self.hover_hook.is_invalid() {
            return true;
        }
        let self_ptr: *mut TrayIcon = self;
        let prev = HOOK_INSTANCE.load(Ordering::Acquire);
        if !prev.is_null() && prev != self_ptr {
            // SAFETY: Previous instance registered itself in `HOOK_INSTANCE` and hasn't dropped.
            unsafe {
                (*prev).stop_hover_tracking();
            }
        }
        HOOK_INSTANCE.store(self_ptr, Ordering::Release);

        let mod_handle: HMODULE = if !self.h_inst.is_invalid() {
            HMODULE(self.h_inst.0)
        } else {
            // SAFETY: Retrieves the current executable's module handle.
            unsafe { GetModuleHandleW(None) }.unwrap_or_default()
        };

        // SAFETY: Installs a `WH_MOUSE_LL` hook on the UI thread with valid module handle.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(Self::low_level_mouse_proc),
                Some(mod_handle.into()),
                0,
            )
        };
        match hook {
            Ok(h) if !h.is_invalid() => {
                self.hover_hook = h;
                true
            }
            _ => {
                let _ = HOOK_INSTANCE.compare_exchange(
                    self_ptr,
                    std::ptr::null_mut(),
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
                false
            }
        }
    }

    fn ensure_raw_mouse_sink(&mut self) -> bool {
        if self.raw_mouse_sink_active {
            return true;
        }
        if self.hwnd.is_invalid() {
            return false;
        }
        let rid = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: self.hwnd,
        };
        // SAFETY: `rid` is a valid slice of 1 `RAWINPUTDEVICE` with matching `cbSize`.
        if unsafe { RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32) }
            .is_err()
        {
            return false;
        }
        self.raw_mouse_sink_active = true;
        true
    }

    fn stop_raw_mouse_sink(&mut self) {
        if !self.raw_mouse_sink_active {
            return;
        }
        let rid = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: RIDEV_REMOVE,
            hwndTarget: HWND::default(),
        };
        // SAFETY: `rid` is a valid slice of 1 `RAWINPUTDEVICE` removing the mouse sink.
        unsafe {
            let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        }
        self.raw_mouse_sink_active = false;
    }

    pub(super) fn stop_hover_tracking(&mut self) {
        self.hover_active = false;
        self.hover_check_posted = false;
        self.using_fallback_rect = false;
        self.hover_icon_rect = RECT::default();
        self.wheel_accumulator.reset();
        if self.hover_timer_active && !self.hwnd.is_invalid() {
            // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
            if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                kill_timer(self.hwnd, Self::HOVER_CHECK_TIMER_ID);
            }
        }
        self.hover_timer_active = false;
        self.stop_raw_mouse_sink();

        if let Some(cb) = self.callbacks.release_external_hover_hook.as_mut()
            && std::panic::catch_unwind(std::panic::AssertUnwindSafe(cb)).is_err()
        {
            let msg = to_wide_null(
                "LumaTray: release_external_hover_hook panicked during stop_hover_tracking.\n",
            );
            // SAFETY: `msg` is a null-terminated UTF-16 string alive for the call.
            unsafe { OutputDebugStringW(PCWSTR(msg.as_ptr())) };
        }

        if !self.hover_hook.is_invalid() {
            // SAFETY: Unhooks the hook handle owned by this `TrayIcon`.
            unsafe {
                let _ = UnhookWindowsHookEx(self.hover_hook);
            }
            self.hover_hook = HHOOK::default();
        }
        let self_ptr: *mut TrayIcon = self;
        let _ = HOOK_INSTANCE.compare_exchange(
            self_ptr,
            std::ptr::null_mut(),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}
