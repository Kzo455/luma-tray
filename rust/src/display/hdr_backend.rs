//! HDR SDR White Level backend (Windows DisplayConfig API).
//! Mirror of `src/display/hdr_backend.h`.

use windows::Win32::Foundation::LUID;

pub struct HdrSdrBackend;

impl HdrSdrBackend {
    pub fn probe_hdr_active_and_brightness(_adapter_id: LUID, _target_id: u32) -> Option<i32> {
        todo!("port HdrSdrBackend::ProbeHdrActiveAndBrightness")
    }

    pub fn set_brightness(_adapter_id: LUID, _target_id: u32, _brightness_pct: i32) -> bool {
        todo!("port HdrSdrBackend::SetBrightness")
    }

    /// Pure conversion helper: 80..480 nits (step 4) -> 0..100%.
    pub fn nits_to_percent(_nits: i32) -> i32 {
        todo!("port HdrSdrBackend::NitsToPercent")
    }

    /// Pure conversion helper: 0..100% -> 80..480 nits (step 4).
    pub fn percent_to_nits(_brightness_pct: i32) -> i32 {
        todo!("port HdrSdrBackend::PercentToNits")
    }
}
