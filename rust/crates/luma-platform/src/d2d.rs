//! Direct2D, DirectWrite, and DWM helper utilities shared by UI windows.

use windows::Foundation::Numerics::Vector2;
use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1Factory,
    ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{PCWSTR, Result, w};

use luma_core::ui::layout::{RectF, sanitize_dpi};

/// Convert a Win32 `COLORREF` (`0x00BBGGRR`) and alpha into a `D2D1_COLOR_F`.
#[inline]
pub fn color_from_ref(c: COLORREF, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (c.0 & 0xFF) as f32 / 255.0,
        g: ((c.0 >> 8) & 0xFF) as f32 / 255.0,
        b: ((c.0 >> 16) & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

/// Construct a `D2D1_COLOR_F` from RGBA floating-point components in `0.0..=1.0`.
#[inline]
pub const fn color_rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

/// Construct a `D2D_RECT_F` from edge coordinates.
#[inline]
pub const fn rect_f(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    }
}

/// Convert a platform-independent `luma_core::ui::layout::RectF` into a `D2D_RECT_F`.
#[inline]
pub const fn rect_f_from_core(r: RectF) -> D2D_RECT_F {
    rect_f(r.left, r.top, r.right, r.bottom)
}

/// Construct a `D2D1_ROUNDED_RECT` from a rectangle and corner radii.
#[inline]
pub const fn rounded_rect(rect: D2D_RECT_F, radius_x: f32, radius_y: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius_x,
        radiusY: radius_y,
    }
}

/// Construct a 2D Direct2D point (`Vector2`).
#[inline]
pub const fn pt_f(x: f32, y: f32) -> Vector2 {
    Vector2 { x, y }
}

/// Encode a UTF-8 string into UTF-16 code units without a trailing NUL (for `ID2D1RenderTarget::DrawText`).
#[inline]
pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Create a single-threaded Direct2D factory.
pub fn create_d2d_factory() -> Result<ID2D1Factory> {
    // SAFETY: Standard D2D1CreateFactory call with no optional debug options.
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

/// Create a shared DirectWrite factory.
pub fn create_dwrite_factory() -> Result<IDWriteFactory> {
    // SAFETY: Standard DWriteCreateFactory call for shared factory instance.
    unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
}

/// Create a DirectWrite text format with normal style/stretch and empty locale.
pub fn create_text_format(
    dw: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Result<IDWriteTextFormat> {
    // SAFETY: Caller supplies valid NUL-terminated `family` PCWSTR (typically `w!(...)` literal).
    unsafe {
        dw.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!(""),
        )
    }
}

/// Create a DirectWrite text format using `primary` font family, falling back to `fallback` if unavailable.
pub fn create_text_format_with_fallback(
    dw: &IDWriteFactory,
    primary: PCWSTR,
    fallback: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    size: f32,
) -> Option<(IDWriteTextFormat, PCWSTR)> {
    if let Ok(fmt) = create_text_format(dw, primary, weight, size) {
        return Some((fmt, primary));
    }
    create_text_format(dw, fallback, weight, size)
        .ok()
        .map(|fmt| (fmt, fallback))
}

/// Create a premultiplied-alpha `ID2D1HwndRenderTarget` sized to the window's current client rect.
pub fn create_hwnd_render_target(
    factory: &ID2D1Factory,
    hwnd: HWND,
    dpi: u32,
) -> Result<ID2D1HwndRenderTarget> {
    let mut rc = RECT::default();
    // SAFETY: Valid `hwnd` and writable local `RECT`.
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let dpi = sanitize_dpi(dpi) as f32;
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
        dpiX: dpi,
        dpiY: dpi,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: Default::default(),
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: size,
        presentOptions: D2D1_PRESENT_OPTIONS_NONE,
    };
    // SAFETY: `hwnd` is a live window handle and property structs are fully initialized.
    unsafe { factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) }
}

/// Resize an existing `ID2D1HwndRenderTarget` and update its DPI (clamped to >= 1x1 px).
pub fn resize_render_target(rt: &ID2D1HwndRenderTarget, width_px: i32, height_px: i32, dpi: u32) {
    let dpi_f = sanitize_dpi(dpi) as f32;
    let size = D2D_SIZE_U {
        width: width_px.max(1) as u32,
        height: height_px.max(1) as u32,
    };
    // SAFETY: Valid COM render target pointer with initialized size struct.
    unsafe {
        let _ = rt.Resize(&size);
        rt.SetDpi(dpi_f, dpi_f);
    }
}

/// Apply dark mode, rounded corners, transient acrylic backdrop, and full-frame glass margins.
///
/// Returns `true` if `DWMWA_SYSTEMBACKDROP_TYPE` (`DWMSBT_TRANSIENTWINDOW`) succeeded (Windows 11 22H2+).
pub fn apply_transient_dwm_theme(hwnd: HWND, is_light: bool) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    let is_dark: i32 = if is_light { 0 } else { 1 };
    let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW;
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };

    // SAFETY: All pointers reference initialized stack values matching the exact byte size passed.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&is_dark as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let backdrop_supported = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        )
        .is_ok();
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        backdrop_supported
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_and_geometry_helpers() {
        let c = color_from_ref(COLORREF(0x00D4_7800), 0.5);
        assert!((c.r - 0.0).abs() < 1e-6);
        assert!((c.g - 120.0 / 255.0).abs() < 1e-6);
        assert!((c.b - 212.0 / 255.0).abs() < 1e-6);
        assert!((c.a - 0.5).abs() < 1e-6);

        let r = rect_f_from_core(RectF::new(1.0, 2.0, 3.0, 4.0));
        assert_eq!((r.left, r.top, r.right, r.bottom), (1.0, 2.0, 3.0, 4.0));

        let rr = rounded_rect(r, 5.0, 6.0);
        assert_eq!((rr.radiusX, rr.radiusY), (5.0, 6.0));

        let p = pt_f(10.0, 20.0);
        assert_eq!((p.x, p.y), (10.0, 20.0));
        assert_eq!(to_wide("OK"), vec![b'O' as u16, b'K' as u16]);
    }
}
