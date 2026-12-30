//! Win32 Raw Input registration, device capability caching, buffer-reusing report reads,
//! and HID usage extraction.

use std::collections::{BTreeSet, HashMap};
use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Devices::HumanInterfaceDevice::{
    HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_STATUS_NULL, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS,
    HidP_GetButtonCaps, HidP_GetCaps, HidP_GetScaledUsageValue, HidP_GetUsageValue,
    HidP_GetUsagesEx, HidP_GetValueCaps, HidP_Input, HidP_MaxUsageListLength, PHIDP_PREPARSED_DATA,
    USAGE_AND_PAGE,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE, HWND, LPARAM};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, HRAWINPUT, RAWINPUT,
    RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RID_DEVICE_INFO, RID_INPUT,
    RIDEV_DEVNOTIFY, RIDEV_INPUTSINK, RIDEV_PAGEONLY, RIDEV_REMOVE, RIDI_DEVICEINFO,
    RIDI_DEVICENAME, RIDI_PREPARSEDDATA, RIM_TYPEHID, RegisterRawInputDevices,
};

use luma_core::input::hid::{HidUsageEvent, decode_raw_usage_value};
use luma_core::types::{HidBinding, HidValueMode};

#[derive(Debug, Clone, Copy)]
pub(crate) struct RegisteredDevice {
    pub usage_page: u16,
    pub usage: u16,
    pub page_only: bool,
}

#[derive(Default)]
pub(crate) struct CachedDeviceInfo {
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_name: String,
    pub preparsed_data: Vec<u8>,
    pub button_caps: Vec<HIDP_BUTTON_CAPS>,
    pub value_caps: Vec<HIDP_VALUE_CAPS>,
    pub uses_report_ids: bool,
    pub valid: bool,
}

/// Properly aligned stack buffer for fast-path `GetRawInputData` reads without heap allocation.
#[repr(C, align(8))]
pub(crate) struct AlignedStackBuf([u8; 128]);

const _: () = assert!(std::mem::align_of::<RAWINPUT>() <= std::mem::align_of::<AlignedStackBuf>());

impl Default for AlignedStackBuf {
    fn default() -> Self {
        Self([0u8; 128])
    }
}

/// Parsed header fields from a `RAWINPUT` HID packet.
#[derive(Debug, Clone, Copy)]
pub(crate) struct HidPacketHeader {
    pub h_device: HANDLE,
    pub count: u32,
    pub report_size: u32,
    pub raw_data_offset: usize,
}

