//! System tray icon, context menu, and hover wheel accumulator.
//! Mirror of `src/ui/tray_icon.h` and `src/ui/tray_icon.cpp`.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, GetLastError, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT,
    RECT, WPARAM,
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
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallNextHookEx, CreatePopupMenu, DestroyIcon, DestroyMenu, EndMenu, FindWindowW,
    GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetSystemMetrics, GetWindowThreadProcessId,
    HC_ACTION, HHOOK, HICON, HMENU, IMAGE_ICON, IsWindow, KillTimer, LR_DEFAULTCOLOR, LoadIconW,
    LoadImageW, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSLLHOOKSTRUCT,
    PostMessageW, RI_MOUSE_WHEEL, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
    SetForegroundWindow, SetTimer, SetWindowsHookExW, TPM_BOTTOMALIGN, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTALIGN, TrackPopupMenuEx, UnhookWindowsHookEx, WH_MOUSE_LL,
    WHEEL_DELTA, WM_CONTEXTMENU, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONUP,
    WindowFromPoint,
};

use crate::core::elevation::{
    allow_tray_messages_across_uipi, is_foreground_window_higher_integrity, is_process_elevated,
};
use crate::core::types::{
    AppConfig, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
    MouseButtonMode, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding, SyncMode,
    WM_APP_TRAY, WM_APP_TRAY_HOVER_CHECK, WM_APP_TRAY_WHEEL,
};
use crate::input::mouse_chord::{
    find_primary_binding_for_target, format_mouse_trigger_display, get_effective_target_step,
};
use crate::ui::theme_utils::system_uses_light_theme;

const IDI_ICON_DARK: u16 = 102;
const IDI_ICON_LIGHT: u16 = 103;
const TRAY_ICON_ID: u32 = 1;
// From shellapi.h: #define NINF_KEY 0x1; #define NIN_KEYSELECT (NIN_SELECT | NINF_KEY)
const NIN_KEYSELECT: u32 = NIN_SELECT | 0x1;

static HOOK_INSTANCE: AtomicPtr<TrayIcon> = AtomicPtr::new(std::ptr::null_mut());

#[inline]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[inline]
fn copy_wide_trunc(dst: &mut [u16], s: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let max_units = dst.len() - 1;
    for (i, unit) in s.encode_utf16().take(max_units).enumerate() {
        dst[i] = unit;
    }
}

#[inline]
fn loword(val: usize) -> u16 {
    (val & 0xFFFF) as u16
}

#[inline]
fn hiword(val: usize) -> u16 {
    ((val >> 16) & 0xFFFF) as u16
}

#[inline]
fn get_wheel_delta_wparam(wparam: WPARAM) -> i32 {
    hiword(wparam.0) as i16 as i32
}

#[inline]
fn get_x_lparam_from_wparam(wparam: WPARAM) -> i32 {
    loword(wparam.0) as i16 as i32
}

#[inline]
fn get_y_lparam_from_wparam(wparam: WPARAM) -> i32 {
    hiword(wparam.0) as i16 as i32
}

#[inline]
fn make_wparam(lo: u16, hi: u16) -> WPARAM {
    WPARAM((lo as usize) | ((hi as usize) << 16))
}

#[inline]
fn mul_div(n: i32, num: i32, den: i32) -> i32 {
    if den == 0 {
        return -1;
    }
    let prod = (n as i64) * (num as i64);
    let d = den as i64;
    if (prod >= 0) == (d >= 0) {
        ((prod + d / 2) / d) as i32
    } else {
        ((prod - d / 2) / d) as i32
    }
}

#[allow(non_camel_case_types)]
pub mod menu_id {
    pub const IDM_MODE_ABSOLUTE: u32 = 2001;
    pub const IDM_MODE_RELATIVE: u32 = 2002;
    pub const IDM_TOGGLE_OSD: u32 = 2003;
    pub const IDM_TOGGLE_INSPECTOR: u32 = 2005;
    pub const IDM_OPEN_INSPECTOR_LOG: u32 = 2006;
    pub const IDM_OPEN_CONFIG: u32 = 2007;
    pub const IDM_REFRESH_MONITORS: u32 = 2008;
    pub const IDM_TOGGLE_STARTUP: u32 = 2009;
    pub const IDM_EXIT: u32 = 2010;
    pub const IDM_RUN_AS_ADMIN: u32 = 2011;
    pub const IDM_RELOAD_CONFIG: u32 = 2014;

    pub const IDM_MOUSE_BRIGHTNESS_NONE: u32 = 2100;
    pub const IDM_MOUSE_BRIGHTNESS_X1: u32 = 2101;
    pub const IDM_MOUSE_BRIGHTNESS_X2: u32 = 2102;
    pub const IDM_MOUSE_BRIGHTNESS_MIDDLE: u32 = 2103;
    pub const IDM_MOUSE_BRIGHTNESS_RIGHT: u32 = 2104;
    pub const IDM_MOUSE_BRIGHTNESS_WHEEL: u32 = 2105;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_CTRL: u32 = 2106;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_ALT: u32 = 2107;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_SHIFT: u32 = 2108;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_WIN: u32 = 2109;

    pub const IDM_MOUSE_VOLUME_NONE: u32 = 2110;
    pub const IDM_MOUSE_VOLUME_X1: u32 = 2111;
    pub const IDM_MOUSE_VOLUME_X2: u32 = 2112;
    pub const IDM_MOUSE_VOLUME_MIDDLE: u32 = 2113;
    pub const IDM_MOUSE_VOLUME_RIGHT: u32 = 2114;
    pub const IDM_MOUSE_VOLUME_WHEEL: u32 = 2115;
    pub const IDM_MOUSE_VOLUME_MOD_CTRL: u32 = 2116;
    pub const IDM_MOUSE_VOLUME_MOD_ALT: u32 = 2117;
    pub const IDM_MOUSE_VOLUME_MOD_SHIFT: u32 = 2118;
    pub const IDM_MOUSE_VOLUME_MOD_WIN: u32 = 2119;

