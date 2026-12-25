#![allow(unsafe_code)]
//! Direct2D / DirectWrite flyout window for per-monitor brightness sliders.
//! Mirror of `src/ui/flyout_window.h` and `src/ui/flyout_window.cpp`.

use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{
    COLORREF, D2DERR_RECREATE_TARGET, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, MonitorFromPoint, MonitorFromWindow, ScreenToClient,
    GetMonitorInfoW, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos,
    GetWindowLongPtrW, GetWindowRect, IsWindowVisible, LoadCursorW, RegisterClassExW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOW,
    WA_INACTIVE, WHEEL_DELTA, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use luma_platform::types::{backend_type_name, clamp_brightness, AppConfig, MonitorInfo, SyncMode};
use luma_platform::theme::{apps_use_light_theme, get_windows_accent_color};

const FLYOUT_CLASS_NAME: PCWSTR = w!("LumaTray_FlyoutWindow");

#[derive(Default)]
pub struct FlyoutCallbacks {
    pub on_set_monitor_brightness: Option<Box<dyn FnMut(&str, i32)>>,
    pub on_sync_all: Option<Box<dyn FnMut()>>,
    pub on_toggle_sync_mode: Option<Box<dyn FnMut()>>,
    pub on_refresh_monitors: Option<Box<dyn FnMut()>>,
}

struct FlyoutState {
    hwnd: HWND,
    dpi: u32,
    in_recalc_layout: bool,
    backdrop_supported: bool,
    callbacks: FlyoutCallbacks,

    controllable_monitors: Vec<MonitorInfo>,
    config: AppConfig,

    mode_btn_rect: D2D_RECT_F,
    sync_all_btn_rect: D2D_RECT_F,
    empty_refresh_btn_rect: D2D_RECT_F,
    slider_hit_rects: Vec<D2D_RECT_F>,

    dragging_slider_idx: i32,
    dragging_monitor_id: String,
    last_layout_row_count: i32,
    last_layout_dpi: u32,
    hovered_slider_idx: i32,
    hovered_button: i32, // 0=none, 1=mode, 2=syncAll, 3=refresh
    last_wheel_slider_idx: i32,
    wheel_remainder: i32,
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
            dpi: 96,
            in_recalc_layout: false,
            backdrop_supported: false,
            callbacks: FlyoutCallbacks::default(),
            controllable_monitors: Vec::new(),
            config: AppConfig::default(),
            mode_btn_rect: D2D_RECT_F::default(),
            sync_all_btn_rect: D2D_RECT_F::default(),
            empty_refresh_btn_rect: D2D_RECT_F::default(),
            slider_hit_rects: Vec::new(),
            dragging_slider_idx: -1,
            dragging_monitor_id: String::new(),
            last_layout_row_count: -2,
            last_layout_dpi: 0,
            hovered_slider_idx: -1,
            hovered_button: 0,
            last_wheel_slider_idx: -1,
            wheel_remainder: 0,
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

#[inline]
fn color_from_ref(c: COLORREF, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (c.0 & 0xFF) as f32 / 255.0,
        g: ((c.0 >> 8) & 0xFF) as f32 / 255.0,
        b: ((c.0 >> 16) & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

#[inline]
fn color_rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

#[inline]
fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

#[inline]
fn rounded_rect(rect: D2D_RECT_F, radius_x: f32, radius_y: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius_x,
        radiusY: radius_y,
    }
}

#[inline]
fn pt_in_rect_f(r: &D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

#[inline]
fn get_x_lparam(lp: LPARAM) -> i32 {
    (lp.0 as u16) as i16 as i32
}

#[inline]
fn get_y_lparam(lp: LPARAM) -> i32 {
    ((lp.0 >> 16) as u16) as i16 as i32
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
fn get_wheel_delta_wparam(wp: WPARAM) -> i32 {
    hiword(wp.0) as i16 as i32
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

struct ReentrancyGuard {
    flag: *mut bool,
}

impl ReentrancyGuard {
    fn new(flag: &mut bool) -> Self {
        *flag = true;
        Self { flag }
    }
}

impl Drop for ReentrancyGuard {
    fn drop(&mut self) {
        unsafe {
            *self.flag = false;
        }
    }
}

impl FlyoutWindow {
    pub const WIDTH_DIP: f32 = 360.0;
    pub const PADDING_DIP: f32 = 16.0;
    pub const HEADER_HEIGHT_DIP: f32 = 52.0;
    pub const ROW_HEIGHT_DIP: f32 = 72.0;
    pub const SLIDER_LEFT_DIP: f32 = 26.0;
    pub const SLIDER_RIGHT_DIP: f32 = Self::WIDTH_DIP - 26.0;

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
            let res: windows::core::Result<ID2D1Factory> =
                unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) };
            match res {
                Ok(f) => self.state.d2d_factory = Some(f),
                Err(_) => return false,
            }
        }

        if let Some(factory) = dwrite_factory {
            self.state.dwrite_factory = Some(factory.clone());
        } else {
            let res: windows::core::Result<IDWriteFactory> =
                unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) };
            match res {
                Ok(f) => self.state.dwrite_factory = Some(f),
                Err(_) => return false,
            }
        }

        if let Some(dw) = self.state.dwrite_factory.clone() {
            let mut font_name = w!("Segoe UI Variable Text");
            let mut title_fmt = unsafe {
                dw.CreateTextFormat(
                    font_name,
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    15.0,
                    w!(""),
                )
                .ok()
            };
            if title_fmt.is_none() {
                font_name = w!("Segoe UI");
                title_fmt = unsafe {
                    dw.CreateTextFormat(
                        font_name,
                        None,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        15.0,
                        w!(""),
                    )
                    .ok()
                };
            }
            if let Some(ref tf) = title_fmt {
                unsafe {
                    let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                }
            }
            self.state.title_format = title_fmt;

            let label_fmt = unsafe {
                dw.CreateTextFormat(
                    font_name,
                    None,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.0,
                    w!(""),
                )
                .ok()
            };
            if let Some(ref lf) = label_fmt {
                unsafe {
                    let _ = lf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    let _ = lf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    if let Ok(ellipsis) = dw.CreateEllipsisTrimmingSign(lf) {
                        let trim = DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        };
                        let _ = lf.SetTrimming(&trim, &ellipsis);
                    }
                }
            }
            self.state.label_format = label_fmt;

            let small_fmt = unsafe {
                dw.CreateTextFormat(
                    font_name,
                    None,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    11.5,
                    w!(""),
                )
                .ok()
            };
            if let Some(ref sf) = small_fmt {
                unsafe {
                    let _ = sf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = sf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                }
            }
            self.state.small_format = small_fmt;
        }

        let state_ptr = (&mut *self.state) as *mut FlyoutState;
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(Self::wnd_proc),
                hInstance: h_inst,
                lpszClassName: FLYOUT_CLASS_NAME,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                FLYOUT_CLASS_NAME,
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
            );
            match hwnd {
                Ok(h) if !h.is_invalid() => {
                    self.state.hwnd = h;
                }
                _ => return false,
            }

            let dpi = GetDpiForWindow(self.state.hwnd);
            self.state.dpi = if dpi == 0 { 96 } else { dpi };
        }

        self.state.apply_dwm_theme();
        true
    }

    pub fn shutdown(&mut self) {
        self.state.discard_device_resources();
        if !self.state.hwnd.is_invalid() {
            let hwnd = self.state.hwnd;
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            self.state.hwnd = HWND::default();
        }
        self.state.dragging_slider_idx = -1;
        self.state.dragging_monitor_id.clear();
        self.state.hovered_slider_idx = -1;
        self.state.hovered_button = 0;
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
        if !self.state.hwnd.is_invalid() && unsafe { IsWindowVisible(self.state.hwnd).as_bool() } {
            unsafe {
                let _ = InvalidateRect(Some(self.state.hwnd), None, false);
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

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let self_ptr: *mut FlyoutState = if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *mut FlyoutState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            if !ptr.is_null() {
                (*ptr).hwnd = hwnd;
            }
            ptr
        } else {
            GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FlyoutState
        };

        if !self_ptr.is_null() {
            return (*self_ptr).handle_message(msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

impl FlyoutState {
    fn apply_dwm_theme(&mut self) {
        if self.hwnd.is_invalid() {
            return;
        }
        unsafe {
            let is_dark: i32 = if apps_use_light_theme() { 0 } else { 1 };
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&is_dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );

            let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );

            let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
            self.backdrop_supported = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            )
            .is_ok();

            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(self.hwnd, &margins);
        }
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
            let mut matched_idx: i32 = -1;
            if !self.dragging_monitor_id.is_empty() {
                for (i, m) in self.controllable_monitors.iter().enumerate() {
                    if m.id == self.dragging_monitor_id {
                        matched_idx = i as i32;
                        break;
                    }
                }
            }
            if matched_idx >= 0 {
                self.dragging_slider_idx = matched_idx;
            } else {
                self.dragging_slider_idx = -1;
                self.dragging_monitor_id.clear();
                if !self.hwnd.is_invalid() && unsafe { GetCapture() == self.hwnd } {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
            }
        }
        if self.hovered_slider_idx >= self.controllable_monitors.len() as i32 {
            self.hovered_slider_idx = -1;
        }
        self.recalc_layout(None, true, false);
        if !self.hwnd.is_invalid() && unsafe { IsWindowVisible(self.hwnd).as_bool() } {
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    fn show_near_anchor(&mut self, anchor_rect: Option<&RECT>) {
        if self.hwnd.is_invalid() {
            return;
        }
        self.recalc_layout(anchor_rect, true, true);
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
            self.dragging_slider_idx = -1;
            self.dragging_monitor_id.clear();
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        self.last_wheel_slider_idx = -1;
        self.wheel_remainder = 0;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    fn is_visible(&self) -> bool {
        !self.hwnd.is_invalid() && unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    fn recalc_layout(
        &mut self,
        anchor_rect: Option<&RECT>,
        query_window_dpi: bool,
        force_placement: bool,
    ) {
        if self.hwnd.is_invalid() {
            return;
        }

        let _guard = ReentrancyGuard::new(&mut self.in_recalc_layout);

        let total_height_dip = if self.controllable_monitors.is_empty() {
            FlyoutWindow::HEADER_HEIGHT_DIP + 104.0
        } else {
            FlyoutWindow::HEADER_HEIGHT_DIP
                + self.controllable_monitors.len() as f32 * FlyoutWindow::ROW_HEIGHT_DIP
                + 12.0
        };

        self.mode_btn_rect = rect_f(
            FlyoutWindow::WIDTH_DIP - 156.0,
            13.0,
            FlyoutWindow::WIDTH_DIP - 88.0,
            39.0,
        );
        self.sync_all_btn_rect = rect_f(
            FlyoutWindow::WIDTH_DIP - 80.0,
            13.0,
            FlyoutWindow::WIDTH_DIP - 16.0,
            39.0,
        );
        self.empty_refresh_btn_rect = rect_f(
            20.0,
            FlyoutWindow::HEADER_HEIGHT_DIP + 50.0,
            118.0,
            FlyoutWindow::HEADER_HEIGHT_DIP + 80.0,
        );

        self.slider_hit_rects.clear();
        self.slider_hit_rects
            .reserve(self.controllable_monitors.len());
        for i in 0..self.controllable_monitors.len() {
            let row_top =
                FlyoutWindow::HEADER_HEIGHT_DIP + i as f32 * FlyoutWindow::ROW_HEIGHT_DIP;
            self.slider_hit_rects.push(rect_f(
                FlyoutWindow::SLIDER_LEFT_DIP - 8.0,
                row_top + 34.0,
                FlyoutWindow::SLIDER_RIGHT_DIP + 8.0,
                row_top + 62.0,
            ));
        }

        if query_window_dpi {
            let queried = unsafe { GetDpiForWindow(self.hwnd) };
            if queried != 0 {
                self.dpi = queried;
            }
        }
        if self.dpi == 0 {
            self.dpi = 96;
        }

        let current_row_count = if self.controllable_monitors.is_empty() {
            -1
        } else {
            self.controllable_monitors.len() as i32
        };
        let layout_changed = force_placement
            || anchor_rect.is_some()
            || current_row_count != self.last_layout_row_count
            || self.dpi != self.last_layout_dpi;
        if !layout_changed {
            return;
        }

        let hwnd = self.hwnd;
        let apply_placement = |target_dpi: u32| -> (i32, i32) {
            let scale = target_dpi as f32 / 96.0;
            let w_px = (FlyoutWindow::WIDTH_DIP * scale).round() as i32;
            let h_px = (total_height_dip * scale).round() as i32;

            unsafe {
                let mut cur_rect = RECT::default();
                let _ = GetWindowRect(hwnd, &mut cur_rect);

                if anchor_rect.is_some() || !IsWindowVisible(hwnd).as_bool() {
                    let pt = if let Some(ar) = anchor_rect {
                        POINT {
                            x: (ar.left + ar.right) / 2,
                            y: (ar.top + ar.bottom) / 2,
                        }
                    } else {
                        let mut cp = POINT::default();
                        let _ = GetCursorPos(&mut cp);
                        cp
                    };

                    let h_mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let _ = GetMonitorInfoW(h_mon, &mut mi);

                    let gap = (12.0 * scale).round() as i32;
                    let (mut x, mut y) = if let Some(ar) = anchor_rect {
                        let rx = ar.right - w_px;
                        let mut ry = ar.top - h_px - gap;
                        if ry < mi.rcWork.top {
                            ry = ar.bottom + gap;
                        }
                        (rx, ry)
                    } else {
                        (mi.rcWork.right - w_px - gap, mi.rcWork.bottom - h_px - gap)
                    };

                    let min_x = mi.rcWork.left + gap;
                    let max_x = min_x.max(mi.rcWork.right - w_px - gap);
                    let min_y = mi.rcWork.top + gap;
                    let max_y = min_y.max(mi.rcWork.bottom - h_px - gap);
                    x = x.clamp(min_x, max_x);
                    y = y.clamp(min_y, max_y);

                    let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
                } else {
                    let h_mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    let _ = GetMonitorInfoW(h_mon, &mut mi);

                    let gap = (12.0 * scale).round() as i32;
                    let min_x = mi.rcWork.left + gap;
                    let max_x = min_x.max(mi.rcWork.right - w_px - gap);
                    let min_y = mi.rcWork.top + gap;
                    let max_y = min_y.max(mi.rcWork.bottom - h_px - gap);
                    let new_x = cur_rect.left.clamp(min_x, max_x);
                    let new_y = (cur_rect.bottom - h_px).clamp(min_y, max_y);
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        new_x,
                        new_y,
                        w_px,
                        h_px,
                        SWP_NOACTIVATE,
                    );
                }
            }
            (w_px, h_px)
        };

        let initial_dpi = self.dpi;
        let (mut w_px, mut h_px) = apply_placement(initial_dpi);

        if query_window_dpi {
            let post_dpi = unsafe { GetDpiForWindow(self.hwnd) };
            if post_dpi != 0 {
                self.dpi = post_dpi;
            }
            if self.dpi != initial_dpi {
                let dims = apply_placement(self.dpi);
                w_px = dims.0;
                h_px = dims.1;
            }
        }

        self.last_layout_row_count = current_row_count;
        self.last_layout_dpi = self.dpi;

        if let Some(ref rt) = self.render_target {
            unsafe {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: w_px.max(1) as u32,
                    height: h_px.max(1) as u32,
                });
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
            }
        }
    }

    fn ensure_device_resources(&mut self) {
        if self.render_target.is_some() || self.hwnd.is_invalid() {
            return;
        }
        let Some(ref factory) = self.d2d_factory else {
            return;
        };
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            let size = D2D_SIZE_U {
                width: (rc.right - rc.left).max(1) as u32,
                height: (rc.bottom - rc.top).max(1) as u32,
            };
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: Default::default(), // DXGI_FORMAT_UNKNOWN
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.dpi as f32,
                dpiY: self.dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: size,
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            if let Ok(rt) = factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) {
                self.render_target = Some(rt);
            }
        }
    }

    fn discard_device_resources(&mut self) {
        self.render_target = None;
    }

    fn paint(&mut self) {
        self.ensure_device_resources();
        let Some(rt) = self.render_target.clone() else {
            return;
        };

        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let scale = self.dpi.max(1) as f32 / 96.0;
        let width_dip = (rc.right - rc.left) as f32 / scale;
        let height_dip = (rc.bottom - rc.top) as f32 / scale;

        let light = apps_use_light_theme();
        let bg_tint = if self.backdrop_supported {
            color_rgba(0.0, 0.0, 0.0, 0.0)
        } else if light {
            color_rgba(0.95 * 0.95, 0.95 * 0.95, 0.96 * 0.95, 0.95)
        } else {
            color_rgba(0.13 * 0.95, 0.13 * 0.95, 0.14 * 0.95, 0.95)
        };
        let card_bg = if light {
            color_rgba(1.0, 1.0, 1.0, 0.55)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.06)
        };
        let btn_bg = if light {
            color_rgba(0.0, 0.0, 0.0, 0.06)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.09)
        };
        let btn_hover_bg = if light {
            color_rgba(0.0, 0.0, 0.0, 0.12)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.15)
        };
        let border_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.09)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.11)
        };
        let fg_col = if light {
            color_rgba(0.10, 0.10, 0.10, 1.0)
        } else {
            color_rgba(0.96, 0.96, 0.96, 1.0)
        };
        let sub_fg_col = if light {
            color_rgba(0.35, 0.35, 0.38, 1.0)
        } else {
            color_rgba(0.72, 0.72, 0.76, 1.0)
        };
        let track_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.16)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.20)
        };
        let accent_col = color_from_ref(get_windows_accent_color(), 1.0);

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&bg_tint));

            let brush: Option<ID2D1SolidColorBrush> = rt.CreateSolidColorBrush(&fg_col, None).ok();
            let Some(brush) = brush else {
                if rt.EndDraw(None, None) == Err(D2DERR_RECREATE_TARGET.into()) {
                    self.discard_device_resources();
                }
                return;
            };

            // Outer subtle border
            brush.SetColor(&border_col);
            rt.DrawRoundedRectangle(
                &rounded_rect(rect_f(0.5, 0.5, width_dip - 0.5, height_dip - 0.5), 8.0, 8.0),
                &brush,
                1.0,
                None,
            );

            // Header title
            if let Some(ref tf) = self.title_format {
                brush.SetColor(&fg_col);
                let title_w = to_wide("LumaTray");
                rt.DrawText(
                    &title_w,
                    tf,
                    &rect_f(18.0, 8.0, 180.0, 44.0),
                    &brush,
                    Default::default(),
                    Default::default(),
                );
            }

            // Mode toggle pill button
            brush.SetColor(if self.hovered_button == 1 {
                &btn_hover_bg
            } else {
                &btn_bg
            });
            rt.FillRoundedRectangle(&rounded_rect(self.mode_btn_rect, 5.0, 5.0), &brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&fg_col);
                let mode_str = if self.config.sync_mode == SyncMode::Absolute {
                    "Absolute"
                } else {
                    "Relative"
                };
                let mode_w = to_wide(mode_str);
                rt.DrawText(
                    &mode_w,
                    sf,
                    &self.mode_btn_rect,
                    &brush,
                    Default::default(),
                    Default::default(),
                );
            }

            // Sync All button
            brush.SetColor(if self.hovered_button == 2 {
                &btn_hover_bg
            } else {
                &btn_bg
            });
            rt.FillRoundedRectangle(&rounded_rect(self.sync_all_btn_rect, 5.0, 5.0), &brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&fg_col);
                let sync_w = to_wide("Sync All");
                rt.DrawText(
                    &sync_w,
                    sf,
                    &self.sync_all_btn_rect,
                    &brush,
                    Default::default(),
                    Default::default(),
                );
            }

            // Divider line under header
            brush.SetColor(&border_col);
            rt.DrawLine(
                Vector2 {
                    x: 16.0,
                    y: FlyoutWindow::HEADER_HEIGHT_DIP - 1.0,
                },
                Vector2 {
                    x: width_dip - 16.0,
                    y: FlyoutWindow::HEADER_HEIGHT_DIP - 1.0,
                },
                &brush,
                1.0,
                None,
            );

            if self.controllable_monitors.is_empty() {
                if let Some(ref lf) = self.label_format {
                    brush.SetColor(&sub_fg_col);
                    let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                    let msg_w = to_wide("No WMI, DDC/CI, or HDR monitors detected.");
                    rt.DrawText(
                        &msg_w,
                        lf,
                        &rect_f(
                            20.0,
                            FlyoutWindow::HEADER_HEIGHT_DIP + 12.0,
                            width_dip - 20.0,
                            FlyoutWindow::HEADER_HEIGHT_DIP + 40.0,
                        ),
                        &brush,
                        Default::default(),
                        Default::default(),
                    );
                }

                brush.SetColor(if self.hovered_button == 3 {
                    &btn_hover_bg
                } else {
                    &btn_bg
                });
                rt.FillRoundedRectangle(
                    &rounded_rect(self.empty_refresh_btn_rect, 5.0, 5.0),
                    &brush,
                );
                if let Some(ref sf) = self.small_format {
                    brush.SetColor(&fg_col);
                    let ref_w = to_wide("Refresh");
                    rt.DrawText(
                        &ref_w,
                        sf,
                        &self.empty_refresh_btn_rect,
                        &brush,
                        Default::default(),
                        Default::default(),
                    );
                }
            } else {
                for (i, m) in self.controllable_monitors.iter().enumerate() {
                    let row_top = FlyoutWindow::HEADER_HEIGHT_DIP
                        + i as f32 * FlyoutWindow::ROW_HEIGHT_DIP
                        + 6.0;
                    let card_rect = rect_f(
                        14.0,
                        row_top,
                        width_dip - 14.0,
                        row_top + FlyoutWindow::ROW_HEIGHT_DIP - 8.0,
                    );

                    brush.SetColor(&card_bg);
                    rt.FillRoundedRectangle(&rounded_rect(card_rect, 6.0, 6.0), &brush);

                    // Monitor label + percentage
                    if let Some(ref lf) = self.label_format {
                        brush.SetColor(&fg_col);
                        let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                        let name_w = to_wide(&m.name);
                        rt.DrawText(
                            &name_w,
                            lf,
                            &rect_f(
                                FlyoutWindow::SLIDER_LEFT_DIP,
                                row_top + 6.0,
                                width_dip - 122.0,
                                row_top + 28.0,
                            ),
                            &brush,
                            Default::default(),
                            Default::default(),
                        );

                        let pct_w = to_wide(&format!("{}%", m.brightness));
                        let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                        rt.DrawText(
                            &pct_w,
                            lf,
                            &rect_f(
                                width_dip - 72.0,
                                row_top + 6.0,
                                FlyoutWindow::SLIDER_RIGHT_DIP,
                                row_top + 28.0,
                            ),
                            &brush,
                            Default::default(),
                            Default::default(),
                        );
                    }

                    // Backend badge
                    let badge_rect = rect_f(
                        width_dip - 118.0,
                        row_top + 9.0,
                        width_dip - 72.0,
                        row_top + 25.0,
                    );
                    brush.SetColor(&btn_bg);
                    rt.FillRoundedRectangle(&rounded_rect(badge_rect, 3.0, 3.0), &brush);
                    if let Some(ref sf) = self.small_format {
                        brush.SetColor(&sub_fg_col);
                        let b_w = to_wide(backend_type_name(m.backend));
                        rt.DrawText(
                            &b_w,
                            sf,
                            &badge_rect,
                            &brush,
                            Default::default(),
                            Default::default(),
                        );
                    }

                    // Slider track
                    let track_cy = row_top + 44.0;
                    let track_half_h = 2.5;
                    let pct_norm = clamp_brightness(m.brightness, 0, 100) as f32 / 100.0;
                    let thumb_x = FlyoutWindow::SLIDER_LEFT_DIP
                        + (FlyoutWindow::SLIDER_RIGHT_DIP - FlyoutWindow::SLIDER_LEFT_DIP)
                            * pct_norm;

                    brush.SetColor(&track_col);
                    rt.FillRoundedRectangle(
                        &rounded_rect(
                            rect_f(
                                FlyoutWindow::SLIDER_LEFT_DIP,
                                track_cy - track_half_h,
                                FlyoutWindow::SLIDER_RIGHT_DIP,
                                track_cy + track_half_h,
                            ),
                            track_half_h,
                            track_half_h,
                        ),
                        &brush,
                    );

                    if thumb_x > FlyoutWindow::SLIDER_LEFT_DIP {
                        brush.SetColor(&accent_col);
                        rt.FillRoundedRectangle(
                            &rounded_rect(
                                rect_f(
                                    FlyoutWindow::SLIDER_LEFT_DIP,
                                    track_cy - track_half_h,
                                    thumb_x,
                                    track_cy + track_half_h,
                                ),
                                track_half_h,
                                track_half_h,
                            ),
                            &brush,
                        );
                    }

                    // Thumb
                    let active = self.dragging_slider_idx == i as i32
                        || self.hovered_slider_idx == i as i32;
                    let outer_r = if active { 9.0 } else { 8.0 };
                    let inner_r = if self.dragging_slider_idx == i as i32 {
                        3.5
                    } else if active {
                        5.5
                    } else {
                        4.5
                    };

                    let outer_fill = if light {
                        color_rgba(1.0, 1.0, 1.0, 1.0)
                    } else {
                        color_rgba(0.28, 0.28, 0.30, 1.0)
                    };
                    brush.SetColor(&outer_fill);
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: thumb_x,
                                y: track_cy,
                            },
                            radiusX: outer_r,
                            radiusY: outer_r,
                        },
                        &brush,
                    );

                    brush.SetColor(&border_col);
                    rt.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: thumb_x,
                                y: track_cy,
                            },
                            radiusX: outer_r,
                            radiusY: outer_r,
                        },
                        &brush,
                        1.0,
                        None,
                    );

                    brush.SetColor(&accent_col);
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: Vector2 {
                                x: thumb_x,
                                y: track_cy,
                            },
                            radiusX: inner_r,
                            radiusY: inner_r,
                        },
                        &brush,
                    );
                }
            }

            if rt.EndDraw(None, None) == Err(D2DERR_RECREATE_TARGET.into()) {
                self.discard_device_resources();
            }
        }
    }

    fn hit_test_slider(&self, dip_x: f32, dip_y: f32) -> i32 {
        for (i, r) in self.slider_hit_rects.iter().enumerate() {
            if pt_in_rect_f(r, dip_x, dip_y) {
                return i as i32;
            }
        }
        -1
    }

    fn brightness_from_slider_x(&self, dip_x: f32) -> i32 {
        let norm = ((dip_x - FlyoutWindow::SLIDER_LEFT_DIP)
            / (FlyoutWindow::SLIDER_RIGHT_DIP - FlyoutWindow::SLIDER_LEFT_DIP))
            .clamp(0.0, 1.0);
        clamp_brightness((norm * 100.0).round() as i32, 0, 100)
    }

    fn invoke_set_monitor_brightness(&mut self, id: &str, value: i32) {
        if let Some(mut cb) = self.callbacks.on_set_monitor_brightness.take() {
            cb(id, value);
            if self.callbacks.on_set_monitor_brightness.is_none() {
                self.callbacks.on_set_monitor_brightness = Some(cb);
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

    fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let scale = (if self.dpi > 0 { self.dpi } else { 96 }) as f32 / 96.0;

        match msg {
            WM_PAINT => {
                unsafe {
                    let mut ps = PAINTSTRUCT::default();
                    BeginPaint(self.hwnd, &mut ps);
                    self.paint();
                    let _ = EndPaint(self.hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_ACTIVATE => {
                if loword(wparam.0) == WA_INACTIVE as u16 {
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
                unsafe { DefWindowProcW(self.hwnd, msg, wparam, lparam) }
            }
            WM_LBUTTONDOWN => {
                let dip_x = get_x_lparam(lparam) as f32 / scale;
                let dip_y = get_y_lparam(lparam) as f32 / scale;

                if pt_in_rect_f(&self.mode_btn_rect, dip_x, dip_y) {
                    self.invoke_toggle_sync_mode();
                    return LRESULT(0);
                }
                if pt_in_rect_f(&self.sync_all_btn_rect, dip_x, dip_y) {
                    self.invoke_sync_all();
                    return LRESULT(0);
                }
                if self.controllable_monitors.is_empty()
                    && pt_in_rect_f(&self.empty_refresh_btn_rect, dip_x, dip_y)
                {
                    self.invoke_refresh_monitors();
                    return LRESULT(0);
                }

                let idx = self.hit_test_slider(dip_x, dip_y);
                if idx >= 0 && (idx as usize) < self.controllable_monitors.len() {
                    let mon_id = self.controllable_monitors[idx as usize].id.clone();
                    self.dragging_slider_idx = idx;
                    self.dragging_monitor_id = mon_id.clone();
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    let val = self.brightness_from_slider_x(dip_x);
                    self.invoke_set_monitor_brightness(&mon_id, val);
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let dip_x = get_x_lparam(lparam) as f32 / scale;
                let dip_y = get_y_lparam(lparam) as f32 / scale;

                if self.dragging_slider_idx >= 0
                    && (self.dragging_slider_idx as usize) < self.controllable_monitors.len()
                {
                    let mon_id =
                        self.controllable_monitors[self.dragging_slider_idx as usize].id.clone();
                    let val = self.brightness_from_slider_x(dip_x);
                    self.invoke_set_monitor_brightness(&mon_id, val);
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                    return LRESULT(0);
                }

                let new_hover_btn = if pt_in_rect_f(&self.mode_btn_rect, dip_x, dip_y) {
                    1
                } else if pt_in_rect_f(&self.sync_all_btn_rect, dip_x, dip_y) {
                    2
                } else if self.controllable_monitors.is_empty()
                    && pt_in_rect_f(&self.empty_refresh_btn_rect, dip_x, dip_y)
                {
                    3
                } else {
                    0
                };

                let new_hover_slider = self.hit_test_slider(dip_x, dip_y);
                if new_hover_btn != self.hovered_button
                    || new_hover_slider != self.hovered_slider_idx
                {
                    self.hovered_button = new_hover_btn;
                    self.hovered_slider_idx = new_hover_slider;
                    unsafe {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                self.hovered_button = 0;
                self.hovered_slider_idx = -1;
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty() {
                    self.dragging_slider_idx = -1;
                    self.dragging_monitor_id.clear();
                    unsafe {
                        if GetCapture() == self.hwnd {
                            let _ = ReleaseCapture();
                        }
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                let new_capture = HWND(lparam.0 as *mut core::ffi::c_void);
                if new_capture != self.hwnd
                    && (self.dragging_slider_idx >= 0 || !self.dragging_monitor_id.is_empty())
                {
                    self.dragging_slider_idx = -1;
                    self.dragging_monitor_id.clear();
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                let mut pt = POINT {
                    x: get_x_lparam(lparam),
                    y: get_y_lparam(lparam),
                };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                }
                let dip_x = pt.x as f32 / scale;
                let dip_y = pt.y as f32 / scale;
                let mut idx = self.hit_test_slider(dip_x, dip_y);
                if idx < 0 && !self.controllable_monitors.is_empty() {
                    let row =
                        ((dip_y - FlyoutWindow::HEADER_HEIGHT_DIP) / FlyoutWindow::ROW_HEIGHT_DIP)
                            as i32;
                    if row >= 0 && (row as usize) < self.controllable_monitors.len() {
                        idx = row;
                    }
                }
                if idx >= 0 && (idx as usize) < self.controllable_monitors.len() {
                    if idx != self.last_wheel_slider_idx {
                        self.wheel_remainder = 0;
                        self.last_wheel_slider_idx = idx;
                    }
                    let wheel_delta = get_wheel_delta_wparam(wparam);
                    if wheel_delta != 0 {
                        if (wheel_delta > 0 && self.wheel_remainder < 0)
                            || (wheel_delta < 0 && self.wheel_remainder > 0)
                        {
                            self.wheel_remainder = 0;
                        }
                        self.wheel_remainder += wheel_delta;
                        let notches = self.wheel_remainder / WHEEL_DELTA as i32;
                        self.wheel_remainder %= WHEEL_DELTA as i32;
                        let step_per_notch = self.config.mouse_brightness_step.clamp(1, 50);
                        let delta = notches * step_per_notch;
                        if delta != 0 {
                            let mon = &self.controllable_monitors[idx as usize];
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
                if !self.in_recalc_layout {
                    self.recalc_layout(None, false, false);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                self.hide();
                LRESULT(0)
            }
            WM_NCDESTROY => {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                }
                self.hwnd = HWND::default();
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(self.hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    use luma_platform::types::BackendType;
    use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::SystemServices::MK_LBUTTON;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW};

    fn make_wparam(lo: u16, hi: u16) -> WPARAM {
        WPARAM(((hi as usize) << 16) | (lo as usize))
    }

    fn make_lparam(lo: i32, hi: i32) -> LPARAM {
        LPARAM((((hi as u16) as isize) << 16) | ((lo as u16) as isize))
    }

    fn make_test_monitors(b_int: i32, b_ddc: i32, b_hdr: i32) -> Vec<MonitorInfo> {
        vec![
            MonitorInfo {
                id: "INTERNAL".to_string(),
                name: "Built-in Display".to_string(),
                backend: BackendType::Wmi,
                brightness: b_int,
                supports_brightness: true,
                is_internal: true,
                ..Default::default()
            },
            MonitorInfo {
                id: "EXT_DDC".to_string(),
                name: "External DDC".to_string(),
                backend: BackendType::DdcCi,
                brightness: b_ddc,
                supports_brightness: true,
                ..Default::default()
            },
            MonitorInfo {
                id: "EXT_HDR".to_string(),
                name: "External HDR".to_string(),
                backend: BackendType::SdrWhiteLevel,
                brightness: b_hdr,
                supports_brightness: true,
                ..Default::default()
            },
        ]
    }

    /// Port of `TestFlyoutWindowDpiAndLayout` from `tests/test_main.cpp`.
    #[test]
    fn test_flyout_window_dpi_and_layout() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let h_inst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };

        let last_mon_id = Rc::new(RefCell::new(String::new()));
        let last_brightness = Rc::new(RefCell::new(-1i32));

        let cb_id = Rc::clone(&last_mon_id);
        let cb_val = Rc::clone(&last_brightness);
        let callbacks = FlyoutCallbacks {
            on_set_monitor_brightness: Some(Box::new(move |id: &str, val: i32| {
                *cb_id.borrow_mut() = id.to_string();
                *cb_val.borrow_mut() = val;
            })),
            ..Default::default()
        };

        let mut flyout = FlyoutWindow::new();
        assert!(flyout.initialize(h_inst, callbacks, None, None));
        assert!(!flyout.hwnd().is_invalid());

        let mut cfg = AppConfig::default();
        cfg.mouse_brightness_step = 12;
        flyout.update_data(&make_test_monitors(50, 60, 70), &cfg);

        let mut rc_before = RECT::default();
        unsafe {
            assert!(GetWindowRect(flyout.hwnd(), &mut rc_before).is_ok());
        }
        let base_dpi = flyout.dpi();
        assert!(base_dpi >= 96);
        let expected_base_w = (360.0f32 * (base_dpi as f32 / 96.0)).round() as i32;
        assert_eq!(rc_before.right - rc_before.left, expected_base_w);

        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let h_mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            assert!(GetMonitorInfoW(h_mon, &mut mi).as_bool());
        }
        let anchor = RECT {
            left: mi.rcWork.right - 40,
            top: mi.rcWork.bottom - 20,
            right: mi.rcWork.right - 10,
            bottom: mi.rcWork.bottom,
        };
        flyout.show_near_anchor(Some(&anchor));
        assert!(flyout.is_visible());

        let test_dpi: u16 = 144;
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_DPICHANGED,
                Some(make_wparam(test_dpi, test_dpi)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(flyout.dpi(), test_dpi as u32);

        let mut rc_scaled = RECT::default();
        unsafe {
            assert!(GetWindowRect(flyout.hwnd(), &mut rc_scaled).is_ok());
        }
        assert_eq!(rc_scaled.right - rc_scaled.left, 540);
        assert!(rc_scaled.right <= mi.rcWork.right);
        assert!(rc_scaled.bottom <= mi.rcWork.bottom);

        // Wheel over first monitor row respects configured mouse_brightness_step (12)
        let wheel_x = (rc_scaled.left + rc_scaled.right) / 2;
        let wheel_y = rc_scaled.top + (75.0f32 * (test_dpi as f32 / 96.0)).round() as i32;
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_MOUSEWHEEL,
                Some(make_wparam(0, WHEEL_DELTA as u16)),
                Some(make_lparam(wheel_x, wheel_y)),
            );
        }
        assert_eq!(*last_mon_id.borrow(), "INTERNAL");
        assert_eq!(*last_brightness.borrow(), 62);

        // Empty monitors list updates layout without crashing
        flyout.update_data(&[], &cfg);
        assert!(flyout.is_visible());

        // Regression: mid-drag monitor reordering/removal preserves dragged monitor ID and never leaks SetCapture
        {
            let three_mons = make_test_monitors(50, 60, 70);
            flyout.update_data(&three_mons, &cfg);
            let drag_scale = flyout.dpi() as f32 / 96.0;
            let row1_center_y = (52.0f32 + 72.0 + 46.0) * drag_scale;
            let mid_slider_x = 190.0f32 * drag_scale;
            unsafe {
                SendMessageW(
                    flyout.hwnd(),
                    WM_LBUTTONDOWN,
                    Some(WPARAM(MK_LBUTTON.0 as usize)),
                    Some(make_lparam(
                        mid_slider_x.round() as i32,
                        row1_center_y.round() as i32,
                    )),
                );
            }
            assert_eq!(flyout.dragging_slider_index_for_test(), 1);
            assert_eq!(flyout.dragging_monitor_id_for_test(), "EXT_DDC");
            assert_eq!(unsafe { GetCapture() }, flyout.hwnd());

            // Remove earlier monitor (INTERNAL) while dragging EXT_DDC -> index shifts 1 -> 0, target stays EXT_DDC
            flyout.update_data(&[three_mons[1].clone(), three_mons[2].clone()], &cfg);
            assert_eq!(flyout.dragging_slider_index_for_test(), 0);
            assert_eq!(flyout.dragging_monitor_id_for_test(), "EXT_DDC");
            last_mon_id.borrow_mut().clear();
            unsafe {
                SendMessageW(
                    flyout.hwnd(),
                    WM_MOUSEMOVE,
                    Some(WPARAM(MK_LBUTTON.0 as usize)),
                    Some(make_lparam(
                        (mid_slider_x + 10.0 * drag_scale).round() as i32,
                        row1_center_y.round() as i32,
                    )),
                );
            }
            assert_eq!(*last_mon_id.borrow(), "EXT_DDC");

            // Remove dragged monitor (EXT_DDC) mid-drag -> clears drag state & releases SetCapture
            flyout.update_data(&[three_mons[2].clone()], &cfg);
            assert_eq!(flyout.dragging_slider_index_for_test(), -1);
            assert!(flyout.dragging_monitor_id_for_test().is_empty());
            assert_ne!(unsafe { GetCapture() }, flyout.hwnd());

            // WM_CAPTURECHANGED clears drag state cleanly
            flyout.update_data(&three_mons, &cfg);
            unsafe {
                SendMessageW(
                    flyout.hwnd(),
                    WM_LBUTTONDOWN,
                    Some(WPARAM(MK_LBUTTON.0 as usize)),
                    Some(make_lparam(
                        mid_slider_x.round() as i32,
                        row1_center_y.round() as i32,
                    )),
                );
            }
            assert_eq!(flyout.dragging_slider_index_for_test(), 1);
            unsafe {
                SendMessageW(
                    flyout.hwnd(),
                    WM_CAPTURECHANGED,
                    Some(WPARAM(0)),
                    Some(LPARAM(0)),
                );
            }
            assert_eq!(flyout.dragging_slider_index_for_test(), -1);
            assert!(flyout.dragging_monitor_id_for_test().is_empty());
            unsafe {
                if GetCapture() == flyout.hwnd() {
                    let _ = ReleaseCapture();
                }
            }
        }

        flyout.hide();
        assert!(!flyout.is_visible());

        // Regression: WM_CLOSE (e.g. Alt+F4) hides flyout instead of destroying its HWND
        flyout.show_near_anchor(Some(&anchor));
        assert!(flyout.is_visible());
        unsafe {
            SendMessageW(flyout.hwnd(), WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
        }
        assert!(!flyout.is_visible());
        assert!(unsafe { IsWindow(Some(flyout.hwnd())).as_bool() });
        flyout.show_near_anchor(Some(&anchor));
        assert!(flyout.is_visible());
        flyout.hide();

        flyout.shutdown();
        assert!(flyout.hwnd().is_invalid());

        unsafe {
            CoUninitialize();
        }
    }
}
