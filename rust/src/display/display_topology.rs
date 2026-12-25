//! Display topology enumeration via QueryDisplayConfig / EnumDisplayDevices.
//! Mirror of `src/display/display_topology.h`.

use windows::Win32::Devices::Display::DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Gdi::HMONITOR;

#[derive(Debug, Clone)]
pub struct DisplayTargetInfo {
    pub id: String,
    pub friendly_name: String,
    pub gdi_device_name: String,
    pub device_path: String,
    /// Normalized lowercase device_path up to "#{".
    pub device_key: String,
    pub h_monitor: HMONITOR,
    pub adapter_id: LUID,
    pub target_id: u32,
    pub is_internal: bool,
}

impl Default for DisplayTargetInfo {
    fn default() -> Self {
        Self {
            id: String::new(),
            friendly_name: String::new(),
            gdi_device_name: String::new(),
            device_path: String::new(),
            device_key: String::new(),
            h_monitor: HMONITOR::default(),
            adapter_id: LUID::default(),
            target_id: 0,
            is_internal: false,
        }
    }
}

unsafe impl Send for DisplayTargetInfo {}
unsafe impl Sync for DisplayTargetInfo {}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DisplayDeviceEntry {
    pub adapter_name: String, // e.g. "\\.\DISPLAY1"
    pub device_name: String,  // e.g. "\\.\DISPLAY1\Monitor0"
    pub device_id: String,    // e.g. "\\?\DISPLAY#DELA1B2#...#{GUID}"
    pub device_key: String,   // Normalized lowercase device_id up to "#{"
}

pub struct DisplayTopology;

impl DisplayTopology {
    pub fn enumerate_active_displays() -> Vec<DisplayTargetInfo> {
        todo!("port DisplayTopology::EnumerateActiveDisplays")
    }

    pub fn enumerate_display_devices() -> Vec<DisplayDeviceEntry> {
        todo!("port DisplayTopology::EnumerateDisplayDevices")
    }

    pub fn is_internal_output_technology(_tech: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
        todo!("port DisplayTopology::IsInternalOutputTechnology")
    }

    pub fn normalize_device_key(_device_path_or_id: &str) -> String {
        todo!("port DisplayTopology::NormalizeDeviceKey")
    }

    pub fn extract_model_id(_device_path_or_key: &str) -> String {
        todo!("port DisplayTopology::ExtractModelId")
    }
}