    pub const IDM_MOUSE_BRIGHTNESS_STEP_1: u32 = 2120;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_2: u32 = 2121;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_3: u32 = 2122;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_5: u32 = 2123;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_10: u32 = 2124;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_15: u32 = 2125;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_20: u32 = 2126;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC: u32 = 2127;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC: u32 = 2128;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC5: u32 = 2129;

    pub const IDM_MOUSE_VOLUME_STEP_1: u32 = 2130;
    pub const IDM_MOUSE_VOLUME_STEP_2: u32 = 2131;
    pub const IDM_MOUSE_VOLUME_STEP_3: u32 = 2132;
    pub const IDM_MOUSE_VOLUME_STEP_5: u32 = 2133;
    pub const IDM_MOUSE_VOLUME_STEP_10: u32 = 2134;
    pub const IDM_MOUSE_VOLUME_STEP_15: u32 = 2135;
    pub const IDM_MOUSE_VOLUME_STEP_20: u32 = 2136;
    pub const IDM_MOUSE_VOLUME_STEP_INC: u32 = 2137;
    pub const IDM_MOUSE_VOLUME_STEP_DEC: u32 = 2138;
    pub const IDM_MOUSE_VOLUME_STEP_INC5: u32 = 2139;

    pub const IDM_MOUSE_SWAP_TARGETS: u32 = 2140;
    pub const IDM_MOUSE_INVERT_BRIGHTNESS: u32 = 2141;
    pub const IDM_MOUSE_INVERT_VOLUME: u32 = 2142;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC5: u32 = 2143;
    pub const IDM_MOUSE_VOLUME_STEP_DEC5: u32 = 2144;

    pub const IDM_MOUSE_BTN_MODE_AUTO: u32 = 2145;
    pub const IDM_MOUSE_BTN_MODE_DEFER: u32 = 2146;
    pub const IDM_MOUSE_BTN_MODE_PASSTHROUGH: u32 = 2147;
    pub const IDM_MOUSE_TOGGLE_LATENCY_LOG: u32 = 2148;
    pub const IDM_MOUSE_OPEN_LATENCY_LOG: u32 = 2149;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WheelDeltaAccumulator {
    remainder: i32,
}

impl WheelDeltaAccumulator {
    pub const WHEEL_DELTA_PER_NOTCH: i32 = WHEEL_DELTA as i32;
    pub const DEFAULT_STEP_PER_NOTCH: i32 = 5;

    pub fn new() -> Self {
        Self { remainder: 0 }
    }

    pub fn accumulate(&mut self, raw_wheel_delta: i32, step_per_notch: i32) -> i32 {
        if raw_wheel_delta == 0 || step_per_notch <= 0 {
            return 0;
        }
        if (raw_wheel_delta > 0 && self.remainder < 0)
            || (raw_wheel_delta < 0 && self.remainder > 0)
        {
            self.remainder = 0;
        }
        self.remainder += raw_wheel_delta;
        let notches = self.remainder / Self::WHEEL_DELTA_PER_NOTCH;
        self.remainder %= Self::WHEEL_DELTA_PER_NOTCH;
        notches * step_per_notch
    }

    pub fn reset(&mut self) {
        self.remainder = 0;
    }

    pub fn remainder(&self) -> i32 {
        self.remainder
    }
}

#[derive(Default)]
pub struct TrayCallbacks {
    pub on_left_click: Option<Box<dyn FnMut()>>,
    pub on_menu_command: Option<Box<dyn FnMut(u32)>>,
    pub on_mouse_wheel: Option<Box<dyn FnMut(i32)>>,
    pub can_intercept_wheel_at: Option<Box<dyn FnMut(POINT) -> bool>>,
    pub is_startup_enabled: Option<Box<dyn FnMut() -> bool>>,
    pub acquire_external_hover_hook: Option<Box<dyn FnMut() -> bool>>,
    pub release_external_hover_hook: Option<Box<dyn FnMut()>>,
    pub is_external_hover_hook_active: Option<Box<dyn Fn() -> bool>>,
}

pub struct TrayIcon {
    h_inst: HINSTANCE,
    hwnd: HWND,
    h_icon: HICON,
    hover_hook: HHOOK,
    taskbar_created_msg: u32,
    callbacks: TrayCallbacks,
    added: bool,
    version4: bool,
    hover_active: bool,
    hover_timer_active: bool,
    hover_check_posted: bool,
    using_fallback_rect: bool,
    raw_mouse_sink_active: bool,
    in_context_menu: bool,
    hover_icon_rect: RECT,
    last_rect_query_ms: u64,
    wheel_step: i32,
    wheel_accumulator: WheelDeltaAccumulator,
}

impl Default for TrayIcon {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl TrayIcon {
    pub const HOVER_CHECK_TIMER_ID: usize = 2001;
    pub const HOVER_CHECK_INTERVAL_MS: u32 = 100;

    pub fn new() -> Self {
        Self {
            h_inst: HINSTANCE::default(),
            hwnd: HWND::default(),
            h_icon: HICON::default(),
            hover_hook: HHOOK::default(),
            taskbar_created_msg: 0,
            callbacks: TrayCallbacks::default(),
            added: false,
            version4: false,
            hover_active: false,
            hover_timer_active: false,
            hover_check_posted: false,
            using_fallback_rect: false,
            raw_mouse_sink_active: false,
            in_context_menu: false,
            hover_icon_rect: RECT::default(),
            last_rect_query_ms: 0,
            wheel_step: WheelDeltaAccumulator::DEFAULT_STEP_PER_NOTCH,
            wheel_accumulator: WheelDeltaAccumulator::new(),
        }
    }

    pub fn initialize(&mut self, h_inst: HINSTANCE, hwnd: HWND, callbacks: TrayCallbacks) -> bool {
        self.h_inst = h_inst;
        self.hwnd = hwnd;
        self.callbacks = callbacks;
        let msg_name = to_wide_null("TaskbarCreated");
        self.taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(msg_name.as_ptr())) };
        allow_tray_messages_across_uipi(self.hwnd, self.taskbar_created_msg);
        self.re_add()
    }

