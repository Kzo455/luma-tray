//! Pure display domain rules: PNP/device-path normalization, WMI matching,
//! 3-tier DDC/CI monitor matching, VCP quirk tables, DDC error classification,
//! and HDR SDR White Level linear mapping.
//!
//! Zero Win32 dependencies — fully testable on any platform.

use std::collections::HashSet;

use crate::types::clamp_brightness;

// ---------------------------------------------------------------------------
// DDC/CI VCP codes & Win32 MCA/DDC error codes
// ---------------------------------------------------------------------------

/// MCCS VCP code for Luminance (standard brightness).
pub const VCP_LUMINANCE: u8 = 0x10;
/// MCCS VCP code for Backlight Control / legacy Brightness.
pub const VCP_BRIGHTNESS: u8 = 0x13;
/// MCCS VCP code for Backlight Level White (used by some Fujitsu panels).
pub const VCP_BACKLIGHT_WHITE: u8 = 0x6B;

// Win32 DDC/CI / MCA error codes (`winerror.h`).
pub const ERR_GRAPHICS_I2C_TRANSMIT: u32 = 0xC026_2582;
pub const ERR_GRAPHICS_I2C_RECEIVE: u32 = 0xC026_2583;
pub const ERR_GRAPHICS_DDCCI_INVALID_TIMING: u32 = 0xC026_2586;
pub const ERR_GRAPHICS_DDCCI_INVALID_COMMAND: u32 = 0xC026_2589;
pub const ERR_GRAPHICS_DDCCI_INVALID_LENGTH: u32 = 0xC026_258A;
pub const ERR_GRAPHICS_DDCCI_INVALID_CHECKSUM: u32 = 0xC026_258B;
pub const ERR_GRAPHICS_INVALID_PHYSICAL_HANDLE: u32 = 0xC026_258C;
pub const ERR_GRAPHICS_MONITOR_NO_LONGER_EXISTS: u32 = 0xC026_258D;

/// Minimum HDR SDR white level in nits (maps to 0%).
pub const HDR_MIN_NITS: i32 = 80;
/// Maximum HDR SDR white level in nits (maps to 100%).
pub const HDR_MAX_NITS: i32 = 480;
/// Step size in nits per 1% HDR SDR white level.
pub const HDR_STEP_NITS: i32 = 4;

// ---------------------------------------------------------------------------
// Topology / PNP path normalization & WMI matching
// ---------------------------------------------------------------------------

/// Normalize a Win32 display device path or ID to a lowercase key truncated before `#{`.
pub fn normalize_device_key(device_path_or_id: &str) -> String {
    if device_path_or_id.is_empty() {
        return String::new();
    }
    let mut key = device_path_or_id.to_lowercase();
    if let Some(pos) = key.find("#{") {
        key.truncate(pos);
    }
    key
}

/// Extract the uppercase monitor model ID (segment between the first and second `#`).
pub fn extract_model_id(device_path_or_key: &str) -> String {
    let Some(first_hash) = device_path_or_key.find('#') else {
        return String::new();
    };
    let rest = &device_path_or_key[first_hash + 1..];
    let Some(rel_second_hash) = rest.find('#') else {
        return String::new();
    };
    if rel_second_hash == 0 {
        return String::new();
    }
    rest[..rel_second_hash].to_uppercase()
}

/// Normalize a WMI `InstanceName` or DisplayConfig `device_path` for exact PNP comparison.
///
/// When `strip_wmi_instance_suffix` is `true`, strips a trailing `_<digits>` instance
/// suffix (present only on WMI instance names, never on DisplayConfig device paths).
pub fn normalize_pnp_segment(raw: &str, strip_wmi_instance_suffix: bool) -> String {
    let mut s: String = raw
        .chars()
        .map(|ch| {
            let mapped = if ch == '#' { '\\' } else { ch };
            mapped.to_lowercase().next().unwrap_or(mapped)
        })
        .collect();

    if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    if let Some(brace_pos) = s.find(r"\{") {
        s.truncate(brace_pos);
    }
    while s.ends_with('\\') {
        s.pop();
    }
    if strip_wmi_instance_suffix && let Some(under_pos) = s.rfind('_') {
        let suffix = &s[under_pos + 1..];
        if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
            s.truncate(under_pos);
        }
    }
    s
}

