//! DDC/CI external monitor brightness backend.
//! Mirror of `src/display/ddcci_backend.h` and `src/display/ddcci_backend.cpp`.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use windows::core::BOOL;
use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitor, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, SetMonitorBrightness,
    SetVCPFeature, PHYSICAL_MONITOR,
};
use windows::Win32::Foundation::{GetLastError, SetLastError, ERROR_SUCCESS, HANDLE, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW};
use windows::Win32::System::Threading::Sleep;

use crate::core::types::clamp_brightness;
use crate::display::display_topology::{
    wide_buf_to_string, DisplayDeviceEntry, DisplayTargetInfo, DisplayTopology,
};

const VCP_LUMINANCE: u8 = 0x10;
const VCP_BRIGHTNESS: u8 = 0x13;
const VCP_BACKLIGHT_WHITE: u8 = 0x6B;

// Win32 DDC/CI / MCA error codes (winerror.h)
const ERR_GRAPHICS_I2C_TRANSMIT: u32 = 0xC026_2582;
const ERR_GRAPHICS_I2C_RECEIVE: u32 = 0xC026_2583;
const ERR_GRAPHICS_DDCCI_INVALID_TIMING: u32 = 0xC026_2586;
const ERR_GRAPHICS_DDCCI_INVALID_COMMAND: u32 = 0xC026_2589;
const ERR_GRAPHICS_DDCCI_INVALID_LENGTH: u32 = 0xC026_258A;
const ERR_GRAPHICS_DDCCI_INVALID_CHECKSUM: u32 = 0xC026_258B;
const ERR_GRAPHICS_INVALID_PHYSICAL_HANDLE: u32 = 0xC026_258C;
const ERR_GRAPHICS_MONITOR_NO_LONGER_EXISTS: u32 = 0xC026_258D;

fn scale_to_percent(cur: u32, min_v: u32, max_v: u32) -> i32 {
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

fn scale_from_percent(pct: i32, min_v: u32, max_v: u32) -> u32 {
    if max_v <= min_v {
        return min_v;
    }
    let clamped = clamp_brightness(pct, 0, 100);
    let ratio = clamped as f64 / 100.0;
    min_v + (ratio * (max_v - min_v) as f64).round() as u32
}

fn try_ddcci_operation<F>(mut op: F, max_attempts: i32, retry_delay_ms: u32) -> (bool, u32)
where
    F: FnMut() -> bool,
{
    let mut last_error = ERROR_SUCCESS.0;
    for attempt in 0..max_attempts {
        if attempt > 0 {
            unsafe { Sleep(retry_delay_ms) };
        }
        unsafe { SetLastError(ERROR_SUCCESS) };
        if op() {
            return (true, ERROR_SUCCESS.0);
        }
        last_error = unsafe { GetLastError().0 };
        if !DdcCiBackend::is_transient_ddc_error(last_error) {
            return (false, last_error);
        }
    }
    (false, last_error)
}

struct EnumHMonEntry {
    h_monitor: HMONITOR,
    gdi_name: String,
}

unsafe extern "system" fn enum_monitors_callback(
    h_mon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    l_param: LPARAM,
) -> BOOL {
    let list = &mut *(l_param.0 as *mut Vec<EnumHMonEntry>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(h_mon, &mut mi.monitorInfo).as_bool() {
        list.push(EnumHMonEntry {
            h_monitor: h_mon,
            gdi_name: wide_buf_to_string(&mi.szDevice),
        });
    }
    BOOL::from(true)
}

struct AcquiredPhysicalHandle {
    candidate: PhysicalMonitorCandidate,
    h_physical: HANDLE,
}

fn acquire_all_physical_handles() -> (Vec<AcquiredPhysicalHandle>, bool) {
    let mut saw_null_handle = false;
    let mut hmons: Vec<EnumHMonEntry> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitors_callback),
            LPARAM(&mut hmons as *mut Vec<EnumHMonEntry> as isize),
        );
    }

    let mut acquired = Vec::new();
    for hm in hmons {
        let mut num_physical: u32 = 0;
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hm.h_monitor, &mut num_physical) }
            .is_err()
            || num_physical == 0
        {
            continue;
        }
        let mut phys = vec![PHYSICAL_MONITOR::default(); num_physical as usize];
        if unsafe { GetPhysicalMonitorsFromHMONITOR(hm.h_monitor, &mut phys) }.is_err() {
            continue;
        }

        // Count duplicate descriptions on this HMONITOR for unambiguous Tier 1 matching
        let mut desc_counts: HashMap<String, usize> = HashMap::new();
        for p in &phys {
            let h_phys = p.hPhysicalMonitor;
            let desc_buf = p.szPhysicalMonitorDescription;
            if h_phys.is_invalid() || h_phys.0.is_null() {
                saw_null_handle = true;
            }
            let desc = wide_buf_to_string(&desc_buf);
            if !desc.is_empty() {
                *desc_counts.entry(desc).or_insert(0) += 1;
            }
        }

        for (i, p) in phys.into_iter().enumerate() {
            let h_phys = p.hPhysicalMonitor;
            let desc_buf = p.szPhysicalMonitorDescription;
            if h_phys.is_invalid() || h_phys.0.is_null() {
                continue;
            }
            let desc = wide_buf_to_string(&desc_buf);
            let duplicate = !desc.is_empty() && desc_counts.get(&desc).copied().unwrap_or(0) > 1;
            acquired.push(AcquiredPhysicalHandle {
                candidate: PhysicalMonitorCandidate {
                    gdi_name: hm.gdi_name.clone(),
                    index_on_hmonitor: i,
                    description: desc,
                    duplicate_description_on_hmonitor: duplicate,
                },
                h_physical: h_phys,
            });
        }
    }

    (acquired, saw_null_handle)
}

