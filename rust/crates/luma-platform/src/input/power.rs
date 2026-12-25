//! Power broadcast listener (WM_POWERBROADCAST / display brightness changes / resume).
//! Direct port of `src/input/power_listener.h` and `src/input/power_listener.cpp`.

use std::fmt;
use std::ptr;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    PBT_POWERSETTINGCHANGE,
};
use windows::core::GUID;

use crate::types::clamp_brightness;

/// GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS: {8FFEE2C6-2D01-46BE-ADB9-398ADDC5B4FF}
const GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS: GUID =
    GUID::from_u128(0x8ffee2c6_2d01_46be_adb9_398addc5b4ff);

pub type BrightnessCallback = Box<dyn FnMut(i32)>;
pub type WakeCallback = Box<dyn FnMut()>;

#[derive(Default)]
pub struct PowerListener {
    brightness_notify: HPOWERNOTIFY,
    on_brightness: Option<BrightnessCallback>,
    on_wake: Option<WakeCallback>,
}

impl fmt::Debug for PowerListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PowerListener")
            .field("brightness_notify", &self.brightness_notify)
            .field("has_brightness_cb", &self.on_brightness.is_some())
            .field("has_wake_cb", &self.on_wake.is_some())
            .finish()
    }
}

impl Drop for PowerListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl PowerListener {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        hwnd: HWND,
        on_brightness: BrightnessCallback,
        on_wake: WakeCallback,
    ) -> bool {
        self.shutdown();
        self.on_brightness = Some(on_brightness);
        self.on_wake = Some(on_wake);

        if hwnd.0.is_null() {
            return false;
        }

        // SAFETY: `hwnd` is checked non-null and `GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS` is valid.
        let handle = unsafe {
            RegisterPowerSettingNotification(
                hwnd.into(),
                &GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        };
        match handle {
            Ok(h) if h.0 != 0 => {
                self.brightness_notify = h;
                true
            }
            _ => {
                self.brightness_notify = HPOWERNOTIFY::default();
                false
            }
        }
    }

    pub fn shutdown(&mut self) {
        if self.brightness_notify.0 != 0 {
            // SAFETY: `self.brightness_notify` was returned by RegisterPowerSettingNotification.
            unsafe {
                let _ = UnregisterPowerSettingNotification(self.brightness_notify);
            }
            self.brightness_notify = HPOWERNOTIFY::default();
        }
    }

    pub fn handle_power_broadcast(&mut self, wparam: WPARAM, lparam: LPARAM) -> bool {
        let wp = wparam.0 as u32;
        if wp == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
            // SAFETY: Windows sends a valid pointer to POWERBROADCAST_SETTING for PBT_POWERSETTINGCHANGE.
            let pbs = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
            if pbs.PowerSetting == GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS
                && pbs.DataLength as usize >= std::mem::size_of::<u32>()
            {
                // SAFETY: `DataLength >= size_of::<u32>()`; read_unaligned avoids alignment UB.
                let val = unsafe { ptr::read_unaligned(pbs.Data.as_ptr() as *const u32) };
                if let Some(cb) = self.on_brightness.as_mut() {
                    cb(clamp_brightness(val as i32, 0, 100));
                }
                return true;
            }
        } else if wp == PBT_APMRESUMEAUTOMATIC || wp == PBT_APMRESUMESUSPEND {
            if let Some(cb) = self.on_wake.as_mut() {
                cb();
            }
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn handle_power_broadcast_brightness_and_wake() {
        let last_brightness = Rc::new(Cell::new(-1));
        let wake_count = Rc::new(Cell::new(0));
        let lb = last_brightness.clone();
        let wc = wake_count.clone();

        let mut listener = PowerListener::new();
        listener.on_brightness = Some(Box::new(move |b| lb.set(b)));
        listener.on_wake = Some(Box::new(move || wc.set(wc.get() + 1)));

        #[repr(C)]
        struct SettingWithDword {
            guid: GUID,
            data_length: u32,
            data: u32,
        }

        let setting = SettingWithDword {
            guid: GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS,
            data_length: 4,
            data: 142, // clamped to 100
        };
        assert!(listener.handle_power_broadcast(
            WPARAM(PBT_POWERSETTINGCHANGE as usize),
            LPARAM(&setting as *const _ as isize),
        ));
        assert_eq!(last_brightness.get(), 100);

        assert!(
            listener.handle_power_broadcast(WPARAM(PBT_APMRESUMEAUTOMATIC as usize), LPARAM(0))
        );
        assert!(listener.handle_power_broadcast(WPARAM(PBT_APMRESUMESUSPEND as usize), LPARAM(0)));
        assert_eq!(wake_count.get(), 2);

        assert!(!listener.handle_power_broadcast(WPARAM(0xFFFF), LPARAM(0)));
    }
}