/// Return `true` if a WMI `InstanceName` and a DisplayConfig `device_path` refer to the
/// exact same monitor instance (avoiding substring collisions such as `UID8` vs `UID80`).
pub fn matches_device_path(wmi_instance_name: &str, device_path: &str) -> bool {
    if wmi_instance_name.is_empty() || device_path.is_empty() {
        return false;
    }
    let norm_wmi = normalize_pnp_segment(wmi_instance_name, true);
    let norm_dev = normalize_pnp_segment(device_path, false);
    if norm_wmi.is_empty() || norm_dev.is_empty() {
        return false;
    }
    norm_wmi == norm_dev
}

// ---------------------------------------------------------------------------
// DDC/CI rules, scaling & error classification
// ---------------------------------------------------------------------------

/// Linearly scale a raw hardware brightness value in `min_v..=max_v` to `0..=100%`.
pub fn scale_to_percent(cur: u32, min_v: u32, max_v: u32) -> i32 {
    if max_v <= min_v {
        return 50;
    }
    if cur <= min_v {
        return 0;
    }
    if cur >= max_v {
        return 100;
    }
    let ratio = (cur - min_v) as f64 / (max_v - min_v) as f64;
    clamp_brightness((ratio * 100.0).round() as i32, 0, 100)
}

/// Linearly scale a percentage in `0..=100` to a raw hardware value in `min_v..=max_v`.
pub fn scale_from_percent(pct: i32, min_v: u32, max_v: u32) -> u32 {
    if max_v <= min_v {
        return min_v;
    }
    let clamped = clamp_brightness(pct, 0, 100);
    let ratio = clamped as f64 / 100.0;
    min_v + (ratio * (max_v - min_v) as f64).round() as u32
}

/// Classify transient DDC/CI errors that are worth retrying.
pub const fn is_transient_ddc_error(error_code: u32) -> bool {
    matches!(
        error_code,
        ERR_GRAPHICS_I2C_TRANSMIT
            | ERR_GRAPHICS_I2C_RECEIVE
            | ERR_GRAPHICS_DDCCI_INVALID_TIMING
            | ERR_GRAPHICS_DDCCI_INVALID_COMMAND
            | ERR_GRAPHICS_DDCCI_INVALID_LENGTH
            | ERR_GRAPHICS_DDCCI_INVALID_CHECKSUM
    )
}

/// Classify DDC/CI errors indicating the physical monitor handle is no longer valid.
pub const fn is_invalid_handle_ddc_error(error_code: u32) -> bool {
    error_code == ERR_GRAPHICS_INVALID_PHYSICAL_HANDLE
        || error_code == ERR_GRAPHICS_MONITOR_NO_LONGER_EXISTS
}

/// Return `true` for monitor models that should bypass High-Level `SetMonitorBrightness`
/// and use low-level VCP codes first (adapted from Twinkle Tray's `monitor-rules.json`).
pub fn should_prefer_low_level_vcp(model_id: &str) -> bool {
    matches!(model_id, "FUS087C" | "FUS06AB" | "SPT0ACD")
}

/// Return the ordered brightness VCP code candidates for a monitor model ID.
pub fn candidate_brightness_vcp_codes(model_id: &str) -> [u8; 3] {
    match model_id {
        "FUS087C" => [VCP_BACKLIGHT_WHITE, VCP_LUMINANCE, VCP_BRIGHTNESS],
        "FUS06AB" => [VCP_BRIGHTNESS, VCP_LUMINANCE, VCP_BACKLIGHT_WHITE],
        _ => [VCP_LUMINANCE, VCP_BRIGHTNESS, VCP_BACKLIGHT_WHITE],
    }
}

// ---------------------------------------------------------------------------
// 3-tier DDC/CI physical monitor matching
// ---------------------------------------------------------------------------

/// Pure descriptor of a physical monitor returned by `GetPhysicalMonitorsFromHMONITOR`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PhysicalMonitorCandidate {
    pub gdi_name: String,
    pub index_on_hmonitor: usize,
    pub description: String,
    pub duplicate_description_on_hmonitor: bool,
}

