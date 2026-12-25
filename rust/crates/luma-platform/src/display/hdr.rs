//! HDR SDR White Level backend (Windows DisplayConfig API).
//! Mirror of `src/display/hdr_backend.h` and `src/display/hdr_backend.cpp`.

use std::mem::size_of;

use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo,
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_SDR_WHITE_LEVEL,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID};

use luma_core::display::rules::{hdr_nits_to_percent, hdr_percent_to_nits};

const DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const DEVICE_INFO_SET_SDR_WHITE_LEVEL: i32 = 0xFFFFFFEEu32 as i32;
const ADVANCED_COLOR_MODE_HDR: u32 = 2;
const DISPLAYCONFIG_COLOR_ENCODING_RGB: u32 = 0;

#[repr(C)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
    color_encoding: u32,
    bits_per_color_channel: u32,
    active_color_mode: u32,
}

#[repr(C)]
struct SetSdrWhiteLevelPacket {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    sdr_white_level: u32,
    final_value: u8,
}

fn apply_sdr_white_nits(adapter_id: LUID, target_id: u32, nits: i32) -> i32 {
    let pkt = SetSdrWhiteLevelPacket {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(DEVICE_INFO_SET_SDR_WHITE_LEVEL),
            size: size_of::<SetSdrWhiteLevelPacket>() as u32,
            adapterId: adapter_id,
            id: target_id,
        },
        sdr_white_level: (nits as u32) * 1000 / 80,
        final_value: 1,
    };
    // SAFETY: `pkt.header.size` and `r#type` match `SetSdrWhiteLevelPacket`.
    unsafe { DisplayConfigSetDeviceInfo(&pkt.header) }
}

#[derive(Debug)]
pub struct HdrSdrBackend;

impl HdrSdrBackend {
    pub fn probe_hdr_active_and_brightness(adapter_id: LUID, target_id: u32) -> Option<i32> {
        if adapter_id.LowPart == 0 && adapter_id.HighPart == 0 && target_id == 0 {
            return None;
        }

        let mut sdr_info = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
        sdr_info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
        sdr_info.header.size = size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32;
        sdr_info.header.adapterId = adapter_id;
        sdr_info.header.id = target_id;
        // SAFETY: `sdr_info.header.size` and `r#type` match `DISPLAYCONFIG_SDR_WHITE_LEVEL`.
        if unsafe { DisplayConfigGetDeviceInfo(&mut sdr_info.header) } != ERROR_SUCCESS.0 as i32 {
            return None;
        }
        let current_nits = (sdr_info.SDRWhiteLevel * 80 / 1000) as i32;

        let mut hdr_active = false;

        // Prefer Win11 24H2+ GET_ADVANCED_COLOR_INFO_2 (distinguishes real HDR from WCG/ACM)
        let mut info2 = AdvancedColorInfo2 {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_TYPE(DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2),
                size: size_of::<AdvancedColorInfo2>() as u32,
                adapterId: adapter_id,
                id: target_id,
            },
            flags: 0,
            color_encoding: DISPLAYCONFIG_COLOR_ENCODING_RGB,
            bits_per_color_channel: 0,
            active_color_mode: 0,
        };
        // SAFETY: `info2.header.size` and `r#type` match `AdvancedColorInfo2`.
        if unsafe { DisplayConfigGetDeviceInfo(&mut info2.header) } == ERROR_SUCCESS.0 as i32 {
            hdr_active = info2.active_color_mode == ADVANCED_COLOR_MODE_HDR;
        } else {
            // Fallback for older Windows 10/11 builds
            let mut info1 = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
            info1.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
            info1.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
            info1.header.adapterId = adapter_id;
            info1.header.id = target_id;
            // SAFETY: `info1.header.size` and `r#type` match `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO`.
            if unsafe { DisplayConfigGetDeviceInfo(&mut info1.header) } == ERROR_SUCCESS.0 as i32
                // SAFETY: `info1.Anonymous.value` is a plain `u32` bitfield view initialized by `DisplayConfigGetDeviceInfo`.
                && (unsafe { info1.Anonymous.value } & 0x2) != 0
            {
                hdr_active = true;
            }
        }

        if !hdr_active {
            return None;
        }

        Some(Self::nits_to_percent(current_nits))
    }

    pub fn set_brightness(adapter_id: LUID, target_id: u32, brightness_pct: i32) -> bool {
        let nits = Self::percent_to_nits(brightness_pct);
        apply_sdr_white_nits(adapter_id, target_id, nits) == ERROR_SUCCESS.0 as i32
    }

    /// Pure conversion helper: 80..480 nits (step 4) -> 0..100%.
    pub fn nits_to_percent(nits: i32) -> i32 {
        hdr_nits_to_percent(nits)
    }

    /// Pure conversion helper: 0..100% -> 80..480 nits (step 4).
    pub fn percent_to_nits(brightness_pct: i32) -> i32 {
        hdr_percent_to_nits(brightness_pct)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hdr_nits_percent_conversion() {
        assert_eq!(HdrSdrBackend::percent_to_nits(0), 80);
        assert_eq!(HdrSdrBackend::percent_to_nits(50), 280);
        assert_eq!(HdrSdrBackend::percent_to_nits(100), 480);
        assert_eq!(HdrSdrBackend::nits_to_percent(80), 0);
        assert_eq!(HdrSdrBackend::nits_to_percent(280), 50);
        assert_eq!(HdrSdrBackend::nits_to_percent(480), 100);
        assert_eq!(HdrSdrBackend::nits_to_percent(40), 0);
        assert_eq!(HdrSdrBackend::nits_to_percent(600), 100);
    }
}
