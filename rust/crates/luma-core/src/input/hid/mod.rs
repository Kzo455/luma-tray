//! Pure HID binding matching, report value decoding, repeat state machine, and inspector formatting.
//!
//! This module lives in `luma-core`, has zero `windows` dependencies, and forbids `unsafe`.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::types::{
    Clock, HidAction, HidBinding, HidInspectorLogEntry, HidValueMode, clamp_brightness,
};

#[inline]
const fn invert_action(a: HidAction) -> HidAction {
    match a {
        HidAction::BrightnessUp => HidAction::BrightnessDown,
        HidAction::BrightnessDown => HidAction::BrightnessUp,
        HidAction::None => HidAction::None,
    }
}

/// Decodes a raw unsigned HID usage value into a signed integer using two's complement
/// when `logical_min < 0` and `bit_size` is in `1..32`.
#[inline]
pub const fn decode_raw_usage_value(raw_val: u32, logical_min: i32, bit_size: u16) -> i32 {
    if logical_min < 0 && bit_size > 0 && bit_size < 32 {
        let shift = bit_size as u32;
        let sign_bit = 1u32 << (shift - 1);
        if (raw_val & sign_bit) != 0 {
            return (raw_val | (!0u32 << shift)) as i32;
        }
    }
    raw_val as i32
}

/// Formats a single HID inspector log entry line (without trailing newline).
pub fn format_inspector_log_line(
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
    entry: &HidInspectorLogEntry,
) -> String {
    let kind = if entry.is_button { "Button" } else { "Value" };
    let mut line = String::with_capacity(96);
    let _ = write!(
        line,
        "{hour:02}:{minute:02}:{second:02}.{milliseconds:03} VID=0x{:04X} PID=0x{:04X} UsagePage=0x{:02X} Usage=0x{:02X} {kind}={}",
        entry.vendor_id, entry.product_id, entry.usage_page, entry.usage, entry.value
    );
    line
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
    usage_page: u16,
    usage: u16,
    action: HidAction,
    step_override: i32,
    press_start_ms: u64,
    next_repeat_ms: u64,
}

