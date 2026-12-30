#![allow(unsafe_code)]
//! System tray icon, context menu, and hover wheel accumulator.
//! Mirror of `src/ui/tray_icon.h` and `src/ui/tray_icon.cpp`.

mod hover;
mod menu_builder;
#[cfg(test)]
mod tests;

use std::fmt;

use luma_platform::elevation::allow_tray_messages_across_uipi;
use luma_platform::msg::{WM_APP_TRAY, loword};
use luma_platform::theme::system_uses_light_theme;
use luma_platform::types::AppConfig;
use luma_platform::wide::to_wide_null;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EndMenu, GetCursorPos, GetSystemMetrics, HHOOK, HICON, IMAGE_ICON,
    LR_DEFAULTCOLOR, LoadIconW, LoadImageW, RegisterWindowMessageW, SM_CXSMICON, SM_CYSMICON,
    WHEEL_DELTA, WM_CONTEXTMENU, WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP,
};
use windows::core::PCWSTR;

pub use crate::app::menu::menu_id;

const IDI_ICON_DARK: u16 = 102;
const IDI_ICON_LIGHT: u16 = 103;
const TRAY_ICON_ID: u32 = 1;
// From shellapi.h: #define NINF_KEY 0x1; #define NIN_KEYSELECT (NIN_SELECT | NINF_KEY)
const NIN_KEYSELECT: u32 = NIN_SELECT | 0x1;

#[inline]
pub(crate) fn copy_wide_trunc(dst: &mut [u16], s: &str) {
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
pub(crate) fn get_wheel_delta_wparam(wparam: WPARAM) -> i32 {
    luma_platform::msg::hiword(wparam.0) as i16 as i32
}

#[inline]
fn get_x_lparam_from_wparam(wparam: WPARAM) -> i32 {
    loword(wparam.0) as i16 as i32
}

#[inline]
fn get_y_lparam_from_wparam(wparam: WPARAM) -> i32 {
    luma_platform::msg::hiword(wparam.0) as i16 as i32
}

#[inline]
pub(crate) fn make_wparam(lo: u16, hi: u16) -> WPARAM {
    WPARAM((lo as usize) | ((hi as usize) << 16))
}

#[inline]
pub(crate) fn mul_div(n: i32, num: i32, den: i32) -> i32 {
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

/// High-resolution mouse wheel delta accumulator (parity with C++ `WheelDeltaAccumulator`).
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

/// Callbacks wired by the application shell into [`TrayIcon`].
#[derive(Default)]
pub struct TrayCallbacks {
    pub on_left_click: Option<Box<dyn FnMut()>>,
    pub on_menu_command: Option<Box<dyn FnMut(u32)>>,
    pub on_mouse_wheel: Option<Box<dyn FnMut(i32)>>,
    pub can_intercept_wheel_at: Option<Box<dyn FnMut(windows::Win32::Foundation::POINT) -> bool>>,
    pub is_startup_enabled: Option<Box<dyn FnMut() -> bool>>,
    pub acquire_external_hover_hook: Option<Box<dyn FnMut() -> bool>>,
    pub release_external_hover_hook: Option<Box<dyn FnMut()>>,
    pub is_external_hover_hook_active: Option<Box<dyn Fn() -> bool>>,
}

impl fmt::Debug for TrayCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayCallbacks")
            .field("on_left_click", &self.on_left_click.is_some())
            .field("on_menu_command", &self.on_menu_command.is_some())
            .field("on_mouse_wheel", &self.on_mouse_wheel.is_some())
            .field(
                "can_intercept_wheel_at",
                &self.can_intercept_wheel_at.is_some(),
            )
            .field("is_startup_enabled", &self.is_startup_enabled.is_some())
            .field(
                "acquire_external_hover_hook",
                &self.acquire_external_hover_hook.is_some(),
            )
            .field(
                "release_external_hover_hook",
                &self.release_external_hover_hook.is_some(),
            )
            .field(
                "is_external_hover_hook_active",
                &self.is_external_hover_hook_active.is_some(),
            )
            .finish()
    }
}

/// Summary of a controllable display for the native Win32 tooltip and tray menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayMonitorSummary {
    pub id: String,
    pub name: String,
    pub brightness: i32,
    pub is_internal: bool,
    pub locked: bool,
}

/// Format a concise multiline tooltip showing per-monitor brightness percentages.
pub fn format_monitors_tooltip(monitors: &[TrayMonitorSummary]) -> String {
    if monitors.is_empty() {
        return "LumaTray (0 displays)".to_string();
    }
    let mut tip = String::from("LumaTray");
    for m in monitors {
        tip.push('\n');
        tip.push_str(&m.name);
        tip.push_str(": ");
        tip.push_str(&m.brightness.clamp(0, 100).to_string());
        tip.push('%');
        if m.locked {
            tip.push_str(" (Locked)");
        }
    }
    tip
}

/// Win32 notification area icon, native context menu host, and hover wheel tracker.
pub struct TrayIcon {
    pub(super) h_inst: HINSTANCE,
    pub(super) hwnd: HWND,
    h_icon: HICON,
    pub(super) hover_hook: HHOOK,
    taskbar_created_msg: u32,
    pub(super) callbacks: TrayCallbacks,
    pub(super) added: bool,
    version4: bool,
    pub(super) hover_active: bool,
    pub(super) hover_timer_active: bool,
    pub(super) hover_check_posted: bool,
    pub(super) using_fallback_rect: bool,
    pub(super) raw_mouse_sink_active: bool,
    pub(super) in_context_menu: bool,
    pub(super) hover_icon_rect: RECT,
    pub(super) last_rect_query_ms: u64,
    pub(super) wheel_step: i32,
    pub(super) wheel_accumulator: WheelDeltaAccumulator,
    pub(super) monitors: Vec<TrayMonitorSummary>,
}

