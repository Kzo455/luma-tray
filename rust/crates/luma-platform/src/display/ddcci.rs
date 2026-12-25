//! DDC/CI external monitor brightness backend.
//! Mirror of `src/display/ddcci_backend.h` and `src/display/ddcci_backend.cpp`.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitor, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    SetMonitorBrightness, SetVCPFeature,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, GetLastError, HANDLE, LPARAM, RECT, SetLastError};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Threading::Sleep;
use windows::core::BOOL;

use crate::display::topology::{DisplayDeviceEntry, DisplayTargetInfo, DisplayTopology};
use crate::types::{BackendType, Percent};
use crate::wide::from_wide_null;
use luma_core::CoreError;
use luma_core::display::rules::{
    DeviceEntryCandidate, TargetCandidate, VCP_LUMINANCE, match_physical_monitors,
    scale_from_percent, scale_to_percent,
};

pub use luma_core::display::rules::{MatchedMonitorBinding, PhysicalMonitorCandidate};

fn try_ddcci_operation<F>(mut op: F, max_attempts: i32, retry_delay_ms: u32) -> (bool, u32)
where
    F: FnMut() -> bool,
{
    let mut last_error = ERROR_SUCCESS.0;
    for attempt in 0..max_attempts {
        if attempt > 0 {
            // SAFETY: `Sleep` is safe to call on the display worker thread.
            unsafe { Sleep(retry_delay_ms) };
        }
        // SAFETY: Clears thread-local Win32 error before invoking the DDC/CI operation.
        unsafe { SetLastError(ERROR_SUCCESS) };
        if op() {
            return (true, ERROR_SUCCESS.0);
        }
        // SAFETY: Reads thread-local Win32 error set by the failed DDC/CI operation.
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
    // SAFETY: `acquire_all_physical_handles` passes a valid `&mut Vec<EnumHMonEntry>` for the synchronous call.
    let list = unsafe { &mut *(l_param.0 as *mut Vec<EnumHMonEntry>) };
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `mi.monitorInfo.cbSize` is initialized to `size_of::<MONITORINFOEXW>()`.
    if unsafe { GetMonitorInfoW(h_mon, &mut mi.monitorInfo) }.as_bool() {
        list.push(EnumHMonEntry {
            h_monitor: h_mon,
            gdi_name: from_wide_null(&mi.szDevice),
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
    // SAFETY: `hmons` outlives the synchronous `EnumDisplayMonitors` invocation.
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
        // SAFETY: `hm.h_monitor` was returned by `EnumDisplayMonitors`.
        if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(hm.h_monitor, &mut num_physical) }
            .is_err()
            || num_physical == 0
        {
            continue;
        }
        let mut phys = vec![PHYSICAL_MONITOR::default(); num_physical as usize];
        // SAFETY: `phys` has length `num_physical` as required by `GetPhysicalMonitorsFromHMONITOR`.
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
            let desc = from_wide_null(&desc_buf);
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
            let desc = from_wide_null(&desc_buf);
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
            // SAFETY: Handle is owned and non-null, and is cleared immediately after destruction.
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

/// Pure 3-tier physical monitor matching algorithm (adapted from Twinkle Tray's node-ddcci).
pub fn match_physical_monitors_to_targets(
    physicals: &[PhysicalMonitorCandidate],
    targets: &[DisplayTargetInfo],
    display_devices: &[DisplayDeviceEntry],
) -> Vec<Option<MatchedMonitorBinding>> {
    let target_candidates: Vec<TargetCandidate> = targets
        .iter()
        .map(|t| TargetCandidate {
            friendly_name: t.friendly_name.clone(),
            gdi_device_name: t.gdi_device_name.clone(),
            device_key: t.device_key.clone(),
        })
        .collect();
    let device_candidates: Vec<DeviceEntryCandidate> = display_devices
        .iter()
        .map(|d| DeviceEntryCandidate {
            adapter_name: d.adapter_name.clone(),
            device_key: d.device_key.clone(),
        })
        .collect();
    match_physical_monitors(physicals, &target_candidates, &device_candidates)
}

#[derive(Debug, Default)]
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
                // SAFETY: `DdcCiBackend` exclusively owns `state.h_physical` and clears it immediately.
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
            // SAFETY: Brief wait before retrying physical monitor enumeration after wake/plug.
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
                // SAFETY: Unmatched owned handle must be destroyed.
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
                // SAFETY: Unresolved target handle must be destroyed.
                unsafe {
                    let _ = DestroyPhysicalMonitor(h_phys);
                }
                continue;
            };

            if target.is_internal
                || skip_monitor_ids.contains(&target.id)
                || self.monitors.contains_key(&target.id)
            {
                // SAFETY: Skipped/duplicate monitor handle must be destroyed.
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
                    // SAFETY: `h_phys` is a valid physical monitor handle with valid output pointers.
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
                        // SAFETY: `h_phys` is a valid physical monitor handle with valid output pointers.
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
                // SAFETY: Unsupported monitor handle must be destroyed.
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
                // SAFETY: `h_phys` is owned and validated non-null, with valid output pointers.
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
            // SAFETY: `h_phys` is owned and validated non-null, with valid output pointers.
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
                // SAFETY: `h_phys` is owned and validated non-null.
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
                        // SAFETY: `h_phys` is owned and validated non-null, with valid output pointers.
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
                            // SAFETY: `h_phys` is owned and validated non-null.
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
            // SAFETY: `h_phys` is owned and validated non-null.
            || unsafe { SetVCPFeature(h_phys, code, raw) != 0 },
            Self::MAX_RETRIES,
            Self::RETRY_DELAY_MS,
        );
        ok
    }

    pub fn is_transient_ddc_error(error_code: u32) -> bool {
        luma_core::display::rules::is_transient_ddc_error(error_code)
    }

    pub fn is_invalid_handle_ddc_error(error_code: u32) -> bool {
        luma_core::display::rules::is_invalid_handle_ddc_error(error_code)
    }

    pub fn should_prefer_low_level_vcp(model_id: &str) -> bool {
        // Twinkle Tray monitor-rules.json ddcBrightnessCodes bypass High-Level SetMonitorBrightness
        luma_core::display::rules::should_prefer_low_level_vcp(model_id)
    }

    pub fn candidate_brightness_vcp_codes(model_id: &str) -> Vec<u8> {
        // Known monitor quirks from Twinkle Tray monitor-rules.json
        luma_core::display::rules::candidate_brightness_vcp_codes(model_id).to_vec()
    }
    pub fn backend_type(&self) -> BackendType {
        BackendType::DdcCi
    }

    pub fn read_brightness(&mut self, monitor_id: &str) -> Result<Percent, CoreError> {
        self.get_brightness(monitor_id)
            .map(Percent::new_clamped)
            .ok_or_else(|| CoreError::Backend(format!("DDC/CI read failed for {monitor_id}")))
    }

    pub fn write_brightness(&mut self, monitor_id: &str, value: Percent) -> Result<(), CoreError> {
        if self.set_brightness(monitor_id, value.as_i32()) {
            Ok(())
        } else {
            Err(CoreError::Backend(format!(
                "DDC/CI write failed for {monitor_id}"
            )))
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
