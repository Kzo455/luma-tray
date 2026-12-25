//! WMI internal monitor brightness backend.
//! Mirror of `src/display/wmi_backend.h`.

use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::IWbemServices;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmiMonitorEntry {
    pub instance_name: String,
    pub current_brightness: i32,
}

impl Default for WmiMonitorEntry {
    fn default() -> Self {
        Self {
            instance_name: String::new(),
            current_brightness: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WmiMonitorNameEntry {
    pub instance_name: String,
    pub friendly_name: String,
}

#[derive(Default)]
pub struct WmiBackend {
    services: Option<IWbemServices>,
}

impl WmiBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_connected(&mut self) -> bool {
        todo!("port WmiBackend::EnsureConnected")
    }

    pub fn reset(&mut self) {
        self.services = None;
    }

    pub fn enumerate(&mut self) -> Vec<WmiMonitorEntry> {
        todo!("port WmiBackend::Enumerate")
    }

    pub fn enumerate_friendly_names(&mut self) -> Vec<WmiMonitorNameEntry> {
        todo!("port WmiBackend::EnumerateFriendlyNames")
    }

    pub fn get_brightness(&mut self, _instance_name: &str) -> Option<i32> {
        todo!("port WmiBackend::GetBrightness")
    }

    pub fn set_brightness(&mut self, _instance_name: &str, _brightness: i32) -> bool {
        todo!("port WmiBackend::SetBrightness")
    }

    pub fn matches_device_path(_wmi_instance_name: &str, _device_path: &str) -> bool {
        todo!("port WmiBackend::MatchesDevicePath")
    }

    pub fn decode_uint16_safearray(_v: &VARIANT) -> String {
        todo!("port WmiBackend::DecodeUint16SafeArray")
    }
}