impl fmt::Debug for TrayIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayIcon")
            .field("hwnd", &self.hwnd)
            .field("added", &self.added)
            .field("version4", &self.version4)
            .field("hover_active", &self.hover_active)
            .field("hover_timer_active", &self.hover_timer_active)
            .field("raw_mouse_sink_active", &self.raw_mouse_sink_active)
            .field("in_context_menu", &self.in_context_menu)
            .field("wheel_step", &self.wheel_step)
            .field("wheel_accumulator", &self.wheel_accumulator)
            .finish_non_exhaustive()
    }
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
            monitors: Vec::new(),
        }
    }

    /// Update the controllable monitor summaries shown in the tooltip and Win32 menu.
    pub fn set_monitors(&mut self, monitors: Vec<TrayMonitorSummary>) {
        let tip = format_monitors_tooltip(&monitors);
        self.monitors = monitors;
        self.update_tooltip(&tip);
    }

    /// Return the monitor ID corresponding to a menu submenu index, if valid.
    pub fn monitor_id_at(&self, index: usize) -> Option<&str> {
        self.monitors.get(index).map(|m| m.id.as_str())
    }

    /// Show the native Win32 context menu at the current cursor position.
    pub fn show_menu_at_cursor(&mut self, cfg: &AppConfig, startup_enabled: bool) {
        if self.in_context_menu {
            return;
        }
        let mut pt = windows::Win32::Foundation::POINT::default();
        // SAFETY: `pt` is valid writable memory.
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

    pub fn initialize(&mut self, h_inst: HINSTANCE, hwnd: HWND, callbacks: TrayCallbacks) -> bool {
        self.h_inst = h_inst;
        self.hwnd = hwnd;
        self.callbacks = callbacks;
        let msg_name = to_wide_null("TaskbarCreated");
        // SAFETY: `msg_name` is a null-terminated UTF-16 string alive for the call.
        self.taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(msg_name.as_ptr())) };
        allow_tray_messages_across_uipi(self.hwnd, self.taskbar_created_msg);
        self.re_add()
    }

    pub fn shutdown(&mut self) {
        if self.in_context_menu {
            // SAFETY: Ends any active popup menu belonging to this thread.
            unsafe {
                let _ = EndMenu();
            }
        }
        self.stop_hover_tracking();
        if self.added && !self.hwnd.is_invalid() {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            // SAFETY: `nid` is initialized with the correct `cbSize` and valid owner `HWND`.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.h_icon.is_invalid() {
            // SAFETY: Destroys the icon handle owned by this `TrayIcon`.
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
        // SAFETY: `GetSystemMetrics` has no preconditions.
        let cx = unsafe { GetSystemMetrics(SM_CXSMICON) };
        // SAFETY: `GetSystemMetrics` has no preconditions.
        let cy = unsafe { GetSystemMetrics(SM_CYSMICON) };
        let w = if cx > 0 { cx } else { 16 };
        let h = if cy > 0 { cy } else { 16 };
        // SAFETY: `res_id` is an integer resource ID loaded from `self.h_inst`.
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
        if let Ok(himg) = handle
            && !himg.is_invalid()
        {
            return HICON(himg.0);
        }
        // SAFETY: Fallback icon load from integer resource ID in `self.h_inst`.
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
            // SAFETY: Releases the previously owned icon handle before replacing it.
            unsafe {
                let _ = DestroyIcon(self.h_icon);
            }
            self.h_icon = HICON::default();
        }
        self.h_icon = self.load_themed_icon();

        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: self.h_icon,
            ..Default::default()
        };
        copy_wide_trunc(&mut nid.szTip, "LumaTray \u{2014} Brightness Control");

        // SAFETY: `nid` is fully initialized with accurate `cbSize`.
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            return false;
        }

        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: `nid` holds valid window/icon IDs and version 4 flag.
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
            // SAFETY: Releases the previously owned icon handle before replacing it.
            unsafe {
                let _ = DestroyIcon(self.h_icon);
            }
        }
        self.h_icon = new_icon;

        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_ICON | NIF_SHOWTIP,
            hIcon: self.h_icon,
            ..Default::default()
        };
        // SAFETY: `nid` is initialized with accurate `cbSize` and valid `HWND`.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn update_tooltip(&mut self, tip: &str) {
        if !self.added || self.hwnd.is_invalid() {
            return;
        }
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_TIP | NIF_SHOWTIP,
            ..Default::default()
        };
        copy_wide_trunc(&mut nid.szTip, tip);
        // SAFETY: `nid` is initialized with accurate `cbSize` and valid `HWND`.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn get_icon_rect(&self) -> Option<RECT> {
        if self.hwnd.is_invalid() || !self.added {
            return None;
        }
        let nii = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        };
        // SAFETY: `nii` is initialized with accurate `cbSize` and valid `HWND`.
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
                if !self.version4
                    && let Some(cb) = self.callbacks.on_left_click.as_mut()
                {
                    cb();
                }
                true
            }
            WM_CONTEXTMENU => {
                if self.in_context_menu {
                    return true;
                }
                let mut pt = windows::Win32::Foundation::POINT {
                    x: get_x_lparam_from_wparam(wparam),
                    y: get_y_lparam_from_wparam(wparam),
                };
                if pt.x == 0 && pt.y == 0 {
                    // SAFETY: `pt` is valid writable memory.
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
                    let mut pt = windows::Win32::Foundation::POINT::default();
                    // SAFETY: `pt` is valid writable memory.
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

    pub fn taskbar_created_message(&self) -> u32 {
        self.taskbar_created_msg
    }
}
