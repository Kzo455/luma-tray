//! Direct2D / DirectWrite flyout window for per-monitor brightness sliders.
//! Mirror of `src/ui/flyout_window.h`.

use windows::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows::Win32::Graphics::Direct2D::ID2D1Factory;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

use crate::core::types::{AppConfig, MonitorInfo};

#[derive(Default)]
pub struct FlyoutCallbacks {
    pub on_set_monitor_brightness: Option<Box<dyn FnMut(&str, i32)>>,
    pub on_sync_all: Option<Box<dyn FnMut()>>,
    pub on_toggle_sync_mode: Option<Box<dyn FnMut()>>,
    pub on_refresh_monitors: Option<Box<dyn FnMut()>>,
}

#[derive(Default)]
pub struct FlyoutWindow {
    hwnd: HWND,
    dpi: u32,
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
            hwnd: HWND::default(),
            dpi: 96,
        }
    }

    pub fn initialize(
        &mut self,
        _h_inst: HINSTANCE,
        _callbacks: FlyoutCallbacks,
        _d2d_factory: Option<&ID2D1Factory>,
        _dwrite_factory: Option<&IDWriteFactory>,
    ) -> bool {
        todo!("port FlyoutWindow::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port FlyoutWindow::Shutdown")
    }

    pub fn update_data(&mut self, _monitors: &[MonitorInfo], _config: &AppConfig) {
        todo!("port FlyoutWindow::UpdateData")
    }

    pub fn show_near_anchor(&mut self, _anchor_rect: Option<&RECT>) {
        todo!("port FlyoutWindow::ShowNearAnchor")
    }

    pub fn hide(&mut self) {
        todo!("port FlyoutWindow::Hide")
    }

    pub fn is_visible(&self) -> bool {
        todo!("port FlyoutWindow::IsVisible")
    }

    pub fn was_recently_dismissed(&self, _now_ms: u64, _threshold_ms: u64) -> bool {
        todo!("port FlyoutWindow::WasRecentlyDismissed")
    }

    pub fn on_theme_changed(&mut self) {
        todo!("port FlyoutWindow::OnThemeChanged")
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }

    pub fn dragging_slider_index_for_test(&self) -> i32 {
        todo!("port FlyoutWindow::DraggingSliderIndexForTest")
    }

    pub fn dragging_monitor_id_for_test(&self) -> &str {
        todo!("port FlyoutWindow::DraggingMonitorIdForTest")
    }
}
