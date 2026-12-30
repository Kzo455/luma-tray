#![allow(unsafe_code)]
//! Direct2D / DirectWrite flyout window for per-monitor brightness sliders.
//! Mirror of `src/ui/flyout_window.h` and `src/ui/flyout_window.cpp`.

mod render;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::fmt;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, IDWriteFactory,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromPoint, MonitorFromWindow, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetCursorPos, GetWindowRect,
    HWND_TOPMOST, IsWindowVisible, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CLOSE, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use luma_core::ui::WheelDeltaAccumulator;
use luma_core::ui::layout::flyout::{self as layout, FlyoutButton};
use luma_core::ui::layout::{BASE_DPI, RectF, RectI, dip_to_px, px_to_dip, sanitize_dpi};
use luma_platform::d2d::{
    apply_transient_dwm_theme, create_d2d_factory, create_dwrite_factory, create_text_format,
    create_text_format_with_fallback, resize_render_target,
};
use luma_platform::msg::{hiword, loword};
use luma_platform::theme::apps_use_light_theme;
use luma_platform::types::{AppConfig, MonitorInfo, clamp_brightness};
use luma_platform::window::{WindowHandler, register_window_class, wndproc_trampoline};

const FLYOUT_CLASS_NAME: &str = "LumaTray_FlyoutWindow";
const FLYOUT_CLASS_NAME_W: PCWSTR = w!("LumaTray_FlyoutWindow");

#[inline]
fn get_x_lparam(lp: LPARAM) -> i32 {
    (lp.0 as u16) as i16 as i32
}

#[inline]
fn get_y_lparam(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) as u16) as i16 as i32
}

#[inline]
fn get_wheel_delta_wparam(wp: WPARAM) -> i32 {
    hiword(wp.0) as i16 as i32
}

/// Callback invoked when a monitor's brightness slider changes.
pub type SetBrightnessCallback = Box<dyn FnMut(&str, i32)>;
/// Callback invoked when a monitor's lock toggle pill is clicked.
pub type ToggleLockCallback = Box<dyn FnMut(&str)>;

#[derive(Default)]
pub struct FlyoutCallbacks {
    pub on_set_monitor_brightness: Option<SetBrightnessCallback>,
    pub on_toggle_monitor_lock: Option<ToggleLockCallback>,
    pub on_sync_all: Option<Box<dyn FnMut()>>,
    pub on_toggle_sync_mode: Option<Box<dyn FnMut()>>,
    pub on_refresh_monitors: Option<Box<dyn FnMut()>>,
}

impl fmt::Debug for FlyoutCallbacks {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlyoutCallbacks")
            .field(
                "on_set_monitor_brightness",
                &self.on_set_monitor_brightness.is_some(),
            )
            .field(
                "on_toggle_monitor_lock",
                &self.on_toggle_monitor_lock.is_some(),
            )
            .field("on_sync_all", &self.on_sync_all.is_some())
            .field("on_toggle_sync_mode", &self.on_toggle_sync_mode.is_some())
            .field("on_refresh_monitors", &self.on_refresh_monitors.is_some())
            .finish()
    }
}

#[derive(Debug)]
struct FlyoutState {
    hwnd: HWND,
    dpi: u32,
    in_recalc_layout: Cell<bool>,
    backdrop_supported: bool,
    callbacks: FlyoutCallbacks,

    controllable_monitors: Vec<MonitorInfo>,
    config: AppConfig,

    slider_hit_rects: Vec<RectF>,
    lock_button_rects: Vec<RectF>,

    dragging_slider_idx: i32,
    dragging_monitor_id: String,
    last_layout_row_count: i32,
    last_layout_dpi: u32,
    hovered_slider_idx: i32,
    hovered_lock_idx: i32,
    hovered_button: FlyoutButton,
    last_wheel_slider_idx: i32,
    wheel_accumulator: WheelDeltaAccumulator,
    last_deactivated_ms: u64,

    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    title_format: Option<IDWriteTextFormat>,
    label_format: Option<IDWriteTextFormat>,
    small_format: Option<IDWriteTextFormat>,
    render_target: Option<ID2D1HwndRenderTarget>,
}

