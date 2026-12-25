//! DDC/CI external monitor brightness backend.
//! Mirror of `src/display/ddcci_backend.h`.

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::HANDLE;

use crate::display::display_topology::{DisplayDeviceEntry, DisplayTargetInfo};

#[derive(Debug, Clone)]
pub struct DdcMonitorState {
    pub h_physical: HANDLE,
    pub min_val: u32,
    pub max_val: u32,
    pub vcp_code: u8,
    pub use_vcp_fallback: bool,
    pub model_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhysicalMonitorCandidate {
    pub gdi_name: String,
    pub index_on_hmonitor: usize,
    pub description: String,
    pub duplicate_description_on_hmonitor: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MatchedMonitorBinding {
    pub device_key: String,
    pub match_method: String,
}

/// Pure 3-tier physical monitor matching algorithm (adapted from Twinkle Tray's node-ddcci).
pub fn match_physical_monitors_to_targets(
    _physicals: &[PhysicalMonitorCandidate],
    _targets: &[DisplayTargetInfo],
    _display_devices: &[DisplayDeviceEntry],
) -> Vec<Option<MatchedMonitorBinding>> {
    todo!("port MatchPhysicalMonitorsToTargets")
}

#[derive(Default)]
pub struct DdcCiBackend {
    monitors: HashMap<String, DdcMonitorState>,
}

impl DdcCiBackend {
    pub const MAX_RETRIES: i32 = 3;
    pub const RETRY_DELAY_MS: u32 = 50;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.monitors.clear();
    }

    pub fn enumerate_and_probe(
        &mut self,
        _targets: &[DisplayTargetInfo],
        _skip_monitor_ids: &HashSet<String>,
    ) -> HashMap<String, i32> {
        todo!("port DdcCiBackend::EnumerateAndProbe")
    }

    pub fn get_brightness(&mut self, _monitor_id: &str) -> Option<i32> {
        todo!("port DdcCiBackend::GetBrightness")
    }

    pub fn set_brightness(&mut self, _monitor_id: &str, _brightness: i32) -> bool {
        todo!("port DdcCiBackend::SetBrightness")
    }

    pub fn is_transient_ddc_error(_error_code: u32) -> bool {
        todo!("port DdcCiBackend::IsTransientDdcError")
    }

    pub fn is_invalid_handle_ddc_error(_error_code: u32) -> bool {
        todo!("port DdcCiBackend::IsInvalidHandleDdcError")
    }

    pub fn should_prefer_low_level_vcp(_model_id: &str) -> bool {
        todo!("port DdcCiBackend::ShouldPreferLowLevelVcp")
    }

    pub fn candidate_brightness_vcp_codes(_model_id: &str) -> Vec<u8> {
        todo!("port DdcCiBackend::CandidateBrightnessVcpCodes")
    }
}

impl Drop for DdcCiBackend {
    fn drop(&mut self) {
        // Physical handles will be destroyed cleanly once implemented.
    }
}