/// Pure descriptor of an active `QueryDisplayConfig` target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetCandidate {
    pub friendly_name: String,
    pub gdi_device_name: String,
    pub device_key: String,
}

/// Pure descriptor of an `EnumDisplayDevicesW` monitor entry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceEntryCandidate {
    pub adapter_name: String,
    pub device_key: String,
}

/// Result of matching a physical monitor handle to a `QueryDisplayConfig` target.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MatchedMonitorBinding {
    pub device_key: String,
    pub match_method: String,
}

/// Pure 3-tier physical monitor matching algorithm (adapted from Twinkle Tray's `node-ddcci`):
///
/// 1. `description` — unambiguous `szPhysicalMonitorDescription` == `friendly_name` on the same GDI adapter.
/// 2. `display_device` — positional index match against `EnumDisplayDevicesW` order on the same adapter.
/// 3. `qdc_index` — positional index fallback against `QueryDisplayConfig` target order on the same GDI adapter.
pub fn match_physical_monitors(
    physicals: &[PhysicalMonitorCandidate],
    targets: &[TargetCandidate],
    display_devices: &[DeviceEntryCandidate],
) -> Vec<Option<MatchedMonitorBinding>> {
    let mut results: Vec<Option<MatchedMonitorBinding>> = vec![None; physicals.len()];
    let mut claimed_device_keys: HashSet<String> = HashSet::new();

    for (idx, phys) in physicals.iter().enumerate() {
        // Tier 1: Unambiguous physical description match against QueryDisplayConfig friendly_name
        if !phys.description.is_empty() && !phys.duplicate_description_on_hmonitor {
            let mut matched_target: Option<&TargetCandidate> = None;
            let mut match_count: usize = 0;
            for t in targets {
                if t.gdi_device_name == phys.gdi_name && t.friendly_name == phys.description {
                    matched_target = Some(t);
                    match_count += 1;
                }
            }
            if match_count == 1
                && let Some(t) = matched_target
                && !t.device_key.is_empty()
                && !claimed_device_keys.contains(&t.device_key)
            {
                claimed_device_keys.insert(t.device_key.clone());
                results[idx] = Some(MatchedMonitorBinding {
                    device_key: t.device_key.clone(),
                    match_method: "description".to_string(),
                });
                continue;
            }
        }

        // Tier 2: EnumDisplayDevices enumeration order fallback on the same adapter
        {
            let mut found_count: usize = 0;
            let mut resolved = false;
            for dev in display_devices {
                if dev.adapter_name == phys.gdi_name {
                    if found_count == phys.index_on_hmonitor {
                        if !dev.device_key.is_empty()
                            && !claimed_device_keys.contains(&dev.device_key)
                        {
                            claimed_device_keys.insert(dev.device_key.clone());
                            results[idx] = Some(MatchedMonitorBinding {
                                device_key: dev.device_key.clone(),
                                match_method: "display_device".to_string(),
                            });
                            resolved = true;
                        }
                        break;
                    }
                    found_count += 1;
                }
            }
            if resolved {
                continue;
            }
        }

        // Tier 3: QueryDisplayConfig positional fallback on the same gdi_device_name
        {
            let mut found_count: usize = 0;
            for t in targets {
                if t.gdi_device_name == phys.gdi_name {
                    if found_count == phys.index_on_hmonitor {
                        if !t.device_key.is_empty() && !claimed_device_keys.contains(&t.device_key)
                        {
                            claimed_device_keys.insert(t.device_key.clone());
                            results[idx] = Some(MatchedMonitorBinding {
                                device_key: t.device_key.clone(),
                                match_method: "qdc_index".to_string(),
                            });
                        }
                        break;
                    }
                    found_count += 1;
                }
            }
        }
    }

    results
}

// ---------------------------------------------------------------------------
// HDR SDR White Level linear mapping (80..=480 nits, step 4 <-> 0..=100%)
// ---------------------------------------------------------------------------

