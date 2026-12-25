#![allow(unsafe_code)]
//! Direct2D / DirectWrite on-screen display (OSD) pill window.
//! Mirror of `src/ui/osd_window.h` and `src/ui/osd_window.cpp`.

mod render;
#[cfg(test)]
mod tests;

use std::cell::Cell;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, PAINTSTRUCT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IsWindowVisible, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetWindowPos, ShowWindow, WM_DPICHANGED, WM_ERASEBKGND,
    WM_NCCREATE, WM_PAINT, WM_TIMER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use luma_core::ui::layout::{osd as layout, sanitize_dpi};
use luma_platform::d2d::{
    apply_transient_dwm_theme, create_d2d_factory, create_dwrite_factory,
    create_text_format_with_fallback, resize_render_target,
};
use luma_platform::msg::hiword;
use luma_platform::theme::apps_use_light_theme;
use luma_platform::timer::{kill_timer, set_timer};
use luma_platform::types::clamp_brightness;
use luma_platform::window::{WindowHandler, register_window_class, wndproc_trampoline};

const OSD_CLASS_NAME: &str = "LumaTray_OsdWindow";
const OSD_CLASS_NAME_W: PCWSTR = w!("LumaTray_OsdWindow");

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OsdMode {
    #[default]
    Brightness = 0,
    Volume = 1,
}

#[derive(Debug)]
struct OsdState {
    hwnd: HWND,
    dpi: u32,
    in_update_position: Cell<bool>,
    backdrop_supported: bool,
    mode: OsdMode,
    value: i32,
    muted: bool,

    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    text_format: Option<IDWriteTextFormat>,
    render_target: Option<ID2D1HwndRenderTarget>,
}

impl Default for OsdState {
    fn default() -> Self {
        Self {
            hwnd: HWND::default(),
            dpi: luma_core::ui::layout::BASE_DPI,
            in_update_position: Cell::new(false),
            backdrop_supported: false,
            mode: OsdMode::Brightness,
            value: 50,
            muted: false,
            d2d_factory: None,
            dwrite_factory: None,
            text_format: None,
            render_target: None,
        }
    }
}

/// Floating pill overlay displaying transient brightness or volume changes.
#[derive(Debug)]
pub struct OsdWindow {
    state: Box<OsdState>,
}

impl Default for OsdWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OsdWindow {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl OsdWindow {
    pub const HIDE_TIMER_ID: usize = layout::HIDE_TIMER_ID;
    pub const HIDE_DELAY_MS: u32 = layout::HIDE_DELAY_MS;
    pub const WIDTH_DIP: f32 = layout::WIDTH_DIP;
    pub const HEIGHT_DIP: f32 = layout::HEIGHT_DIP;

    pub fn new() -> Self {
        Self {
            state: Box::new(OsdState::default()),
        }
    }

    pub fn initialize(
        &mut self,
        h_inst: HINSTANCE,
        d2d_factory: Option<&ID2D1Factory>,
        dwrite_factory: Option<&IDWriteFactory>,
    ) -> bool {
        if let Some(factory) = d2d_factory {
            self.state.d2d_factory = Some(factory.clone());
        } else {
            match create_d2d_factory() {
                Ok(f) => self.state.d2d_factory = Some(f),
                Err(_) => return false,
            }
        }

        if let Some(factory) = dwrite_factory {
            self.state.dwrite_factory = Some(factory.clone());
        } else {
            match create_dwrite_factory() {
                Ok(f) => self.state.dwrite_factory = Some(f),
                Err(_) => return false,
            }
        }

        if let Some(dw) = self.state.dwrite_factory.clone()
            && let Some((tf, _)) = create_text_format_with_fallback(
                &dw,
                w!("Segoe UI Variable Text"),
                w!("Segoe UI"),
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                13.0,
            )
        {
            // SAFETY: Valid COM `IDWriteTextFormat` just created above.
            unsafe {
                let _ = tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            }
            self.state.text_format = Some(tf);
        }

        if register_window_class(h_inst, OSD_CLASS_NAME, wndproc_trampoline::<OsdState>, None)
            .is_err()
        {
            return false;
        }

        let state_ptr = (&mut *self.state) as *mut OsdState;
        // SAFETY: `state_ptr` points to the heap-allocated `Box<OsdState>` which stays pinned
        // for the lifetime of `OsdWindow`, and `shutdown()` destroys `hwnd` before drop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                OSD_CLASS_NAME_W,
                w!(""),
                WS_POPUP,
                0,
                0,
                layout::WIDTH_DIP as i32,
                layout::HEIGHT_DIP as i32,
                None,
                None,
                Some(h_inst),
                Some(state_ptr.cast()),
            )
        };
        match hwnd {
            Ok(h) if !h.is_invalid() => self.state.hwnd = h,
            _ => return false,
        }