    pub fn shutdown(&mut self) {
        if self.in_context_menu {
            unsafe {
                let _ = EndMenu();
            }
        }
        self.stop_hover_tracking();
        if self.added && !self.hwnd.is_invalid() {
            let mut nid = NOTIFYICONDATAW::default();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = TRAY_ICON_ID;
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.h_icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.h_icon);
            }
            self.h_icon = HICON::default();
        }
        self.hwnd = HWND::default();
        self.h_inst = HINSTANCE::default();
        self.callbacks = TrayCallbacks::default();
    }

    fn load_themed_icon(&self) -> HICON {
        let res_id = if system_uses_light_theme() {
            IDI_ICON_DARK
        } else {
            IDI_ICON_LIGHT
        };
        let cx = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let cy = unsafe { GetSystemMetrics(SM_CYSMICON) };
        let w = if cx > 0 { cx } else { 16 };
        let h = if cy > 0 { cy } else { 16 };
        let handle = unsafe {
            LoadImageW(
                Some(self.h_inst),
                PCWSTR(res_id as usize as *const u16),
                IMAGE_ICON,
                w,
                h,
                LR_DEFAULTCOLOR,
            )
        };
        if let Ok(himg) = handle {
            if !himg.is_invalid() {
                return HICON(himg.0);
            }
        }
        unsafe { LoadIconW(Some(self.h_inst), PCWSTR(res_id as usize as *const u16)) }
            .unwrap_or_default()
    }

    pub fn re_add(&mut self) -> bool {
        if self.hwnd.is_invalid() || self.h_inst.is_invalid() {
            return false;
        }
        self.stop_hover_tracking();
        allow_tray_messages_across_uipi(self.hwnd, self.taskbar_created_msg);

        if !self.h_icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.h_icon);
            }
            self.h_icon = HICON::default();
        }
        self.h_icon = self.load_themed_icon();

        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        nid.hIcon = self.h_icon;
        copy_wide_trunc(&mut nid.szTip, "LumaTray \u{2014} Brightness Control");

        if !unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            return false;
        }

        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.version4 = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &nid) }.as_bool();
        self.added = true;
        true
    }

    pub fn update_theme_icon(&mut self) {
        if !self.added || self.hwnd.is_invalid() {
            return;
        }
        let new_icon = self.load_themed_icon();
        if new_icon.is_invalid() {
            return;
        }
        if !self.h_icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.h_icon);
            }
        }
        self.h_icon = new_icon;

        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_ICON | NIF_SHOWTIP;
        nid.hIcon = self.h_icon;
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn update_tooltip(&mut self, tip: &str) {
        if !self.added || self.hwnd.is_invalid() {
            return;
        }
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = self.hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_wide_trunc(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn get_icon_rect(&self) -> Option<RECT> {
        if self.hwnd.is_invalid() || !self.added {
            return None;
        }
        let mut nii = NOTIFYICONIDENTIFIER::default();
        nii.cbSize = std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32;
        nii.hWnd = self.hwnd;
        nii.uID = TRAY_ICON_ID;
        unsafe { Shell_NotifyIconGetRect(&nii).ok() }
    }

    pub fn handle_taskbar_created(&mut self, msg: u32) -> bool {
        if self.taskbar_created_msg != 0 && msg == self.taskbar_created_msg {
            self.stop_hover_tracking();
            self.added = false;
            return self.re_add();
        }
        false
    }

    pub fn handle_tray_message(
        &mut self,
        wparam: WPARAM,
        lparam: LPARAM,
        cfg: &AppConfig,
        startup_enabled: bool,
    ) -> bool {
        let evt = if self.version4 {
            loword(lparam.0 as usize) as u32
        } else {
            lparam.0 as u32
        };
        match evt {
            WM_MOUSEMOVE => {
                self.on_tray_mouse_move();
                true
            }
            NIN_SELECT | NIN_KEYSELECT => {
                if let Some(cb) = self.callbacks.on_left_click.as_mut() {
                    cb();
                }
                true
            }
            WM_LBUTTONUP => {
                if !self.version4 {
                    if let Some(cb) = self.callbacks.on_left_click.as_mut() {
                        cb();
                    }
                }
                true
            }
            WM_CONTEXTMENU => {
                if self.in_context_menu {
                    return true;
                }
                let mut pt = POINT {
                    x: get_x_lparam_from_wparam(wparam),
                    y: get_y_lparam_from_wparam(wparam),
                };
                if pt.x == 0 && pt.y == 0 {
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                }
                let effective_startup = self
                    .callbacks
                    .is_startup_enabled
                    .as_mut()
                    .map(|f| f())
                    .unwrap_or(startup_enabled);
                self.show_context_menu(pt, cfg, effective_startup);
                true
            }
            WM_RBUTTONUP => {
                if !self.version4 && !self.in_context_menu {
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    let effective_startup = self
                        .callbacks
                        .is_startup_enabled
                        .as_mut()
                        .map(|f| f())
                        .unwrap_or(startup_enabled);
                    self.show_context_menu(pt, cfg, effective_startup);
                }
                true
            }
            _ => false,
        }
    }

    pub fn handle_timer(&mut self, timer_id: WPARAM) -> bool {
        if timer_id.0 != Self::HOVER_CHECK_TIMER_ID {
            return false;
        }
        if !self.hover_active || !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            self.stop_hover_tracking();
            return true;
        }

        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            self.stop_hover_tracking();
            return true;
        }

        if let Some(rect) = self.get_icon_rect() {
            if !unsafe { IsRectEmpty(&rect) }.as_bool() {
                self.hover_icon_rect = rect;
                self.using_fallback_rect = false;
                self.last_rect_query_ms = unsafe { GetTickCount64() };
            } else if !self.using_fallback_rect {
                self.stop_hover_tracking();
                return true;
            }
        } else if !self.using_fallback_rect {
            self.stop_hover_tracking();
            return true;
        }

        if !unsafe { PtInRect(&self.hover_icon_rect, pt) }.as_bool() {
            self.stop_hover_tracking();
            return true;
        }

        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut() {
            if !cb(pt) {
                self.stop_hover_tracking();
                return true;
            }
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
        if brightness_delta != 0 {
            if let Some(cb) = self.callbacks.on_mouse_wheel.as_mut() {
                cb(brightness_delta);
            }
        }
    }

    pub fn handle_hover_check_message(&mut self) {
        self.hover_check_posted = false;
        if !self.hover_active || !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            self.stop_hover_tracking();
            return;
        }

        let mut pt = POINT::default();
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
        let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
        if (button_flags & (RI_MOUSE_WHEEL as u16)) == 0 {
            return false;
        }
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
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return false;
            }
            let mut required_size: u32 = 0;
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
            unsafe { std::ptr::read_unaligned(heap_buf.as_ptr().cast::<RAWINPUT>()) }
        };

        if raw.header.dwType != RIM_TYPEMOUSE.0 {
            return false;
        }
        let mouse = unsafe { raw.data.mouse };
        let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };
        if (button_flags & (RI_MOUSE_WHEEL as u16)) == 0 {
            return false;
        }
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
        if !unsafe { PtInRect(&self.hover_icon_rect, screen_pt) }.as_bool() {
            return false;
        }
        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut() {
            if !cb(screen_pt) {
                return false;
            }
        }
        true
    }

    pub fn handle_low_level_mouse_event(
        &mut self,
        n_code: i32,
        wparam: WPARAM,
        ms: &MSLLHOOKSTRUCT,
    ) -> bool {
        if n_code != HC_ACTION as i32
            || !self.hover_active
            || self.in_context_menu
            || !self.added
        {
            return false;
        }
        let msg = wparam.0 as u32;
        if msg == WM_MOUSEWHEEL {
            if self.should_intercept_wheel_at(ms.pt) {
                let wheel_delta = hiword(ms.mouseData as usize) as i16 as i32;
                if wheel_delta != 0
                    && !self.hwnd.is_invalid()
                    && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
                {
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
            return false;
        }
        if msg == WM_MOUSEMOVE {
            if !self.should_intercept_wheel_at(ms.pt)
                && !self.hover_check_posted
                && !self.hwnd.is_invalid()
                && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
            {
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
        }
        false
    }

    pub fn activate_hover_for_test(&mut self, icon_rect: RECT, using_fallback: bool) -> bool {
        if self.hwnd.is_invalid() || unsafe { IsRectEmpty(&icon_rect) }.as_bool() {
            return false;
        }
        self.stop_hover_tracking();
        self.added = true;
        self.hover_icon_rect = icon_rect;
        self.using_fallback_rect = using_fallback;
        self.last_rect_query_ms = unsafe { GetTickCount64() };
        self.hover_active = true;
        let has_hook = self.ensure_hover_hook();
        let has_raw_sink = self.ensure_raw_mouse_sink();
        if !has_hook && !has_raw_sink {
            self.stop_hover_tracking();
            return false;
        }
        if unsafe {
            SetTimer(
                Some(self.hwnd),
                Self::HOVER_CHECK_TIMER_ID,
                Self::HOVER_CHECK_INTERVAL_MS,
                None,
            )
        } != 0
        {
            self.hover_timer_active = true;
        }
        true
    }

    pub fn disable_hover_hook_for_test(&mut self) {
        if !self.hover_hook.is_invalid() {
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

    pub fn taskbar_created_message(&self) -> u32 {
        self.taskbar_created_msg
    }

    unsafe extern "system" fn low_level_mouse_proc(
        n_code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if n_code == HC_ACTION as i32 {
            let inst_ptr = HOOK_INSTANCE.load(Ordering::Acquire);
            if !inst_ptr.is_null() && lparam.0 != 0 {
                let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
                if (*inst_ptr).handle_low_level_mouse_event(n_code, wparam, ms) {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, n_code, wparam, lparam)
    }

    fn is_cursor_over_tray_window(&self, pt: POINT) -> bool {
        let taskbar_cls = to_wide_null("Shell_TrayWnd");
        let taskbar = unsafe { FindWindowW(PCWSTR(taskbar_cls.as_ptr()), None) };
        let Ok(taskbar) = taskbar else {
            return true;
        };
        if taskbar.is_invalid() {
            return true;
        }

        let wnd_at_pt = unsafe { WindowFromPoint(pt) };
        if wnd_at_pt.is_invalid() {
            return false;
        }
        let root = unsafe { GetAncestor(wnd_at_pt, GA_ROOT) };
        let root = if root.is_invalid() { wnd_at_pt } else { root };

        let mut taskbar_pid: u32 = 0;
        let mut root_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(taskbar, Some(&mut taskbar_pid));
            GetWindowThreadProcessId(root, Some(&mut root_pid));
        }
        if taskbar_pid == 0 || root_pid != taskbar_pid {
            return false;
        }

        let mut cls_buf = [0u16; 128];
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

    fn on_tray_mouse_move(&mut self) {
        if !self.added || self.hwnd.is_invalid() || self.in_context_menu {
            return;
        }

        let mut cursor_pt = POINT::default();
        if unsafe { GetCursorPos(&mut cursor_pt) }.is_err() {
            return;
        }

        let now = unsafe { GetTickCount64() };
        let need_refresh = !self.hover_active
            || self.using_fallback_rect
            || !unsafe { PtInRect(&self.hover_icon_rect, cursor_pt) }.as_bool()
            || now.saturating_sub(self.last_rect_query_ms) >= 250;

        if need_refresh {
            let rect_opt = self.get_icon_rect();
            self.last_rect_query_ms = now;
            let valid_rect = rect_opt.filter(|r| !unsafe { IsRectEmpty(r) }.as_bool());
            if let Some(rect) = valid_rect {
                if !unsafe { PtInRect(&rect, cursor_pt) }.as_bool() {
                    self.stop_hover_tracking();
                    return;
                }
                self.hover_icon_rect = rect;
                self.using_fallback_rect = false;
            } else {
                let dpi = if !self.hwnd.is_invalid()
                    && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
                {
                    unsafe { GetDpiForWindow(self.hwnd) }
                } else {
                    96
                };
                let scaled_half = mul_div(16, if dpi > 0 { dpi as i32 } else { 96 }, 96);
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

        if let Some(cb) = self.callbacks.can_intercept_wheel_at.as_mut() {
            if !cb(cursor_pt) {
                self.stop_hover_tracking();
                return;
            }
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

        if !self.hover_timer_active {
            if unsafe {
                SetTimer(
                    Some(self.hwnd),
                    Self::HOVER_CHECK_TIMER_ID,
                    Self::HOVER_CHECK_INTERVAL_MS,
                    None,
                )
            } != 0
            {
                self.hover_timer_active = true;
            }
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
            unsafe {
                (*prev).stop_hover_tracking();
            }
        }
        HOOK_INSTANCE.store(self_ptr, Ordering::Release);

        let mod_handle: HMODULE = if !self.h_inst.is_invalid() {
            HMODULE(self.h_inst.0)
        } else {
            unsafe { GetModuleHandleW(None) }.unwrap_or_default()
        };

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
        unsafe {
            let _ = RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        }
        self.raw_mouse_sink_active = false;
    }

    fn stop_hover_tracking(&mut self) {
        self.hover_active = false;
        self.hover_check_posted = false;
        self.using_fallback_rect = false;
        self.hover_icon_rect = RECT::default();
        self.wheel_accumulator.reset();
        if self.hover_timer_active
            && !self.hwnd.is_invalid()
            && unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), Self::HOVER_CHECK_TIMER_ID);
            }
        }
        self.hover_timer_active = false;
        self.stop_raw_mouse_sink();

        if let Some(cb) = self.callbacks.release_external_hover_hook.as_mut() {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cb())).is_err() {
                let msg = to_wide_null(
                    "LumaTray: release_external_hover_hook panicked during stop_hover_tracking.\n",
                );
                unsafe { OutputDebugStringW(PCWSTR(msg.as_ptr())) };
            }
        }

        if !self.hover_hook.is_invalid() {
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

    fn append_str(menu: HMENU, flags: u32, id: usize, label: &str) {
        let label_w = to_wide_null(label);
        unsafe {
            let _ = AppendMenuW(
                menu,
                windows::Win32::UI::WindowsAndMessaging::MENU_ITEM_FLAGS(flags),
                id,
                PCWSTR(label_w.as_ptr()),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_trigger_submenu(
        binding: Option<&MouseShortcutBinding>,
        id_none: u32,
        id_x1: u32,
        id_x2: u32,
        id_middle: u32,
        id_right: u32,
        id_wheel_only: u32,
        id_mod_ctrl: u32,
        id_mod_alt: u32,
        id_mod_shift: u32,
        id_mod_win: u32,
    ) -> Option<HMENU> {
        let sub = unsafe { CreatePopupMenu() }.ok()?;
        let has_binding = binding.is_some();
        let active_btn = binding.map(|b| b.button).unwrap_or(MouseButtonTrigger::None);
        let active_mods = binding.map(|b| b.modifiers).unwrap_or(MOUSE_MOD_NONE);

        let chk = |cond: bool| -> u32 {
            if cond { MF_CHECKED.0 } else { 0 }
        };

        Self::append_str(sub, MF_STRING.0 | chk(!has_binding), id_none as usize, "Disabled");
        Self::append_str(sub, MF_SEPARATOR.0, 0, "");
        Self::append_str(
            sub,
            MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::XButton1),
            id_x1 as usize,
            "Mouse 4 (Back / X1)",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::XButton2),
            id_x2 as usize,
            "Mouse 5 (Forward / X2)",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::Middle),
            id_middle as usize,
            "Middle Button (Mouse 3)",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::Right),
            id_right as usize,
            "Right Button (Mouse 2)",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::None),
            id_wheel_only as usize,
            "Wheel Only (with Modifier)",
        );
        Self::append_str(sub, MF_SEPARATOR.0, 0, "");
        Self::append_str(
            sub,
            MF_STRING.0 | chk((active_mods & MOUSE_MOD_CTRL) != 0),
            id_mod_ctrl as usize,
            "Modifier: Ctrl",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk((active_mods & MOUSE_MOD_ALT) != 0),
            id_mod_alt as usize,
            "Modifier: Alt",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk((active_mods & MOUSE_MOD_SHIFT) != 0),
            id_mod_shift as usize,
            "Modifier: Shift",
        );
        Self::append_str(
            sub,
            MF_STRING.0 | chk((active_mods & MOUSE_MOD_WIN) != 0),
            id_mod_win as usize,
            "Modifier: Win",
        );
        Some(sub)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_step_submenu(
        current_step: i32,
        id1: u32,
        id2: u32,
        id3: u32,
        id5: u32,
        id10: u32,
        id15: u32,
        id20: u32,
        id_inc: u32,
        id_dec: u32,
        id_inc5: u32,
        id_dec5: u32,
    ) -> Option<HMENU> {
        let sub = unsafe { CreatePopupMenu() }.ok()?;
        let presets: [(i32, u32, &str); 7] = [
            (1, id1, "1% per notch"),
            (2, id2, "2% per notch"),
            (3, id3, "3% per notch"),
            (5, id5, "5% per notch"),
            (10, id10, "10% per notch"),
            (15, id15, "15% per notch"),
            (20, id20, "20% per notch"),
        ];
        let mut matched = false;
        for (step, id, label) in presets {
            let checked = current_step == step;
            if checked {
                matched = true;
            }
            let flag = MF_STRING.0 | if checked { MF_CHECKED.0 } else { 0 };
            Self::append_str(sub, flag, id as usize, label);
        }
        if !matched {
            let custom = format!("{current_step}% per notch (Custom)");
            Self::append_str(sub, MF_STRING.0 | MF_CHECKED.0 | MF_GRAYED.0, 0, &custom);
        }
        Self::append_str(sub, MF_SEPARATOR.0, 0, "");
        let hi_flag = MF_STRING.0 | if current_step >= 50 { MF_GRAYED.0 } else { 0 };
        let lo_flag = MF_STRING.0 | if current_step <= 1 { MF_GRAYED.0 } else { 0 };
        Self::append_str(sub, hi_flag, id_inc as usize, "+1% (Increase)");
        Self::append_str(sub, lo_flag, id_dec as usize, "-1% (Decrease)");
        Self::append_str(sub, hi_flag, id_inc5 as usize, "+5%");
        Self::append_str(sub, lo_flag, id_dec5 as usize, "-5%");
        Some(sub)
    }

    fn show_context_menu(&mut self, pt: POINT, cfg: &AppConfig, startup_enabled: bool) {
        if self.in_context_menu
            || self.hwnd.is_invalid()
            || !unsafe { IsWindow(Some(self.hwnd)) }.as_bool()
        {
            return;
        }
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };

        self.in_context_menu = true;
        self.stop_hover_tracking();

        let chk = |cond: bool| -> u32 {
            if cond { MF_CHECKED.0 } else { 0 }
        };
        let gray = |cond: bool| -> u32 {
            if cond { MF_GRAYED.0 } else { 0 }
        };

        if let Ok(sync_sub) = unsafe { CreatePopupMenu() } {
            Self::append_str(
                sync_sub,
                MF_STRING.0 | chk(cfg.sync_mode == SyncMode::Absolute),
                menu_id::IDM_MODE_ABSOLUTE as usize,
                "Absolute (Sync % to Internal)",
            );
            Self::append_str(
                sync_sub,
                MF_STRING.0 | chk(cfg.sync_mode == SyncMode::Relative),
                menu_id::IDM_MODE_RELATIVE as usize,
                "Relative (Keep Offsets)",
            );
            Self::append_str(menu, MF_POPUP.0, sync_sub.0 as usize, "Sync Mode");
            Self::append_str(menu, MF_SEPARATOR.0, 0, "");
        }

        let bright_binding =
            find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness);
        let vol_binding =
            find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume);

        if let Ok(mouse_sub) = unsafe { CreatePopupMenu() } {
            if let Some(sub) = Self::build_trigger_submenu(
                bright_binding,
                menu_id::IDM_MOUSE_BRIGHTNESS_NONE,
                menu_id::IDM_MOUSE_BRIGHTNESS_X1,
                menu_id::IDM_MOUSE_BRIGHTNESS_X2,
                menu_id::IDM_MOUSE_BRIGHTNESS_MIDDLE,
                menu_id::IDM_MOUSE_BRIGHTNESS_RIGHT,
                menu_id::IDM_MOUSE_BRIGHTNESS_WHEEL,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_CTRL,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_ALT,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_SHIFT,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_WIN,
            ) {
                let label = format!(
                    "Brightness Trigger: {}",
                    bright_binding
                        .map(format_mouse_trigger_display)
                        .unwrap_or_else(|| "Disabled".to_string())
                );
                Self::append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            if let Some(sub) = Self::build_trigger_submenu(
                vol_binding,
                menu_id::IDM_MOUSE_VOLUME_NONE,
                menu_id::IDM_MOUSE_VOLUME_X1,
                menu_id::IDM_MOUSE_VOLUME_X2,
                menu_id::IDM_MOUSE_VOLUME_MIDDLE,
                menu_id::IDM_MOUSE_VOLUME_RIGHT,
                menu_id::IDM_MOUSE_VOLUME_WHEEL,
                menu_id::IDM_MOUSE_VOLUME_MOD_CTRL,
                menu_id::IDM_MOUSE_VOLUME_MOD_ALT,
                menu_id::IDM_MOUSE_VOLUME_MOD_SHIFT,
                menu_id::IDM_MOUSE_VOLUME_MOD_WIN,
            ) {
                let label = format!(
                    "Volume Trigger: {}",
                    vol_binding
                        .map(format_mouse_trigger_display)
                        .unwrap_or_else(|| "Disabled".to_string())
                );
                Self::append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            Self::append_str(mouse_sub, MF_SEPARATOR.0, 0, "");

            let bright_step = get_effective_target_step(cfg, MouseChordTarget::Brightness);
            if let Some(sub) = Self::build_step_submenu(
                bright_step,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_1,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_2,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_3,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_5,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_10,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_15,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_20,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC5,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC5,
            ) {
                let label = format!("Brightness Step: {bright_step}%");
                Self::append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            let vol_step = get_effective_target_step(cfg, MouseChordTarget::Volume);
            if let Some(sub) = Self::build_step_submenu(
                vol_step,
                menu_id::IDM_MOUSE_VOLUME_STEP_1,
                menu_id::IDM_MOUSE_VOLUME_STEP_2,
                menu_id::IDM_MOUSE_VOLUME_STEP_3,
                menu_id::IDM_MOUSE_VOLUME_STEP_5,
                menu_id::IDM_MOUSE_VOLUME_STEP_10,
                menu_id::IDM_MOUSE_VOLUME_STEP_15,
                menu_id::IDM_MOUSE_VOLUME_STEP_20,
                menu_id::IDM_MOUSE_VOLUME_STEP_INC,
                menu_id::IDM_MOUSE_VOLUME_STEP_DEC,
                menu_id::IDM_MOUSE_VOLUME_STEP_INC5,
                menu_id::IDM_MOUSE_VOLUME_STEP_DEC5,
            ) {
                let label = format!("Volume Step: {vol_step}%");
                Self::append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            Self::append_str(mouse_sub, MF_SEPARATOR.0, 0, "");
            Self::append_str(
                mouse_sub,
                MF_STRING.0 | gray(bright_binding.is_none() && vol_binding.is_none()),
                menu_id::IDM_MOUSE_SWAP_TARGETS as usize,
                "Swap Brightness && Volume",
            );
            Self::append_str(
                mouse_sub,
                MF_STRING.0
                    | chk(bright_binding.map(|b| b.invert).unwrap_or(false))
                    | gray(bright_binding.is_none()),
                menu_id::IDM_MOUSE_INVERT_BRIGHTNESS as usize,
                "Invert Brightness Scroll",
            );
            Self::append_str(
                mouse_sub,
                MF_STRING.0
                    | chk(vol_binding.map(|b| b.invert).unwrap_or(false))
                    | gray(vol_binding.is_none()),
                menu_id::IDM_MOUSE_INVERT_VOLUME as usize,
                "Invert Volume Scroll",
            );

            Self::append_str(mouse_sub, MF_SEPARATOR.0, 0, "");
            if let Ok(btn_mode_sub) = unsafe { CreatePopupMenu() } {
                Self::append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::Auto),
                    menu_id::IDM_MOUSE_BTN_MODE_AUTO as usize,
                    "Auto (Defer Desktop, Pass-Through Games)",
                );
                Self::append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::AlwaysDefer),
                    menu_id::IDM_MOUSE_BTN_MODE_DEFER as usize,
                    "Always Defer Until Release",
                );
                Self::append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::AlwaysPassThrough),
                    menu_id::IDM_MOUSE_BTN_MODE_PASSTHROUGH as usize,
                    "Always Pass-Through (0ms)",
                );

                let mode_tag = match cfg.mouse_button_mode {
                    MouseButtonMode::Auto => "Auto",
                    MouseButtonMode::AlwaysDefer => "Always Defer",
                    MouseButtonMode::AlwaysPassThrough => "Pass-Through",
                };
                let label = format!("Click Behavior (Mouse 4/5): {mode_tag}");
                Self::append_str(mouse_sub, MF_POPUP.0, btn_mode_sub.0 as usize, &label);
            }

            Self::append_str(
                mouse_sub,
                MF_STRING.0 | chk(cfg.mouse_latency_log),
                menu_id::IDM_MOUSE_TOGGLE_LATENCY_LOG as usize,
                "Log Tap Latency (QPC)",
            );
            Self::append_str(
                mouse_sub,
                MF_STRING.0,
                menu_id::IDM_MOUSE_OPEN_LATENCY_LOG as usize,
                "Open Mouse Latency Log...",
            );

            Self::append_str(
                menu,
                MF_POPUP.0,
                mouse_sub.0 as usize,
                "Mouse + Wheel Shortcuts",
            );
        }

        Self::append_str(menu, MF_SEPARATOR.0, 0, "");
        Self::append_str(
            menu,
            MF_STRING.0 | chk(cfg.show_osd),
            menu_id::IDM_TOGGLE_OSD as usize,
            "Show OSD on Shortcuts",
        );
        Self::append_str(
            menu,
            MF_STRING.0 | chk(cfg.hid_inspector),
            menu_id::IDM_TOGGLE_INSPECTOR as usize,
            "HID Inspector (Log Input)",
        );
        Self::append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_INSPECTOR_LOG as usize,
            "Open HID Inspector Log...",
        );
        Self::append_str(menu, MF_SEPARATOR.0, 0, "");
        Self::append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_REFRESH_MONITORS as usize,
            "Refresh Monitors",
        );
        Self::append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_CONFIG as usize,
            "Open config.ini...",
        );
        Self::append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_RELOAD_CONFIG as usize,
            "Reload config.ini",
        );
        Self::append_str(
            menu,
            MF_STRING.0 | chk(startup_enabled),
            menu_id::IDM_TOGGLE_STARTUP as usize,
            "Run at Windows Startup",
        );
        if is_process_elevated() {
            Self::append_str(
                menu,
                MF_STRING.0 | MF_CHECKED.0 | MF_GRAYED.0,
                menu_id::IDM_RUN_AS_ADMIN as usize,
                "Running as Administrator",
            );
        } else {
            Self::append_str(
                menu,
                MF_STRING.0,
                menu_id::IDM_RUN_AS_ADMIN as usize,
                "Run as Administrator",
            );
        }
        Self::append_str(menu, MF_SEPARATOR.0, 0, "");
        Self::append_str(menu, MF_STRING.0, menu_id::IDM_EXIT as usize, "Exit");

        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        let cmd = unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
        };
        if !self.hwnd.is_invalid() && unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            }
        }
        unsafe {
            let _ = DestroyMenu(menu);
        }
        self.in_context_menu = false;

        if cmd.0 != 0 && !self.hwnd.is_invalid() {
            if let Some(cb) = self.callbacks.on_menu_command.as_mut() {
                cb(cmd.0 as u32);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn test_wheel_delta_accumulator() {
        let mut acc = WheelDeltaAccumulator::new();
        assert_eq!(acc.accumulate(0, 5), 0);
        assert_eq!(acc.accumulate(WHEEL_DELTA as i32, 5), 5);
        assert_eq!(acc.remainder(), 0);
        assert_eq!(acc.accumulate(-(WHEEL_DELTA as i32), 5), -5);
        assert_eq!(acc.remainder(), 0);
        assert_eq!(acc.accumulate((WHEEL_DELTA as i32) * 2, 5), 10);
        assert_eq!(acc.remainder(), 0);

        // Precision / high-res wheel accumulation
        assert_eq!(acc.accumulate(40, 5), 0);
        assert_eq!(acc.remainder(), 40);
        assert_eq!(acc.accumulate(40, 5), 0);
        assert_eq!(acc.remainder(), 80);
        assert_eq!(acc.accumulate(40, 5), 5);
        assert_eq!(acc.remainder(), 0);

        // Reversing direction discards stale partial remainder
        assert_eq!(acc.accumulate(80, 5), 0);
        assert_eq!(acc.remainder(), 80);
        assert_eq!(acc.accumulate(-(WHEEL_DELTA as i32), 5), -5);
        assert_eq!(acc.remainder(), 0);

        acc.accumulate(60, 5);
        assert_eq!(acc.remainder(), 60);
        acc.reset();
        assert_eq!(acc.remainder(), 0);
    }

    #[test]
    fn test_is_non_tray_explorer_class() {
        assert!(TrayIcon::is_non_tray_explorer_class("Progman"));
        assert!(TrayIcon::is_non_tray_explorer_class("WorkerW"));
        assert!(TrayIcon::is_non_tray_explorer_class("CabinetWClass"));
        assert!(TrayIcon::is_non_tray_explorer_class("ExploreWClass"));
        assert!(TrayIcon::is_non_tray_explorer_class("#32768"));
        assert!(TrayIcon::is_non_tray_explorer_class("#32770"));
        assert!(TrayIcon::is_non_tray_explorer_class("OperationStatusWindow"));
        assert!(TrayIcon::is_non_tray_explorer_class("TaskListThumbnailWnd"));
        assert!(TrayIcon::is_non_tray_explorer_class("MultitaskingViewFrame"));
        assert!(!TrayIcon::is_non_tray_explorer_class("Shell_TrayWnd"));
        assert!(!TrayIcon::is_non_tray_explorer_class("NotifyIconOverflowWindow"));
        assert!(!TrayIcon::is_non_tray_explorer_class("TopLevelWindowForOverflowXamlIsland"));
        assert!(!TrayIcon::is_non_tray_explorer_class("tooltips_class32"));
    }

    #[test]
    fn test_wheel_message_and_step_clamping() {
        let deltas = Rc::new(RefCell::new(Vec::<i32>::new()));
        let deltas_cb = Rc::clone(&deltas);
        let mut tray = TrayIcon::new();
        tray.callbacks.on_mouse_wheel = Some(Box::new(move |d| {
            deltas_cb.borrow_mut().push(d);
        }));

        assert!(!tray.is_hover_tracking());
        assert!(!tray.should_intercept_wheel_at(POINT { x: 10, y: 10 }));
        assert!(!tray.handle_timer(WPARAM(9999)));
        assert!(tray.handle_timer(WPARAM(TrayIcon::HOVER_CHECK_TIMER_ID)));

        let notch_up = make_wparam(0, WHEEL_DELTA as u16);
        let notch_down = make_wparam(0, (-(WHEEL_DELTA as i32)) as i16 as u16);
        tray.handle_wheel_message(notch_up, 0);
        tray.handle_wheel_message(notch_down, 0);
        tray.handle_wheel_message(make_wparam(0, 40), 0);
        tray.handle_wheel_message(make_wparam(0, 80), 0);
        tray.set_wheel_step(10);
        tray.handle_wheel_message(notch_up, 0);
        tray.handle_wheel_message(notch_up, 3);
        tray.set_wheel_step(5);

        assert_eq!(*deltas.borrow(), vec![5, -5, 5, 10, 3]);
    }

    #[test]
    #[ignore = "requires core::elevation and ui::theme_utils (todo! on port/ui-shell)"]
    fn test_tray_hover_hook_and_raw_mouse_fallback() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, PeekMessageW,
            PM_REMOVE, RegisterClassExW, UnregisterClassW, WNDCLASSEXW, MSG,
        };

        unsafe extern "system" fn test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }

        let h_inst = HINSTANCE(unsafe { GetModuleHandleW(None) }.unwrap().0);
        let cls = to_wide_null("LumaTray_TestTrayHost_Rs");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: h_inst,
            lpszClassName: PCWSTR(cls.as_ptr()),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) };
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                PCWSTR(cls.as_ptr()),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(h_inst),
                None,
            )
        }
        .unwrap();

        let wheel_deltas = Rc::new(RefCell::new(Vec::<i32>::new()));
        let block_zone = Rc::new(RefCell::new(false));
        let startup_queries = Rc::new(RefCell::new(0i32));

        let wd = Rc::clone(&wheel_deltas);
        let bz = Rc::clone(&block_zone);
        let sq = Rc::clone(&startup_queries);

        let mut tray = TrayIcon::new();
        let cb = TrayCallbacks {
            on_mouse_wheel: Some(Box::new(move |d| wd.borrow_mut().push(d))),
            can_intercept_wheel_at: Some(Box::new(move |pt| {
                !(*bz.borrow() && pt.x == 115 && pt.y == 115)
            })),
            is_startup_enabled: Some(Box::new(move || {
                *sq.borrow_mut() += 1;
                false
            })),
            ..Default::default()
        };
        tray.initialize(h_inst, hwnd, cb);

        let cfg = AppConfig::default();
        assert!(tray.handle_tray_message(WPARAM(0), LPARAM(WM_MOUSEMOVE as isize), &cfg, false));
        assert_eq!(*startup_queries.borrow(), 0);
        assert!(!tray.handle_raw_input(LPARAM(0)));

        let icon_rect = RECT {
            left: 100,
            top: 100,
            right: 132,
            bottom: 132,
        };
        assert!(tray.activate_hover_for_test(icon_rect, false));
        assert!(tray.is_hover_tracking());
        assert!(tray.should_intercept_wheel_at(POINT { x: 110, y: 110 }));
        assert!(!tray.should_intercept_wheel_at(POINT { x: 132, y: 110 }));
        assert!(!tray.should_intercept_wheel_at(POINT { x: 99, y: 110 }));

        *block_zone.borrow_mut() = true;
        assert!(!tray.should_intercept_wheel_at(POINT { x: 115, y: 115 }));
        *block_zone.borrow_mut() = false;

        let ms_in = MSLLHOOKSTRUCT {
            pt: POINT { x: 110, y: 110 },
            mouseData: (WHEEL_DELTA as u32) << 16,
            ..Default::default()
        };
        assert!(tray.handle_low_level_mouse_event(HC_ACTION as i32, WPARAM(WM_MOUSEWHEEL as usize), &ms_in));

        let ms_out = MSLLHOOKSTRUCT {
            pt: POINT { x: 200, y: 200 },
            mouseData: (WHEEL_DELTA as u32) << 16,
            ..Default::default()
        };
        assert!(!tray.handle_low_level_mouse_event(HC_ACTION as i32, WPARAM(WM_MOUSEWHEEL as usize), &ms_out));

        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_APP_TRAY_WHEEL {
                tray.handle_wheel_message(msg.wParam, 0);
            }
        }
        assert_eq!(*wheel_deltas.borrow(), vec![5]);

        // Raw mouse fallback no-double-step checks
        wheel_deltas.borrow_mut().clear();
        let mut rm_up = RAWMOUSE::default();
        rm_up.Anonymous.Anonymous.usButtonFlags = RI_MOUSE_WHEEL as u16;
        rm_up.Anonymous.Anonymous.usButtonData = WHEEL_DELTA as u16;
        assert!(!tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, false, false));
        assert!(wheel_deltas.borrow().is_empty());
        assert!(tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, true, false));
        assert_eq!(*wheel_deltas.borrow(), vec![5]);

        tray.disable_hover_hook_for_test();
        assert!(!tray.has_hover_hook());
        assert!(tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, false, false));
        assert_eq!(*wheel_deltas.borrow(), vec![5, 5]);

        tray.shutdown();
        assert!(!tray.is_hover_tracking());
        assert!(!tray.has_hover_hook());
        assert!(!tray.is_raw_mouse_sink_active());

        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(PCWSTR(cls.as_ptr()), Some(h_inst));
        }
    }
}
