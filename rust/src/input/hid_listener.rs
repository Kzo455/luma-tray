//! Raw Input HID listener and pure HID event processor.
//! Direct port of `src/input/hid_listener.h` and `src/input/hid_listener.cpp`.

use std::collections::{BTreeSet, HashMap};
use std::ffi::c_void;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::size_of;
use std::path::PathBuf;

use windows::Win32::Devices::HumanInterfaceDevice::{
    HidP_GetButtonCaps, HidP_GetCaps, HidP_GetScaledUsageValue, HidP_GetUsageValue,
    HidP_GetUsagesEx, HidP_GetValueCaps, HidP_Input, HidP_MaxUsageListLength, HIDP_BUTTON_CAPS,
    HIDP_CAPS, HIDP_STATUS_NULL, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
    USAGE_AND_PAGE,
};
use windows::Win32::Foundation::{
    GetLastError, ERROR_INSUFFICIENT_BUFFER, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, GetRawInputDeviceList, RegisterRawInputDevices,
    HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICELIST, RAWINPUTHEADER, RIDEV_DEVNOTIFY,
    RIDEV_INPUTSINK, RIDEV_PAGEONLY, RIDEV_REMOVE, RIDI_DEVICEINFO, RIDI_DEVICENAME,
    RIDI_PREPARSEDDATA, RID_DEVICE_INFO, RID_INPUT, RIM_TYPEHID,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, KillTimer, SetTimer, GIDC_ARRIVAL, GIDC_REMOVAL,
};

use crate::core::types::{
    clamp_brightness, AppConfig, HidAction, HidBinding, HidInspectorLogEntry, HidValueMode,
};

#[inline]
fn invert_action(a: HidAction) -> HidAction {
    match a {
        HidAction::BrightnessUp => HidAction::BrightnessDown,
        HidAction::BrightnessDown => HidAction::BrightnessUp,
        HidAction::None => HidAction::None,
    }
}

