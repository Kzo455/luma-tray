//! Core Audio master volume controller (IMMDeviceEnumerator / IAudioEndpointVolume).
//! Mirror of `src/audio/audio_controller.h`.

use windows::Win32::Foundation::HWND;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioVolumeResult {
    pub ok: bool,
    pub volume_percent: i32, // 0..100
    pub muted: bool,
}

#[derive(Default)]
pub struct AudioController {
    notify_hwnd: HWND,
    initialized: bool,
}

impl AudioController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(&mut self, _notify_hwnd: HWND) -> bool {
        todo!("port AudioController::Initialize")
    }

    pub fn shutdown(&mut self) {
        self.initialized = false;
        self.notify_hwnd = HWND::default();
    }

    pub fn get_volume_state(&mut self) -> AudioVolumeResult {
        todo!("port AudioController::GetVolumeState")
    }

    pub fn adjust_volume_by_delta(
        &mut self,
        _delta_percent: i32,
        _unmute_on_increase: bool,
    ) -> AudioVolumeResult {
        todo!("port AudioController::AdjustVolumeByDelta")
    }

    pub fn handle_endpoint_changed_message(&mut self) {
        todo!("port AudioController::HandleEndpointChangedMessage")
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn has_endpoint(&self) -> bool {
        todo!("port AudioController::HasEndpoint")
    }
}
