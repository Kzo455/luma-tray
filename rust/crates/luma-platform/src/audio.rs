//! Core Audio master volume controller (IMMDeviceEnumerator / IAudioEndpointVolume).
//! Direct port of `src/audio/audio_controller.h` and `src/audio/audio_controller.cpp`.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Foundation::{
    CO_E_OBJNOTCONNECTED, ERROR_NOT_FOUND, HWND, LPARAM, RPC_E_DISCONNECTED, WPARAM,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING, EDataFlow, ERole,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{HRESULT, PCWSTR, Result as WinResult, implement};

use luma_core::error::CoreError;
use luma_core::types::{Percent, VolumeState};

use crate::types::WM_APP_AUDIO_ENDPOINT_CHANGED;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioVolumeResult {
    pub ok: bool,
    pub volume_percent: i32, // 0..100
    pub muted: bool,
}

#[derive(Default)]
struct NotificationState {
    active: AtomicBool,
    hwnd: AtomicIsize,
    dirty: AtomicBool,
    post_pending: AtomicBool,
}

impl NotificationState {
    fn new(hwnd: HWND) -> Self {
        Self {
            active: AtomicBool::new(true),
            hwnd: AtomicIsize::new(hwnd.0 as isize),
            dirty: AtomicBool::new(false),
            post_pending: AtomicBool::new(false),
        }
    }

    fn deactivate(&self) {
        self.active.store(false, Ordering::Release);
        self.hwnd.store(0, Ordering::Release);
    }

    fn consume_dirty(&self) -> bool {
        self.post_pending.store(false, Ordering::Release);
        self.dirty.swap(false, Ordering::AcqRel)
    }
}

#[implement(IMMNotificationClient)]
struct AudioNotificationClient {
    state: Arc<NotificationState>,
}

impl IMMNotificationClient_Impl for AudioNotificationClient_Impl {
    fn OnDeviceStateChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _dwnewstate: windows::Win32::Media::Audio::DEVICE_STATE,
    ) -> WinResult<()> {
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, _pwstrdeviceid: &PCWSTR) -> WinResult<()> {
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        _pwstrdefaultdeviceid: &PCWSTR,
    ) -> WinResult<()> {
        if flow == eRender
            && (role == eConsole || role == eMultimedia)
            && self.state.active.load(Ordering::Acquire)
        {
            self.state.dirty.store(true, Ordering::Release);
            let target_raw = self.state.hwnd.load(Ordering::Acquire);
            if target_raw != 0 && !self.state.post_pending.swap(true, Ordering::AcqRel) {
                let target = HWND(target_raw as *mut std::ffi::c_void);
                // SAFETY: `target` was stored from a valid HWND before shutdown clears `active`.
                let res = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_APP_AUDIO_ENDPOINT_CHANGED,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
                if res.is_err() {
                    self.state.post_pending.store(false, Ordering::Release);
                }
            }
        }
        Ok(())
    }

    fn OnPropertyValueChanged(&self, _pwstrdeviceid: &PCWSTR, _key: &PROPERTYKEY) -> WinResult<()> {
        Ok(())
    }
}

#[inline]
fn is_endpoint_transient_error(hr: HRESULT) -> bool {
    hr == AUDCLNT_E_DEVICE_INVALIDATED
        || hr == AUDCLNT_E_SERVICE_NOT_RUNNING
        || hr == ERROR_NOT_FOUND.to_hresult()
        || hr == CO_E_OBJNOTCONNECTED
        || hr == RPC_E_DISCONNECTED
}

#[derive(Default)]
pub struct AudioController {
    notify_hwnd: HWND,
    initialized: bool,
    enumerator: Option<IMMDeviceEnumerator>,
    endpoint: Option<IAudioEndpointVolume>,
    notify_client: Option<IMMNotificationClient>,
    notify_state: Option<Arc<NotificationState>>,
}

impl fmt::Debug for AudioController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioController")
            .field("notify_hwnd", &self.notify_hwnd)
            .field("initialized", &self.initialized)
            .field("has_enumerator", &self.enumerator.is_some())
            .field("has_endpoint", &self.endpoint.is_some())
            .field("has_notify_client", &self.notify_client.is_some())
            .finish()
    }
}

