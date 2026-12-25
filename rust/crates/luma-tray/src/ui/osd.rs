#![allow(unsafe_code)]
//! Direct2D / DirectWrite on-screen display (OSD) pill window.
//! Mirror of `src/ui/osd_window.h` and `src/ui/osd_window.cpp`.

use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{
    COLORREF, D2DERR_RECREATE_TARGET, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_SWEEP_DIRECTION_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, PAINTSTRUCT,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    IsWindowVisible, KillTimer, LoadCursorW, RegisterClassExW, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCCREATE,
    WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use luma_platform::types::clamp_brightness;
use luma_platform::theme::{apps_use_light_theme, get_windows_accent_color};

const OSD_CLASS_NAME: PCWSTR = w!("LumaTray_OsdWindow");

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OsdMode {
    #[default]
    Brightness = 0,
    Volume = 1,
}

struct OsdState {
    hwnd: HWND,
    dpi: u32,
    in_update_position: bool,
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
            dpi: 96,
            in_update_position: false,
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
fn pt_f(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

#[inline]
fn hiword(val: usize) -> u16 {
    ((val >> 16) & 0xFFFF) as u16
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

impl OsdWindow {
    pub const HIDE_TIMER_ID: usize = 3001;
    pub const HIDE_DELAY_MS: u32 = 1500;
    pub const WIDTH_DIP: f32 = 224.0;
    pub const HEIGHT_DIP: f32 = 48.0;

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
            let mut text_fmt = unsafe {
                dw.CreateTextFormat(
                    w!("Segoe UI Variable Text"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    13.0,
                    w!(""),
                )
                .ok()
            };
            if text_fmt.is_none() {
                text_fmt = unsafe {
                    dw.CreateTextFormat(
                        w!("Segoe UI"),
                        None,
                        DWRITE_FONT_WEIGHT_SEMI_BOLD,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        13.0,
                        w!(""),
                    )
                    .ok()
                };
            }
            if let Some(ref tf) = text_fmt {
                unsafe {
                    let _ = tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                    let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                }
            }
            self.state.text_format = text_fmt;
        }

        let state_ptr = (&mut *self.state) as *mut OsdState;
        unsafe {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(Self::wnd_proc),
                hInstance: h_inst,
                lpszClassName: OSD_CLASS_NAME,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                OSD_CLASS_NAME,
                w!(""),
                WS_POPUP,
                0,
                0,
                224,
                48,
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
        self.state.update_position(true);
        true
    }

    pub fn shutdown(&mut self) {
        self.state.discard_device_resources();
        if !self.state.hwnd.is_invalid() {
            let hwnd = self.state.hwnd;
            unsafe {
                let _ = KillTimer(Some(hwnd), Self::HIDE_TIMER_ID);
                let _ = DestroyWindow(hwnd);
            }
            self.state.hwnd = HWND::default();
        }
        self.state.text_format = None;
        self.state.dwrite_factory = None;
        self.state.d2d_factory = None;
    }

    pub fn show_brightness(&mut self, brightness: i32) {
        if self.state.hwnd.is_invalid() {
            return;
        }
        self.state.mode = OsdMode::Brightness;
        self.state.value = clamp_brightness(brightness, 0, 100);
        self.state.muted = false;
        self.state.update_position(true);
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.state.hwnd), None, false);
            SetTimer(
                Some(self.state.hwnd),
                Self::HIDE_TIMER_ID,
                Self::HIDE_DELAY_MS,
                None,
            );
        }
    }

    pub fn show_volume(&mut self, volume: i32, muted: bool) {
        if self.state.hwnd.is_invalid() {
            return;
        }
        self.state.mode = OsdMode::Volume;
        self.state.value = clamp_brightness(volume, 0, 100);
        self.state.muted = muted;
        self.state.update_position(true);
        unsafe {
            let _ = ShowWindow(self.state.hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.state.hwnd), None, false);
            SetTimer(
                Some(self.state.hwnd),
                Self::HIDE_TIMER_ID,
                Self::HIDE_DELAY_MS,
                None,
            );
        }
    }

    pub fn hide(&mut self) {
        self.state.hide();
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

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let self_ptr: *mut OsdState = if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *mut OsdState;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            if !ptr.is_null() {
                (*ptr).hwnd = hwnd;
            }
            ptr
        } else {
            GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut OsdState
        };

        if !self_ptr.is_null() {
            return (*self_ptr).handle_message(msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

impl OsdState {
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

    fn update_position(&mut self, query_window_dpi: bool) {
        if self.hwnd.is_invalid() {
            return;
        }
        let _guard = ReentrancyGuard::new(&mut self.in_update_position);

        let origin = POINT { x: 0, y: 0 };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let h_mon = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
            let _ = GetMonitorInfoW(h_mon, &mut mi);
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
        let scale = self.dpi as f32 / 96.0;

        let w_px = (OsdWindow::WIDTH_DIP * scale).round() as i32;
        let h_px = (OsdWindow::HEIGHT_DIP * scale).round() as i32;
        let margin_bottom_px = (56.0 * scale).round() as i32;

        let x = mi.rcWork.left + ((mi.rcWork.right - mi.rcWork.left) - w_px) / 2;
        let y = mi.rcWork.bottom - h_px - margin_bottom_px;

        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w_px, h_px, SWP_NOACTIVATE);
            if let Some(ref rt) = self.render_target {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: w_px.max(1) as u32,
                    height: h_px.max(1) as u32,
                });
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
            }
        }
    }

    fn hide(&mut self) {
        if self.hwnd.is_invalid() {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), OsdWindow::HIDE_TIMER_ID);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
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

        let light = apps_use_light_theme();
        let bg_tint = if self.backdrop_supported {
            color_rgba(0.0, 0.0, 0.0, 0.0)
        } else if light {
            color_rgba(0.96 * 0.95, 0.96 * 0.95, 0.96 * 0.95, 0.95)
        } else {
            color_rgba(0.12 * 0.95, 0.12 * 0.95, 0.12 * 0.95, 0.95)
        };
        let border_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.08)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.12)
        };
        let fg_col = if light {
            color_rgba(0.10, 0.10, 0.10, 1.0)
        } else {
            color_rgba(0.95, 0.95, 0.95, 1.0)
        };
        let track_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.14)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.18)
        };
        let accent_col = color_from_ref(get_windows_accent_color(), 1.0);

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&bg_tint));

            let brush: Option<ID2D1SolidColorBrush> =
                rt.CreateSolidColorBrush(&border_col, None).ok();
            if let Some(ref brush) = brush {
                rt.DrawRoundedRectangle(
                    &rounded_rect(
                        rect_f(0.5, 0.5, OsdWindow::WIDTH_DIP - 0.5, OsdWindow::HEIGHT_DIP - 0.5),
                        8.0,
                        8.0,
                    ),
                    brush,
                    1.0,
                    None,
                );
            }

            // Left icon (cx=24, cy=24)
            if let Some(ref brush) = brush {
                brush.SetColor(&fg_col);
                let cy = OsdWindow::HEIGHT_DIP * 0.5;
                if self.mode == OsdMode::Brightness {
                    let cx = 24.0f32;
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: pt_f(cx, cy),
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        brush,
                    );
                    for i in 0..8 {
                        let ang = i as f32 * std::f32::consts::FRAC_PI_4;
                        let c = ang.cos();
                        let s = ang.sin();
                        rt.DrawLine(
                            pt_f(cx + c * 6.0, cy + s * 6.0),
                            pt_f(cx + c * 8.2, cy + s * 8.2),
                            brush,
                            1.5,
                            None,
                        );
                    }
                } else {
                    // Speaker body + cone
                    if let Some(ref factory) = self.d2d_factory {
                        if let Ok(cone_geom) = factory.CreatePathGeometry() {
                            if let Ok(sink) = cone_geom.Open() {
                                let pts = [
                                    pt_f(19.0, cy - 2.5),
                                    pt_f(23.0, cy - 6.0),
                                    pt_f(23.0, cy + 6.0),
                                    pt_f(19.0, cy + 2.5),
                                    pt_f(16.0, cy + 2.5),
                                ];
                                sink.BeginFigure(pt_f(16.0, cy - 2.5), D2D1_FIGURE_BEGIN_FILLED);
                                sink.AddLines(&pts);
                                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                                let _ = sink.Close();
                                rt.FillGeometry(&cone_geom, brush, None);
                            }
                        }
                    }

                    if self.muted {
                        rt.DrawLine(
                            pt_f(25.5, cy - 2.5),
                            pt_f(30.5, cy + 2.5),
                            brush,
                            1.6,
                            None,
                        );
                        rt.DrawLine(
                            pt_f(30.5, cy - 2.5),
                            pt_f(25.5, cy + 2.5),
                            brush,
                            1.6,
                            None,
                        );
                    } else if self.value > 0 {
                        let draw_wave_arc = |r: f32, angle_rad: f32| {
                            let Some(ref factory) = self.d2d_factory else {
                                return;
                            };
                            if let Ok(arc_geom) = factory.CreatePathGeometry() {
                                if let Ok(sink) = arc_geom.Open() {
                                    let origin_x = 23.2f32;
                                    let dx = r * angle_rad.cos();
                                    let dy = r * angle_rad.sin();
                                    sink.BeginFigure(
                                        pt_f(origin_x + dx, cy - dy),
                                        D2D1_FIGURE_BEGIN_HOLLOW,
                                    );
                                    sink.AddArc(&D2D1_ARC_SEGMENT {
                                        point: pt_f(origin_x + dx, cy + dy),
                                        size: D2D_SIZE_F {
                                            width: r,
                                            height: r,
                                        },
                                        rotationAngle: 0.0,
                                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                                        arcSize: D2D1_ARC_SIZE_SMALL,
                                    });
                                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                                    let _ = sink.Close();
                                    rt.DrawGeometry(&arc_geom, brush, 1.5, None);
                                }
                            }
                        };
                        draw_wave_arc(3.2, std::f32::consts::FRAC_PI_4);
                        if self.value >= 50 {
                            draw_wave_arc(6.0, 0.837_758_06);
                        }
                    }
                }
            }

            // Track (x: 44 .. 166)
            let track_left = 44.0f32;
            let track_right = 166.0f32;
            let track_cy = OsdWindow::HEIGHT_DIP * 0.5;
            let track_half_h = 2.5f32;

            if let Some(ref brush) = brush {
                brush.SetColor(&track_col);
                rt.FillRoundedRectangle(
                    &rounded_rect(
                        rect_f(
                            track_left,
                            track_cy - track_half_h,
                            track_right,
                            track_cy + track_half_h,
                        ),
                        track_half_h,
                        track_half_h,
                    ),
                    brush,
                );

                let fill_right = track_left
                    + (track_right - track_left) * (self.value as f32 / 100.0);
                if fill_right > track_left {
                    if self.mode == OsdMode::Volume && self.muted {
                        let mut muted_fill = fg_col;
                        muted_fill.a = 0.35;
                        brush.SetColor(&muted_fill);
                    } else {
                        brush.SetColor(&accent_col);
                    }
                    rt.FillRoundedRectangle(
                        &rounded_rect(
                            rect_f(
                                track_left,
                                track_cy - track_half_h,
                                fill_right,
                                track_cy + track_half_h,
                            ),
                            track_half_h,
                            track_half_h,
                        ),
                        brush,
                    );
                }
            }

            // Percentage text (x: 170 .. 210)
            if let (Some(tf), Some(brush)) = (&self.text_format, &brush) {
                brush.SetColor(&fg_col);
                let pct_w = to_wide(&format!("{}%", self.value));
                rt.DrawText(
                    &pct_w,
                    tf,
                    &rect_f(170.0, 0.0, OsdWindow::WIDTH_DIP - 14.0, OsdWindow::HEIGHT_DIP),
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            if rt.EndDraw(None, None) == Err(D2DERR_RECREATE_TARGET.into()) {
                self.discard_device_resources();
            }
        }
    }

    fn handle_message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
            WM_TIMER => {
                if wparam.0 == OsdWindow::HIDE_TIMER_ID {
                    self.hide();
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(self.hwnd, msg, wparam, lparam) }
            }
            WM_DPICHANGED => {
                let new_dpi = hiword(wparam.0) as u32;
                if new_dpi != 0 {
                    self.dpi = new_dpi;
                }
                if !self.in_update_position {
                    self.update_position(false);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(self.hwnd, msg, wparam, lparam) },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
    };

    fn pump_paint() {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// OSD smoke portion of `TestAudioControllerAndOsdSmoke` from `tests/test_main.cpp`.
    #[test]
    fn test_osd_window_smoke() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let h_inst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };

        let mut osd = OsdWindow::new();
        assert!(osd.initialize(h_inst, None, None));
        assert!(!osd.hwnd().is_invalid());
        assert!(osd.dpi() >= 96);

        osd.show_brightness(60);
        pump_paint();
        osd.show_volume(40, false);
        pump_paint();
        osd.show_volume(80, false);
        pump_paint();
        osd.show_volume(0, true);
        pump_paint();
        osd.on_theme_changed();
        pump_paint();
        osd.hide();
        osd.shutdown();
        assert!(osd.hwnd().is_invalid());

        unsafe {
            CoUninitialize();
        }
    }
}