fn destroy_acquired_handles(handles: &mut [AcquiredPhysicalHandle]) {
    for h in handles.iter_mut() {
        if !h.h_physical.is_invalid() && !h.h_physical.0.is_null() {
            unsafe {
                let _ = DestroyPhysicalMonitor(h.h_physical);
            }
            h.h_physical = HANDLE::default();
        }
    }
}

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
    physicals: &[PhysicalMonitorCandidate],
    targets: &[DisplayTargetInfo],
    display_devices: &[DisplayDeviceEntry],
) -> Vec<Option<MatchedMonitorBinding>> {
    let mut results: Vec<Option<MatchedMonitorBinding>> = vec![None; physicals.len()];
    let mut claimed_device_keys: HashSet<String> = HashSet::new();

    for (idx, phys) in physicals.iter().enumerate() {
        // Tier 1: Unambiguous physical description match against QueryDisplayConfig friendly_name
        if !phys.description.is_empty() && !phys.duplicate_description_on_hmonitor {
            let mut matched_target: Option<&DisplayTargetInfo> = None;
            let mut match_count: usize = 0;
            for t in targets {
                if t.gdi_device_name == phys.gdi_name && t.friendly_name == phys.description {
                    matched_target = Some(t);
                    match_count += 1;
                }
            }
            if match_count == 1 {
                if let Some(t) = matched_target {
                    if !t.device_key.is_empty() && !claimed_device_keys.contains(&t.device_key) {
                        claimed_device_keys.insert(t.device_key.clone());
                        results[idx] = Some(MatchedMonitorBinding {
                            device_key: t.device_key.clone(),
                            match_method: "description".to_string(),
                        });
                        continue;
                    }
                }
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
                        if !t.device_key.is_empty() && !claimed_device_keys.contains(&t.device_key) {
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
        for state in self.monitors.values_mut() {
            if !state.h_physical.is_invalid() && !state.h_physical.0.is_null() {
                unsafe {
                    let _ = DestroyPhysicalMonitor(state.h_physical);
                }
                state.h_physical = HANDLE::default();
            }
        }
        self.monitors.clear();
    }

    pub fn enumerate_and_probe(
        &mut self,
        targets: &[DisplayTargetInfo],
        skip_monitor_ids: &HashSet<String>,
    ) -> HashMap<String, i32> {
        self.clear();
        let mut discovered_brightness = HashMap::new();
        if targets.is_empty() {
            return discovered_brightness;
        }

        let (mut acquired, saw_null_handle) = acquire_all_physical_handles();
        if saw_null_handle {
            // Twinkle Tray retry pattern for transient NULL physical handles after plug/wake
            destroy_acquired_handles(&mut acquired);
            unsafe { Sleep(200) };
            let (retried, _) = acquire_all_physical_handles();
            acquired = retried;
        }

        if acquired.is_empty() {
            return discovered_brightness;
        }

        let display_devices = DisplayTopology::enumerate_display_devices();
        let candidates: Vec<PhysicalMonitorCandidate> =
            acquired.iter().map(|item| item.candidate.clone()).collect();
        let bindings = match_physical_monitors_to_targets(&candidates, targets, &display_devices);

        let mut target_by_key: HashMap<String, &DisplayTargetInfo> = HashMap::new();
        for t in targets {
            if !t.device_key.is_empty() {
                target_by_key.insert(t.device_key.clone(), t);
            }
        }

        for (i, item) in acquired.iter_mut().enumerate() {
            let h_phys = item.h_physical;
            item.h_physical = HANDLE::default(); // Ownership transferred or destroyed below

            if h_phys.is_invalid() || h_phys.0.is_null() {
                continue;
            }

            let Some(binding) = &bindings[i] else {
                unsafe {
                    let _ = DestroyPhysicalMonitor(h_phys);
                }
                continue;
            };

            let target = target_by_key.get(&binding.device_key).copied().or_else(|| {
                // Fallback when QueryDisplayConfig failed and target used gdiDeviceName as deviceKey
                let norm_gdi = DisplayTopology::normalize_device_key(&item.candidate.gdi_name);
                target_by_key.get(&norm_gdi).copied()
            });

            let Some(target) = target else {
                unsafe {
                    let _ = DestroyPhysicalMonitor(h_phys);
                }
                continue;
            };

            if target.is_internal
                || skip_monitor_ids.contains(&target.id)
                || self.monitors.contains_key(&target.id)
            {
                unsafe {
                    let _ = DestroyPhysicalMonitor(h_phys);
                }
                continue;
            }

            let model_id = DisplayTopology::extract_model_id(if !target.device_path.is_empty() {
                &target.device_path
            } else {
                &target.device_key
            });
            let vcp_codes = Self::candidate_brightness_vcp_codes(&model_id);
            let prefer_low_level_first = Self::should_prefer_low_level_vcp(&model_id);

            let mut chosen_state = DdcMonitorState {
                h_physical: HANDLE::default(),
                min_val: 0,
                max_val: 100,
                vcp_code: VCP_LUMINANCE,
                use_vcp_fallback: false,
                model_id,
            };
            let mut supported = false;
            let mut initial_brightness = 50;

            // 1. Try High-Level brightness API unless model rule specifies a non-0x10 VCP code first
            if !prefer_low_level_first {
                let mut min_b: u32 = 0;
                let mut cur_b: u32 = 0;
                let mut max_b: u32 = 0;
                let (hl_ok, _) = try_ddcci_operation(
                    || unsafe {
                        GetMonitorBrightness(h_phys, &mut min_b, &mut cur_b, &mut max_b) != 0
                    },
                    Self::MAX_RETRIES,
                    Self::RETRY_DELAY_MS,
                );
                if hl_ok && max_b > min_b {
                    chosen_state.h_physical = h_phys;
                    chosen_state.min_val = min_b;
                    chosen_state.max_val = max_b;
                    chosen_state.vcp_code = VCP_LUMINANCE;
                    chosen_state.use_vcp_fallback = false;
                    initial_brightness = scale_to_percent(cur_b, min_b, max_b);
                    supported = true;
                }
            }

            // 2. Try Low-Level VCP codes (0x10 Luminance, 0x13 Brightness, 0x6B Backlight White)
            if !supported {
                for &code in &vcp_codes {
                    let mut cur_b: u32 = 0;
                    let mut max_b: u32 = 0;
                    let (vcp_ok, _) = try_ddcci_operation(
                        || unsafe {
                            GetVCPFeatureAndVCPFeatureReply(
                                h_phys,
                                code,
                                None,
                                &mut cur_b,
                                Some(&mut max_b),
                            ) != 0
                        },
                        Self::MAX_RETRIES,
                        Self::RETRY_DELAY_MS,
                    );
                    if vcp_ok && max_b > 0 {
                        chosen_state.h_physical = h_phys;
                        chosen_state.min_val = 0;
                        chosen_state.max_val = max_b;
                        chosen_state.vcp_code = code;
                        chosen_state.use_vcp_fallback = true;
                        initial_brightness = scale_to_percent(cur_b, 0, max_b);
                        supported = true;
                        break;
                    }
                }
            }

            if supported {
                self.monitors.insert(target.id.clone(), chosen_state);
                discovered_brightness.insert(target.id.clone(), initial_brightness);
            } else {
                unsafe {
                    let _ = DestroyPhysicalMonitor(h_phys);
                }
            }
        }

        discovered_brightness
    }

    pub fn get_brightness(&mut self, monitor_id: &str) -> Option<i32> {
        let state = self.monitors.get_mut(monitor_id)?;
        if state.h_physical.is_invalid() || state.h_physical.0.is_null() {
            return None;
        }
        let h_phys = state.h_physical;

        if !state.use_vcp_fallback {
            let mut min_b: u32 = 0;
            let mut cur_b: u32 = 0;
            let mut max_b: u32 = 0;
            let (ok, _) = try_ddcci_operation(
                || unsafe { GetMonitorBrightness(h_phys, &mut min_b, &mut cur_b, &mut max_b) != 0 },
                Self::MAX_RETRIES,
                Self::RETRY_DELAY_MS,
            );
            if ok && max_b > min_b {
                state.min_val = min_b;
                state.max_val = max_b;
                return Some(scale_to_percent(cur_b, min_b, max_b));
            }
            return None;
        }

        let code = state.vcp_code;
        let mut cur_b: u32 = 0;
        let mut max_b: u32 = 0;
        let (ok, _) = try_ddcci_operation(
            || unsafe {
                GetVCPFeatureAndVCPFeatureReply(h_phys, code, None, &mut cur_b, Some(&mut max_b))
                    != 0
            },
            Self::MAX_RETRIES,
            Self::RETRY_DELAY_MS,
        );
        if ok && max_b > 0 {
            state.min_val = 0;
            state.max_val = max_b;
            return Some(scale_to_percent(cur_b, 0, max_b));
        }
        None
    }

    pub fn set_brightness(&mut self, monitor_id: &str, brightness: i32) -> bool {
        let Some(state) = self.monitors.get_mut(monitor_id) else {
            return false;
        };
        if state.h_physical.is_invalid() || state.h_physical.0.is_null() {
            return false;
        }

        let h_phys = state.h_physical;
        let raw = scale_from_percent(brightness, state.min_val, state.max_val);

        if !state.use_vcp_fallback {
            let (hl_ok, last_err) = try_ddcci_operation(
                || unsafe { SetMonitorBrightness(h_phys, raw) != 0 },
                Self::MAX_RETRIES,
                Self::RETRY_DELAY_MS,
            );
            if hl_ok {
                return true;
            }

            // If High-Level failed for a non-disconnect reason, fall back to Low-Level VCP candidates (0x10/0x13/0x6B)
            if !Self::is_invalid_handle_ddc_error(last_err) {
                for code in Self::candidate_brightness_vcp_codes(&state.model_id) {
                    let mut cur_b: u32 = 0;
                    let mut max_b: u32 = 0;
                    let (probe_ok, _) = try_ddcci_operation(
                        || unsafe {
                            GetVCPFeatureAndVCPFeatureReply(
                                h_phys,
                                code,
                                None,
                                &mut cur_b,
                                Some(&mut max_b),
                            ) != 0
                        },
                        Self::MAX_RETRIES,
                        Self::RETRY_DELAY_MS,
                    );
                    if probe_ok && max_b > 0 {
                        let vcp_raw = scale_from_percent(brightness, 0, max_b);
                        let (set_ok, _) = try_ddcci_operation(
                            || unsafe { SetVCPFeature(h_phys, code, vcp_raw) != 0 },
                            Self::MAX_RETRIES,
                            Self::RETRY_DELAY_MS,
                        );
                        if set_ok {
                            state.vcp_code = code;
                            state.min_val = 0;
                            state.max_val = max_b;
                            state.use_vcp_fallback = true;
                            return true;
                        }
                    }
                }
            }
            return false;
        }

        let code = state.vcp_code;
        let (ok, _) = try_ddcci_operation(
            || unsafe { SetVCPFeature(h_phys, code, raw) != 0 },
            Self::MAX_RETRIES,
            Self::RETRY_DELAY_MS,
        );
        ok
    }

    pub fn is_transient_ddc_error(error_code: u32) -> bool {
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

    pub fn is_invalid_handle_ddc_error(error_code: u32) -> bool {
        error_code == ERR_GRAPHICS_INVALID_PHYSICAL_HANDLE
            || error_code == ERR_GRAPHICS_MONITOR_NO_LONGER_EXISTS
    }

    pub fn should_prefer_low_level_vcp(model_id: &str) -> bool {
        // Twinkle Tray monitor-rules.json ddcBrightnessCodes bypass High-Level SetMonitorBrightness
        matches!(model_id, "FUS087C" | "FUS06AB" | "SPT0ACD")
    }

    pub fn candidate_brightness_vcp_codes(model_id: &str) -> Vec<u8> {
        // Known monitor quirks from Twinkle Tray monitor-rules.json
        match model_id {
            "FUS087C" => vec![VCP_BACKLIGHT_WHITE, VCP_LUMINANCE, VCP_BRIGHTNESS],
            "FUS06AB" => vec![VCP_BRIGHTNESS, VCP_LUMINANCE, VCP_BACKLIGHT_WHITE],
            _ => vec![VCP_LUMINANCE, VCP_BRIGHTNESS, VCP_BACKLIGHT_WHITE],
        }
    }
}

impl Drop for DdcCiBackend {
    fn drop(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::LUID;

    #[test]
    fn test_twinkle_tray_external_monitor_matching_and_rules() {
        // 1. Tier 1: Unambiguous description match even if QueryDisplayConfig order differs
        {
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
                DisplayTargetInfo {
                    id: "id_lg".into(),
                    friendly_name: "LG UltraGear".into(),
                    gdi_device_name: r"\\.\DISPLAY1".into(),
                    device_path: String::new(),
                    device_key: r"\\?\display#gsm5b00#1".into(),
                    h_monitor: HMONITOR::default(),
                    adapter_id: LUID::default(),
                    target_id: 1,
                    is_internal: false,
                },
                DisplayTargetInfo {
                    id: "id_dell".into(),
                    friendly_name: "Dell U2723QE".into(),
                    gdi_device_name: r"\\.\DISPLAY1".into(),
                    device_path: String::new(),
                    device_key: r"\\?\display#del41d9#2".into(),
                    h_monitor: HMONITOR::default(),
                    adapter_id: LUID::default(),
                    target_id: 2,
                    is_internal: false,
                },
            ];
            let devs = vec![
                DisplayDeviceEntry {
                    adapter_name: r"\\.\DISPLAY1".into(),
                    device_name: r"\\.\DISPLAY1\Monitor0".into(),
                    device_id: String::new(),
                    device_key: r"\\?\display#gsm5b00#1".into(),
                },
                DisplayDeviceEntry {
                    adapter_name: r"\\.\DISPLAY1".into(),
                    device_name: r"\\.\DISPLAY1\Monitor1".into(),
                    device_id: String::new(),
                    device_key: r"\\?\display#del41d9#2".into(),
                },
            ];

            let matched = match_physical_monitors_to_targets(&phys, &targets, &devs);
            assert_eq!(matched.len(), 2);
            let m0 = matched[0].as_ref().unwrap();
            assert_eq!(m0.device_key, r"\\?\display#del41d9#2");
            assert_eq!(m0.match_method, "description");
            let m1 = matched[1].as_ref().unwrap();
            assert_eq!(m1.device_key, r"\\?\display#gsm5b00#1");
            assert_eq!(m1.match_method, "description");
        }

        // 2. Ambiguous duplicate descriptions -> Tier 2 (DISPLAY_DEVICE order)
        {
            let phys = vec![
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
            let targets = vec![
                DisplayTargetInfo {
                    id: "id_ext".into(),
                    friendly_name: "Generic PnP Monitor".into(),
                    gdi_device_name: r"\\.\DISPLAY1".into(),
                    device_path: String::new(),
                    device_key: r"\\?\display#del1234#ext".into(),
                    h_monitor: HMONITOR::default(),
                    adapter_id: LUID::default(),
                    target_id: 1,
                    is_internal: false,
                },
                DisplayTargetInfo {
                    id: "id_int".into(),
                    friendly_name: "Generic PnP Monitor".into(),
                    gdi_device_name: r"\\.\DISPLAY1".into(),
                    device_path: String::new(),
                    device_key: r"\\?\display#boe08b4#int".into(),
                    h_monitor: HMONITOR::default(),
                    adapter_id: LUID::default(),
                    target_id: 2,
                    is_internal: true,
                },
            ];
            let devs = vec![
                DisplayDeviceEntry {
                    adapter_name: r"\\.\DISPLAY1".into(),
                    device_name: r"\\.\DISPLAY1\Monitor0".into(),
                    device_id: String::new(),
                    device_key: r"\\?\display#boe08b4#int".into(),
                },
                DisplayDeviceEntry {
                    adapter_name: r"\\.\DISPLAY1".into(),
                    device_name: r"\\.\DISPLAY1\Monitor1".into(),
                    device_id: String::new(),
                    device_key: r"\\?\display#del1234#ext".into(),
                },
            ];

            let matched = match_physical_monitors_to_targets(&phys, &targets, &devs);
            assert_eq!(matched.len(), 2);
            let m0 = matched[0].as_ref().unwrap();
            assert_eq!(m0.device_key, r"\\?\display#boe08b4#int");
            assert_eq!(m0.match_method, "display_device");
            let m1 = matched[1].as_ref().unwrap();
            assert_eq!(m1.device_key, r"\\?\display#del1234#ext");
            assert_eq!(m1.match_method, "display_device");
        }

        // 3. Tier 3: QueryDisplayConfig index fallback when EnumDisplayDevices has no entry
        {
            let phys = vec![PhysicalMonitorCandidate {
                gdi_name: r"\\.\DISPLAY2".into(),
                index_on_hmonitor: 0,
                description: String::new(),
                duplicate_description_on_hmonitor: false,
            }];
            let targets = vec![DisplayTargetInfo {
                id: "id_2".into(),
                friendly_name: "ASUS VG27A".into(),
                gdi_device_name: r"\\.\DISPLAY2".into(),
                device_path: String::new(),
                device_key: r"\\?\display#aus27a1#1".into(),
                h_monitor: HMONITOR::default(),
                adapter_id: LUID::default(),
                target_id: 3,
                is_internal: false,
            }];
            let matched = match_physical_monitors_to_targets(&phys, &targets, &[]);
            assert_eq!(matched.len(), 1);
            let m0 = matched[0].as_ref().unwrap();
            assert_eq!(m0.device_key, r"\\?\display#aus27a1#1");
            assert_eq!(m0.match_method, "qdc_index");
        }

        // 4. VCP code candidate ordering & known monitor rules
        assert_eq!(
            DdcCiBackend::candidate_brightness_vcp_codes("DELA1B2"),
            vec![0x10, 0x13, 0x6B]
        );
        assert_eq!(
            DdcCiBackend::candidate_brightness_vcp_codes("FUS087C")[0],
            0x6B
        );
        assert_eq!(
            DdcCiBackend::candidate_brightness_vcp_codes("FUS06AB")[0],
            0x13
        );
        assert!(DdcCiBackend::should_prefer_low_level_vcp("FUS087C"));
        assert!(DdcCiBackend::should_prefer_low_level_vcp("FUS06AB"));
        assert!(DdcCiBackend::should_prefer_low_level_vcp("SPT0ACD"));
        assert!(!DdcCiBackend::should_prefer_low_level_vcp("DELA1B2"));

        // 5. Transient vs permanent DDC error classification
        assert!(DdcCiBackend::is_transient_ddc_error(0xC026_2582)); // I2C transmit
        assert!(DdcCiBackend::is_transient_ddc_error(0xC026_2583)); // I2C receive
        assert!(DdcCiBackend::is_transient_ddc_error(0xC026_258B)); // invalid checksum
        assert!(!DdcCiBackend::is_transient_ddc_error(0xC026_2580)); // I2C not supported
        assert!(!DdcCiBackend::is_transient_ddc_error(0xC026_2584)); // VCP unsupported
        assert!(DdcCiBackend::is_invalid_handle_ddc_error(0xC026_258C));
        assert!(DdcCiBackend::is_invalid_handle_ddc_error(0xC026_258D));
    }

    #[test]
    fn test_ddcci_live_probe_sanity() {
        let displays = DisplayTopology::enumerate_active_displays();
        let mut ddc = DdcCiBackend::new();
        let skip = HashSet::new();
        let probed = ddc.enumerate_and_probe(&displays, &skip);
        for (id, pct) in &probed {
            assert!(!id.is_empty());
            assert!((0..=100).contains(pct));
        }
        ddc.clear();
    }
}
