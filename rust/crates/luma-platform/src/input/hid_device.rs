//! Raw Input HID listener orchestration and inspector log writer.
//!
//! Pure state machine and report decoding live in [`luma_core::input::hid`].
//! Low-level Win32 Raw Input plumbing lives in [`crate::input::raw_input`].

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use windows::Win32::Devices::HumanInterfaceDevice::USAGE_AND_PAGE;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{GIDC_ARRIVAL, GIDC_REMOVAL, IsWindow};

pub use luma_core::input::hid::{
    HidDeviceReport, HidInputProcessor, HidTriggeredAction, HidUsageEvent, decode_raw_usage_value,
    format_inspector_log_line,
};

use crate::config::ConfigManager;
use crate::input::raw_input::{
    AlignedStackBuf, CachedDeviceInfo, RegisteredDevice, extract_hid_events, get_or_cache_device,
    parse_hid_header, read_raw_input_bytes, register_hid_devices, unregister_hid_devices,
};
use crate::timer::{kill_timer, set_timer};
use crate::types::{AppConfig, HidInspectorLogEntry};

pub type HidActionCallback = Box<dyn FnMut(&HidTriggeredAction)>;
pub type HidInspectorCallback = Box<dyn FnMut(&HidInspectorLogEntry)>;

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
    // Reusable scratch buffers to keep the WM_INPUT hot path allocation-free.
    raw_heap_buf: Vec<u64>,
    usages_buf: Vec<USAGE_AND_PAGE>,
    events_buf: Vec<HidUsageEvent>,
    actions_buf: Vec<HidTriggeredAction>,
    logs_buf: Vec<HidInspectorLogEntry>,
}