fn default_inspector_log_path() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let mut p = PathBuf::from(appdata);
        p.push("LumaTray");
        p.push("hid_inspector.log");
        p
    } else {
        PathBuf::from("LumaTray").join("hid_inspector.log")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidUsageEvent {
    pub usage_page: u16,
    pub usage: u16,
    pub value: i32,
    pub logical_min: i32,
    pub logical_max: i32,
    pub is_button: bool,
    pub is_pressed: bool,
}

impl Default for HidUsageEvent {
    fn default() -> Self {
        Self {
            usage_page: 0,
            usage: 0,
            value: 0,
            logical_min: 0,
            logical_max: 0,
            is_button: true,
            is_pressed: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidDeviceReport {
    pub device_key: usize,
    pub report_id: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub device_name: String,
    pub events: Vec<HidUsageEvent>,
    pub includes_button_state: bool,
}

impl Default for HidDeviceReport {
    fn default() -> Self {
        Self {
            device_key: 0,
            report_id: 0,
            vendor_id: 0,
            product_id: 0,
            device_name: String::new(),
            events: Vec::new(),
            includes_button_state: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HidTriggeredAction {
    pub action: HidAction,
    pub step_override: i32,
    pub is_absolute: bool,
    pub absolute_value: i32,
}

#[derive(Debug, Clone, Copy)]
struct HeldState {
    device_key: usize,
    #[allow(dead_code)]
    report_id: u8,
    usage_page: u16,
    usage: u16,
    action: HidAction,
    step_override: i32,
    press_start_ms: u64,
    next_repeat_ms: u64,
}

/// Pure logic processor for HID events, custom bindings, per-device held state, repeat & 10s timeout.
#[derive(Default)]
pub struct HidInputProcessor {
    bindings: Vec<HidBinding>,
    held_devices: HashMap<u64, HeldState>,
    inspector_enabled: bool,
}

impl HidInputProcessor {
    pub const INITIAL_REPEAT_DELAY_MS: u64 = 400;
    pub const REPEAT_INTERVAL_MS: u64 = 120;
    pub const MAX_HOLD_DURATION_MS: u64 = 10_000;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_bindings(&mut self, bindings: Vec<HidBinding>) {
        self.bindings = bindings;
    }

    pub fn bindings(&self) -> &[HidBinding] {
        &self.bindings
    }

    pub fn set_inspector_enabled(&mut self, enabled: bool) {
        self.inspector_enabled = enabled;
    }

    pub fn inspector_enabled(&self) -> bool {
        self.inspector_enabled
    }

    #[inline]
    const fn make_hold_key(device_key: usize, report_id: u8) -> u64 {
        ((device_key as u64) << 8) ^ (report_id as u64)
    }

    fn match_binding(
        &self,
        usage_page: u16,
        usage: u16,
        vid: u16,
        pid: u16,
    ) -> Option<&HidBinding> {
        let mut wildcard_match: Option<&HidBinding> = None;
        for b in &self.bindings {
            if b.usage_page != usage_page || b.usage != usage || b.action == HidAction::None {
                continue;
            }
            let vid_match = b.vendor_id == 0 || b.vendor_id == vid;
            let pid_match = b.product_id == 0 || b.product_id == pid;
            if !vid_match || !pid_match {
                continue;
            }
            if b.vendor_id != 0 || b.product_id != 0 {
                return Some(b); // Specific device binding takes priority
            }
            if wildcard_match.is_none() {
                wildcard_match = Some(b);
            }
        }
        wildcard_match
    }

    pub fn process_report(
        &mut self,
        report: &HidDeviceReport,
        now_ms: u64,
        mut out_inspector_logs: Option<&mut Vec<HidInspectorLogEntry>>,
    ) -> Vec<HidTriggeredAction> {
        let mut actions = Vec::new();

        let mut has_any_button_event = false;
        let mut held_button_still_pressed = false;
        let hold_key = Self::make_hold_key(report.device_key, report.report_id);

        for ev in &report.events {
            if ev.is_button {
                has_any_button_event = true;
                if !ev.is_pressed {
                    continue;
                }

                if self.inspector_enabled {
                    if let Some(logs) = out_inspector_logs.as_deref_mut() {
                        logs.push(HidInspectorLogEntry {
                            vendor_id: report.vendor_id,
                            product_id: report.product_id,
                            usage_page: ev.usage_page,
                            usage: ev.usage,
                            value: 1,
                            is_button: true,
                            pressed: true,
                            device_name: report.device_name.clone(),
                        });
                    }
                }

                if let Some(existing) = self.held_devices.get(&hold_key) {
                    if existing.usage_page == ev.usage_page && existing.usage == ev.usage {
                        held_button_still_pressed = true;
                        continue;
                    }
                }

                if let Some(b) =
                    self.match_binding(ev.usage_page, ev.usage, report.vendor_id, report.product_id)
                {
                    if b.mode == HidValueMode::Button {
                        let action = b.action;
                        let step_override = b.step_override;
                        actions.push(HidTriggeredAction {
                            action,
                            step_override,
                            is_absolute: false,
                            absolute_value: 0,
                        });

                        let hs = HeldState {
                            device_key: report.device_key,
                            report_id: report.report_id,
                            usage_page: ev.usage_page,
                            usage: ev.usage,
                            action,
                            step_override,
                            press_start_ms: now_ms,
                            next_repeat_ms: now_ms + Self::INITIAL_REPEAT_DELAY_MS,
                        };
                        self.held_devices.insert(hold_key, hs);
                        held_button_still_pressed = true;
                    }
                }
            } else {
                if self.inspector_enabled && ev.value != 0 {
                    if let Some(logs) = out_inspector_logs.as_deref_mut() {
                        logs.push(HidInspectorLogEntry {
                            vendor_id: report.vendor_id,
                            product_id: report.product_id,
                            usage_page: ev.usage_page,
                            usage: ev.usage,
                            value: ev.value,
                            is_button: false,
                            pressed: false,
                            device_name: report.device_name.clone(),
                        });
                    }
                }

                let Some(b) = self.match_binding(
                    ev.usage_page,
                    ev.usage,
                    report.vendor_id,
                    report.product_id,
                ) else {
                    continue;
                };

                if b.mode == HidValueMode::RelativeDelta && ev.value != 0 {
                    let act = if ev.value > 0 {
                        b.action
                    } else {
                        invert_action(b.action)
                    };
                    let count = ev.value.abs().clamp(1, 5);
                    for _ in 0..count {
                        actions.push(HidTriggeredAction {
                            action: act,
                            step_override: b.step_override,
                            is_absolute: false,
                            absolute_value: 0,
                        });
                    }
                } else if b.mode == HidValueMode::AbsoluteValue {
                    let pct = if ev.logical_max > ev.logical_min {
                        let ratio = (ev.value - ev.logical_min) as f64
                            / (ev.logical_max - ev.logical_min) as f64;
                        clamp_brightness((ratio * 100.0).round() as i32, 0, 100)
                    } else {
                        clamp_brightness(ev.value, 0, 100)
                    };
                    actions.push(HidTriggeredAction {
                        action: b.action,
                        step_override: 0,
                        is_absolute: true,
                        absolute_value: pct,
                    });
                }
            }
        }

        // If no pressed matching button was in this button-capable report, release held state for this device
        if !held_button_still_pressed && self.held_devices.contains_key(&hold_key) {
            if has_any_button_event || report.events.is_empty() || report.includes_button_state {
                self.held_devices.remove(&hold_key);
            }
        }

        actions
    }

    pub fn tick_repeat(&mut self, now_ms: u64) -> Vec<HidTriggeredAction> {
        let mut actions = Vec::new();
        self.held_devices.retain(|_, hs| {
            if now_ms >= hs.press_start_ms
                && (now_ms - hs.press_start_ms) >= Self::MAX_HOLD_DURATION_MS
            {
                return false;
            }
            if now_ms >= hs.next_repeat_ms {
                actions.push(HidTriggeredAction {
                    action: hs.action,
                    step_override: hs.step_override,
                    is_absolute: false,
                    absolute_value: 0,
                });
                hs.next_repeat_ms = now_ms + Self::REPEAT_INTERVAL_MS;
            }
            true
        });
        actions
    }

    pub fn remove_device(&mut self, device_key: usize) {
        self.held_devices.retain(|_, hs| hs.device_key != device_key);
    }

    pub fn clear_held(&mut self) {
        self.held_devices.clear();
    }

    pub fn has_held_devices(&self) -> bool {
        !self.held_devices.is_empty()
    }

    pub fn held_device_count(&self) -> usize {
        self.held_devices.len()
    }
}

pub type HidActionCallback = Box<dyn FnMut(&HidTriggeredAction)>;
pub type HidInspectorCallback = Box<dyn FnMut(&HidInspectorLogEntry)>;

#[derive(Debug, Clone, Copy)]
struct RegisteredDevice {
    usage_page: u16,
    usage: u16,
    page_only: bool,
}

#[derive(Default)]
struct CachedDeviceInfo {
    vendor_id: u16,
    product_id: u16,
    device_name: String,
    preparsed_data: Vec<u8>,
    button_caps: Vec<HIDP_BUTTON_CAPS>,
    value_caps: Vec<HIDP_VALUE_CAPS>,
    uses_report_ids: bool,
    valid: bool,
}

#[derive(Default)]
pub struct HidListener {
    hwnd: HWND,
    processor: HidInputProcessor,
    on_action: Option<HidActionCallback>,
    on_inspector: Option<HidInspectorCallback>,
    device_cache: HashMap<isize, CachedDeviceInfo>,
    registered_devices: Vec<RegisteredDevice>,
    inspector_log_path: PathBuf,
    inspector_dir_created: bool,
    inspector_throttle_window_ms: u64,
    inspector_throttle_count: u32,
    initialized: bool,
    timer_active: bool,
}

impl Drop for HidListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl HidListener {
    pub const REPEAT_TIMER_ID: usize = 1001;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        hwnd: HWND,
        config: &AppConfig,
        on_action: HidActionCallback,
        on_inspector: Option<HidInspectorCallback>,
    ) -> bool {
        self.hwnd = hwnd;
        self.on_action = Some(on_action);
        self.on_inspector = on_inspector;
        self.inspector_log_path = default_inspector_log_path();
        self.inspector_dir_created = false;
        self.processor.set_bindings(config.hid_bindings.clone());
        self.processor.set_inspector_enabled(config.hid_inspector);
        self.initialized = true;
        self.register_devices()
    }

    fn unregister_devices(&mut self) {
        if !self.hwnd.0.is_null() && !self.registered_devices.is_empty() {
            for reg in &self.registered_devices {
                let flags = RIDEV_REMOVE | if reg.page_only { RIDEV_PAGEONLY } else { Default::default() };
                let rid = RAWINPUTDEVICE {
                    usUsagePage: reg.usage_page,
                    usUsage: reg.usage,
                    dwFlags: flags,
                    hwndTarget: HWND::default(),
                };
                unsafe {
                    let _ = RegisterRawInputDevices(&[rid], size_of::<RAWINPUTDEVICE>() as u32);
                }
            }
        }
        self.registered_devices.clear();
    }

    pub fn shutdown(&mut self) {
        if !self.initialized {
            return;
        }
        if self.timer_active && !self.hwnd.0.is_null() && unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), Self::REPEAT_TIMER_ID);
            }
            self.timer_active = false;
        }
        self.unregister_devices();
        self.device_cache.clear();
        self.processor.clear_held();
        self.hwnd = HWND::default();
        self.on_action = None;
        self.on_inspector = None;
        self.initialized = false;
    }

    pub fn update_config(&mut self, config: &AppConfig) {
        self.processor.set_bindings(config.hid_bindings.clone());
        self.processor.set_inspector_enabled(config.hid_inspector);
        if self.initialized {
            self.register_devices();
        }
    }

    fn register_devices(&mut self) -> bool {
        if self.hwnd.0.is_null() {
            return false;
        }

        self.unregister_devices();

        let mut page_only_pages: BTreeSet<u16> = BTreeSet::new();
        let mut specific_usages: BTreeSet<(u16, u16)> = BTreeSet::new();
        let mut bound_pages: BTreeSet<u16> = BTreeSet::new();

        if self.processor.inspector_enabled() {
            page_only_pages.insert(0x0C);
        } else {
            specific_usages.insert((0x0C, 0x01)); // Consumer Control
        }

        for b in self.processor.bindings() {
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

        // In Inspector mode, register connected non-mouse/keyboard/touchpad/sensor HID pages
        if self.processor.inspector_enabled() {
            let mut num_devices: u32 = 0;
            let list_res = unsafe {
                GetRawInputDeviceList(None, &mut num_devices, size_of::<RAWINPUTDEVICELIST>() as u32)
            };
            if list_res == 0 && num_devices > 0 {
                let mut dev_list = vec![RAWINPUTDEVICELIST::default(); num_devices as usize];
                let count = unsafe {
                    GetRawInputDeviceList(
                        Some(dev_list.as_mut_ptr()),
                        &mut num_devices,
                        size_of::<RAWINPUTDEVICELIST>() as u32,
                    )
                };
                if count != u32::MAX {
                    for dev in dev_list.iter().take(count as usize) {
                        if dev.dwType != RIM_TYPEHID {
                            continue;
                        }
                        let mut rdi = RID_DEVICE_INFO {
                            cbSize: size_of::<RID_DEVICE_INFO>() as u32,
                            ..Default::default()
                        };
                        let mut sz = size_of::<RID_DEVICE_INFO>() as u32;
                        let info_res = unsafe {
                            GetRawInputDeviceInfoW(
                                Some(dev.hDevice),
                                RIDI_DEVICEINFO,
                                Some(&mut rdi as *mut _ as *mut c_void),
                                &mut sz,
                            )
                        };
                        if info_res != u32::MAX {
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
                }
            }
        }

        let mut rids = Vec::new();
        let mut pending_regs = Vec::new();
        for &page in &page_only_pages {
            rids.push(RAWINPUTDEVICE {
                usUsagePage: page,
                usUsage: 0x00,
                dwFlags: RIDEV_PAGEONLY | RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                hwndTarget: self.hwnd,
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
                hwndTarget: self.hwnd,
            });
            pending_regs.push(RegisteredDevice {
                usage_page: page,
                usage,
                page_only: false,
            });
        }

        let mut any_ok = false;
        for (rid, reg) in rids.iter().zip(pending_regs.iter()) {
            let ok = unsafe {
                RegisterRawInputDevices(std::slice::from_ref(rid), size_of::<RAWINPUTDEVICE>() as u32)
            };
            if ok.is_ok() {
                self.registered_devices.push(*reg);
                any_ok = true;
            }
        }
        any_ok
    }

    fn get_or_cache_device(&mut self, h_device: HANDLE) -> Option<&CachedDeviceInfo> {
        if h_device.0.is_null() {
            return None;
        }
        let key = h_device.0 as isize;
        if self.device_cache.contains_key(&key) {
            return self.device_cache.get(&key).filter(|c| c.valid);
        }

        let mut info = CachedDeviceInfo::default();

        let mut rdi = RID_DEVICE_INFO {
            cbSize: size_of::<RID_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        let mut rdi_size = size_of::<RID_DEVICE_INFO>() as u32;
        let rdi_res = unsafe {
            GetRawInputDeviceInfoW(
                Some(h_device),
                RIDI_DEVICEINFO,
                Some(&mut rdi as *mut _ as *mut c_void),
                &mut rdi_size,
            )
        };
        if rdi_res != u32::MAX && rdi.dwType == RIM_TYPEHID {
            let hid = unsafe { rdi.Anonymous.hid };
            info.vendor_id = (hid.dwVendorId & 0xFFFF) as u16;
            info.product_id = (hid.dwProductId & 0xFFFF) as u16;
        }

        let mut name_len: u32 = 0;
        if unsafe { GetRawInputDeviceInfoW(Some(h_device), RIDI_DEVICENAME, None, &mut name_len) }
            == 0
            && name_len > 0
        {
            let mut buf = vec![0u16; name_len as usize];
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
        if unsafe { GetRawInputDeviceInfoW(Some(h_device), RIDI_PREPARSEDDATA, None, &mut ppd_size) }
            != 0
            || ppd_size == 0
        {
            self.device_cache.insert(key, info);
            return None;
        }

        info.preparsed_data = vec![0u8; ppd_size as usize];
        let ppd_res = unsafe {
            GetRawInputDeviceInfoW(
                Some(h_device),
                RIDI_PREPARSEDDATA,
                Some(info.preparsed_data.as_mut_ptr() as *mut c_void),
                &mut ppd_size,
            )
        };
        if ppd_res == u32::MAX {
            self.device_cache.insert(key, info);
            return None;
        }

        let ppd = PHIDP_PREPARSED_DATA(info.preparsed_data.as_mut_ptr() as isize);
        let mut caps = HIDP_CAPS::default();
        if unsafe { HidP_GetCaps(ppd, &mut caps) } != HIDP_STATUS_SUCCESS {
            self.device_cache.insert(key, info);
            return None;
        }

        if caps.NumberInputButtonCaps > 0 {
            let mut len = caps.NumberInputButtonCaps;
            let mut btn_caps = vec![HIDP_BUTTON_CAPS::default(); len as usize];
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
        self.device_cache.insert(key, info);
        self.device_cache.get(&key)
    }

    pub fn handle_raw_input(&mut self, lparam: LPARAM, now_ms: u64) -> bool {
        #[repr(C, align(8))]
        struct AlignedStackBuf([u8; 128]);
        const _: () = assert!(std::mem::align_of::<RAWINPUT>() <= std::mem::align_of::<AlignedStackBuf>());

        let mut stack_buf = AlignedStackBuf([0u8; 128]);
        let mut heap_buf: Vec<u64> = Vec::new();
        let h_raw = HRAWINPUT(lparam.0 as *mut c_void);

        let mut size = stack_buf.0.len() as u32;
        let copied = unsafe {
            GetRawInputData(
                h_raw,
                RID_INPUT,
                Some(stack_buf.0.as_mut_ptr() as *mut c_void),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };

        let buf_slice: &mut [u8] = if copied != u32::MAX {
            if (copied as usize) < size_of::<RAWINPUTHEADER>()
                || (copied as usize) > stack_buf.0.len()
            {
                return false;
            }
            &mut stack_buf.0[..copied as usize]
        } else {
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return false;
            }
            let mut required_size: u32 = 0;
            if unsafe {
                GetRawInputData(
                    h_raw,
                    RID_INPUT,
                    None,
                    &mut required_size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            } != 0
                || (required_size as usize) < size_of::<RAWINPUTHEADER>()
            {
                return false;
            }
            let words = (required_size as usize).div_ceil(size_of::<u64>());
            heap_buf.resize(words, 0);
            let got = unsafe {
                GetRawInputData(
                    h_raw,
                    RID_INPUT,
                    Some(heap_buf.as_mut_ptr() as *mut c_void),
                    &mut required_size,
                    size_of::<RAWINPUTHEADER>() as u32,
                )
            };
            if got != required_size || (got as usize) > heap_buf.len() * size_of::<u64>() {
                return false;
            }
            unsafe {
                std::slice::from_raw_parts_mut(heap_buf.as_mut_ptr() as *mut u8, got as usize)
            }
        };

        if buf_slice.len() < size_of::<RAWINPUT>() {
            return false;
        }
        let buf_base = buf_slice.as_ptr() as usize;
        let (dw_type, h_device, count, report_size, raw_data_offset) = {
            let raw = unsafe { &*(buf_slice.as_ptr() as *const RAWINPUT) };
            let hid = unsafe { &raw.data.hid };
            let offset = (hid.bRawData.as_ptr() as usize).saturating_sub(buf_base);
            (
                raw.header.dwType,
                raw.header.hDevice,
                hid.dwCount,
                hid.dwSizeHid,
                offset,
            )
        };

        if dw_type != RIM_TYPEHID.0 || report_size == 0 {
            return false;
        }
        if self.get_or_cache_device(h_device).is_none() {
            return false;
        }

        let key = h_device.0 as isize;
        let mut handled = false;
        let report_len = report_size as usize;

        for i in 0..count {
            let Some(rel_off) = (i as usize).checked_mul(report_len) else {
                break;
            };
            let Some(start) = raw_data_offset.checked_add(rel_off) else {
                break;
            };
            let Some(end) = start.checked_add(report_len) else {
                break;
            };
            if end > buf_slice.len() {
                break;
            }
            let report_bytes = &mut buf_slice[start..end];

            let (rep_id, vendor_id, product_id, device_name, report_has_buttons, mut rep_events) = {
                let Some(cached) = self.device_cache.get_mut(&key) else {
                    break;
                };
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
                let mut events = Vec::new();
                let mut includes_button_state = false;

                // 1. Read all pressed Button usages across all pages
                let max_usages = if report_has_buttons {
                    unsafe { HidP_MaxUsageListLength(HidP_Input, Some(0), ppd) }
                } else {
                    0
                };
                if max_usages > 0 {
                    let mut usages = vec![USAGE_AND_PAGE::default(); max_usages as usize];
                    let mut num_usages = max_usages;
                    let st = unsafe {
                        HidP_GetUsagesEx(
                            HidP_Input,
                            Some(0),
                            usages.as_mut_ptr(),
                            &mut num_usages,
                            ppd,
                            report_bytes,
                        )
                    };
                    if st == HIDP_STATUS_SUCCESS {
                        includes_button_state = true;
                        for u in usages.iter().take(num_usages as usize) {
                            events.push(HidUsageEvent {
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
                if !cached.value_caps.is_empty() {
                    for vc in &cached.value_caps {
                        if vc.IsRange != 0 {
                            continue;
                        }
                        if cached.uses_report_ids && vc.ReportID != 0 && vc.ReportID != rep_id {
                            continue;
                        }

                        let up = vc.UsagePage;
                        let u = unsafe { vc.Anonymous.NotRange.Usage };

                        let mut interesting = self.processor.inspector_enabled();
                        if !interesting {
                            for b in self.processor.bindings() {
                                if b.usage_page == up
                                    && b.usage == u
                                    && b.mode != HidValueMode::Button
                                {
                                    interesting = true;
                                    break;
                                }
                            }
                        }
                        if !interesting {
                            continue;
                        }

                        let mut scaled_val: i32 = 0;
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
                                scaled_val =
                                    Self::decode_raw_usage_value(raw_val, vc.LogicalMin, vc.BitSize);
                            }
                        }
                        if st == HIDP_STATUS_SUCCESS {
                            events.push(HidUsageEvent {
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
                }

                (
                    rep_id,
                    cached.vendor_id,
                    cached.product_id,
                    cached.device_name.clone(),
                    includes_button_state,
                    events,
                )
            };

            let rep = HidDeviceReport {
                device_key: h_device.0 as usize,
                report_id: rep_id,
                vendor_id,
                product_id,
                device_name,
                events: std::mem::take(&mut rep_events),
                includes_button_state: report_has_buttons,
            };

            let mut logs = Vec::new();
            let actions = if self.processor.inspector_enabled() {
                self.processor.process_report(&rep, now_ms, Some(&mut logs))
            } else {
                self.processor.process_report(&rep, now_ms, None)
            };

            if !logs.is_empty() {
                self.append_inspector_logs(&logs, now_ms);
                if let Some(cb) = self.on_inspector.as_mut() {
                    for log in &logs {
                        cb(log);
                    }
                }
            }
            for act in &actions {
                handled = true;
                if let Some(cb) = self.on_action.as_mut() {
                    cb(act);
                }
            }
        }

        self.sync_repeat_timer();
        handled
    }

    pub fn handle_device_change(&mut self, wparam: WPARAM, lparam: LPARAM) {
        let wp = wparam.0 as u32;
        let h_device = lparam.0 as isize;
        if wp == GIDC_REMOVAL && h_device != 0 {
            self.device_cache.remove(&h_device);
            self.processor.remove_device(h_device as usize);
            self.sync_repeat_timer();
        } else if wp == GIDC_ARRIVAL && self.processor.inspector_enabled() {
            self.register_devices();
        }
    }

    pub fn handle_timer(&mut self, timer_id: WPARAM, now_ms: u64) {
        if timer_id.0 != Self::REPEAT_TIMER_ID {
            return;
        }
        let actions = self.processor.tick_repeat(now_ms);
        if let Some(cb) = self.on_action.as_mut() {
            for act in &actions {
                cb(act);
            }
        }
        self.sync_repeat_timer();
    }

    fn sync_repeat_timer(&mut self) {
        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            return;
        }
        let need_timer = self.processor.has_held_devices();
        if need_timer && !self.timer_active {
            unsafe {
                SetTimer(Some(self.hwnd), Self::REPEAT_TIMER_ID, 30, None);
            }
            self.timer_active = true;
        } else if !need_timer && self.timer_active {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), Self::REPEAT_TIMER_ID);
            }
            self.timer_active = false;
        }
    }

    fn append_inspector_logs(&mut self, entries: &[HidInspectorLogEntry], now_ms: u64) {
        if entries.is_empty() {
            return;
        }

        // Rate-limit noisy vendor/sensor HID streams (max 30 entries per 250ms window)
        if now_ms < self.inspector_throttle_window_ms
            || (now_ms - self.inspector_throttle_window_ms) >= 250
        {
            self.inspector_throttle_window_ms = now_ms;
            self.inspector_throttle_count = 0;
        }
        if self.inspector_throttle_count >= 30 {
            return;
        }

        if self.inspector_log_path.as_os_str().is_empty() {
            self.inspector_log_path = default_inspector_log_path();
        }
        if !self.inspector_dir_created {
            if let Some(parent) = self.inspector_log_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            self.inspector_dir_created = true;
        }

        let Ok(mut out) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.inspector_log_path)
        else {
            return;
        };

        let st = unsafe { GetLocalTime() };
        for entry in entries {
            if self.inspector_throttle_count >= 30 {
                break;
            }
            self.inspector_throttle_count += 1;
            let kind = if entry.is_button { "Button" } else { "Value" };
            let _ = writeln!(
                out,
                "{:02}:{:02}:{:02}.{:03} VID=0x{:04X} PID=0x{:04X} UsagePage=0x{:02X} Usage=0x{:02X} {}={}",
                st.wHour,
                st.wMinute,
                st.wSecond,
                st.wMilliseconds,
                entry.vendor_id,
                entry.product_id,
                entry.usage_page,
                entry.usage,
                kind,
                entry.value
            );
        }
    }

    pub fn decode_raw_usage_value(raw_val: u32, logical_min: i32, bit_size: u16) -> i32 {
        if logical_min < 0 && bit_size > 0 && bit_size < 32 {
            let shift = bit_size as u32;
            let sign_bit = 1u32 << (shift - 1);
            if (raw_val & sign_bit) != 0 {
                return (raw_val | (!0u32 << shift)) as i32;
            }
        }
        raw_val as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, UnregisterClassW,
        HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    };

    fn default_test_bindings() -> Vec<HidBinding> {
        vec![
            HidBinding {
                usage_page: 0x0C,
                usage: 0x6F,
                action: HidAction::BrightnessUp,
                mode: HidValueMode::Button,
                step_override: 0,
                vendor_id: 0,
                product_id: 0,
            },
            HidBinding {
                usage_page: 0x0C,
                usage: 0x70,
                action: HidAction::BrightnessDown,
                mode: HidValueMode::Button,
                step_override: 0,
                vendor_id: 0,
                product_id: 0,
            },
        ]
    }

    /// Port of `TestHidProcessorRepeatAndCustom` from `tests/test_main.cpp`.
    #[test]
    fn test_hid_processor_repeat_and_custom() {
        let mut bindings = default_test_bindings();
        bindings.push(HidBinding {
            usage_page: 0x0C,
            usage: 0x6F,
            action: HidAction::BrightnessUp,
            mode: HidValueMode::Button,
            step_override: 25,
            vendor_id: 0x1111,
            product_id: 0x2222,
        });
        bindings.push(HidBinding {
            usage_page: 0x01,
            usage: 0x37,
            action: HidAction::BrightnessUp,
            mode: HidValueMode::RelativeDelta,
            step_override: 5,
            vendor_id: 0,
            product_id: 0,
        });
        bindings.push(HidBinding {
            usage_page: 0xFF00,
            usage: 0x05,
            action: HidAction::BrightnessUp,
            mode: HidValueMode::AbsoluteValue,
            step_override: 0,
            vendor_id: 0,
            product_id: 0,
        });

        let mut proc = HidInputProcessor::new();
        proc.set_bindings(bindings);
        proc.set_inspector_enabled(true);

        // 1. Press 0x0C:0x6F on generic keyboard (device 1) at t=1000
        let rep_press = HidDeviceReport {
            device_key: 1,
            vendor_id: 0x045E,
            product_id: 0x0001,
            events: vec![HidUsageEvent {
                usage_page: 0x0C,
                usage: 0x6F,
                value: 1,
                logical_min: 0,
                logical_max: 1,
                is_button: true,
                is_pressed: true,
            }],
            ..Default::default()
        };

        let mut logs = Vec::new();
        let a1 = proc.process_report(&rep_press, 1000, Some(&mut logs));
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].action, HidAction::BrightnessUp);
        assert_eq!(a1[0].step_override, 0);
        assert_eq!(logs.len(), 1);
        assert!(proc.has_held_devices());

        // Duplicate held report at t=1050 should NOT fire extra step
        let a_dup = proc.process_report(&rep_press, 1050, None);
        assert!(a_dup.is_empty());

        // Repeat timer
        assert!(proc.tick_repeat(1399).is_empty());
        assert_eq!(proc.tick_repeat(1400).len(), 1);
        assert!(proc.tick_repeat(1519).is_empty());
        assert_eq!(proc.tick_repeat(1520).len(), 1);

        // Per-device isolation
        let rep_other_release = HidDeviceReport {
            device_key: 2,
            ..Default::default()
        };
        proc.process_report(&rep_other_release, 1600, None);
        assert!(proc.has_held_devices());

        // 10s safety timeout
        assert!(proc.tick_repeat(11_000).is_empty());
        assert!(!proc.has_held_devices());

        // 2. Specific VID/PID binding
        let rep_custom = HidDeviceReport {
            device_key: 3,
            vendor_id: 0x1111,
            product_id: 0x2222,
            events: vec![HidUsageEvent {
                usage_page: 0x0C,
                usage: 0x6F,
                value: 1,
                logical_min: 0,
                logical_max: 1,
                is_button: true,
                is_pressed: true,
            }],
            ..Default::default()
        };
        let a_custom = proc.process_report(&rep_custom, 12_000, None);
        assert_eq!(a_custom.len(), 1);
        assert_eq!(a_custom[0].step_override, 25);

        // Release device 3
        let rep_custom_rel = HidDeviceReport {
            device_key: 3,
            ..Default::default()
        };
        proc.process_report(&rep_custom_rel, 12_050, None);
        assert!(!proc.has_held_devices());

        // 3. Rotary RelativeDelta
        let mut rep_dial = HidDeviceReport {
            device_key: 4,
            events: vec![HidUsageEvent {
                usage_page: 0x01,
                usage: 0x37,
                value: 2,
                logical_min: -127,
                logical_max: 127,
                is_button: false,
                is_pressed: false,
            }],
            ..Default::default()
        };
        let a_dial_up = proc.process_report(&rep_dial, 13_000, None);
        assert_eq!(a_dial_up.len(), 2);
        assert_eq!(a_dial_up[0].action, HidAction::BrightnessUp);
        assert_eq!(a_dial_up[0].step_override, 5);

        rep_dial.events[0].value = -1;
        let a_dial_down = proc.process_report(&rep_dial, 13_010, None);
        assert_eq!(a_dial_down.len(), 1);
        assert_eq!(a_dial_down[0].action, HidAction::BrightnessDown);

        // 4. AbsoluteValue
        let rep_abs = HidDeviceReport {
            device_key: 5,
            events: vec![HidUsageEvent {
                usage_page: 0xFF00,
                usage: 0x05,
                value: 128,
                logical_min: 0,
                logical_max: 255,
                is_button: false,
                is_pressed: false,
            }],
            ..Default::default()
        };
        let a_abs = proc.process_report(&rep_abs, 14_000, None);
        assert_eq!(a_abs.len(), 1);
        assert!(a_abs[0].is_absolute);
        assert_eq!(a_abs[0].absolute_value, 50);

        // 5. Multi-Report-ID isolation
        let rep_id1 = HidDeviceReport {
            device_key: 99,
            report_id: 1,
            events: vec![HidUsageEvent {
                usage_page: 0x0C,
                usage: 0x6F,
                value: 1,
                logical_min: 0,
                logical_max: 1,
                is_button: true,
                is_pressed: true,
            }],
            ..Default::default()
        };
        assert_eq!(proc.process_report(&rep_id1, 15_000, None).len(), 1);
        assert_eq!(proc.held_device_count(), 1);

        let rep_id2 = HidDeviceReport {
            device_key: 99,
            report_id: 2,
            ..Default::default()
        };
        proc.process_report(&rep_id2, 15_050, None);
        assert_eq!(proc.held_device_count(), 1);
        assert_eq!(proc.tick_repeat(15_400).len(), 1);

        proc.remove_device(99);
        assert!(!proc.has_held_devices());

        // 6. Signed two's-complement raw HID value decoding
        assert_eq!(HidListener::decode_raw_usage_value(0xFF, -127, 8), -1);
        assert_eq!(HidListener::decode_raw_usage_value(0xFE, -127, 8), -2);
        assert_eq!(HidListener::decode_raw_usage_value(0x01, -127, 8), 1);
        assert_eq!(HidListener::decode_raw_usage_value(0xFFFE, -32768, 16), -2);
        assert_eq!(HidListener::decode_raw_usage_value(0xFF, 0, 8), 255);

        // 7. Shared reportId with both button and value usages
        let press_shared = HidDeviceReport {
            device_key: 200,
            report_id: 1,
            includes_button_state: true,
            events: vec![
                HidUsageEvent {
                    usage_page: 0x0C,
                    usage: 0x6F,
                    value: 1,
                    logical_min: 0,
                    logical_max: 1,
                    is_button: true,
                    is_pressed: true,
                },
                HidUsageEvent {
                    usage_page: 0x01,
                    usage: 0x37,
                    value: 0,
                    logical_min: -127,
                    logical_max: 127,
                    is_button: false,
                    is_pressed: false,
                },
            ],
            ..Default::default()
        };
        assert_eq!(proc.process_report(&press_shared, 20_000, None).len(), 1);
        assert!(proc.has_held_devices());

        // Value-only packet on a report that explicitly does NOT carry button state must NOT release
        let value_no_buttons = HidDeviceReport {
            device_key: 200,
            report_id: 1,
            includes_button_state: false,
            events: vec![HidUsageEvent {
                usage_page: 0x01,
                usage: 0x37,
                value: 0,
                logical_min: -127,
                logical_max: 127,
                is_button: false,
                is_pressed: false,
            }],
            ..Default::default()
        };
        assert!(proc.process_report(&value_no_buttons, 20_020, None).is_empty());
        assert!(proc.has_held_devices());

        // Release report on shared reportId containing value usage and 0 pressed buttons MUST release
        let release_shared = HidDeviceReport {
            device_key: 200,
            report_id: 1,
            includes_button_state: true,
            events: vec![HidUsageEvent {
                usage_page: 0x01,
                usage: 0x37,
                value: 0,
                logical_min: -127,
                logical_max: 127,
                is_button: false,
                is_pressed: false,
            }],
            ..Default::default()
        };
        assert!(proc.process_report(&release_shared, 20_050, None).is_empty());
        assert!(!proc.has_held_devices());
    }

    /// Port of HID part of `TestEdgeCases` from `tests/test_main.cpp`.
    #[test]
    fn test_hid_inspector_disabled_produces_no_logs() {
        let mut proc = HidInputProcessor::new();
        proc.set_bindings(default_test_bindings());
        proc.set_inspector_enabled(false);
        let rep = HidDeviceReport {
            device_key: 1,
            events: vec![HidUsageEvent {
                usage_page: 0x0C,
                usage: 0x6F,
                value: 1,
                logical_min: 0,
                logical_max: 1,
                is_button: true,
                is_pressed: true,
            }],
            ..Default::default()
        };
        let mut logs = Vec::new();
        let acts = proc.process_report(&rep, 1000, Some(&mut logs));
        assert_eq!(acts.len(), 1);
        assert!(logs.is_empty());
    }

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Port of `TestHidListenerRegisterUnregister` from `tests/test_main.cpp`.
    #[test]
    fn test_hid_listener_register_unregister() {
        let h_inst = unsafe { GetModuleHandleW(None).unwrap() };
        let class_name = w!("LumaTray_TestHidHost_Rs");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: h_inst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) };

        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(h_inst.into()),
                None,
            )
        }
        .expect("CreateWindowExW failed");

        let mut cfg = AppConfig {
            hid_bindings: default_test_bindings(),
            ..Default::default()
        };

        let mut listener = HidListener::new();
        assert!(listener.initialize(hwnd, &cfg, Box::new(|_| {}), None));

        cfg.hid_inspector = true;
        listener.update_config(&cfg);
        cfg.hid_inspector = false;
        listener.update_config(&cfg);

        listener.shutdown();
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
        }
    }
}