/// Reads a `WM_INPUT` payload into `stack_buf` (allocation-free hot path) or reuses
/// `heap_buf` if the packet exceeds 128 bytes. Returns a non-aliasing `&mut [u8]` slice.
pub(crate) fn read_raw_input_bytes<'a>(
    lparam: LPARAM,
    stack_buf: &'a mut AlignedStackBuf,
    heap_buf: &'a mut Vec<u64>,
) -> Option<&'a mut [u8]> {
    let h_raw = HRAWINPUT(lparam.0 as *mut c_void);
    let mut size = stack_buf.0.len() as u32;

    // SAFETY: `h_raw` is passed from WM_INPUT LPARAM; `stack_buf.0` is writable and sized to `size`.
    let copied = unsafe {
        GetRawInputData(
            h_raw,
            RID_INPUT,
            Some(stack_buf.0.as_mut_ptr() as *mut c_void),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };

    if copied != u32::MAX {
        let len = copied as usize;
        if len < size_of::<RAWINPUTHEADER>() || len > stack_buf.0.len() {
            return None;
        }
        return Some(&mut stack_buf.0[..len]);
    }

    // SAFETY: Calling GetLastError immediately after GetRawInputData returned u32::MAX.
    if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
        return None;
    }

    let mut required_size: u32 = 0;
    // SAFETY: Passing None for pData queries the required byte size without writing memory.
    let probe = unsafe {
        GetRawInputData(
            h_raw,
            RID_INPUT,
            None,
            &mut required_size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if probe != 0 || (required_size as usize) < size_of::<RAWINPUTHEADER>() {
        return None;
    }

    let words = (required_size as usize).div_ceil(size_of::<u64>());
    if heap_buf.len() < words {
        heap_buf.resize(words, 0);
    }

    // SAFETY: `heap_buf` is 8-byte aligned (Vec<u64>) and holds at least `required_size` bytes.
    let got = unsafe {
        GetRawInputData(
            h_raw,
            RID_INPUT,
            Some(heap_buf.as_mut_ptr() as *mut c_void),
            &mut required_size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    let len = got as usize;
    if got != required_size || len > heap_buf.len() * size_of::<u64>() {
        return None;
    }

    // SAFETY: `heap_buf` is uniquely borrowed (`&'a mut Vec<u64>`), initialized up to `len` bytes,
    // and we produce a single non-aliasing `&'a mut [u8]` covering those bytes.
    Some(unsafe { std::slice::from_raw_parts_mut(heap_buf.as_mut_ptr() as *mut u8, len) })
}

/// Validates and extracts the HID packet header from a raw input byte slice.
///
/// Only requires enough bytes for `RAWINPUTHEADER` and the `RAWHID` prefix
/// (`dwSizeHid`, `dwCount`, and `count * report_size` payload bytes), rather
/// than the full `size_of::<RAWINPUT>()` (48 bytes on x64 due to `RAWMOUSE`),
/// because typical Consumer Control HID reports are only 33–40 bytes total.
pub(crate) fn parse_hid_header(buf_slice: &[u8]) -> Option<HidPacketHeader> {
    const HEADER_SIZE: usize = size_of::<RAWINPUTHEADER>();
    const SIZE_HID_OFF: usize = std::mem::offset_of!(RAWINPUT, data.hid.dwSizeHid);
    const COUNT_OFF: usize = std::mem::offset_of!(RAWINPUT, data.hid.dwCount);
    const RAW_DATA_OFF: usize = std::mem::offset_of!(RAWINPUT, data.hid.bRawData);

    if buf_slice.len() < HEADER_SIZE {
        return None;
    }
    // SAFETY: `buf_slice` has at least `size_of::<RAWINPUTHEADER>()` bytes;
    // `read_unaligned` avoids any alignment precondition on the slice pointer.
    let header = unsafe { std::ptr::read_unaligned(buf_slice.as_ptr() as *const RAWINPUTHEADER) };
    if header.dwType != RIM_TYPEHID.0 {
        return None;
    }
    if buf_slice.len() < RAW_DATA_OFF {
        return None;
    }
    let size_hid_bytes: [u8; 4] = buf_slice[SIZE_HID_OFF..SIZE_HID_OFF + 4].try_into().ok()?;
    let count_bytes: [u8; 4] = buf_slice[COUNT_OFF..COUNT_OFF + 4].try_into().ok()?;
    let report_size = u32::from_ne_bytes(size_hid_bytes);
    let count = u32::from_ne_bytes(count_bytes);
    if report_size == 0 || count == 0 {
        return None;
    }
    let payload_len = (report_size as usize).checked_mul(count as usize)?;
    let total_needed = RAW_DATA_OFF.checked_add(payload_len)?;
    if buf_slice.len() < total_needed {
        return None;
    }
    Some(HidPacketHeader {
        h_device: header.hDevice,
        count,
        report_size,
        raw_data_offset: RAW_DATA_OFF,
    })
}

/// Unregisters all previously registered Raw Input devices.
pub(crate) fn unregister_hid_devices(hwnd: HWND, registered: &mut Vec<RegisteredDevice>) {
    if !hwnd.0.is_null() && !registered.is_empty() {
        for reg in registered.iter() {
            let flags = RIDEV_REMOVE
                | if reg.page_only {
                    RIDEV_PAGEONLY
                } else {
                    Default::default()
                };
            let rid = RAWINPUTDEVICE {
                usUsagePage: reg.usage_page,
                usUsage: reg.usage,
                dwFlags: flags,
                hwndTarget: HWND::default(),
            };
            // SAFETY: Valid single-element slice of RAWINPUTDEVICE with matching cbSize.
            unsafe {
                let _ = RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32);
            }
        }
    }
    registered.clear();
}

/// Registers Raw Input HID usage pages / usages for the given bindings and inspector mode.
pub(crate) fn register_hid_devices(
    hwnd: HWND,
    bindings: &[HidBinding],
    inspector_enabled: bool,
    registered: &mut Vec<RegisteredDevice>,
) -> bool {
    if hwnd.0.is_null() {
        return false;
    }

    unregister_hid_devices(hwnd, registered);

    let mut page_only_pages: BTreeSet<u16> = BTreeSet::new();
    let mut specific_usages: BTreeSet<(u16, u16)> = BTreeSet::new();
    let mut bound_pages: BTreeSet<u16> = BTreeSet::new();

    if inspector_enabled {
        page_only_pages.insert(0x0C);
    } else {
        specific_usages.insert((0x0C, 0x01)); // Consumer Control
    }

    for b in bindings {
        if b.usage_page == 0 {
            continue;
        }
        bound_pages.insert(b.usage_page);
        if b.usage_page == 0x01 {
            // Never register RIDEV_PAGEONLY on Generic Desktop (0x01) because that subscribes
            // to all mouse (0x02) & keyboard (0x06) WM_INPUT traffic globally.
            if b.usage != 0 && b.usage != 0x02 && b.usage != 0x06 {
                specific_usages.insert((b.usage_page, b.usage));
            }
        } else {
            page_only_pages.insert(b.usage_page);
        }
    }

    if inspector_enabled {
        collect_connected_hid_pages(&bound_pages, &mut page_only_pages, &mut specific_usages);
    }

    let mut rids = Vec::new();
    let mut pending_regs = Vec::new();
    for &page in &page_only_pages {
        rids.push(RAWINPUTDEVICE {
            usUsagePage: page,
            usUsage: 0x00,
            dwFlags: RIDEV_PAGEONLY | RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: hwnd,
        });
        pending_regs.push(RegisteredDevice {
            usage_page: page,
            usage: 0x00,
            page_only: true,
        });
    }
    for &(page, usage) in &specific_usages {
        if page_only_pages.contains(&page) {
            continue;
        }
        rids.push(RAWINPUTDEVICE {
            usUsagePage: page,
            usUsage: usage,
            dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
            hwndTarget: hwnd,
        });
        pending_regs.push(RegisteredDevice {
            usage_page: page,
            usage,
            page_only: false,
        });
    }

    let mut any_ok = false;
    for (rid, reg) in rids.iter().zip(pending_regs.iter()) {
        // SAFETY: `std::slice::from_ref(rid)` is a valid 1-element slice with matching element size.
        let ok = unsafe {
            RegisterRawInputDevices(
                std::slice::from_ref(rid),
                size_of::<RAWINPUTDEVICE>() as u32,
            )
        };
        if ok.is_ok() {
            registered.push(*reg);
            any_ok = true;
        }
    }
    any_ok
}

fn collect_connected_hid_pages(
    bound_pages: &BTreeSet<u16>,
    page_only_pages: &mut BTreeSet<u16>,
    specific_usages: &mut BTreeSet<(u16, u16)>,
) {
    let mut num_devices: u32 = 0;
    // SAFETY: Passing None queries the number of raw input devices without writing a list buffer.
    let list_res = unsafe {
        GetRawInputDeviceList(
            None,
            &mut num_devices,
            size_of::<RAWINPUTDEVICELIST>() as u32,
        )
    };
    if list_res != 0 || num_devices == 0 {
        return;
    }

    let mut dev_list = vec![RAWINPUTDEVICELIST::default(); num_devices as usize];
    // SAFETY: `dev_list` has capacity for `num_devices` elements of `RAWINPUTDEVICELIST`.
    let count = unsafe {
        GetRawInputDeviceList(
            Some(dev_list.as_mut_ptr()),
            &mut num_devices,
            size_of::<RAWINPUTDEVICELIST>() as u32,
        )
    };
    if count == u32::MAX {
        return;
    }

    for dev in dev_list.iter().take(count as usize) {
        if dev.dwType != RIM_TYPEHID {
            continue;
        }
        let mut rdi = RID_DEVICE_INFO {
            cbSize: size_of::<RID_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let mut sz = size_of::<RID_DEVICE_INFO>() as u32;
        // SAFETY: `rdi` is properly sized with `cbSize` set and writable for `sz` bytes.
        let info_res = unsafe {
            GetRawInputDeviceInfoW(
                Some(dev.hDevice),
                RIDI_DEVICEINFO,
                Some(&mut rdi as *mut _ as *mut c_void),
                &mut sz,
            )
        };
        if info_res == u32::MAX {
            continue;
        }
        // SAFETY: `dev.dwType == RIM_TYPEHID`, so `rdi.Anonymous.hid` is active.
        let hid = unsafe { rdi.Anonymous.hid };
        let up = hid.usUsagePage;
        let u = hid.usUsage;
        if up == 0 {
            continue;
        }
        if up == 0x01 {
            if u != 0 && u != 0x02 && u != 0x06 {
                specific_usages.insert((up, u));
            }
            continue;
        }
        // Skip noisy Digitizer/Touchpad (0x0D) and Sensor (0x20) pages unless explicitly bound
        if (up == 0x0D || up == 0x20) && !bound_pages.contains(&up) {
            continue;
        }
        page_only_pages.insert(up);
    }
}

/// Fetches and caches HID device metadata, preparsed data, and button/value caps.
pub(crate) fn get_or_cache_device(
    cache: &mut HashMap<isize, CachedDeviceInfo>,
    h_device: HANDLE,
) -> Option<&mut CachedDeviceInfo> {
    if h_device.0.is_null() {
        return None;
    }
    let key = h_device.0 as isize;
    if cache.contains_key(&key) {
        return cache.get_mut(&key).filter(|c| c.valid);
    }

    let mut info = CachedDeviceInfo::default();

    let mut rdi = RID_DEVICE_INFO {
        cbSize: size_of::<RID_DEVICE_INFO>() as u32,
        ..Default::default()
    };
    let mut rdi_size = size_of::<RID_DEVICE_INFO>() as u32;
    // SAFETY: `rdi` is properly sized with `cbSize` set and writable for `rdi_size` bytes.
    let rdi_res = unsafe {
        GetRawInputDeviceInfoW(
            Some(h_device),
            RIDI_DEVICEINFO,
            Some(&mut rdi as *mut _ as *mut c_void),
            &mut rdi_size,
        )
    };
    if rdi_res != u32::MAX && rdi.dwType == RIM_TYPEHID {
        // SAFETY: `rdi.dwType == RIM_TYPEHID`, so `rdi.Anonymous.hid` is active.
        let hid = unsafe { rdi.Anonymous.hid };
        info.vendor_id = (hid.dwVendorId & 0xFFFF) as u16;
        info.product_id = (hid.dwProductId & 0xFFFF) as u16;
    }

    let mut name_len: u32 = 0;
    // SAFETY: Querying required buffer length in UTF-16 code units with `None` buffer.
    if unsafe { GetRawInputDeviceInfoW(Some(h_device), RIDI_DEVICENAME, None, &mut name_len) } == 0
        && name_len > 0
    {
        let mut buf = vec![0u16; name_len as usize];
        // SAFETY: `buf` is allocated with `name_len` UTF-16 code units.
        let res = unsafe {
            GetRawInputDeviceInfoW(
                Some(h_device),
                RIDI_DEVICENAME,
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut name_len,
            )
        };
        if res != u32::MAX {
            while buf.last() == Some(&0) {
                buf.pop();
            }
            info.device_name = String::from_utf16_lossy(&buf);
        }
    }

    let mut ppd_size: u32 = 0;
    // SAFETY: Querying required preparsed data byte size with `None` buffer.
    if unsafe { GetRawInputDeviceInfoW(Some(h_device), RIDI_PREPARSEDDATA, None, &mut ppd_size) }
        != 0
        || ppd_size == 0
    {
        cache.insert(key, info);
        return None;
    }

    info.preparsed_data = vec![0u8; ppd_size as usize];
    // SAFETY: `info.preparsed_data` is allocated with `ppd_size` bytes.
    let ppd_res = unsafe {
        GetRawInputDeviceInfoW(
            Some(h_device),
            RIDI_PREPARSEDDATA,
            Some(info.preparsed_data.as_mut_ptr() as *mut c_void),
            &mut ppd_size,
        )
    };
    if ppd_res == u32::MAX {
        cache.insert(key, info);
        return None;
    }

    let ppd = PHIDP_PREPARSED_DATA(info.preparsed_data.as_mut_ptr() as isize);
    let mut caps = HIDP_CAPS::default();
    // SAFETY: `ppd` points to a valid preparsed data buffer populated by GetRawInputDeviceInfoW.
    if unsafe { HidP_GetCaps(ppd, &mut caps) } != HIDP_STATUS_SUCCESS {
        cache.insert(key, info);
        return None;
    }

    if caps.NumberInputButtonCaps > 0 {
        let mut len = caps.NumberInputButtonCaps;
        let mut btn_caps = vec![HIDP_BUTTON_CAPS::default(); len as usize];
        // SAFETY: `btn_caps` holds `len` elements and `ppd` is valid.
        if unsafe { HidP_GetButtonCaps(HidP_Input, btn_caps.as_mut_ptr(), &mut len, ppd) }
            == HIDP_STATUS_SUCCESS
        {
            btn_caps.truncate(len as usize);
            if btn_caps.iter().any(|c| c.ReportID != 0) {
                info.uses_report_ids = true;
            }
            info.button_caps = btn_caps;
        }
    }

    if caps.NumberInputValueCaps > 0 {
        let mut len = caps.NumberInputValueCaps;
        let mut val_caps = vec![HIDP_VALUE_CAPS::default(); len as usize];
        // SAFETY: `val_caps` holds `len` elements and `ppd` is valid.
        if unsafe { HidP_GetValueCaps(HidP_Input, val_caps.as_mut_ptr(), &mut len, ppd) }
            == HIDP_STATUS_SUCCESS
        {
            val_caps.truncate(len as usize);
            if !info.uses_report_ids && val_caps.iter().any(|c| c.ReportID != 0) {
                info.uses_report_ids = true;
            }
            info.value_caps = val_caps;
        }
    }

    info.valid = true;
    cache.insert(key, info);
    cache.get_mut(&key)
}

/// Decodes pressed buttons and relevant value usages from a single HID report into
/// `events_buf` (reusing caller buffers to avoid steady-state heap allocations).
/// Returns `(report_id, includes_button_state)`.
pub(crate) fn extract_hid_events(
    cached: &mut CachedDeviceInfo,
    report_bytes: &mut [u8],
    bindings: &[HidBinding],
    inspector_enabled: bool,
    usages_buf: &mut Vec<USAGE_AND_PAGE>,
    events_buf: &mut Vec<HidUsageEvent>,
) -> (u8, bool) {
    events_buf.clear();

    let rep_id = if cached.uses_report_ids {
        report_bytes[0]
    } else {
        0
    };
    let report_has_buttons = if !cached.button_caps.is_empty() {
        if !cached.uses_report_ids {
            true
        } else {
            cached
                .button_caps
                .iter()
                .any(|bc| bc.ReportID == 0 || bc.ReportID == rep_id)
        }
    } else {
        false
    };

    let ppd = PHIDP_PREPARSED_DATA(cached.preparsed_data.as_mut_ptr() as isize);
    let mut includes_button_state = false;

    // 1. Read all pressed Button usages across all pages
    let max_usages = if report_has_buttons {
        // SAFETY: `ppd` points to the device's valid cached preparsed data buffer.
        unsafe { HidP_MaxUsageListLength(HidP_Input, Some(0), ppd) }
    } else {
        0
    };
    if max_usages > 0 {
        let needed = max_usages as usize;
        if usages_buf.len() < needed {
            usages_buf.resize(needed, USAGE_AND_PAGE::default());
        }
        let mut num_usages = max_usages;
        // SAFETY: `usages_buf` has at least `max_usages` elements; `ppd` and `report_bytes` are valid.
        let st = unsafe {
            HidP_GetUsagesEx(
                HidP_Input,
                Some(0),
                usages_buf.as_mut_ptr(),
                &mut num_usages,
                ppd,
                report_bytes,
            )
        };
        if st == HIDP_STATUS_SUCCESS {
            includes_button_state = true;
            for u in usages_buf.iter().take(num_usages as usize) {
                events_buf.push(HidUsageEvent {
                    usage_page: u.UsagePage,
                    usage: u.Usage,
                    value: 1,
                    logical_min: 0,
                    logical_max: 0,
                    is_button: true,
                    is_pressed: true,
                });
            }
        }
    }

    // 2. Read Value usages (rotary encoders, dials, sliders)
    for vc in &cached.value_caps {
        if vc.IsRange != 0 {
            continue;
        }
        if cached.uses_report_ids && vc.ReportID != 0 && vc.ReportID != rep_id {
            continue;
        }

        let up = vc.UsagePage;
        // SAFETY: `vc.IsRange == 0`, so `vc.Anonymous.NotRange` is the active union variant.
        let u = unsafe { vc.Anonymous.NotRange.Usage };

        let interesting = inspector_enabled
            || bindings
                .iter()
                .any(|b| b.usage_page == up && b.usage == u && b.mode != HidValueMode::Button);
        if !interesting {
            continue;
        }

        let mut scaled_val: i32 = 0;
        // SAFETY: `ppd` and `report_bytes` are valid for this device's HID report.
        let mut st = unsafe {
            HidP_GetScaledUsageValue(
                HidP_Input,
                up,
                Some(vc.LinkCollection),
                u,
                &mut scaled_val,
                ppd,
                report_bytes,
            )
        };
        if st == HIDP_STATUS_NULL {
            continue;
        }
        if st != HIDP_STATUS_SUCCESS {
            let mut raw_val: u32 = 0;
            // SAFETY: `ppd` and `report_bytes` are valid for this device's HID report.
            st = unsafe {
                HidP_GetUsageValue(
                    HidP_Input,
                    up,
                    Some(vc.LinkCollection),
                    u,
                    &mut raw_val,
                    ppd,
                    report_bytes,
                )
            };
            if st == HIDP_STATUS_SUCCESS {
                scaled_val = decode_raw_usage_value(raw_val, vc.LogicalMin, vc.BitSize);
            }
        }
        if st == HIDP_STATUS_SUCCESS {
            events_buf.push(HidUsageEvent {
                usage_page: up,
                usage: u,
                value: scaled_val,
                logical_min: vc.LogicalMin,
                logical_max: vc.LogicalMax,
                is_button: false,
                is_pressed: false,
            });
        }
    }

    (rep_id, includes_button_state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Input::RIM_TYPEMOUSE;

    fn make_raw_hid_packet(dw_type: u32, report_size: u32, count: u32, payload: &[u8]) -> Vec<u8> {
        let raw_data_off = std::mem::offset_of!(RAWINPUT, data.hid.bRawData);
        let size_hid_off = std::mem::offset_of!(RAWINPUT, data.hid.dwSizeHid);
        let count_off = std::mem::offset_of!(RAWINPUT, data.hid.dwCount);
        let mut buf = vec![0u8; raw_data_off + payload.len()];
        let header = RAWINPUTHEADER {
            dwType: dw_type,
            dwSize: buf.len() as u32,
            hDevice: HANDLE(0x1234 as *mut c_void),
            wParam: windows::Win32::Foundation::WPARAM(0),
        };
        // SAFETY: `buf` is sized >= `size_of::<RAWINPUTHEADER>()` and we write raw bytes.
        unsafe {
            std::ptr::write_unaligned(buf.as_mut_ptr() as *mut RAWINPUTHEADER, header);
        }
        buf[size_hid_off..size_hid_off + 4].copy_from_slice(&report_size.to_ne_bytes());
        buf[count_off..count_off + 4].copy_from_slice(&count.to_ne_bytes());
        buf[raw_data_off..].copy_from_slice(payload);
        buf
    }

    #[test]
    fn parse_hid_header_accepts_short_consumer_control_packets() {
        // 1-byte report (33 bytes total < 48-byte sizeof(RAWINPUT) on x64)
        let pkt_1b = make_raw_hid_packet(RIM_TYPEHID.0, 1, 1, &[0x01]);
        assert!(pkt_1b.len() < size_of::<RAWINPUT>());
        let h1 = parse_hid_header(&pkt_1b).expect("1-byte HID report must parse");
        assert_eq!(h1.report_size, 1);
        assert_eq!(h1.count, 1);
        assert_eq!(pkt_1b[h1.raw_data_offset], 0x01);

        // 2-byte Consumer Control report (34 bytes total)
        let pkt_2b = make_raw_hid_packet(RIM_TYPEHID.0, 2, 1, &[0x6F, 0x00]);
        let h2 = parse_hid_header(&pkt_2b).expect("2-byte HID report must parse");
        assert_eq!(h2.report_size, 2);
        assert_eq!(h2.count, 1);

        // Multi-report 8-byte packet (40 bytes total)
        let pkt_8b = make_raw_hid_packet(RIM_TYPEHID.0, 4, 2, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let h8 = parse_hid_header(&pkt_8b).expect("2x4-byte HID report must parse");
        assert_eq!(h8.report_size, 4);
        assert_eq!(h8.count, 2);
    }

    #[test]
    fn parse_hid_header_rejects_invalid_and_truncated_packets() {
        assert!(parse_hid_header(&[]).is_none());
        assert!(parse_hid_header(&[0u8; 23]).is_none());
        assert!(parse_hid_header(&[0u8; 31]).is_none());

        // Non-HID packet
        let mouse_pkt = make_raw_hid_packet(RIM_TYPEMOUSE.0, 2, 1, &[0x00, 0x00]);
        assert!(parse_hid_header(&mouse_pkt).is_none());

        // Zero report size or zero count
        assert!(parse_hid_header(&make_raw_hid_packet(RIM_TYPEHID.0, 0, 1, &[])).is_none());
        assert!(parse_hid_header(&make_raw_hid_packet(RIM_TYPEHID.0, 2, 0, &[])).is_none());

        // Truncated payload (header claims 2x4 = 8 bytes, only 4 provided)
        let truncated = make_raw_hid_packet(RIM_TYPEHID.0, 4, 2, &[1, 2, 3, 4]);
        assert!(parse_hid_header(&truncated).is_none());
    }
}