/// Pure logic processor for HID events, custom bindings, per-device/report-ID held state,
/// repeat timing, and 10s safety timeout.
#[derive(Debug, Default)]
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

    /// Processes a decoded HID report using a [`Clock`] seam.
    pub fn process_report_with_clock(
        &mut self,
        report: &HidDeviceReport,
        clock: &dyn Clock,
        out_inspector_logs: Option<&mut Vec<HidInspectorLogEntry>>,
    ) -> Vec<HidTriggeredAction> {
        self.process_report(report, clock.now_ms(), out_inspector_logs)
    }

    /// Processes a decoded HID report into caller-supplied output buffers to avoid
    /// per-report allocations on the hot path.
    pub fn process_report_into(
        &mut self,
        report: &HidDeviceReport,
        now_ms: u64,
        out_actions: &mut Vec<HidTriggeredAction>,
        mut out_inspector_logs: Option<&mut Vec<HidInspectorLogEntry>>,
    ) {
        let mut has_any_button_event = false;
        let mut held_button_still_pressed = false;
        let hold_key = Self::make_hold_key(report.device_key, report.report_id);

        for ev in &report.events {
            if ev.is_button {
                has_any_button_event = true;
                if !ev.is_pressed {
                    continue;
                }

                if self.inspector_enabled
                    && let Some(logs) = out_inspector_logs.as_deref_mut()
                {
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

                if let Some(existing) = self.held_devices.get(&hold_key)
                    && existing.usage_page == ev.usage_page
                    && existing.usage == ev.usage
                {
                    held_button_still_pressed = true;
                    continue;
                }

                if let Some(b) =
                    self.match_binding(ev.usage_page, ev.usage, report.vendor_id, report.product_id)
                    && b.mode == HidValueMode::Button
                {
                    let action = b.action;
                    let step_override = b.step_override;
                    out_actions.push(HidTriggeredAction {
                        action,
                        step_override,
                        is_absolute: false,
                        absolute_value: 0,
                    });

                    let hs = HeldState {
                        device_key: report.device_key,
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
            } else {
                if self.inspector_enabled
                    && ev.value != 0
                    && let Some(logs) = out_inspector_logs.as_deref_mut()
                {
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
                        out_actions.push(HidTriggeredAction {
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
                    out_actions.push(HidTriggeredAction {
                        action: b.action,
                        step_override: 0,
                        is_absolute: true,
                        absolute_value: pct,
                    });
                }
            }
        }

        // If no pressed matching button was in this button-capable report, release held state.
        if !held_button_still_pressed
            && self.held_devices.contains_key(&hold_key)
            && (has_any_button_event || report.events.is_empty() || report.includes_button_state)
        {
            self.held_devices.remove(&hold_key);
        }
    }

    pub fn process_report(
        &mut self,
        report: &HidDeviceReport,
        now_ms: u64,
        out_inspector_logs: Option<&mut Vec<HidInspectorLogEntry>>,
    ) -> Vec<HidTriggeredAction> {
        let mut actions = Vec::new();
        self.process_report_into(report, now_ms, &mut actions, out_inspector_logs);
        actions
    }

    /// Evaluates repeat timing for held buttons using a [`Clock`] seam.
    pub fn tick_repeat_with_clock(&mut self, clock: &dyn Clock) -> Vec<HidTriggeredAction> {
        self.tick_repeat(clock.now_ms())
    }

    /// Evaluates repeat timing into a caller-supplied output buffer.
    pub fn tick_repeat_into(&mut self, now_ms: u64, out_actions: &mut Vec<HidTriggeredAction>) {
        self.held_devices.retain(|_, hs| {
            if now_ms >= hs.press_start_ms
                && (now_ms - hs.press_start_ms) >= Self::MAX_HOLD_DURATION_MS
            {
                return false;
            }
            if now_ms >= hs.next_repeat_ms {
                out_actions.push(HidTriggeredAction {
                    action: hs.action,
                    step_override: hs.step_override,
                    is_absolute: false,
                    absolute_value: 0,
                });
                hs.next_repeat_ms = now_ms + Self::REPEAT_INTERVAL_MS;
            }
            true
        });
    }

    pub fn tick_repeat(&mut self, now_ms: u64) -> Vec<HidTriggeredAction> {
        let mut actions = Vec::new();
        self.tick_repeat_into(now_ms, &mut actions);
        actions
    }

    pub fn remove_device(&mut self, device_key: usize) {
        self.held_devices
            .retain(|_, hs| hs.device_key != device_key);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakeClock {
        now: AtomicU64,
    }

    impl FakeClock {
        fn new(start_ms: u64) -> Self {
            Self {
                now: AtomicU64::new(start_ms),
            }
        }

        fn set(&self, ms: u64) {
            self.now.store(ms, Ordering::Relaxed);
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.now.load(Ordering::Relaxed)
        }
    }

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

    /// Port of `TestHidProcessorRepeatAndCustom` from `tests/test_main.cpp`,
    /// driven deterministically via `FakeClock`.
    #[test]
    fn test_hid_processor_repeat_and_custom() {
        let clock = FakeClock::new(1000);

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
        let a1 = proc.process_report_with_clock(&rep_press, &clock, Some(&mut logs));
        assert_eq!(a1.len(), 1);
        assert_eq!(a1[0].action, HidAction::BrightnessUp);
        assert_eq!(a1[0].step_override, 0);
        assert_eq!(logs.len(), 1);
        assert!(proc.has_held_devices());

        // Duplicate held report at t=1050 should NOT fire extra step
        clock.set(1050);
        let a_dup = proc.process_report_with_clock(&rep_press, &clock, None);
        assert!(a_dup.is_empty());

        // Repeat timer: INITIAL_REPEAT_DELAY_MS = 400, REPEAT_INTERVAL_MS = 120
        clock.set(1399);
        assert!(proc.tick_repeat_with_clock(&clock).is_empty());
        clock.set(1400);
        assert_eq!(proc.tick_repeat_with_clock(&clock).len(), 1);
        clock.set(1519);
        assert!(proc.tick_repeat_with_clock(&clock).is_empty());
        clock.set(1520);
        assert_eq!(proc.tick_repeat_with_clock(&clock).len(), 1);

        // Per-device isolation
        let rep_other_release = HidDeviceReport {
            device_key: 2,
            ..Default::default()
        };
        clock.set(1600);
        proc.process_report_with_clock(&rep_other_release, &clock, None);
        assert!(proc.has_held_devices());

        // 10s safety timeout (MAX_HOLD_DURATION_MS = 10_000)
        clock.set(11_000);
        assert!(proc.tick_repeat_with_clock(&clock).is_empty());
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
        clock.set(12_000);
        let a_custom = proc.process_report_with_clock(&rep_custom, &clock, None);
        assert_eq!(a_custom.len(), 1);
        assert_eq!(a_custom[0].step_override, 25);

        // Release device 3
        let rep_custom_rel = HidDeviceReport {
            device_key: 3,
            ..Default::default()
        };
        clock.set(12_050);
        proc.process_report_with_clock(&rep_custom_rel, &clock, None);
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
        clock.set(13_000);
        let a_dial_up = proc.process_report_with_clock(&rep_dial, &clock, None);
        assert_eq!(a_dial_up.len(), 2);
        assert_eq!(a_dial_up[0].action, HidAction::BrightnessUp);
        assert_eq!(a_dial_up[0].step_override, 5);

        rep_dial.events[0].value = -1;
        clock.set(13_010);
        let a_dial_down = proc.process_report_with_clock(&rep_dial, &clock, None);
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
        clock.set(14_000);
        let a_abs = proc.process_report_with_clock(&rep_abs, &clock, None);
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
        clock.set(15_000);
        assert_eq!(
            proc.process_report_with_clock(&rep_id1, &clock, None).len(),
            1
        );
        assert_eq!(proc.held_device_count(), 1);

        let rep_id2 = HidDeviceReport {
            device_key: 99,
            report_id: 2,
            ..Default::default()
        };
        clock.set(15_050);
        proc.process_report_with_clock(&rep_id2, &clock, None);
        assert_eq!(proc.held_device_count(), 1);
        clock.set(15_400);
        assert_eq!(proc.tick_repeat_with_clock(&clock).len(), 1);

        proc.remove_device(99);
        assert!(!proc.has_held_devices());

        // 6. Signed two's-complement raw HID value decoding
        assert_eq!(decode_raw_usage_value(0xFF, -127, 8), -1);
        assert_eq!(decode_raw_usage_value(0xFE, -127, 8), -2);
        assert_eq!(decode_raw_usage_value(0x01, -127, 8), 1);
        assert_eq!(decode_raw_usage_value(0xFFFE, -32768, 16), -2);
        assert_eq!(decode_raw_usage_value(0xFF, 0, 8), 255);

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
        clock.set(20_000);
        assert_eq!(
            proc.process_report_with_clock(&press_shared, &clock, None)
                .len(),
            1
        );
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
        clock.set(20_020);
        assert!(
            proc.process_report_with_clock(&value_no_buttons, &clock, None)
                .is_empty()
        );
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
        clock.set(20_050);
        assert!(
            proc.process_report_with_clock(&release_shared, &clock, None)
                .is_empty()
        );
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

    #[test]
    fn test_format_inspector_log_line() {
        let entry = HidInspectorLogEntry {
            vendor_id: 0x1111,
            product_id: 0x00AB,
            usage_page: 0x0C,
            usage: 0x6F,
            value: 1,
            is_button: true,
            pressed: true,
            device_name: String::new(),
        };
        assert_eq!(
            format_inspector_log_line(9, 5, 3, 7, &entry),
            "09:05:03.007 VID=0x1111 PID=0x00AB UsagePage=0x0C Usage=0x6F Button=1"
        );
    }
}