impl Default for FlyoutState {
    fn default() -> Self {
        Self {
            hwnd: HWND::default(),
            dpi: BASE_DPI,
            in_recalc_layout: Cell::new(false),
            backdrop_supported: false,
            callbacks: FlyoutCallbacks::default(),
            controllable_monitors: Vec::new(),
            config: AppConfig::default(),
            slider_hit_rects: Vec::new(),
            lock_button_rects: Vec::new(),
            dragging_slider_idx: -1,
            dragging_monitor_id: String::new(),
            last_layout_row_count: -2,
            last_layout_dpi: 0,
            hovered_slider_idx: -1,
            hovered_lock_idx: -1,
            hovered_button: FlyoutButton::None,
            last_wheel_slider_idx: -1,
            wheel_accumulator: WheelDeltaAccumulator::new(),
            last_deactivated_ms: 0,
            d2d_factory: None,
            dwrite_factory: None,
            title_format: None,
            label_format: None,
            small_format: None,
            render_target: None,
        }
    }
}

/// Popup brightness flyout window showing per-monitor sliders and sync controls.
#[derive(Debug)]
pub struct FlyoutWindow {
    state: Box<FlyoutState>,
}

impl Default for FlyoutWindow {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for FlyoutWindow {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl FlyoutWindow {
    pub const WIDTH_DIP: f32 = layout::WIDTH_DIP;
    pub const PADDING_DIP: f32 = layout::PADDING_DIP;
    pub const HEADER_HEIGHT_DIP: f32 = layout::HEADER_HEIGHT_DIP;
    pub const ROW_HEIGHT_DIP: f32 = layout::ROW_HEIGHT_DIP;
    pub const SLIDER_LEFT_DIP: f32 = layout::SLIDER_LEFT_DIP;
    pub const SLIDER_RIGHT_DIP: f32 = layout::SLIDER_RIGHT_DIP;

    pub fn new() -> Self {
        Self {
            state: Box::new(FlyoutState::default()),
        }
    }

    pub fn initialize(
        &mut self,
        h_inst: HINSTANCE,
        callbacks: FlyoutCallbacks,
        d2d_factory: Option<&ID2D1Factory>,
        dwrite_factory: Option<&IDWriteFactory>,
    ) -> bool {
        self.state.callbacks = callbacks;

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

        self.state.init_text_formats();

        if register_window_class(
            h_inst,
            FLYOUT_CLASS_NAME,
            wndproc_trampoline::<FlyoutState>,
            None,
        )
        .is_err()
        {
            return false;
        }

        let state_ptr = (&mut *self.state) as *mut FlyoutState;
        // SAFETY: `state_ptr` points to the heap-allocated `Box<FlyoutState>` which stays pinned
        // for the lifetime of `FlyoutWindow`, and `shutdown()` destroys `hwnd` before drop.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                FLYOUT_CLASS_NAME_W,
                w!("LumaTray"),
                WS_POPUP,
                0,
                0,
                360,
                160,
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
        true
    }

    pub fn shutdown(&mut self) {
        self.state.discard_device_resources();
        if !self.state.hwnd.is_invalid() {
            let hwnd = self.state.hwnd;
            // SAFETY: Valid window handle owned by this `FlyoutWindow`.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            self.state.hwnd = HWND::default();
        }
        self.state.dragging_slider_idx = -1;
        self.state.dragging_monitor_id.clear();
        self.state.hovered_slider_idx = -1;
        self.state.hovered_button = FlyoutButton::None;
        self.state.callbacks = FlyoutCallbacks::default();
        self.state.small_format = None;
        self.state.label_format = None;
        self.state.title_format = None;
        self.state.dwrite_factory = None;
        self.state.d2d_factory = None;
    }

    pub fn update_data(&mut self, monitors: &[MonitorInfo], config: &AppConfig) {
        self.state.update_data(monitors, config);
    }

    pub fn show_near_anchor(&mut self, anchor_rect: Option<&RECT>) {
        self.state.show_near_anchor(anchor_rect);
    }

    pub fn hide(&mut self) {
        self.state.hide();
    }

    pub fn is_visible(&self) -> bool {
        self.state.is_visible()
    }