// Note: `AudioController` holds STA COM interfaces and an `HWND`, so it is intentionally
// not `Send` and cannot directly implement `luma_core::types::VolumeControl: Send`.
// Callers needing the pure domain result type can use `get_volume` / `adjust_volume`.

impl Drop for AudioController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AudioController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(&mut self, notify_hwnd: HWND) -> bool {
        self.shutdown();
        self.notify_hwnd = notify_hwnd;

        // SAFETY: COM is initialized by the host thread; CoCreateInstance creates MMDeviceEnumerator.
        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(e) => e,
                Err(_) => return false,
            };

        let state = Arc::new(NotificationState::new(notify_hwnd));
        let client: IMMNotificationClient = AudioNotificationClient {
            state: Arc::clone(&state),
        }
        .into();

        // SAFETY: `client` is a valid COM object implementing IMMNotificationClient.
        if unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.is_ok() {
            self.notify_client = Some(client);
            self.notify_state = Some(state);
        } else {
            state.deactivate();
        }

        self.enumerator = Some(enumerator);
        self.initialized = true;
        self.rebind_endpoint();
        true
    }

    pub fn shutdown(&mut self) {
        self.initialized = false;
        self.endpoint = None;
        if let Some(state) = self.notify_state.take() {
            state.deactivate();
        }
        if let Some(client) = self.notify_client.take()
            && let Some(ref enumerator) = self.enumerator
        {
            // SAFETY: `client` was previously registered with this `enumerator`.
            let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
        }
        self.enumerator = None;
        self.notify_hwnd = HWND::default();
    }

    fn rebind_endpoint(&mut self) -> bool {
        self.endpoint = None;
        if let Some(ref state) = self.notify_state {
            state.consume_dirty();
        }
        let Some(ref enumerator) = self.enumerator else {
            return false;
        };

        // SAFETY: `enumerator` is a valid COM IMMDeviceEnumerator pointer.
        let Ok(device) = (unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }) else {
            return false;
        };

        // SAFETY: Activating IAudioEndpointVolume on a valid default audio render endpoint.
        match unsafe { device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) } {
            Ok(ep) => {
                self.endpoint = Some(ep);
                true
            }
            Err(_) => {
                self.endpoint = None;
                false
            }
        }
    }

    pub fn handle_endpoint_changed_message(&mut self) {
        if !self.initialized {
            return;
        }
        self.rebind_endpoint();
    }

    pub fn get_volume(&mut self) -> Result<VolumeState, CoreError> {
        let res = self.get_volume_state();
        if res.ok {
            Ok(VolumeState {
                percent: Percent::new_clamped(res.volume_percent),
                muted: res.muted,
            })
        } else {
            Err(CoreError::Audio("failed to read master volume".into()))
        }
    }

    pub fn adjust_volume(
        &mut self,
        delta: i32,
        unmute_if_raising: bool,
    ) -> Result<VolumeState, CoreError> {
        let res = self.adjust_volume_by_delta(delta, unmute_if_raising);
        if res.ok {
            Ok(VolumeState {
                percent: Percent::new_clamped(res.volume_percent),
                muted: res.muted,
            })
        } else {
            Err(CoreError::Audio("failed to adjust master volume".into()))
        }
    }

    pub fn get_volume_state(&mut self) -> AudioVolumeResult {
        self.adjust_volume_by_delta(0, false)
    }

    pub fn adjust_volume_by_delta(
        &mut self,
        delta_percent: i32,
        unmute_on_increase: bool,
    ) -> AudioVolumeResult {
        if !self.initialized {
            return AudioVolumeResult::default();
        }

        let dirty = self
            .notify_state
            .as_ref()
            .is_some_and(|s| s.consume_dirty());
        if self.endpoint.is_none() || dirty {
            self.rebind_endpoint();
        }

        for attempt in 0..2 {
            let Some(ref endpoint) = self.endpoint else {
                return AudioVolumeResult::default();
            };

            // SAFETY: `endpoint` is a valid COM IAudioEndpointVolume pointer.
            let scalar = match unsafe { endpoint.GetMasterVolumeLevelScalar() } {
                Ok(v) => v,
                Err(err) => {
                    if attempt == 0
                        && is_endpoint_transient_error(err.code())
                        && self.rebind_endpoint()
                    {
                        continue;
                    }
                    return AudioVolumeResult::default();
                }
            };

            // SAFETY: `endpoint` is a valid COM IAudioEndpointVolume pointer.
            let mut is_muted = match unsafe { endpoint.GetMute() } {
                Ok(m) => m.as_bool(),
                Err(err) => {
                    if attempt == 0
                        && is_endpoint_transient_error(err.code())
                        && self.rebind_endpoint()
                    {
                        continue;
                    }
                    return AudioVolumeResult::default();
                }
            };

            let current_pct = ((scalar * 100.0_f32).round() as i32).clamp(0, 100);
            let new_pct = (current_pct + delta_percent).clamp(0, 100);

            if delta_percent > 0 && unmute_on_increase && is_muted {
                // SAFETY: `endpoint` is valid; null event context GUID is permitted by Win32.
                if let Err(err) = unsafe { endpoint.SetMute(false, std::ptr::null()) } {
                    if attempt == 0
                        && is_endpoint_transient_error(err.code())
                        && self.rebind_endpoint()
                    {
                        continue;
                    }
                    return AudioVolumeResult::default();
                }
                is_muted = false;
            }

            if delta_percent != 0 && new_pct != current_pct {
                let new_scalar = (new_pct as f32) / 100.0_f32;
                if let Err(err) =
                    // SAFETY: `endpoint` is valid; `new_scalar` is in `0.0..=1.0`; null context GUID is permitted.
                    unsafe {
                        endpoint.SetMasterVolumeLevelScalar(new_scalar, std::ptr::null())
                    }
                {
                    if attempt == 0
                        && is_endpoint_transient_error(err.code())
                        && self.rebind_endpoint()
                    {
                        continue;
                    }
                    return AudioVolumeResult::default();
                }
            }

            return AudioVolumeResult {
                ok: true,
                volume_percent: new_pct,
                muted: is_muted,
            };
        }

        AudioVolumeResult::default()
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn has_endpoint(&self) -> bool {
        self.endpoint.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::size_of;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassExW,
        UnregisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    };
    use windows::core::w;

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: Forwarding unhandled window messages to DefWindowProcW.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Port of audio part of `TestAudioControllerAndOsdSmoke` from `tests/test_main.cpp`.
    #[test]
    fn test_audio_controller_smoke() {
        // SAFETY: Initializing COM STA for the duration of this test.
        let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let com_ok = com_hr.is_ok();

        // SAFETY: Getting the current module handle (None) never fails inside a running test binary.
        let h_inst = unsafe { GetModuleHandleW(None).unwrap() };
        let class_name = w!("LumaTray_TestAudioHost_Rs");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: h_inst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // SAFETY: `wc` is valid with static class name and extern "system" wndproc.
        unsafe { RegisterClassExW(&wc) };

        // SAFETY: Creating a message-only window with the registered class.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(h_inst.into()),
                None,
            )
        }
        .expect("CreateWindowExW failed");

        let mut audio = AudioController::new();
        assert!(audio.initialize(hwnd));
        assert!(audio.is_initialized());

        let state = audio.get_volume_state();
        if state.ok {
            assert!((0..=100).contains(&state.volume_percent));
            // Zero-delta query does not modify system volume
            let zero_res = audio.adjust_volume_by_delta(0, false);
            assert!(zero_res.ok);
            assert_eq!(zero_res.volume_percent, state.volume_percent);
            assert_eq!(zero_res.muted, state.muted);
        }

        audio.handle_endpoint_changed_message();
        audio.shutdown();
        assert!(!audio.is_initialized());
        assert!(!audio.has_endpoint());

        // SAFETY: Cleaning up the test window, class, and COM apartment created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
            if com_ok {
                CoUninitialize();
            }
        }
    }
}
