//! Display topology enumeration via QueryDisplayConfig / EnumDisplayDevices.
//! Mirror of `src/display/display_topology.h` and `src/display/display_topology.cpp`.

use std::collections::{HashMap, HashSet};
use std::mem::size_of;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, DISPLAY_DEVICEW,
    DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICE_MIRRORING_DRIVER, HDC, HMONITOR,
    MONITORINFOEXW,
};

const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 0x0000_0001;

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

pub(crate) fn wide_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

struct EnumMonEntry {
    h_monitor: HMONITOR,
    gdi_name: String,
}

unsafe extern "system" fn enum_monitors_proc(
    h_mon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    l_param: LPARAM,
) -> BOOL {
    let list = &mut *(l_param.0 as *mut Vec<EnumMonEntry>);
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(h_mon, &mut mi.monitorInfo).as_bool() {
        list.push(EnumMonEntry {
            h_monitor: h_mon,
            gdi_name: wide_buf_to_string(&mi.szDevice),
        });
    }
    BOOL::from(true)
}

pub struct DisplayTopology;

impl DisplayTopology {
    pub fn enumerate_active_displays() -> Vec<DisplayTargetInfo> {
        let mut hmons: Vec<EnumMonEntry> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(enum_monitors_proc),
                LPARAM(&mut hmons as *mut Vec<EnumMonEntry> as isize),
            );
        }

        let mut gdi_to_hmon: HashMap<String, HMONITOR> = HashMap::new();
        for entry in &hmons {
            gdi_to_hmon.insert(entry.gdi_name.clone(), entry.h_monitor);
        }

        let mut paths: Vec<DISPLAYCONFIG_PATH_INFO> = Vec::new();
        let mut modes: Vec<DISPLAYCONFIG_MODE_INFO> = Vec::new();
        let mut rc = ERROR_SUCCESS;

        for _attempt in 0..4 {
            let mut num_paths: u32 = 0;
            let mut num_modes: u32 = 0;
            rc = unsafe {
                GetDisplayConfigBufferSizes(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut num_paths,
                    &mut num_modes,
                )
            };
            if rc != ERROR_SUCCESS {
                break;
            }
            paths.resize(num_paths as usize, DISPLAYCONFIG_PATH_INFO::default());
            modes.resize(num_modes as usize, DISPLAYCONFIG_MODE_INFO::default());
            rc = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut num_paths,
                    paths.as_mut_ptr(),
                    &mut num_modes,
                    modes.as_mut_ptr(),
                    None,
                )
            };
            if rc == ERROR_SUCCESS {
                paths.truncate(num_paths as usize);
                break;
            }
            if rc != ERROR_INSUFFICIENT_BUFFER {
                break;
            }
        }

        let mut results: Vec<DisplayTargetInfo> = Vec::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        if rc == ERROR_SUCCESS {
            for path in &paths {
                let mut source_name = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                source_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                source_name.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
                source_name.header.adapterId = path.sourceInfo.adapterId;
                source_name.header.id = path.sourceInfo.id;

                let gdi_name = if unsafe { DisplayConfigGetDeviceInfo(&mut source_name.header) }
                    == ERROR_SUCCESS.0 as i32
                {
                    wide_buf_to_string(&source_name.viewGdiDeviceName)
                } else {
                    String::new()
                };
                if gdi_name.is_empty() {
                    continue;
                }

                let mut target_name = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                target_name.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                target_name.header.size = size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
                target_name.header.adapterId = path.targetInfo.adapterId;
                target_name.header.id = path.targetInfo.id;

                let mut friendly = String::new();
                let mut device_path = String::new();
                let mut is_internal =
                    Self::is_internal_output_technology(path.targetInfo.outputTechnology);

                if unsafe { DisplayConfigGetDeviceInfo(&mut target_name.header) }
                    == ERROR_SUCCESS.0 as i32
                {
                    if target_name.monitorFriendlyDeviceName[0] != 0 {
                        friendly = wide_buf_to_string(&target_name.monitorFriendlyDeviceName);
                    }
                    device_path = wide_buf_to_string(&target_name.monitorDevicePath);
                    is_internal = is_internal
                        || Self::is_internal_output_technology(target_name.outputTechnology);
                }

                if friendly.is_empty() {
                    friendly = if is_internal {
                        "Internal Display".to_string()
                    } else {
                        "External Display".to_string()
                    };
                }

                let h_monitor = gdi_to_hmon.get(&gdi_name).copied().unwrap_or_default();
                let mut device_key = Self::normalize_device_key(&device_path);
                let id = if !device_path.is_empty() {
                    device_path.clone()
                } else {
                    format!("{}#{}", gdi_name, path.targetInfo.id)
                };
                if device_key.is_empty() {
                    device_key = Self::normalize_device_key(&id);
                }

                if !seen_ids.insert(id.clone()) {
                    continue;
                }

                results.push(DisplayTargetInfo {
                    id,
                    friendly_name: friendly,
                    gdi_device_name: gdi_name,
                    device_path,
                    device_key,
                    h_monitor,
                    adapter_id: path.targetInfo.adapterId,
                    target_id: path.targetInfo.id,
                    is_internal,
                });
            }
        }

        // Fallback if QueryDisplayConfig failed or missed all monitors
        if results.is_empty() {
            for entry in hmons {
                let device_key = Self::normalize_device_key(&entry.gdi_name);
                results.push(DisplayTargetInfo {
                    id: entry.gdi_name.clone(),
                    friendly_name: entry.gdi_name.clone(),
                    gdi_device_name: entry.gdi_name,
                    device_path: String::new(),
                    device_key,
                    h_monitor: entry.h_monitor,
                    adapter_id: LUID::default(),
                    target_id: 0,
                    is_internal: false,
                });
            }
        }

        results
    }

    pub fn enumerate_display_devices() -> Vec<DisplayDeviceEntry> {
        let mut entries = Vec::new();
        let mut adapter_dev = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };

        let mut adapter_idx: u32 = 0;
        while unsafe { EnumDisplayDevicesW(None, adapter_idx, &mut adapter_dev, 0) }.as_bool() {
            let mut disp_idx: u32 = 0;
            loop {
                let mut display_dev = DISPLAY_DEVICEW {
                    cb: size_of::<DISPLAY_DEVICEW>() as u32,
                    ..Default::default()
                };
                let ok = unsafe {
                    EnumDisplayDevicesW(
                        PCWSTR(adapter_dev.DeviceName.as_ptr()),
                        disp_idx,
                        &mut display_dev,
                        EDD_GET_DEVICE_INTERFACE_NAME,
                    )
                };
                if !ok.as_bool() {
                    break;
                }
                disp_idx += 1;

                if (display_dev.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP).0 == 0 {
                    continue;
                }
                if (display_dev.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER).0 != 0 {
                    continue;
                }

                let adapter_name = wide_buf_to_string(&adapter_dev.DeviceName);
                let device_name = wide_buf_to_string(&display_dev.DeviceName);
                let device_id = wide_buf_to_string(&display_dev.DeviceID);
                let mut device_key = Self::normalize_device_key(&device_id);
                if device_key.is_empty() {
                    device_key = Self::normalize_device_key(&device_name);
                }

                entries.push(DisplayDeviceEntry {
                    adapter_name,
                    device_name,
                    device_id,
                    device_key,
                });
            }

            adapter_idx += 1;
            adapter_dev = DISPLAY_DEVICEW {
                cb: size_of::<DISPLAY_DEVICEW>() as u32,
                ..Default::default()
            };
        }

        entries
    }

    pub fn is_internal_output_technology(tech: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
        matches!(
            tech,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
                | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
                | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
                | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
        )
    }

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
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI,
    };

    #[test]
    fn test_display_topology_helpers_and_live_enum() {
        assert!(DisplayTopology::is_internal_output_technology(
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
        ));
        assert!(DisplayTopology::is_internal_output_technology(
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
        ));
        assert!(!DisplayTopology::is_internal_output_technology(
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI
        ));
        assert!(!DisplayTopology::is_internal_output_technology(
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL
        ));

        assert_eq!(
            DisplayTopology::normalize_device_key(
                r"\\?\DISPLAY#DELA1B2#5&1A2B3C&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
            ),
            r"\\?\display#dela1b2#5&1a2b3c&0&uid4352"
        );
        assert_eq!(
            DisplayTopology::extract_model_id(r"\\?\DISPLAY#FUS087C#5&1a2b&0&UID123#{guid}"),
            "FUS087C"
        );
        assert_eq!(DisplayTopology::extract_model_id(r"\\.\DISPLAY1"), "");

        // Live read-only enumeration sanity check
        let displays = DisplayTopology::enumerate_active_displays();
        for d in &displays {
            assert!(!d.id.is_empty());
            assert!(!d.friendly_name.is_empty());
            assert!(!d.device_key.is_empty());
        }
    }
}
