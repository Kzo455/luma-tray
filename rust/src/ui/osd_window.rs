//! Direct2D / DirectWrite on-screen display (OSD) pill window.
//! Mirror of `src/ui/osd_window.h`.

use windows::Win32::Foundation::{HINSTANCE, HWND};
use windows::Win32::Graphics::Direct2D::ID2D1Factory;
use windows::Win32::Graphics::DirectWrite::IDWriteFactory;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OsdMode {
    #[default]
    Brightness = 0,
    Volume = 1,
}

#[derive(Default)]
pub struct OsdWindow {
    hwnd: HWND,
    dpi: u32,
}

impl OsdWindow {
    pub const HIDE_TIMER_ID: usize = 3001;
    pub const HIDE_DELAY_MS: u32 = 1500;
    pub const WIDTH_DIP: f32 = 224.0;
    pub const HEIGHT_DIP: f32 = 48.0;

    pub fn new() -> Self {
        Self {
            hwnd: HWND::default(),
            dpi: 96,
        }
    }

    pub fn initialize(
        &mut self,
        _h_inst: HINSTANCE,
        _d2d_factory: Option<&ID2D1Factory>,
        _dwrite_factory: Option<&IDWriteFactory>,
    ) -> bool {
        todo!("port OsdWindow::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port OsdWindow::Shutdown")
    }

    pub fn show_brightness(&mut self, _brightness: i32) {
        todo!("port OsdWindow::ShowBrightness")
    }

    pub fn show_volume(&mut self, _volume: i32, _muted: bool) {
        todo!("port OsdWindow::ShowVolume")
    }

    pub fn hide(&mut self) {
        todo!("port OsdWindow::Hide")
    }

    pub fn on_theme_changed(&mut self) {
        todo!("port OsdWindow::OnThemeChanged")
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn dpi(&self) -> u32 {
        self.dpi
    }
}