/// Convert HDR SDR white level in nits (`80..=480`, step 4) to `0..=100%`.
pub fn hdr_nits_to_percent(nits: i32) -> i32 {
    let clamped = nits.clamp(HDR_MIN_NITS, HDR_MAX_NITS);
    clamp_brightness(
        ((clamped - HDR_MIN_NITS) as f64 / HDR_STEP_NITS as f64).round() as i32,
        0,
        100,
    )
}

/// Convert brightness percentage (`0..=100%`) to HDR SDR white level in nits (`80..=480`, step 4).
pub fn hdr_percent_to_nits(brightness_pct: i32) -> i32 {
    let pct = clamp_brightness(brightness_pct, 0, 100);
    let mut nits = (HDR_MIN_NITS + pct * HDR_STEP_NITS).clamp(HDR_MIN_NITS, HDR_MAX_NITS);
    if nits % HDR_STEP_NITS != 0 {
        nits += HDR_STEP_NITS - (nits % HDR_STEP_NITS);
    }
    nits.clamp(HDR_MIN_NITS, HDR_MAX_NITS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CoreError;
    use crate::types::{BackendType, BrightnessBackend, Percent};
    use std::collections::HashMap;

    #[test]
    fn test_device_key_and_model_id() {
        assert_eq!(
            normalize_device_key(
                r"\\?\DISPLAY#DELA1B2#5&1A2B3C&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
            ),
            r"\\?\display#dela1b2#5&1a2b3c&0&uid4352"
        );
        assert_eq!(normalize_device_key(""), "");
        assert_eq!(
            extract_model_id(r"\\?\DISPLAY#FUS087C#5&1a2b&0&UID123#{guid}"),
            "FUS087C"
        );
        assert_eq!(extract_model_id(r"\\.\DISPLAY1"), "");
        assert_eq!(extract_model_id("DISPLAY##rest"), "");
    }

    #[test]
    fn test_wmi_pnp_normalization_and_matching() {
        assert!(matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8388688_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8388688_0",
            r"\\?\DISPLAY#DELA1B2#5&9999&0&UID1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        // Regression: no substring collision (UID8 vs UID80) and no _digits stripping on device_path
        assert!(!matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID80#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID8_1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!matches_device_path("", r"\\?\DISPLAY#BOE08B4#1"));
        assert!(!matches_device_path(r"DISPLAY\BOE08B4\1", ""));
    }

    #[test]
    fn test_ddcci_vcp_rules_and_error_classification() {
        assert_eq!(
            candidate_brightness_vcp_codes("DELA1B2"),
            [VCP_LUMINANCE, VCP_BRIGHTNESS, VCP_BACKLIGHT_WHITE]
        );
        assert_eq!(
            candidate_brightness_vcp_codes("FUS087C"),
            [VCP_BACKLIGHT_WHITE, VCP_LUMINANCE, VCP_BRIGHTNESS]
        );
        assert_eq!(
            candidate_brightness_vcp_codes("FUS06AB"),
            [VCP_BRIGHTNESS, VCP_LUMINANCE, VCP_BACKLIGHT_WHITE]
        );
        assert!(should_prefer_low_level_vcp("FUS087C"));
        assert!(should_prefer_low_level_vcp("FUS06AB"));
        assert!(should_prefer_low_level_vcp("SPT0ACD"));
        assert!(!should_prefer_low_level_vcp("DELA1B2"));

        assert!(is_transient_ddc_error(ERR_GRAPHICS_I2C_TRANSMIT));
        assert!(is_transient_ddc_error(ERR_GRAPHICS_I2C_RECEIVE));
        assert!(is_transient_ddc_error(ERR_GRAPHICS_DDCCI_INVALID_TIMING));
        assert!(is_transient_ddc_error(ERR_GRAPHICS_DDCCI_INVALID_COMMAND));
        assert!(is_transient_ddc_error(ERR_GRAPHICS_DDCCI_INVALID_LENGTH));
        assert!(is_transient_ddc_error(ERR_GRAPHICS_DDCCI_INVALID_CHECKSUM));
        assert!(!is_transient_ddc_error(0xC026_2580)); // I2C not supported
        assert!(!is_transient_ddc_error(0xC026_2584)); // VCP unsupported
        assert!(is_invalid_handle_ddc_error(
            ERR_GRAPHICS_INVALID_PHYSICAL_HANDLE
        ));
        assert!(is_invalid_handle_ddc_error(
            ERR_GRAPHICS_MONITOR_NO_LONGER_EXISTS
        ));
        assert!(!is_invalid_handle_ddc_error(ERR_GRAPHICS_I2C_TRANSMIT));
    }

    #[test]
    fn test_ddcci_scaling_round_trip() {
        assert_eq!(scale_to_percent(0, 0, 100), 0);
        assert_eq!(scale_to_percent(50, 0, 100), 50);
        assert_eq!(scale_to_percent(100, 0, 100), 100);
        assert_eq!(scale_to_percent(150, 100, 200), 50);
        assert_eq!(scale_to_percent(50, 100, 200), 0);
        assert_eq!(scale_to_percent(250, 100, 200), 100);
        assert_eq!(scale_to_percent(42, 10, 10), 50);

        assert_eq!(scale_from_percent(0, 100, 200), 100);
        assert_eq!(scale_from_percent(50, 100, 200), 150);
        assert_eq!(scale_from_percent(100, 100, 200), 200);
        assert_eq!(scale_from_percent(-10, 0, 100), 0);
        assert_eq!(scale_from_percent(150, 0, 100), 100);
        assert_eq!(scale_from_percent(50, 10, 10), 10);
    }

    #[test]
    fn test_match_physical_monitors_three_tiers() {
        // Tier 1: description match even when order differs
        let phys = vec![
            PhysicalMonitorCandidate {
                gdi_name: r"\\.\DISPLAY1".into(),
                index_on_hmonitor: 0,
                description: "Dell U2723QE".into(),
                duplicate_description_on_hmonitor: false,
            },
            PhysicalMonitorCandidate {
                gdi_name: r"\\.\DISPLAY1".into(),
                index_on_hmonitor: 1,
                description: "LG UltraGear".into(),
                duplicate_description_on_hmonitor: false,
            },
        ];
        let targets = vec![
            TargetCandidate {
                friendly_name: "LG UltraGear".into(),
                gdi_device_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#gsm5b00#1".into(),
            },
            TargetCandidate {
                friendly_name: "Dell U2723QE".into(),
                gdi_device_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#del41d9#2".into(),
            },
        ];
        let devs = vec![
            DeviceEntryCandidate {
                adapter_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#gsm5b00#1".into(),
            },
            DeviceEntryCandidate {
                adapter_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#del41d9#2".into(),
            },
        ];
        let matched = match_physical_monitors(&phys, &targets, &devs);
        assert_eq!(
            matched[0].as_ref().unwrap().device_key,
            r"\\?\display#del41d9#2"
        );
        assert_eq!(matched[0].as_ref().unwrap().match_method, "description");
        assert_eq!(
            matched[1].as_ref().unwrap().device_key,
            r"\\?\display#gsm5b00#1"
        );
        assert_eq!(matched[1].as_ref().unwrap().match_method, "description");

        // Tier 2: duplicate descriptions fall back to EnumDisplayDevices order
        let dup_phys = vec![
            PhysicalMonitorCandidate {
                gdi_name: r"\\.\DISPLAY1".into(),
                index_on_hmonitor: 0,
                description: "Generic PnP Monitor".into(),
                duplicate_description_on_hmonitor: true,
            },
            PhysicalMonitorCandidate {
                gdi_name: r"\\.\DISPLAY1".into(),
                index_on_hmonitor: 1,
                description: "Generic PnP Monitor".into(),
                duplicate_description_on_hmonitor: true,
            },
        ];
        let dup_targets = vec![
            TargetCandidate {
                friendly_name: "Generic PnP Monitor".into(),
                gdi_device_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#del1234#ext".into(),
            },
            TargetCandidate {
                friendly_name: "Generic PnP Monitor".into(),
                gdi_device_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#boe08b4#int".into(),
            },
        ];
        let dup_devs = vec![
            DeviceEntryCandidate {
                adapter_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#boe08b4#int".into(),
            },
            DeviceEntryCandidate {
                adapter_name: r"\\.\DISPLAY1".into(),
                device_key: r"\\?\display#del1234#ext".into(),
            },
        ];
        let matched2 = match_physical_monitors(&dup_phys, &dup_targets, &dup_devs);
        assert_eq!(
            matched2[0].as_ref().unwrap().device_key,
            r"\\?\display#boe08b4#int"
        );
        assert_eq!(matched2[0].as_ref().unwrap().match_method, "display_device");
        assert_eq!(
            matched2[1].as_ref().unwrap().device_key,
            r"\\?\display#del1234#ext"
        );
        assert_eq!(matched2[1].as_ref().unwrap().match_method, "display_device");

        // Tier 3: qdc_index fallback when EnumDisplayDevices has no entry
        let t3_phys = vec![PhysicalMonitorCandidate {
            gdi_name: r"\\.\DISPLAY2".into(),
            index_on_hmonitor: 0,
            description: String::new(),
            duplicate_description_on_hmonitor: false,
        }];
        let t3_targets = vec![TargetCandidate {
            friendly_name: "ASUS VG27A".into(),
            gdi_device_name: r"\\.\DISPLAY2".into(),
            device_key: r"\\?\display#aus27a1#1".into(),
        }];
        let matched3 = match_physical_monitors(&t3_phys, &t3_targets, &[]);
        assert_eq!(
            matched3[0].as_ref().unwrap().device_key,
            r"\\?\display#aus27a1#1"
        );
        assert_eq!(matched3[0].as_ref().unwrap().match_method, "qdc_index");
    }

    #[test]
    fn test_hdr_nits_percent_mapping() {
        assert_eq!(hdr_percent_to_nits(0), 80);
        assert_eq!(hdr_percent_to_nits(50), 280);
        assert_eq!(hdr_percent_to_nits(100), 480);
        assert_eq!(hdr_percent_to_nits(-5), 80);
        assert_eq!(hdr_percent_to_nits(120), 480);
        assert_eq!(hdr_nits_to_percent(80), 0);
        assert_eq!(hdr_nits_to_percent(280), 50);
        assert_eq!(hdr_nits_to_percent(480), 100);
        assert_eq!(hdr_nits_to_percent(40), 0);
        assert_eq!(hdr_nits_to_percent(600), 100);

        for pct in 0..=100 {
            let nits = hdr_percent_to_nits(pct);
            assert_eq!(nits % HDR_STEP_NITS, 0);
            assert!((HDR_MIN_NITS..=HDR_MAX_NITS).contains(&nits));
            assert_eq!(hdr_nits_to_percent(nits), pct);
        }
    }

    struct FakeBackend {
        kind: BackendType,
        values: HashMap<String, Percent>,
    }

    impl BrightnessBackend for FakeBackend {
        fn backend_type(&self) -> BackendType {
            self.kind
        }

        fn read_brightness(&mut self, monitor_id: &str) -> Result<Percent, CoreError> {
            self.values
                .get(monitor_id)
                .copied()
                .ok_or_else(|| CoreError::MonitorNotFound(monitor_id.to_string()))
        }

        fn write_brightness(&mut self, monitor_id: &str, value: Percent) -> Result<(), CoreError> {
            if self.values.contains_key(monitor_id) {
                self.values.insert(monitor_id.to_string(), value);
                Ok(())
            } else {
                Err(CoreError::MonitorNotFound(monitor_id.to_string()))
            }
        }
    }

    #[test]
    fn test_fake_brightness_backend_trait() {
        let mut fake = FakeBackend {
            kind: BackendType::DdcCi,
            values: HashMap::from([("EXT_1".to_string(), Percent::new_clamped(50))]),
        };
        assert_eq!(fake.backend_type(), BackendType::DdcCi);
        assert_eq!(fake.read_brightness("EXT_1").unwrap().get(), 50);
        fake.write_brightness("EXT_1", Percent::new_clamped(80))
            .unwrap();
        assert_eq!(fake.read_brightness("EXT_1").unwrap().get(), 80);
        assert!(fake.read_brightness("MISSING").is_err());
    }
}