impl fmt::Debug for HidListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HidListener")
            .field("hwnd", &self.hwnd)
            .field("initialized", &self.initialized)
            .field("timer_active", &self.timer_active)
            .field("cached_devices", &self.device_cache.len())
            .field("registered_devices", &self.registered_devices.len())
            .field("inspector_enabled", &self.processor.inspector_enabled())
            .finish_non_exhaustive()
    }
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
        self.inspector_log_path = ConfigManager::get_inspector_log_path();
        self.inspector_dir_created = false;
        self.processor.set_bindings(config.hid_bindings.clone());
        self.processor.set_inspector_enabled(config.hid_inspector);
        self.initialized = true;
        register_hid_devices(
            self.hwnd,
            self.processor.bindings(),
            self.processor.inspector_enabled(),
            &mut self.registered_devices,
        )
    }

    pub fn shutdown(&mut self) {
        if !self.initialized {
            return;
        }
        if self.timer_active
            && !self.hwnd.0.is_null()
            // SAFETY: `self.hwnd` is checked non-null before querying IsWindow.
            && unsafe { IsWindow(Some(self.hwnd)).as_bool() }
        {
            kill_timer(self.hwnd, Self::REPEAT_TIMER_ID);
            self.timer_active = false;
        }
        unregister_hid_devices(self.hwnd, &mut self.registered_devices);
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
            register_hid_devices(
                self.hwnd,
                self.processor.bindings(),
                self.processor.inspector_enabled(),
                &mut self.registered_devices,
            );
        }
    }

    pub fn handle_raw_input(&mut self, lparam: LPARAM, now_ms: u64) -> bool {
        let mut stack_buf = AlignedStackBuf::default();
        // Temporarily take `raw_heap_buf` out of `self` so `buf_slice` does not alias `&mut self`
        // while dispatching callbacks / writing inspector logs. This is a zero-allocation header move.
        let mut raw_heap_buf = std::mem::take(&mut self.raw_heap_buf);
        let handled =
            self.handle_raw_input_with_buffers(lparam, now_ms, &mut stack_buf, &mut raw_heap_buf);
        self.raw_heap_buf = raw_heap_buf;
        handled
    }

    fn handle_raw_input_with_buffers(
        &mut self,
        lparam: LPARAM,
        now_ms: u64,
        stack_buf: &mut AlignedStackBuf,
        raw_heap_buf: &mut Vec<u64>,
    ) -> bool {
        let Some(buf_slice) = read_raw_input_bytes(lparam, stack_buf, raw_heap_buf) else {
            return false;
        };
        let Some(header) = parse_hid_header(buf_slice) else {
            return false;
        };
        if get_or_cache_device(&mut self.device_cache, header.h_device).is_none() {
            return false;
        }

        let key = header.h_device.0 as isize;
        let report_len = header.report_size as usize;
        let inspector_enabled = self.processor.inspector_enabled();
        let mut handled = false;

        for i in 0..header.count {
            let Some(rel_off) = (i as usize).checked_mul(report_len) else {
                break;
            };
            let Some(start) = header.raw_data_offset.checked_add(rel_off) else {
                break;
            };
            let Some(end) = start.checked_add(report_len) else {
                break;
            };
            if end > buf_slice.len() {
                break;
            }
            let report_bytes = &mut buf_slice[start..end];

            let (rep_id, vendor_id, product_id, device_name, includes_button_state) = {
                let Some(cached) = self.device_cache.get_mut(&key) else {
                    break;
                };
                let (rep_id, includes_button_state) = extract_hid_events(
                    cached,
                    report_bytes,
                    self.processor.bindings(),
                    inspector_enabled,
                    &mut self.usages_buf,
                    &mut self.events_buf,
                );
                let device_name = if inspector_enabled {
                    cached.device_name.clone()
                } else {
                    String::new()
                };
                (
                    rep_id,
                    cached.vendor_id,
                    cached.product_id,
                    device_name,
                    includes_button_state,
                )
            };

            let rep = HidDeviceReport {
                device_key: header.h_device.0 as usize,
                report_id: rep_id,
                vendor_id,
                product_id,
                device_name,
                events: std::mem::take(&mut self.events_buf),
                includes_button_state,
            };

            self.actions_buf.clear();
            self.logs_buf.clear();
            if inspector_enabled {
                self.processor.process_report_into(
                    &rep,
                    now_ms,
                    &mut self.actions_buf,
                    Some(&mut self.logs_buf),
                );
            } else {
                self.processor
                    .process_report_into(&rep, now_ms, &mut self.actions_buf, None);
            }
            // Return the event Vec so its capacity is reused for the next report.
            self.events_buf = rep.events;

            if !self.logs_buf.is_empty() {
                let logs = std::mem::take(&mut self.logs_buf);
                self.append_inspector_logs(&logs, now_ms);
                if let Some(cb) = self.on_inspector.as_mut() {
                    for log in &logs {
                        cb(log);
                    }
                }
                self.logs_buf = logs;
            }
            for act in &self.actions_buf {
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
        let h_device = lparam.0;
        if wp == GIDC_REMOVAL && h_device != 0 {
            self.device_cache.remove(&h_device);
            self.processor.remove_device(h_device as usize);
            self.sync_repeat_timer();
        } else if wp == GIDC_ARRIVAL && self.processor.inspector_enabled() {
            register_hid_devices(
                self.hwnd,
                self.processor.bindings(),
                self.processor.inspector_enabled(),
                &mut self.registered_devices,
            );
        }
    }

    pub fn handle_timer(&mut self, timer_id: WPARAM, now_ms: u64) {
        if timer_id.0 != Self::REPEAT_TIMER_ID {
            return;
        }
        self.actions_buf.clear();
        self.processor
            .tick_repeat_into(now_ms, &mut self.actions_buf);
        if let Some(cb) = self.on_action.as_mut() {
            for act in &self.actions_buf {
                cb(act);
            }
        }
        self.sync_repeat_timer();
    }

    fn sync_repeat_timer(&mut self) {
        // SAFETY: `self.hwnd` is checked non-null before querying IsWindow.
        if self.hwnd.0.is_null() || !unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            return;
        }
        let need_timer = self.processor.has_held_devices();
        if need_timer && !self.timer_active {
            set_timer(self.hwnd, Self::REPEAT_TIMER_ID, 30);
            self.timer_active = true;
        } else if !need_timer && self.timer_active {
            kill_timer(self.hwnd, Self::REPEAT_TIMER_ID);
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
            self.inspector_log_path = ConfigManager::get_inspector_log_path();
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

        // SAFETY: GetLocalTime has no preconditions and always initializes the returned SYSTEMTIME.
        let st = unsafe { GetLocalTime() };
        for entry in entries {
            if self.inspector_throttle_count >= 30 {
                break;
            }
            self.inspector_throttle_count += 1;
            let line = format_inspector_log_line(
                st.wHour,
                st.wMinute,
                st.wSecond,
                st.wMilliseconds,
                entry,
            );
            let _ = writeln!(out, "{line}");
        }
    }

    /// Backwards-compatible delegate to [`luma_core::input::hid::decode_raw_usage_value`].
    #[inline]
    pub fn decode_raw_usage_value(raw_val: u32, logical_min: i32, bit_size: u16) -> i32 {
        decode_raw_usage_value(raw_val, logical_min, bit_size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use luma_core::types::{HidAction, HidBinding, HidValueMode};
    use std::mem::size_of;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassExW,
        UnregisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSEXW,
    };
    use windows::core::w;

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

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        // SAFETY: Forwarding unhandled window messages to DefWindowProcW.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    /// Port of `TestHidListenerRegisterUnregister` from `tests/test_main.cpp`.
    #[test]
    fn test_hid_listener_register_unregister() {
        // SAFETY: Getting the current module handle (None) never fails inside a running test binary.
        let h_inst = unsafe { GetModuleHandleW(None).unwrap() };
        let class_name = w!("LumaTray_TestHidHost_Rs");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: h_inst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // SAFETY: `wc` is valid with static class name and extern "system" wndproc.
        unsafe { RegisterClassExW(&wc) };

        // SAFETY: Creating a message-only window with the registered class.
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
        // SAFETY: Cleaning up the test window and class created above.
        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
        }
    }
}