    pub fn was_recently_dismissed(&self, now_ms: u64, threshold_ms: u64) -> bool {
        let last = self.state.last_deactivated_ms;
        last > 0 && now_ms >= last && (now_ms - last) <= threshold_ms
    }

    pub fn on_theme_changed(&mut self) {
        self.state.apply_dwm_theme();
        if !self.state.hwnd.is_invalid() {
            // SAFETY: Valid window handle owned by this `FlyoutWindow`.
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

    pub fn dragging_slider_index_for_test(&self) -> i32 {
        self.state.dragging_slider_idx
    }

    pub fn dragging_monitor_id_for_test(&self) -> &str {
        &self.state.dragging_monitor_id
    }
}

impl FlyoutState {
    fn init_text_formats(&mut self) {
        let Some(dw) = self.dwrite_factory.clone() else {
            return;
        };
        let Some((title_fmt, font_name)) = create_text_format_with_fallback(
            &dw,
            w!("Segoe UI Variable Text"),
            w!("Segoe UI"),
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            15.0,
        ) else {
            return;
        };
        // SAFETY: Valid COM `IDWriteTextFormat`.
        unsafe {
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        self.title_format = Some(title_fmt);

        if let Ok(label_fmt) = create_text_format(&dw, font_name, DWRITE_FONT_WEIGHT_MEDIUM, 13.0) {
            // SAFETY: Valid COM `IDWriteTextFormat` and `IDWriteFactory`.
            unsafe {
                let _ = label_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                if let Ok(ellipsis) = dw.CreateEllipsisTrimmingSign(&label_fmt) {
                    let trim = DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        delimiter: 0,
                        delimiterCount: 0,
                    };
                    let _ = label_fmt.SetTrimming(&trim, &ellipsis);
                }
            }
            self.label_format = Some(label_fmt);
        }

        if let Ok(small_fmt) = create_text_format(&dw, font_name, DWRITE_FONT_WEIGHT_NORMAL, 11.5) {
            // SAFETY: Valid COM `IDWriteTextFormat`.
            unsafe {
                let _ = small_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = small_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            }
            self.small_format = Some(small_fmt);
        }
    }

    fn apply_dwm_theme(&mut self) {
        self.backdrop_supported = apply_transient_dwm_theme(self.hwnd, apps_use_light_theme());
    }

    fn update_data(&mut self, monitors: &[MonitorInfo], config: &AppConfig) {
        self.config = config.clone();
        self.controllable_monitors.clear();
        for m in monitors {
            if m.supports_brightness {
                self.controllable_monitors.push(m.clone());
            }
        }
        if self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty() {
            let matched = (!self.dragging_monitor_id.is_empty())
                .then(|| {
                    self.controllable_monitors
                        .iter()
                        .position(|m| m.id == self.dragging_monitor_id)
                })
                .flatten();
            if let Some(idx) = matched {
                self.dragging_slider_idx = idx as i32;
            } else {
                self.clear_drag_state(true);
            }
        }
        if self.hovered_slider_idx >= self.controllable_monitors.len() as i32 {
            self.hovered_slider_idx = -1;
        }
        if self.hovered_lock_idx >= self.controllable_monitors.len() as i32 {
            self.hovered_lock_idx = -1;
        }
        self.recalc_layout(None, true, false);
        if self.is_visible() {
            // SAFETY: Valid visible window handle.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn clear_drag_state(&mut self, release_capture: bool) {
        self.dragging_slider_idx = -1;
        self.dragging_monitor_id.clear();
        if release_capture && !self.hwnd.is_invalid() {
            // SAFETY: Checking/releasing capture on our own valid HWND.
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
    }

    fn show_near_anchor(&mut self, anchor_rect: Option<&RECT>) {
        if self.hwnd.is_invalid() {
            return;
        }
        self.recalc_layout(anchor_rect, true, true);
        // SAFETY: Valid window handle owned by this `FlyoutState`.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn hide(&mut self) {
        if self.hwnd.is_invalid() {
            return;
        }
        if self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty() {
            self.clear_drag_state(true);
        }
        self.last_wheel_slider_idx = -1;
        self.wheel_accumulator.reset();
        // SAFETY: Valid window handle.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn is_visible(&self) -> bool {
        // SAFETY: Valid handle check guards `IsWindowVisible`.
        !self.hwnd.is_invalid() && unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    fn recalc_layout(
        &mut self,
        anchor_rect: Option<&RECT>,
        query_window_dpi: bool,
        force_placement: bool,
    ) {
        if self.hwnd.is_invalid() || self.in_recalc_layout.get() {
            return;
        }
        self.in_recalc_layout.set(true);

        let monitor_count = self.controllable_monitors.len();
        self.slider_hit_rects = layout::slider_hit_rects(monitor_count);
        self.lock_button_rects = layout::lock_button_rects(monitor_count);

        if query_window_dpi {
            // SAFETY: Valid window handle.
            let queried = unsafe { GetDpiForWindow(self.hwnd) };
            if queried != 0 {
                self.dpi = queried;
            }
        }
        self.dpi = sanitize_dpi(self.dpi);

        let current_row_count = if monitor_count == 0 {
            -1
        } else {
            monitor_count as i32
        };
        let layout_changed = force_placement
            || anchor_rect.is_some()
            || current_row_count != self.last_layout_row_count
            || self.dpi != self.last_layout_dpi;
        if !layout_changed {
            self.in_recalc_layout.set(false);
            return;
        }

        let initial_dpi = self.dpi;
        let (mut w_px, mut h_px) = self.apply_placement(monitor_count, anchor_rect, initial_dpi);

        if query_window_dpi {
            // SAFETY: Valid window handle.
            let post_dpi = unsafe { GetDpiForWindow(self.hwnd) };
            if post_dpi != 0 {
                self.dpi = post_dpi;
            }
            if self.dpi != initial_dpi {
                let dims = self.apply_placement(monitor_count, anchor_rect, self.dpi);
                w_px = dims.0;
                h_px = dims.1;
            }
        }

        self.last_layout_row_count = current_row_count;
        self.last_layout_dpi = self.dpi;

        if let Some(ref rt) = self.render_target {
            resize_render_target(rt, w_px, h_px, self.dpi);
        }

        self.in_recalc_layout.set(false);
    }

    fn apply_placement(
        &self,
        monitor_count: usize,
        anchor_rect: Option<&RECT>,
        target_dpi: u32,
    ) -> (i32, i32) {
        let hwnd = self.hwnd;
        let (w_px, h_px) = layout::window_size_px(monitor_count, target_dpi);
        let gap = dip_to_px(layout::GAP_DIP, target_dpi);

        let mut cur_rect = RECT::default();
        // SAFETY: Valid window handle and writable `RECT`.
        unsafe {
            let _ = GetWindowRect(hwnd, &mut cur_rect);
        }

        let (x, y) = if anchor_rect.is_some() || !self.is_visible() {
            let pt = if let Some(ar) = anchor_rect {
                POINT {
                    x: (ar.left + ar.right) / 2,
                    y: (ar.top + ar.bottom) / 2,
                }
            } else {
                let mut cp = POINT::default();
                // SAFETY: Writable local `POINT`.
                unsafe {
                    let _ = GetCursorPos(&mut cp);
                }
                cp
            };

            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: Monitor lookup with initialized `MONITORINFO.cbSize`.
            unsafe {
                let h_mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                let _ = GetMonitorInfoW(h_mon, &mut mi);
            }

            let (raw_x, raw_y) = if let Some(ar) = anchor_rect {
                let rx = ar.right - w_px;
                let mut ry = ar.top - h_px - gap;
                if ry < mi.rcWork.top {
                    ry = ar.bottom + gap;
                }
                (rx, ry)
            } else {
                (mi.rcWork.right - w_px - gap, mi.rcWork.bottom - h_px - gap)
            };

            layout::clamp_window_origin(
                raw_x,
                raw_y,
                w_px,
                h_px,
                RectI::new(
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right,
                    mi.rcWork.bottom,
                ),
                gap,
            )
        } else {
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: Monitor lookup with initialized `MONITORINFO.cbSize`.
            unsafe {
                let h_mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let _ = GetMonitorInfoW(h_mon, &mut mi);
            }

            layout::clamp_window_origin(
                cur_rect.left,
                cur_rect.bottom - h_px,
                w_px,
                h_px,
                RectI::new(
                    mi.rcWork.left,
                    mi.rcWork.top,
                    mi.rcWork.right,
                    mi.rcWork.bottom,
                ),
                gap,
            )
        };

        // SAFETY: Valid window handle positioned without activating.
        unsafe {
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
        }
        (w_px, h_px)
    }

    fn discard_device_resources(&mut self) {
        self.render_target = None;
    }

    fn invoke_set_monitor_brightness(&mut self, id: &str, value: i32) {
        if let Some(mut cb) = self.callbacks.on_set_monitor_brightness.take() {
            cb(id, value);
            if self.callbacks.on_set_monitor_brightness.is_none() {
                self.callbacks.on_set_monitor_brightness = Some(cb);
            }
        }
    }

    fn invoke_toggle_monitor_lock(&mut self, id: &str) {
        if let Some(mut cb) = self.callbacks.on_toggle_monitor_lock.take() {
            cb(id);
            if self.callbacks.on_toggle_monitor_lock.is_none() {
                self.callbacks.on_toggle_monitor_lock = Some(cb);
            }
        }
    }

    fn invoke_toggle_sync_mode(&mut self) {
        if let Some(mut cb) = self.callbacks.on_toggle_sync_mode.take() {
            cb();
            if self.callbacks.on_toggle_sync_mode.is_none() {
                self.callbacks.on_toggle_sync_mode = Some(cb);
            }
        }
    }

    fn invoke_sync_all(&mut self) {
        if let Some(mut cb) = self.callbacks.on_sync_all.take() {
            cb();
            if self.callbacks.on_sync_all.is_none() {
                self.callbacks.on_sync_all = Some(cb);
            }
        }
    }

    fn invoke_refresh_monitors(&mut self) {
        if let Some(mut cb) = self.callbacks.on_refresh_monitors.take() {
            cb();
            if self.callbacks.on_refresh_monitors.is_none() {
                self.callbacks.on_refresh_monitors = Some(cb);
            }
        }
    }
}

impl WindowHandler for FlyoutState {
    fn handle_message(&mut self, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            self.hwnd = hwnd;
        }
        let dpi = sanitize_dpi(self.dpi);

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
            WM_ACTIVATE => {
                if loword(wparam.0) == WA_INACTIVE as u16 {
                    // SAFETY: `GetTickCount64` has no preconditions.
                    self.last_deactivated_ms = unsafe { GetTickCount64() };
                    self.hide();
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 == VK_ESCAPE.0 as usize {
                    self.hide();
                    return LRESULT(0);
                }
                // SAFETY: Forwarding unhandled key message to default window proc.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_LBUTTONDOWN => {
                let dip_x = px_to_dip(get_x_lparam(lparam) as f32, dpi);
                let dip_y = px_to_dip(get_y_lparam(lparam) as f32, dpi);

                match layout::hit_test_button(dip_x, dip_y, self.controllable_monitors.is_empty()) {
                    FlyoutButton::Mode => {
                        self.invoke_toggle_sync_mode();
                        return LRESULT(0);
                    }
                    FlyoutButton::SyncAll => {
                        self.invoke_sync_all();
                        return LRESULT(0);
                    }
                    FlyoutButton::Refresh => {
                        self.invoke_refresh_monitors();
                        return LRESULT(0);
                    }
                    FlyoutButton::None => {}
                }

                if let Some(idx) =
                    layout::hit_test_lock_button(&self.lock_button_rects, dip_x, dip_y)
                    && idx < self.controllable_monitors.len()
                {
                    let mon_id = self.controllable_monitors[idx].id.clone();
                    self.invoke_toggle_monitor_lock(&mon_id);
                    // SAFETY: Valid window handle.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }

                if let Some(idx) = layout::hit_test_slider(&self.slider_hit_rects, dip_x, dip_y)
                    && idx < self.controllable_monitors.len()
                {
                    let mon_id = self.controllable_monitors[idx].id.clone();
                    if self.config.is_monitor_locked(&mon_id) {
                        return LRESULT(0);
                    }
                    self.dragging_slider_idx = idx as i32;
                    self.dragging_monitor_id = mon_id.clone();
                    // SAFETY: Valid window handle owned by this `FlyoutState`.
                    unsafe {
                        SetCapture(hwnd);
                    }
                    let val = layout::brightness_from_slider_x(dip_x);
                    self.invoke_set_monitor_brightness(&mon_id, val);
                    // SAFETY: Valid window handle.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let dip_x = px_to_dip(get_x_lparam(lparam) as f32, dpi);
                let dip_y = px_to_dip(get_y_lparam(lparam) as f32, dpi);

                if self.dragging_slider_idx >= 0
                    && (self.dragging_slider_idx as usize) < self.controllable_monitors.len()
                {
                    let mon_id = self.controllable_monitors[self.dragging_slider_idx as usize]
                        .id
                        .clone();
                    let val = layout::brightness_from_slider_x(dip_x);
                    self.invoke_set_monitor_brightness(&mon_id, val);
                    // SAFETY: Valid window handle.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }

                let new_hover_btn =
                    layout::hit_test_button(dip_x, dip_y, self.controllable_monitors.is_empty());
                let new_hover_lock =
                    layout::hit_test_lock_button(&self.lock_button_rects, dip_x, dip_y)
                        .map(|i| i as i32)
                        .unwrap_or(-1);
                let new_hover_slider =
                    layout::hit_test_slider(&self.slider_hit_rects, dip_x, dip_y)
                        .map(|i| i as i32)
                        .unwrap_or(-1);
                if new_hover_btn != self.hovered_button
                    || new_hover_lock != self.hovered_lock_idx
                    || new_hover_slider != self.hovered_slider_idx
                {
                    self.hovered_button = new_hover_btn;
                    self.hovered_lock_idx = new_hover_lock;
                    self.hovered_slider_idx = new_hover_slider;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: Valid `hwnd` and initialized `TRACKMOUSEEVENT`.
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                self.hovered_button = FlyoutButton::None;
                self.hovered_lock_idx = -1;
                self.hovered_slider_idx = -1;
                // SAFETY: Valid window handle.
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty() {
                    self.clear_drag_state(true);
                    // SAFETY: Valid window handle.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                let new_capture = HWND(lparam.0 as *mut core::ffi::c_void);
                if new_capture != hwnd
                    && (self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty())
                {
                    self.clear_drag_state(false);
                    // SAFETY: Valid window handle.
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                };
                // SAFETY: Valid window handle and writable `POINT`.
                unsafe {
                    let _ = ScreenToClient(hwnd, &mut pt);
                }
                let dip_x = px_to_dip(pt.x as f32, dpi);
                let dip_y = px_to_dip(pt.y as f32, dpi);
                let idx =
                    layout::hit_test_slider(&self.slider_hit_rects, dip_x, dip_y).or_else(|| {
                        layout::hit_test_slider_row_fallback(
                            dip_y,
                            self.controllable_monitors.len(),
                        )
                    });
                if let Some(idx) = idx {
                    if idx as i32 != self.last_wheel_slider_idx {
                        self.wheel_accumulator.reset();
                        self.last_wheel_slider_idx = idx as i32;
                    }
                    let wheel_delta = get_wheel_delta_wparam(wparam);
                    let step_per_notch = self.config.mouse_brightness_step.clamp(1, 50);
                    let delta = self
                        .wheel_accumulator
                        .accumulate(wheel_delta, step_per_notch);
                    if delta != 0 {
                        let mon = &self.controllable_monitors[idx];
                        if !self.config.is_monitor_locked(&mon.id) {
                            let mon_id = mon.id.clone();
                            let next = clamp_brightness(mon.brightness + delta, 0, 100);
                            self.invoke_set_monitor_brightness(&mon_id, next);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let new_dpi = hiword(wparam.0) as u32;
                if new_dpi != 0 {
                    self.dpi = new_dpi;
                }
                if !self.in_recalc_layout.get() {
                    self.recalc_layout(None, false, false);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                self.hide();
                LRESULT(0)
            }
            WM_NCDESTROY => {
                // SAFETY: Clearing our own `GWLP_USERDATA` slot on destruction.
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                self.hwnd = HWND::default();
                LRESULT(0)
            }
            _ => {
                // SAFETY: Forwarding unhandled window message to default window proc.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }
}
