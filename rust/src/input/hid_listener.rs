//! Raw Input HID listener and pure HID event processor.
//! Mirror of `src/input/hid_listener.h`.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};

use crate::core::types::{AppConfig, HidAction, HidBinding, HidInspectorLogEntry};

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

/// Pure logic processor for HID events, custom bindings, per-device held state, repeat & 10s timeout.
#[derive(Default)]
pub struct HidInputProcessor {
    bindings: Vec<HidBinding>,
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

    pub fn process_report(
        &mut self,
        _report: &HidDeviceReport,
        _now_ms: u64,
        _out_inspector_logs: Option<&mut Vec<HidInspectorLogEntry>>,
    ) -> Vec<HidTriggeredAction> {
        todo!("port HidInputProcessor::ProcessReport")
    }

    pub fn tick_repeat(&mut self, _now_ms: u64) -> Vec<HidTriggeredAction> {
        todo!("port HidInputProcessor::TickRepeat")
    }

    pub fn remove_device(&mut self, _device_key: usize) {
        todo!("port HidInputProcessor::RemoveDevice")
    }

    pub fn clear_held(&mut self) {
        todo!("port HidInputProcessor::ClearHeld")
    }

    pub fn has_held_devices(&self) -> bool {
        todo!("port HidInputProcessor::HasHeldDevices")
    }

    pub fn held_device_count(&self) -> usize {
        todo!("port HidInputProcessor::HeldDeviceCount")
    }
}

pub type HidActionCallback = Box<dyn FnMut(&HidTriggeredAction)>;
pub type HidInspectorCallback = Box<dyn FnMut(&HidInspectorLogEntry)>;

#[derive(Default)]
pub struct HidListener {
    _private: (),
}

impl HidListener {
    pub const REPEAT_TIMER_ID: usize = 1001;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        _hwnd: HWND,
        _config: &AppConfig,
        _on_action: HidActionCallback,
        _on_inspector: Option<HidInspectorCallback>,
    ) -> bool {
        todo!("port HidListener::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port HidListener::Shutdown")
    }

    pub fn update_config(&mut self, _config: &AppConfig) {
        todo!("port HidListener::UpdateConfig")
    }

    pub fn handle_raw_input(&mut self, _lparam: LPARAM, _now_ms: u64) -> bool {
        todo!("port HidListener::HandleRawInput")
    }

    pub fn handle_device_change(&mut self, _wparam: WPARAM, _lparam: LPARAM) {
        todo!("port HidListener::HandleDeviceChange")
    }

    pub fn handle_timer(&mut self, _timer_id: WPARAM, _now_ms: u64) {
        todo!("port HidListener::HandleTimer")
    }

    pub fn decode_raw_usage_value(_raw_val: u32, _logical_min: i32, _bit_size: u16) -> i32 {
        todo!("port HidListener::DecodeRawUsageValue")
    }
}
