//! Power broadcast listener (WM_POWERBROADCAST / display brightness changes / resume).
//! Mirror of `src/input/power_listener.h`.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};

pub type BrightnessCallback = Box<dyn FnMut(i32)>;
pub type WakeCallback = Box<dyn FnMut()>;

#[derive(Default)]
pub struct PowerListener {
    _private: (),
}

impl PowerListener {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        _hwnd: HWND,
        _on_brightness: BrightnessCallback,
        _on_wake: WakeCallback,
    ) -> bool {
        todo!("port PowerListener::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port PowerListener::Shutdown")
    }

    pub fn handle_power_broadcast(&mut self, _wparam: WPARAM, _lparam: LPARAM) -> bool {
        todo!("port PowerListener::HandlePowerBroadcast")
    }
}