        // SAFETY: `self.state.hwnd` was just verified valid.
        let dpi = unsafe { GetDpiForWindow(self.state.hwnd) };
        self.state.dpi = sanitize_dpi(dpi);

        self.state.apply_dwm_theme();
        self.state.update_position(true);
        true
    }

    pub fn shutdown(&mut self) {
        self.state.discard_device_resources();
        if !self.state.hwnd.is_invalid() {
            let hwnd = self.state.hwnd;
            kill_timer(hwnd, Self::HIDE_TIMER_ID);
            // SAFETY: Valid window handle owned by this `OsdWindow`.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            self.state.hwnd = HWND::default();
        }
        self.state.text_format = None;
        self.state.dwrite_factory = None;
        self.state.d2d_factory = None;
    }

    pub fn show_brightness(&mut self, brightness: i32) {
        self.state.show(OsdMode::Brightness, brightness, false);
    }

    pub fn show_volume(&mut self, volume: i32, muted: bool) {
        self.state.show(OsdMode::Volume, volume, muted);
    }

    pub fn hide(&mut self) {
        self.state.hide();
    }

    pub fn on_theme_changed(&mut self) {
        self.state.apply_dwm_theme();
        if !self.state.hwnd.is_invalid() {
            // SAFETY: Valid window handle owned by this `OsdWindow`.
            unsafe {
                if IsWindowVisible(self.state.hwnd).as_bool() {
                    let _ = InvalidateRect(Some(self.state.hwnd), None, false);
                }
            }
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.state.hwnd
    }

    pub fn dpi(&self) -> u32 {
        self.state.dpi
    }
}

impl OsdState {
    fn apply_dwm_theme(&mut self) {
        self.backdrop_supported = apply_transient_dwm_theme(self.hwnd, apps_use_light_theme());
    }

    fn show(&mut self, mode: OsdMode, value: i32, muted: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        self.mode = mode;
        self.value = clamp_brightness(value, 0, 100);
        self.muted = muted;
        self.update_position(true);
        // SAFETY: Valid window handle owned by this `OsdState`.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        let _ = set_timer(self.hwnd, layout::HIDE_TIMER_ID, layout::HIDE_DELAY_MS);
    }

    fn update_position(&mut self, query_window_dpi: bool) {
        if self.hwnd.is_invalid() || self.in_update_position.get() {
            return;
        }
        self.in_update_position.set(true);

        let origin = POINT { x: 0, y: 0 };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: Standard monitor lookup with initialized `MONITORINFO.cbSize`.
        unsafe {
            let h_mon = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
            let _ = GetMonitorInfoW(h_mon, &mut mi);
        }

        if query_window_dpi {
            // SAFETY: Valid window handle.
            let queried = unsafe { GetDpiForWindow(self.hwnd) };
            if queried != 0 {
                self.dpi = queried;
            }
        }
        self.dpi = sanitize_dpi(self.dpi);

        let (w_px, h_px) = layout::window_size_px(self.dpi);
        let (x, y) = layout::window_position_px(
            mi.rcWork.left,
            mi.rcWork.top,
            mi.rcWork.right,
            mi.rcWork.bottom,
            self.dpi,
        );

        // SAFETY: Valid window handle positioned without activating.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
        }
        if let Some(ref rt) = self.render_target {
            resize_render_target(rt, w_px, h_px, self.dpi);
        }

        self.in_update_position.set(false);
    }

    fn hide(&mut self) {
        if self.hwnd.is_invalid() {
            return;
        }
        kill_timer(self.hwnd, layout::HIDE_TIMER_ID);
        // SAFETY: Valid window handle.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn discard_device_resources(&mut self) {
        self.render_target = None;
    }
}

impl WindowHandler for OsdState {
    fn handle_message(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            self.hwnd = hwnd;
        }
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                // SAFETY: Paired `BeginPaint` / `EndPaint` for `hwnd` during `WM_PAINT`.
                unsafe {
                    BeginPaint(hwnd, &mut ps);
                    self.paint();
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_TIMER => {
                if wparam.0 == layout::HIDE_TIMER_ID {
                    self.hide();
                    return LRESULT(0);
                }
                // SAFETY: Forwarding unhandled timer message to default window proc.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_DPICHANGED => {
                let new_dpi = hiword(wparam.0) as u32;
                if new_dpi != 0 {
                    self.dpi = new_dpi;
                }
                if !self.in_update_position.get() {
                    self.update_position(false);
                }
                LRESULT(0)
            }
            _ => {
                // SAFETY: Forwarding unhandled window message to default window proc.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}
