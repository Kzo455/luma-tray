//! Mouse button/modifier + wheel chord state machine and global LL mouse hook.
//! Mirror of `src/input/mouse_chord.h` / `src/input/mouse_chord.cpp`.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount, GetTickCount64};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, GetWindowThreadProcessId, IsWindow, KillTimer,
    PostMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, EVENT_SYSTEM_FOREGROUND,
    HC_ACTION, HHOOK, LLMHF_INJECTED, MSLLHOOKSTRUCT, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_XBUTTONDOWN, WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

use crate::core::config::ConfigManager;
use crate::core::types::{
    AppConfig, MouseButtonMode, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding,
    MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
    WM_APP_MOUSE_CHORD_REPLAY, WM_APP_MOUSE_CHORD_WHEEL, WM_APP_MOUSE_LATENCY_FLUSH,
};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChordButtonState {
    #[default]
    Idle = 0,
    Pending = 1,
    ChordActive = 2,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseChordEventType {
    ButtonDown = 0,
    ButtonUp = 1,
    #[default]
    MouseWheel = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseChordInput {
    pub event_type: MouseChordEventType,
    pub button: MouseButtonTrigger,
    pub wheel_delta: i32,
    pub now_ms: u64,
    pub extra_info: usize,
    pub modifiers: u8,
}

impl Default for MouseChordInput {
    fn default() -> Self {
        Self {
            event_type: MouseChordEventType::MouseWheel,
            button: MouseButtonTrigger::None,
            wheel_delta: 0,
            now_ms: 0,
            extra_info: 0,
            modifiers: MOUSE_MOD_NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseChordOutput {
    pub swallow: bool,
    pub replay_tap: MouseButtonTrigger,
    pub wheel_target: MouseChordTarget,
    pub wheel_delta: i32,
    pub step_override: i32,
    pub chord_generation: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ForegroundModeDecision {
    pub bypassed: bool,
    pub deferred_tap: bool,
}

#[derive(Debug, Clone, Default)]
pub struct MouseTapLatencyRecord {
    pub button: MouseButtonTrigger,
    pub configured_mode: MouseButtonMode,
    pub deferred_tap: bool,
    pub bypassed: bool,
    pub swallowed_down: bool,
    pub swallowed_up: bool,
    pub replayed: bool,
    pub has_wheel: bool,
    pub inj_fallback_matched: bool,
    pub send_input_sent: u32,
    pub down_flags: u32,
    pub up_flags: u32,
    pub inj_down_flags: u32,
    pub inj_up_flags: u32,
    pub down_extra_info: usize,
    pub up_extra_info: usize,
    pub inj_down_extra_info: usize,
    pub inj_up_extra_info: usize,
    pub down_tick64: u64,
    pub up_tick64: u64,
    pub down_queue_lag_ms: i32,
    pub up_queue_lag_ms: i32,
    pub qpc_freq: i64,
    pub qpc_down_enter: i64,
    pub qpc_down_refresh_end: i64,
    pub qpc_down_exit: i64,
    pub qpc_up_enter: i64,
    pub qpc_up_post_replay: i64,
    pub qpc_up_exit: i64,
    pub qpc_replay_enter: i64,
    pub qpc_send_input_start: i64,
    pub qpc_send_input_end: i64,
    pub qpc_inj_down_enter: i64,
    pub qpc_inj_down_exit: i64,
    pub qpc_inj_up_enter: i64,
    pub qpc_inj_up_exit: i64,
    pub trace_id: u64,
    pub active: bool,
}

#[inline]
fn equals_ignore_case(a: &str, b: &str) -> bool {
    let mut ia = a.chars().flat_map(|c| c.to_lowercase());
    let mut ib = b.chars().flat_map(|c| c.to_lowercase());
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return true,
            (Some(ca), Some(cb)) if ca == cb => continue,
            _ => return false,
        }
    }
}

#[inline]
fn extract_base_name(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        Some(pos) => &path[pos + 1..],
        None => path,
    }
}

#[inline]
fn hiword(v: u32) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

#[inline]
fn makeword(lo: u8, hi: u8) -> u16 {
    (lo as u16) | ((hi as u16) << 8)
}

#[inline]
fn makewparam(lo: u16, hi: u16) -> usize {
    (lo as usize) | ((hi as usize) << 16)
}

#[inline]
fn map_x_button(x_btn: u16) -> MouseButtonTrigger {
    if x_btn == XBUTTON1 {
        MouseButtonTrigger::XButton1
    } else if x_btn == XBUTTON2 {
        MouseButtonTrigger::XButton2
    } else {
        MouseButtonTrigger::None
    }
}

#[inline]
fn modifier_specificity(mask: u8) -> i32 {
    let mut count = 0;
    if (mask & MOUSE_MOD_CTRL) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_ALT) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_SHIFT) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_WIN) != 0 {
        count += 1;
    }
    count
}

#[inline]
fn is_valid_binding(b: &MouseShortcutBinding) -> bool {
    b.target != MouseChordTarget::None
        && (b.button != MouseButtonTrigger::None || b.modifiers != MOUSE_MOD_NONE)
}

fn is_foreground_fullscreen_game() -> bool {
    let Ok(state) = (unsafe { SHQueryUserNotificationState() }) else {
        return false;
    };
    state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY || state == QUNS_PRESENTATION_MODE
}

#[inline]
fn query_qpc_now() -> i64 {
    let mut li = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut li);
    }
    li
}

#[inline]
fn query_qpc_freq() -> i64 {
    let mut li = 0i64;
    unsafe {
        let _ = QueryPerformanceFrequency(&mut li);
    }
    li
}

#[inline]
fn qpc_delta_us(start: i64, end: i64, freq: i64) -> i64 {
    if start <= 0 || end <= 0 || end < start || freq <= 0 {
        return -1;
    }
    ((end - start) as i128 * 1_000_000i128 / freq as i128) as i64
}

#[inline]
fn button_trigger_name(btn: MouseButtonTrigger) -> &'static str {
    match btn {
        MouseButtonTrigger::XButton1 => "XButton1",
        MouseButtonTrigger::XButton2 => "XButton2",
        MouseButtonTrigger::Middle => "Middle",
        MouseButtonTrigger::Right => "Right",
        MouseButtonTrigger::None => "None",
    }
}

#[inline]
fn button_mode_name(mode: MouseButtonMode) -> &'static str {
    match mode {
        MouseButtonMode::AlwaysDefer => "defer",
        MouseButtonMode::AlwaysPassThrough => "passthrough",
        MouseButtonMode::Auto => "auto",
    }
}

#[inline]
fn trace_slot_index(btn: MouseButtonTrigger) -> usize {
    match btn {
        MouseButtonTrigger::XButton1 => 0,
        MouseButtonTrigger::XButton2 => 1,
        MouseButtonTrigger::Middle => 2,
        MouseButtonTrigger::Right => 3,
        MouseButtonTrigger::None => 4,
    }
}

#[inline]
fn button_from_slot_index(idx: usize) -> MouseButtonTrigger {
    match idx {
        0 => MouseButtonTrigger::XButton1,
        1 => MouseButtonTrigger::XButton2,
        2 => MouseButtonTrigger::Middle,
        3 => MouseButtonTrigger::Right,
        _ => MouseButtonTrigger::None,
    }
}

pub fn is_process_path_excluded(process_path: &str, excluded_list: &[String]) -> bool {
    let full_path = process_path.trim();
    if full_path.is_empty() || excluded_list.is_empty() {
        return false;
    }
    let base_name = extract_base_name(full_path);

    for raw_entry in excluded_list {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.contains(['\\', '/']) {
            if equals_ignore_case(full_path, entry) {
                return true;
            }
        } else if equals_ignore_case(base_name, entry) {
            return true;
        }
    }
    false
}

pub fn format_mouse_tap_latency_record(rec: &MouseTapLatencyRecord) -> String {
    let refresh_fg_us = qpc_delta_us(rec.qpc_down_enter, rec.qpc_down_refresh_end, rec.qpc_freq);
    let down_hook_us = qpc_delta_us(rec.qpc_down_enter, rec.qpc_down_exit, rec.qpc_freq);
    let up_hook_us = qpc_delta_us(rec.qpc_up_enter, rec.qpc_up_exit, rec.qpc_freq);
    let post_to_replay_us = qpc_delta_us(rec.qpc_up_post_replay, rec.qpc_replay_enter, rec.qpc_freq);
    let send_input_us = qpc_delta_us(rec.qpc_send_input_start, rec.qpc_send_input_end, rec.qpc_freq);
    let send_to_inj_down_us =
        qpc_delta_us(rec.qpc_send_input_start, rec.qpc_inj_down_exit, rec.qpc_freq);
    let send_to_inj_up_us =
        qpc_delta_us(rec.qpc_send_input_start, rec.qpc_inj_up_exit, rec.qpc_freq);
    let release_to_inj_up_us =
        qpc_delta_us(rec.qpc_up_enter, rec.qpc_inj_up_exit, rec.qpc_freq);
    let hold_ms = if rec.up_tick64 >= rec.down_tick64 && rec.down_tick64 > 0 {
        rec.up_tick64 - rec.down_tick64
    } else {
        0
    };

    let mut out = String::with_capacity(384);
    let _ = write!(
        out,
        "btn={} mode={} deferred={} bypassed={} swallow_down={} swallow_up={} replayed={} wheel={} hold_ms={} down_q_lag_ms={} refresh_fg_us={} down_hook_us={} up_q_lag_ms={} up_hook_us={} post_to_replay_us={} sendinput_us={} send_to_inj_down_us={} send_to_inj_up_us={} release_to_inj_up_us={} sent={} inj_fallback={} down_flags=0x{:x} down_extra=0x{:x} up_flags=0x{:x} up_extra=0x{:x} inj_down_extra=0x{:x} inj_up_extra=0x{:x}",
        button_trigger_name(rec.button),
        button_mode_name(rec.configured_mode),
        i32::from(rec.deferred_tap),
        i32::from(rec.bypassed),
        i32::from(rec.swallowed_down),
        i32::from(rec.swallowed_up),
        i32::from(rec.replayed),
        i32::from(rec.has_wheel),
        hold_ms,
        rec.down_queue_lag_ms,
        refresh_fg_us,
        down_hook_us,
        rec.up_queue_lag_ms,
        up_hook_us,
        post_to_replay_us,
        send_input_us,
        send_to_inj_down_us,
        send_to_inj_up_us,
        release_to_inj_up_us,
        rec.send_input_sent,
        i32::from(rec.inj_fallback_matched),
        rec.down_flags,
        rec.down_extra_info,
        rec.up_flags,
        rec.up_extra_info,
        rec.inj_down_extra_info,
        rec.inj_up_extra_info,
    );
    if release_to_inj_up_us >= 0 {
        let release_ms = release_to_inj_up_us as f64 / 1000.0;
        let total_from_driver_up_ms = rec.up_queue_lag_ms as f64 + release_ms;
        let _ = write!(
            out,
            " release_to_inj_up_ms={:.3} raw_up_to_inj_up_ms={:.3}",
            release_ms, total_from_driver_up_ms
        );
    }
    out
}

pub fn evaluate_foreground_mouse_mode(
    mode: MouseButtonMode,
    has_any_binding: bool,
    foreground_process_path: &str,
    excluded_processes: &[String],
    passthrough_processes: &[String],
    is_fullscreen_game: bool,
) -> ForegroundModeDecision {
    if !has_any_binding {
        return ForegroundModeDecision::default();
    }
    if is_process_path_excluded(foreground_process_path, excluded_processes) {
        return ForegroundModeDecision {
            bypassed: true,
            deferred_tap: false,
        };
    }
    match mode {
        MouseButtonMode::AlwaysPassThrough => ForegroundModeDecision {
            bypassed: false,
            deferred_tap: false,
        },
        MouseButtonMode::AlwaysDefer => ForegroundModeDecision {
            bypassed: false,
            deferred_tap: true,
        },
        MouseButtonMode::Auto => {
            let passthrough = is_fullscreen_game
                || is_process_path_excluded(foreground_process_path, passthrough_processes);
            ForegroundModeDecision {
                bypassed: false,
                deferred_tap: !passthrough,
            }
        }
    }
}

fn find_primary_binding_index_for_target(
    bindings: &[MouseShortcutBinding],
    target: MouseChordTarget,
) -> Option<usize> {
    if target == MouseChordTarget::None {
        return None;
    }
    let mut fallback = None;
    for (i, b) in bindings.iter().enumerate() {
        if b.target != target || !is_valid_binding(b) {
            continue;
        }
        if b.modifiers == MOUSE_MOD_NONE {
            return Some(i);
        }
        if fallback.is_none() {
            fallback = Some(i);
        }
    }
    fallback
}

pub fn find_primary_binding_for_target(
    bindings: &[MouseShortcutBinding],
    target: MouseChordTarget,
) -> Option<&MouseShortcutBinding> {
    find_primary_binding_index_for_target(bindings, target).map(|idx| &bindings[idx])
}

pub fn assign_target_trigger(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
    new_modifiers: u8,
) {
    if target == MouseChordTarget::None {
        return;
    }

    if new_button == MouseButtonTrigger::None && new_modifiers == MOUSE_MOD_NONE {
        bindings.retain(|b| b.target != target);
        return;
    }

    let self_idx = find_primary_binding_index_for_target(bindings, target);
    let old_self = self_idx.map(|i| (bindings[i].button, bindings[i].modifiers));

    if let Some((old_btn, old_mods)) = old_self {
        if old_btn == new_button && old_mods == new_modifiers {
            return;
        }
    }

    // Handle conflict with another binding that already uses (new_button, new_modifiers)
    for (i, other) in bindings.iter_mut().enumerate() {
        if Some(i) == self_idx {
            continue;
        }
        if !is_valid_binding(other) {
            continue;
        }
        if other.button == new_button && other.modifiers == new_modifiers {
            if let Some((old_btn, old_mods)) = old_self {
                if other.target != target {
                    other.button = old_btn;
                    other.modifiers = old_mods;
                    continue;
                }
            }
            // Target already has a secondary binding on the exact new trigger, or self had none
            other.target = MouseChordTarget::None;
        }
    }

    if let Some(idx) = self_idx {
        bindings[idx].button = new_button;
        bindings[idx].modifiers = new_modifiers;
    } else {
        bindings.push(MouseShortcutBinding {
            button: new_button,
            modifiers: new_modifiers,
            target,
            step_override: 0,
            invert: false,
        });
    }

    bindings.retain(is_valid_binding);
}

pub fn assign_target_button(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
) {
    assign_target_trigger(bindings, target, new_button, MOUSE_MOD_NONE);
}

pub fn set_target_button_keep_modifiers(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
) {
    if target == MouseChordTarget::None {
        return;
    }
    let mut mods = find_primary_binding_for_target(bindings, target)
        .map(|b| b.modifiers)
        .unwrap_or(MOUSE_MOD_NONE);
    if new_button == MouseButtonTrigger::None && mods == MOUSE_MOD_NONE {
        mods = MOUSE_MOD_CTRL;
    }
    assign_target_trigger(bindings, target, new_button, mods);
}

pub fn toggle_target_modifier(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    mod_flag: u8,
) {
    if target == MouseChordTarget::None || mod_flag == MOUSE_MOD_NONE {
        return;
    }
    let Some(primary) = find_primary_binding_for_target(bindings, target) else {
        assign_target_trigger(bindings, target, MouseButtonTrigger::None, mod_flag);
        return;
    };
    let button = primary.button;
    let next_mods = primary.modifiers ^ mod_flag;
    assign_target_trigger(bindings, target, button, next_mods);
}

pub fn swap_target_bindings(bindings: &mut [MouseShortcutBinding]) {
    for b in bindings.iter_mut() {
        if b.target == MouseChordTarget::Brightness {
            b.target = MouseChordTarget::Volume;
        } else if b.target == MouseChordTarget::Volume {
            b.target = MouseChordTarget::Brightness;
        }
    }
}

pub fn toggle_target_invert(bindings: &mut [MouseShortcutBinding], target: MouseChordTarget) {
    if let Some(idx) = find_primary_binding_index_for_target(bindings, target) {
        bindings[idx].invert = !bindings[idx].invert;
    }
}

pub fn set_target_step(config: &mut AppConfig, target: MouseChordTarget, step: i32) {
    let clamped = step.clamp(1, 50);
    if target == MouseChordTarget::Brightness {
        config.mouse_brightness_step = clamped;
    } else if target == MouseChordTarget::Volume {
        config.mouse_volume_step = clamped;
    } else {
        return;
    }

    if let Some(primary_idx) = find_primary_binding_index_for_target(&config.mouse_shortcuts, target)
    {
        config.mouse_shortcuts[primary_idx].step_override = 0;
    }
}

pub fn get_effective_target_step(config: &AppConfig, target: MouseChordTarget) -> i32 {
    if let Some(b) = find_primary_binding_for_target(&config.mouse_shortcuts, target) {
        if b.step_override > 0 {
            return b.step_override.clamp(1, 50);
        }
    }
    if target == MouseChordTarget::Brightness {
        return config.mouse_brightness_step.clamp(1, 50);
    }
    if target == MouseChordTarget::Volume {
        return config.mouse_volume_step.clamp(1, 50);
    }
    1
}

pub fn format_mouse_button_name(btn: MouseButtonTrigger) -> String {
    match btn {
        MouseButtonTrigger::XButton1 => "Mouse 4".to_string(),
        MouseButtonTrigger::XButton2 => "Mouse 5".to_string(),
        MouseButtonTrigger::Middle => "Middle".to_string(),
        MouseButtonTrigger::Right => "Right".to_string(),
        MouseButtonTrigger::None => "Disabled".to_string(),
    }
}

pub fn format_mouse_trigger_display(binding: &MouseShortcutBinding) -> String {
    if !is_valid_binding(binding) {
        return "Disabled".to_string();
    }
    let mut out = String::new();
    let mut append_part = |part: &str| {
        if !out.is_empty() {
            out.push_str(" + ");
        }
        out.push_str(part);
    };
    if (binding.modifiers & MOUSE_MOD_CTRL) != 0 {
        append_part("Ctrl");
    }
    if (binding.modifiers & MOUSE_MOD_ALT) != 0 {
        append_part("Alt");
    }
    if (binding.modifiers & MOUSE_MOD_SHIFT) != 0 {
        append_part("Shift");
    }
    if (binding.modifiers & MOUSE_MOD_WIN) != 0 {
        append_part("Win");
    }
    if binding.button != MouseButtonTrigger::None {
        let btn_name = format_mouse_button_name(binding.button);
        append_part(&btn_name);
    } else {
        append_part("Wheel");
    }
    out
}

#[derive(Debug, Clone, Copy, Default)]
struct ButtonSlot {
    state: ChordButtonState,
    press_start_ms: u64,
    press_order: u64,
    generation: u32,
    swallowed_down: bool,
}

const BUTTON_SLOT_COUNT: usize = 4; // XButton1, XButton2, Middle, Right

#[derive(Default)]
pub struct MouseChordProcessor {
    bindings: Vec<MouseShortcutBinding>,
    slots: [ButtonSlot; BUTTON_SLOT_COUNT],
    press_order_counter: u64,
    generation_counter: u32,
    last_mod_wheel_modifiers: u8,
    last_mod_wheel_generation: u32,
    uses_modifiers: bool,
    bypassed: bool,
    deferred_tap_enabled: bool,
}

impl MouseChordProcessor {
    pub const INJECTED_EXTRA_INFO: usize = 0x4D43_4844;
    pub const MAX_HOLD_DURATION_MS: u64 = 10_000;

    pub fn new() -> Self {
        Self::default()
    }

    pub const fn is_deferrable_button(btn: MouseButtonTrigger) -> bool {
        matches!(btn, MouseButtonTrigger::XButton1 | MouseButtonTrigger::XButton2)
    }

    #[inline]
    fn slot_index(btn: MouseButtonTrigger) -> Option<usize> {
        match btn {
            MouseButtonTrigger::XButton1 => Some(0),
            MouseButtonTrigger::XButton2 => Some(1),
            MouseButtonTrigger::Middle => Some(2),
            MouseButtonTrigger::Right => Some(3),
            MouseButtonTrigger::None => None,
        }
    }

    pub fn set_bindings(&mut self, bindings: Vec<MouseShortcutBinding>) {
        self.bindings.clear();
        self.uses_modifiers = false;
        for mut b in bindings {
            if !is_valid_binding(&b) {
                continue;
            }
            b.step_override = b.step_override.clamp(0, 50);
            if b.modifiers != MOUSE_MOD_NONE {
                self.uses_modifiers = true;
            }
            self.bindings.push(b);
        }

        for i in 0..BUTTON_SLOT_COUNT {
            if !self.has_binding_for_button(button_from_slot_index(i)) {
                let keep_swallowed_down = self.slots[i].swallowed_down;
                self.slots[i] = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
        }
    }

    pub fn bindings(&self) -> &[MouseShortcutBinding] {
        &self.bindings
    }

    pub fn has_any_binding(&self) -> bool {
        !self.bindings.is_empty()
    }

    pub fn uses_modifiers(&self) -> bool {
        self.uses_modifiers
    }

    pub fn has_binding_for_button(&self, btn: MouseButtonTrigger) -> bool {
        if btn == MouseButtonTrigger::None {
            return false;
        }
        self.bindings
            .iter()
            .any(|b| b.button == btn && b.target != MouseChordTarget::None)
    }

    pub fn set_bypassed(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
        if self.bypassed {
            for slot in &mut self.slots {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
            self.last_mod_wheel_modifiers = 0;
            self.last_mod_wheel_generation = 0;
        }
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    pub fn set_deferred_tap_enabled(&mut self, enabled: bool) {
        self.deferred_tap_enabled = enabled;
    }

    pub fn is_deferred_tap_enabled(&self) -> bool {
        self.deferred_tap_enabled
    }

    pub fn reset(&mut self, preserve_swallowed_down: bool) {
        if preserve_swallowed_down {
            for slot in &mut self.slots {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
        } else {
            self.slots = [ButtonSlot::default(); BUTTON_SLOT_COUNT];
        }
        self.last_mod_wheel_modifiers = 0;
        self.last_mod_wheel_generation = 0;
    }

    fn has_matching_binding_for_button_down(&self, btn: MouseButtonTrigger, modifiers: u8) -> bool {
        if btn == MouseButtonTrigger::None {
            return false;
        }
        self.bindings.iter().any(|b| {
            b.button == btn
                && b.target != MouseChordTarget::None
                && (b.modifiers == MOUSE_MOD_NONE || (modifiers & b.modifiers) == b.modifiers)
        })
    }

    fn find_best_binding_for_button_wheel(
        &self,
        btn: MouseButtonTrigger,
        modifiers: u8,
    ) -> Option<&MouseShortcutBinding> {
        if btn == MouseButtonTrigger::None {
            return None;
        }
        let mut best: Option<&MouseShortcutBinding> = None;
        let mut best_spec = -1;
        for b in &self.bindings {
            if b.button != btn || b.target == MouseChordTarget::None {
                continue;
            }
            if b.modifiers != MOUSE_MOD_NONE && (modifiers & b.modifiers) != b.modifiers {
                continue;
            }
            let spec = modifier_specificity(b.modifiers);
            if spec > best_spec {
                best = Some(b);
                best_spec = spec;
            }
        }
        best
    }

    fn find_modifier_only_binding_for_wheel(
        &self,
        modifiers: u8,
    ) -> Option<&MouseShortcutBinding> {
        if modifiers == MOUSE_MOD_NONE {
            return None;
        }
        self.bindings.iter().find(|b| {
            b.button == MouseButtonTrigger::None
                && b.target != MouseChordTarget::None
                && b.modifiers == modifiers
        })
    }

    pub fn process_event(&mut self, input: &MouseChordInput) -> MouseChordOutput {
        let mut out = MouseChordOutput::default();

        if input.extra_info == Self::INJECTED_EXTRA_INFO {
            return out;
        }

        if input.event_type == MouseChordEventType::ButtonDown {
            let Some(slot_idx) = Self::slot_index(input.button) else {
                return out;
            };
            if self.bypassed {
                self.slots[slot_idx] = ButtonSlot::default();
                return out;
            }
            if self.slots[slot_idx].state == ChordButtonState::Idle {
                if !self.has_matching_binding_for_button_down(input.button, input.modifiers) {
                    self.slots[slot_idx].swallowed_down = false;
                    return out;
                }
                self.press_order_counter = self.press_order_counter.wrapping_add(1);
                self.generation_counter = self.generation_counter.wrapping_add(1);
                let swallow = self.deferred_tap_enabled && Self::is_deferrable_button(input.button);
                self.slots[slot_idx] = ButtonSlot {
                    state: ChordButtonState::Pending,
                    press_start_ms: input.now_ms,
                    press_order: self.press_order_counter,
                    generation: self.generation_counter,
                    swallowed_down: swallow,
                };
            }
            out.swallow = self.slots[slot_idx].swallowed_down;
            return out;
        }

        if input.event_type == MouseChordEventType::ButtonUp {
            let Some(slot_idx) = Self::slot_index(input.button) else {
                return out;
            };
            if self.slots[slot_idx].state == ChordButtonState::Idle {
                if self.slots[slot_idx].swallowed_down {
                    self.slots[slot_idx].swallowed_down = false;
                    out.swallow = true;
                }
                return out;
            }
            let prev_state = self.slots[slot_idx].state;
            let was_swallowed_down = self.slots[slot_idx].swallowed_down;
            self.slots[slot_idx] = ButtonSlot::default();
            if was_swallowed_down {
                out.swallow = true;
                if prev_state == ChordButtonState::Pending {
                    out.replay_tap = input.button;
                }
            }
            return out;
        }

        // MouseChordEventType::MouseWheel
        if self.bypassed || input.wheel_delta == 0 {
            return out;
        }

        // Check held buttons ordered from most recently pressed to oldest
        let mut held_order = [0usize; BUTTON_SLOT_COUNT];
        let mut held_count = 0usize;
        for i in 0..BUTTON_SLOT_COUNT {
            if self.slots[i].state != ChordButtonState::Idle {
                held_order[held_count] = i;
                held_count += 1;
            }
        }
        held_order[..held_count].sort_by(|&a, &b| {
            self.slots[b].press_order.cmp(&self.slots[a].press_order)
        });

        let mut matched: Option<&MouseShortcutBinding> = None;
        let mut matched_slot_idx = 0usize;
        for &slot_idx in &held_order[..held_count] {
            let btn = button_from_slot_index(slot_idx);
            if let Some(candidate) = self.find_best_binding_for_button_wheel(btn, input.modifiers) {
                matched = Some(candidate);
                matched_slot_idx = slot_idx;
                break;
            }
        }

        if let Some(b) = matched {
            let target = b.target;
            let wheel_delta = if b.invert {
                -input.wheel_delta
            } else {
                input.wheel_delta
            };
            let step_override = b.step_override;
            let chord_generation = self.slots[matched_slot_idx].generation;
            for &slot_idx in &held_order[..held_count] {
                let held_slot = &mut self.slots[slot_idx];
                held_slot.press_start_ms = input.now_ms;
                if held_slot.state == ChordButtonState::Pending {
                    held_slot.state = ChordButtonState::ChordActive;
                }
            }
            out.swallow = true;
            out.wheel_target = target;
            out.wheel_delta = wheel_delta;
            out.step_override = step_override;
            out.chord_generation = chord_generation;
            return out;
        }

        // Fallback: modifier-only wheel binding (e.g., Ctrl + Wheel)
        if let Some(mod_matched) = self.find_modifier_only_binding_for_wheel(input.modifiers) {
            let target = mod_matched.target;
            let wheel_delta = if mod_matched.invert {
                -input.wheel_delta
            } else {
                input.wheel_delta
            };
            let step_override = mod_matched.step_override;
            if self.last_mod_wheel_generation == 0 || self.last_mod_wheel_modifiers != input.modifiers
            {
                self.last_mod_wheel_modifiers = input.modifiers;
                self.generation_counter = self.generation_counter.wrapping_add(1);
                self.last_mod_wheel_generation = self.generation_counter;
            }
            out.swallow = true;
            out.wheel_target = target;
            out.wheel_delta = wheel_delta;
            out.step_override = step_override;
            out.chord_generation = self.last_mod_wheel_generation;
            return out;
        }

        out
    }

    pub fn check_timeout(&mut self, now_ms: u64) -> bool {
        let mut timed_out = false;
        for slot in &mut self.slots {
            if slot.state != ChordButtonState::Idle
                && now_ms >= slot.press_start_ms
                && (now_ms - slot.press_start_ms) >= Self::MAX_HOLD_DURATION_MS
            {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
                timed_out = true;
            }
        }
        timed_out
    }

    pub fn has_active_hold(&self) -> bool {
        self.slots.iter().any(|s| s.state != ChordButtonState::Idle)
    }

    pub fn get_button_state(&self, btn: MouseButtonTrigger) -> ChordButtonState {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].state)
            .unwrap_or(ChordButtonState::Idle)
    }

    pub fn has_swallowed_down(&self, btn: MouseButtonTrigger) -> bool {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].swallowed_down)
            .unwrap_or(false)
    }

    pub fn get_chord_generation(&self, btn: MouseButtonTrigger) -> u32 {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].generation)
            .unwrap_or(0)
    }
}

pub type TrayLowLevelMouseCallback = Box<dyn FnMut(i32, WPARAM, &MSLLHOOKSTRUCT) -> bool>;
pub type ReplayTapFn = fn(MouseButtonTrigger) -> u32;

#[derive(Debug, Clone, Copy, Default)]
struct ExpectedReplayGuard {
    pending_down: i32,
    pending_up: i32,
    last_armed_qpc: i64,
}

static S_INSTANCE: AtomicPtr<GlobalMouseHook> = AtomicPtr::new(ptr::null_mut());

pub struct GlobalMouseHook {
    host_hwnd: HWND,
    mouse_hook: HHOOK,
    win_event_hook: HWINEVENTHOOK,
    on_tray_mouse_event: Option<TrayLowLevelMouseCallback>,
    processor: MouseChordProcessor,
    button_mode: MouseButtonMode,
    excluded_processes: Vec<String>,
    passthrough_processes: Vec<String>,
    active_traces: [MouseTapLatencyRecord; 4],
    replay_guards: [ExpectedReplayGuard; 4],
    pending_replay_traces: Vec<MouseTapLatencyRecord>,
    completed_latency_logs: Vec<MouseTapLatencyRecord>,
    replay_tap_fn: ReplayTapFn,
    next_trace_id: u64,
    qpc_freq: i64,
    latency_log_enabled: bool,
    initialized: bool,
    tray_hover_requested: bool,
    watchdog_timer_active: bool,
}

impl Default for GlobalMouseHook {
    fn default() -> Self {
        Self {
            host_hwnd: HWND::default(),
            mouse_hook: HHOOK::default(),
            win_event_hook: HWINEVENTHOOK::default(),
            on_tray_mouse_event: None,
            processor: MouseChordProcessor::new(),
            button_mode: MouseButtonMode::Auto,
            excluded_processes: Vec::new(),
            passthrough_processes: Vec::new(),
            active_traces: std::array::from_fn(|_| MouseTapLatencyRecord::default()),
            replay_guards: [ExpectedReplayGuard::default(); 4],
            pending_replay_traces: Vec::new(),
            completed_latency_logs: Vec::new(),
            replay_tap_fn: GlobalMouseHook::replay_button_tap,
            next_trace_id: 1,
            qpc_freq: 0,
            latency_log_enabled: true,
            initialized: false,
            tray_hover_requested: false,
            watchdog_timer_active: false,
        }
    }
}

impl Drop for GlobalMouseHook {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl GlobalMouseHook {
    pub const WATCHDOG_TIMER_ID: usize = 5001;
    pub const WATCHDOG_INTERVAL_MS: u32 = 1000;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        host_hwnd: HWND,
        config: &AppConfig,
        on_tray_mouse_event: TrayLowLevelMouseCallback,
    ) -> bool {
        self.shutdown();
        if host_hwnd.is_invalid() {
            return false;
        }
        self.host_hwnd = host_hwnd;
        self.on_tray_mouse_event = Some(on_tray_mouse_event);
        self.qpc_freq = query_qpc_freq();
        self.initialized = true;
        self.update_config(config);
        true
    }

    pub fn shutdown(&mut self) {
        self.flush_latency_logs();
        self.initialized = false;
        self.tray_hover_requested = false;
        self.processor.reset(false);
        self.processor.set_bypassed(false);
        self.processor.set_deferred_tap_enabled(false);

        if self.watchdog_timer_active
            && !self.host_hwnd.is_invalid()
            && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
        {
            unsafe {
                let _ = KillTimer(Some(self.host_hwnd), Self::WATCHDOG_TIMER_ID);
            }
        }
        self.watchdog_timer_active = false;

        if !self.win_event_hook.is_invalid() {
            unsafe {
                let _ = UnhookWinEvent(self.win_event_hook);
            }
            self.win_event_hook = HWINEVENTHOOK::default();
        }
        if !self.mouse_hook.is_invalid() {
            unsafe {
                let _ = UnhookWindowsHookEx(self.mouse_hook);
            }
            self.mouse_hook = HHOOK::default();
        }
        let self_ptr: *mut GlobalMouseHook = self;
        let _ = S_INSTANCE.compare_exchange(
            self_ptr,
            ptr::null_mut(),
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
        self.host_hwnd = HWND::default();
        self.on_tray_mouse_event = None;
        self.button_mode = MouseButtonMode::Auto;
        self.latency_log_enabled = true;
        self.excluded_processes.clear();
        self.passthrough_processes.clear();
        self.active_traces = std::array::from_fn(|_| MouseTapLatencyRecord::default());
        self.replay_guards = [ExpectedReplayGuard::default(); 4];
        self.pending_replay_traces.clear();
        self.completed_latency_logs.clear();
        self.replay_tap_fn = GlobalMouseHook::replay_button_tap;
    }

    pub fn update_config(&mut self, config: &AppConfig) {
        self.button_mode = config.mouse_button_mode;
        self.latency_log_enabled = config.mouse_latency_log;
        self.excluded_processes = config.mouse_excluded_processes.clone();
        self.passthrough_processes = config.mouse_passthrough_processes.clone();
        self.processor.set_bindings(config.mouse_shortcuts.clone());
        if !self.latency_log_enabled {
            self.active_traces = std::array::from_fn(|_| MouseTapLatencyRecord::default());
            self.pending_replay_traces.clear();
            self.completed_latency_logs.clear();
        }

        if !self.initialized {
            return;
        }

        self.sync_win_event_hook();
        self.refresh_foreground_mode();
        self.sync_hooks();
        self.sync_watchdog_timer();
    }

    pub fn set_tray_hover_hook_needed(&mut self, needed: bool) -> bool {
        self.tray_hover_requested = needed;
        if !self.initialized {
            return false;
        }
        self.sync_hooks();
        self.is_hook_active()
    }

    pub fn is_hook_active(&self) -> bool {
        !self.mouse_hook.is_invalid()
    }

    pub fn has_active_hold(&self) -> bool {
        self.processor.has_active_hold()
    }

    pub fn reset_holds(&mut self) {
        self.processor.reset(true);
        self.active_traces = std::array::from_fn(|_| MouseTapLatencyRecord::default());
        self.replay_guards = [ExpectedReplayGuard::default(); 4];
        self.sync_watchdog_timer();
    }

    pub fn handle_timer(&mut self, timer_id: WPARAM, now_ms: u64) -> bool {
        if timer_id.0 != Self::WATCHDOG_TIMER_ID {
            return false;
        }
        if self.processor.check_timeout(now_ms) {
            for i in 0..self.active_traces.len() {
                let btn = button_from_slot_index(i);
                if self.active_traces[i].active
                    && self.processor.get_button_state(btn) == ChordButtonState::Idle
                {
                    self.active_traces[i] = MouseTapLatencyRecord::default();
                }
            }
        }
        self.sync_watchdog_timer();
        true
    }

    fn try_consume_expected_replay(
        &mut self,
        btn: MouseButtonTrigger,
        is_down: bool,
        now_qpc: i64,
    ) -> bool {
        let idx = trace_slot_index(btn);
        if idx >= self.replay_guards.len() {
            return false;
        }
        let guard = &mut self.replay_guards[idx];
        if guard.last_armed_qpc <= 0 {
            return false;
        }
        let max_window = if self.qpc_freq > 0 {
            self.qpc_freq / 2
        } else {
            5_000_000
        };
        if now_qpc < guard.last_armed_qpc || (now_qpc - guard.last_armed_qpc) > max_window {
            *guard = ExpectedReplayGuard::default();
            return false;
        }
        if is_down && guard.pending_down > 0 {
            guard.pending_down -= 1;
            return true;
        }
        if !is_down && guard.pending_up > 0 {
            guard.pending_up -= 1;
            return true;
        }
        false
    }

    pub fn handle_replay_message(&mut self, wparam: WPARAM) {
        let qpc_enter = query_qpc_now();
        let btn = match wparam.0 as u8 {
            1 => MouseButtonTrigger::XButton1,
            2 => MouseButtonTrigger::XButton2,
            3 => MouseButtonTrigger::Middle,
            4 => MouseButtonTrigger::Right,
            _ => MouseButtonTrigger::None,
        };
        if btn == MouseButtonTrigger::None {
            return;
        }

        let guard_idx = trace_slot_index(btn);
        if guard_idx < self.replay_guards.len() {
            let guard = &mut self.replay_guards[guard_idx];
            let max_window = if self.qpc_freq > 0 {
                self.qpc_freq / 2
            } else {
                5_000_000
            };
            if guard.last_armed_qpc > 0 && (qpc_enter - guard.last_armed_qpc) > max_window {
                *guard = ExpectedReplayGuard::default();
            }
            guard.pending_down += 1;
            guard.pending_up += 1;
            guard.last_armed_qpc = qpc_enter;
        }

        let mut matched_trace_id = 0u64;
        if self.latency_log_enabled {
            for trace in &mut self.pending_replay_traces {
                if trace.button == btn && trace.qpc_replay_enter == 0 {
                    if trace.trace_id == 0 {
                        trace.trace_id = self.next_trace_id;
                        self.next_trace_id = self.next_trace_id.wrapping_add(1);
                        if self.next_trace_id == 0 {
                            self.next_trace_id = 1;
                        }
                    }
                    trace.qpc_replay_enter = qpc_enter;
                    trace.qpc_send_input_start = query_qpc_now();
                    matched_trace_id = trace.trace_id;
                    break;
                }
            }
        }

        let sent = (self.replay_tap_fn)(btn);
        let qpc_end = if self.latency_log_enabled {
            query_qpc_now()
        } else {
            0
        };

        if sent < 2 && guard_idx < self.replay_guards.len() {
            let guard = &mut self.replay_guards[guard_idx];
            if sent == 0 && guard.pending_down > 0 {
                guard.pending_down -= 1;
            }
            if guard.pending_up > 0 {
                guard.pending_up -= 1;
            }
            if guard.pending_down == 0 && guard.pending_up == 0 {
                guard.last_armed_qpc = 0;
            }
        }

        if self.latency_log_enabled && matched_trace_id != 0 {
            let mut updated = false;
            if let Some(pos) = self
                .pending_replay_traces
                .iter()
                .position(|t| t.trace_id == matched_trace_id)
            {
                self.pending_replay_traces[pos].qpc_send_input_end = qpc_end;
                self.pending_replay_traces[pos].send_input_sent = sent;
                if sent < 2 {
                    let trace = self.pending_replay_traces.remove(pos);
                    if self.completed_latency_logs.len() < 64 {
                        self.completed_latency_logs.push(trace);
                    }
                    if !self.host_hwnd.is_invalid()
                        && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
                    {
                        unsafe {
                            let _ = PostMessageW(
                                Some(self.host_hwnd),
                                WM_APP_MOUSE_LATENCY_FLUSH,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
                updated = true;
            }
            if !updated {
                for rec in self.completed_latency_logs.iter_mut().rev() {
                    if rec.trace_id == matched_trace_id {
                        rec.qpc_send_input_end = qpc_end;
                        rec.send_input_sent = sent;
                        break;
                    }
                }
            }
        }
    }

    pub fn flush_latency_logs(&mut self) {
        if !self.latency_log_enabled {
            self.completed_latency_logs.clear();
            return;
        }

        let now_ms = unsafe { GetTickCount64() };
        let mut i = 0;
        while i < self.pending_replay_traces.len() {
            let up_tick = self.pending_replay_traces[i].up_tick64;
            if up_tick > 0 && now_ms >= up_tick && (now_ms - up_tick) > 2000 {
                let expired = self.pending_replay_traces.remove(i);
                self.completed_latency_logs.push(expired);
            } else {
                i += 1;
            }
        }

        if self.completed_latency_logs.is_empty() {
            return;
        }

        let to_write = std::mem::take(&mut self.completed_latency_logs);
        let log_path = ConfigManager::get_mouse_latency_log_path();
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        let write_header = !log_path.exists()
            || fs::metadata(&log_path)
                .map(|m| m.len() == 0)
                .unwrap_or(true);

        let Ok(mut out) = OpenOptions::new().create(true).append(true).open(&log_path) else {
            return;
        };
        if write_header {
            let _ = out.write_all(
                b"# LumaTray Mouse Chord QPC Latency Log (us = microseconds, ms = milliseconds)\n",
            );
        }

        let st = unsafe { GetLocalTime() };
        for rec in &to_write {
            let line = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}\n",
                st.wYear,
                st.wMonth,
                st.wDay,
                st.wHour,
                st.wMinute,
                st.wSecond,
                st.wMilliseconds,
                format_mouse_tap_latency_record(rec)
            );
            let _ = out.write_all(line.as_bytes());
        }
    }

    pub fn replay_button_tap(btn: MouseButtonTrigger) -> u32 {
        let mut inputs = [INPUT::default(); 2];
        inputs[0].r#type = INPUT_MOUSE;
        inputs[1].r#type = INPUT_MOUSE;

        let (down_flags, up_flags, mouse_data) = match btn {
            MouseButtonTrigger::XButton1 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1 as u32),
            MouseButtonTrigger::XButton2 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2 as u32),
            MouseButtonTrigger::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            MouseButtonTrigger::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            MouseButtonTrigger::None => return 0,
        };

        inputs[0].Anonymous = INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: down_flags,
                time: 0,
                dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
            },
        };
        inputs[1].Anonymous = INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: up_flags,
                time: 0,
                dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
            },
        };

        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) }
    }

    pub fn set_replay_tap_fn_for_test(&mut self, func: Option<ReplayTapFn>) {
        self.replay_tap_fn = func.unwrap_or(GlobalMouseHook::replay_button_tap);
    }

    pub fn dispatch_low_level_mouse_for_test(
        &mut self,
        wparam: WPARAM,
        ms: &MSLLHOOKSTRUCT,
    ) -> bool {
        self.process_low_level_mouse(HC_ACTION as i32, wparam, ms).0 == 1
    }

    pub fn pending_replay_trace_count_for_test(&self) -> usize {
        self.pending_replay_traces.len()
    }

    pub fn completed_latency_logs_for_test(&self) -> &[MouseTapLatencyRecord] {
        &self.completed_latency_logs
    }

    pub fn pending_guard_down_for_test(&self, btn: MouseButtonTrigger) -> i32 {
        let idx = trace_slot_index(btn);
        if idx < self.replay_guards.len() {
            self.replay_guards[idx].pending_down
        } else {
            0
        }
    }

    pub fn pending_guard_up_for_test(&self, btn: MouseButtonTrigger) -> i32 {
        let idx = trace_slot_index(btn);
        if idx < self.replay_guards.len() {
            self.replay_guards[idx].pending_up
        } else {
            0
        }
    }

    fn query_current_modifiers() -> u8 {
        let mut mods = MOUSE_MOD_NONE;
        unsafe {
            if (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
                mods |= MOUSE_MOD_CTRL;
            }
            if (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
                mods |= MOUSE_MOD_ALT;
            }
            if (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
                mods |= MOUSE_MOD_SHIFT;
            }
            if (GetAsyncKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0
                || (GetAsyncKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0
            {
                mods |= MOUSE_MOD_WIN;
            }
        }
        mods
    }

    fn should_install_mouse_hook(&self) -> bool {
        self.processor.has_any_binding() || self.tray_hover_requested
    }

    fn sync_hooks(&mut self) {
        let need_hook = self.initialized && self.should_install_mouse_hook();
        let self_ptr: *mut GlobalMouseHook = self;
        if need_hook {
            if self.mouse_hook.is_invalid() {
                let prev = S_INSTANCE.load(Ordering::SeqCst);
                if !prev.is_null() && prev != self_ptr {
                    unsafe {
                        (*prev).shutdown();
                    }
                }
                S_INSTANCE.store(self_ptr, Ordering::SeqCst);
                let hmod = unsafe { GetModuleHandleW(None).unwrap_or_default() };
                let hook = unsafe {
                    SetWindowsHookExW(
                        WH_MOUSE_LL,
                        Some(GlobalMouseHook::low_level_mouse_proc),
                        Some(hmod.into()),
                        0,
                    )
                    .unwrap_or_default()
                };
                self.mouse_hook = hook;
                if self.mouse_hook.is_invalid() {
                    let _ = S_INSTANCE.compare_exchange(
                        self_ptr,
                        ptr::null_mut(),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    );
                }
            }
        } else {
            self.processor.reset(false);
            self.sync_watchdog_timer();
            if !self.mouse_hook.is_invalid() {
                unsafe {
                    let _ = UnhookWindowsHookEx(self.mouse_hook);
                }
                self.mouse_hook = HHOOK::default();
            }
            let _ = S_INSTANCE.compare_exchange(
                self_ptr,
                ptr::null_mut(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }

    fn sync_win_event_hook(&mut self) {
        let need_win_event = self.initialized
            && self.processor.has_any_binding()
            && (!self.excluded_processes.is_empty() || self.button_mode == MouseButtonMode::Auto);
        let self_ptr: *mut GlobalMouseHook = self;
        if need_win_event {
            if self.win_event_hook.is_invalid() {
                let prev = S_INSTANCE.load(Ordering::SeqCst);
                if !prev.is_null() && prev != self_ptr {
                    unsafe {
                        (*prev).shutdown();
                    }
                }
                S_INSTANCE.store(self_ptr, Ordering::SeqCst);
                self.win_event_hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        None,
                        Some(GlobalMouseHook::win_event_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
            }
        } else {
            if !self.win_event_hook.is_invalid() {
                unsafe {
                    let _ = UnhookWinEvent(self.win_event_hook);
                }
                self.win_event_hook = HWINEVENTHOOK::default();
            }
            self.processor.set_bypassed(false);
        }
    }

    fn sync_watchdog_timer(&mut self) {
        if self.host_hwnd.is_invalid() || !unsafe { IsWindow(Some(self.host_hwnd)).as_bool() } {
            self.watchdog_timer_active = false;
            return;
        }
        let need_timer = self.initialized && self.processor.has_active_hold();
        if need_timer && !self.watchdog_timer_active {
            let id = unsafe {
                SetTimer(
                    Some(self.host_hwnd),
                    Self::WATCHDOG_TIMER_ID,
                    Self::WATCHDOG_INTERVAL_MS,
                    None,
                )
            };
            if id != 0 {
                self.watchdog_timer_active = true;
            }
        } else if !need_timer && self.watchdog_timer_active {
            unsafe {
                let _ = KillTimer(Some(self.host_hwnd), Self::WATCHDOG_TIMER_ID);
            }
            self.watchdog_timer_active = false;
        }
    }

    fn refresh_foreground_mode(&mut self) {
        if !self.processor.has_any_binding() {
            self.processor.set_bypassed(false);
            self.processor.set_deferred_tap_enabled(false);
            return;
        }

        let need_process_path = !self.excluded_processes.is_empty()
            || (self.button_mode == MouseButtonMode::Auto
                && !self.passthrough_processes.is_empty());

        let mut process_path = String::new();
        if need_process_path {
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_invalid() {
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(fg, Some(&mut pid));
                }
                if pid != 0 && pid != unsafe { GetCurrentProcessId() } {
                    if let Ok(h_proc) =
                        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
                    {
                        let mut path_buf = [0u16; 1024];
                        let mut len = path_buf.len() as u32;
                        let ok = unsafe {
                            QueryFullProcessImageNameW(
                                h_proc,
                                PROCESS_NAME_WIN32,
                                PWSTR(path_buf.as_mut_ptr()),
                                &mut len,
                            )
                        };
                        if ok.is_ok() && len > 0 {
                            process_path = String::from_utf16_lossy(&path_buf[..len as usize]);
                        }
                        unsafe {
                            let _ = CloseHandle(h_proc);
                        }
                    }
                }
            }
        }

        let mut fullscreen_game = false;
        if self.button_mode == MouseButtonMode::Auto
            && !is_process_path_excluded(&process_path, &self.excluded_processes)
            && !is_process_path_excluded(&process_path, &self.passthrough_processes)
        {
            fullscreen_game = is_foreground_fullscreen_game();
        }

        let decision = evaluate_foreground_mouse_mode(
            self.button_mode,
            true,
            &process_path,
            &self.excluded_processes,
            &self.passthrough_processes,
            fullscreen_game,
        );
        self.processor.set_bypassed(decision.bypassed);
        self.processor.set_deferred_tap_enabled(decision.deferred_tap);
    }

    unsafe extern "system" fn low_level_mouse_proc(
        n_code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let instance = S_INSTANCE.load(Ordering::SeqCst);
        if n_code != HC_ACTION as i32 || instance.is_null() || lparam.0 == 0 {
            return CallNextHookEx(None, n_code, wparam, lparam);
        }
        let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let res = (*instance).process_low_level_mouse(n_code, wparam, ms);
        if res.0 != 0 {
            return res;
        }
        CallNextHookEx(None, n_code, wparam, lparam)
    }

    fn process_low_level_mouse(
        &mut self,
        n_code: i32,
        wparam: WPARAM,
        ms: &MSLLHOOKSTRUCT,
    ) -> LRESULT {
        if n_code != HC_ACTION as i32 {
            return LRESULT(0);
        }

        let msg = wparam.0 as u32;

        // Zero-overhead fast path for WM_MOUSEMOVE when tray icon is not being hovered
        if msg == WM_MOUSEMOVE {
            if self.tray_hover_requested {
                if let Some(cb) = self.on_tray_mouse_event.as_mut() {
                    if cb(n_code, wparam, ms) {
                        return LRESULT(1);
                    }
                }
            }
            return LRESULT(0);
        }

        let (btn, is_button_event, is_down) = if msg == WM_XBUTTONDOWN || msg == WM_XBUTTONUP {
            (map_x_button(hiword(ms.mouseData)), true, msg == WM_XBUTTONDOWN)
        } else if msg == WM_MBUTTONDOWN || msg == WM_MBUTTONUP {
            (MouseButtonTrigger::Middle, true, msg == WM_MBUTTONDOWN)
        } else if msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP {
            (MouseButtonTrigger::Right, true, msg == WM_RBUTTONDOWN)
        } else {
            (MouseButtonTrigger::None, false, false)
        };

        if is_button_event {
            if btn == MouseButtonTrigger::None
                || (!self.processor.has_binding_for_button(btn)
                    && self.processor.get_button_state(btn) == ChordButtonState::Idle
                    && !self.processor.has_swallowed_down(btn))
            {
                return LRESULT(0);
            }

            let log_enabled = self.latency_log_enabled;
            let qpc_enter = query_qpc_now();
            let exact_extra = ms.dwExtraInfo == MouseChordProcessor::INJECTED_EXTRA_INFO;
            let injected_flag = (ms.flags & LLMHF_INJECTED) != 0;
            let consumed_expected = if exact_extra || injected_flag {
                self.try_consume_expected_replay(btn, is_down, qpc_enter)
            } else {
                false
            };
            let is_self_injected = exact_extra || (injected_flag && consumed_expected);

            if is_self_injected {
                if log_enabled {
                    let qpc_exit = query_qpc_now();
                    let mut remove_idx = None;
                    for (idx, tr) in self.pending_replay_traces.iter_mut().enumerate() {
                        if tr.button != btn || tr.qpc_replay_enter == 0 {
                            continue;
                        }
                        if is_down && tr.qpc_inj_down_enter == 0 {
                            tr.qpc_inj_down_enter = qpc_enter;
                            tr.qpc_inj_down_exit = qpc_exit;
                            tr.inj_down_flags = ms.flags;
                            tr.inj_down_extra_info = ms.dwExtraInfo;
                            if !exact_extra {
                                tr.inj_fallback_matched = true;
                            }
                            break;
                        }
                        if !is_down && tr.qpc_inj_up_enter == 0 {
                            tr.qpc_inj_up_enter = qpc_enter;
                            tr.qpc_inj_up_exit = qpc_exit;
                            tr.inj_up_flags = ms.flags;
                            tr.inj_up_extra_info = ms.dwExtraInfo;
                            if !exact_extra {
                                tr.inj_fallback_matched = true;
                            }
                            remove_idx = Some(idx);
                            break;
                        }
                    }
                    if let Some(idx) = remove_idx {
                        let done = self.pending_replay_traces.remove(idx);
                        if self.completed_latency_logs.len() < 64 {
                            self.completed_latency_logs.push(done);
                        }
                        if !self.host_hwnd.is_invalid()
                            && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
                        {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(self.host_hwnd),
                                    WM_APP_MOUSE_LATENCY_FLUSH,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }
                return LRESULT(0);
            }

            let trace_idx = trace_slot_index(btn);
            let track_physical_down = log_enabled
                && is_down
                && trace_idx < self.active_traces.len()
                && self.processor.get_button_state(btn) == ChordButtonState::Idle;
            let track_physical_up = log_enabled
                && !is_down
                && trace_idx < self.active_traces.len()
                && self.active_traces[trace_idx].active;

            let mut qpc_refresh_end = 0i64;
            if is_down
                && self.processor.get_button_state(btn) == ChordButtonState::Idle
                && self.processor.has_binding_for_button(btn)
            {
                self.refresh_foreground_mode();
                if log_enabled {
                    qpc_refresh_end = query_qpc_now();
                }
            }

            let now_ms = unsafe { GetTickCount64() };
            let input = MouseChordInput {
                event_type: if is_down {
                    MouseChordEventType::ButtonDown
                } else {
                    MouseChordEventType::ButtonUp
                },
                button: btn,
                wheel_delta: 0,
                now_ms,
                extra_info: ms.dwExtraInfo,
                modifiers: if self.processor.uses_modifiers() {
                    Self::query_current_modifiers()
                } else {
                    MOUSE_MOD_NONE
                },
            };

            let out = self.processor.process_event(&input);
            self.sync_watchdog_timer();

            let mut qpc_post_replay = 0i64;
            if out.replay_tap != MouseButtonTrigger::None
                && !self.host_hwnd.is_invalid()
                && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
            {
                unsafe {
                    let _ = PostMessageW(
                        Some(self.host_hwnd),
                        WM_APP_MOUSE_CHORD_REPLAY,
                        WPARAM(out.replay_tap as usize),
                        LPARAM(0),
                    );
                }
                if log_enabled {
                    qpc_post_replay = query_qpc_now();
                }
            }

            if log_enabled {
                let qpc_exit = query_qpc_now();
                if track_physical_down {
                    let queue_lag = unsafe { GetTickCount().wrapping_sub(ms.time) as i32 };
                    self.active_traces[trace_idx] = MouseTapLatencyRecord {
                        active: true,
                        button: btn,
                        configured_mode: self.button_mode,
                        deferred_tap: self.processor.is_deferred_tap_enabled(),
                        bypassed: self.processor.is_bypassed(),
                        swallowed_down: out.swallow,
                        down_flags: ms.flags,
                        down_extra_info: ms.dwExtraInfo,
                        down_tick64: now_ms,
                        down_queue_lag_ms: queue_lag,
                        qpc_freq: self.qpc_freq,
                        qpc_down_enter: qpc_enter,
                        qpc_down_refresh_end: qpc_refresh_end,
                        qpc_down_exit: qpc_exit,
                        ..MouseTapLatencyRecord::default()
                    };
                } else if track_physical_up {
                    let mut tr = std::mem::take(&mut self.active_traces[trace_idx]);
                    tr.active = false;
                    tr.swallowed_up = out.swallow;
                    tr.replayed = out.replay_tap != MouseButtonTrigger::None;
                    tr.up_flags = ms.flags;
                    tr.up_extra_info = ms.dwExtraInfo;
                    tr.up_tick64 = now_ms;
                    tr.up_queue_lag_ms = unsafe { GetTickCount().wrapping_sub(ms.time) as i32 };
                    tr.qpc_up_enter = qpc_enter;
                    tr.qpc_up_post_replay = qpc_post_replay;
                    tr.qpc_up_exit = qpc_exit;
                    if tr.replayed {
                        tr.trace_id = self.next_trace_id;
                        self.next_trace_id = self.next_trace_id.wrapping_add(1);
                        if self.next_trace_id == 0 {
                            self.next_trace_id = 1;
                        }
                        if self.pending_replay_traces.len() >= 16 {
                            self.pending_replay_traces.remove(0);
                        }
                        self.pending_replay_traces.push(tr);
                    } else {
                        if self.completed_latency_logs.len() < 64 {
                            self.completed_latency_logs.push(tr);
                        }
                        if !self.host_hwnd.is_invalid()
                            && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
                        {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(self.host_hwnd),
                                    WM_APP_MOUSE_LATENCY_FLUSH,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }
            }

            return LRESULT(if out.swallow { 1 } else { 0 });
        }

        if msg == WM_MOUSEWHEEL {
            let wheel_delta = hiword(ms.mouseData) as i16 as i32;
            let input = MouseChordInput {
                event_type: MouseChordEventType::MouseWheel,
                button: MouseButtonTrigger::None,
                wheel_delta,
                now_ms: unsafe { GetTickCount64() },
                extra_info: ms.dwExtraInfo,
                modifiers: if self.processor.uses_modifiers() {
                    Self::query_current_modifiers()
                } else {
                    MOUSE_MOD_NONE
                },
            };

            let out = self.processor.process_event(&input);
            if out.swallow {
                if self.latency_log_enabled {
                    for tr in &mut self.active_traces {
                        if tr.active {
                            tr.has_wheel = true;
                        }
                    }
                }
                if out.wheel_target != MouseChordTarget::None
                    && !self.host_hwnd.is_invalid()
                    && unsafe { IsWindow(Some(self.host_hwnd)).as_bool() }
                {
                    let target_and_step =
                        makeword(out.wheel_target as u8, out.step_override.clamp(0, 50) as u8);
                    let wparam_packed =
                        makewparam(target_and_step, (out.wheel_delta as i16) as u16);
                    unsafe {
                        let _ = PostMessageW(
                            Some(self.host_hwnd),
                            WM_APP_MOUSE_CHORD_WHEEL,
                            WPARAM(wparam_packed),
                            LPARAM(out.chord_generation as isize),
                        );
                    }
                }
                return LRESULT(1);
            }

            if self.tray_hover_requested {
                if let Some(cb) = self.on_tray_mouse_event.as_mut() {
                    if cb(n_code, wparam, ms) {
                        return LRESULT(1);
                    }
                }
            }
            return LRESULT(0);
        }

        LRESULT(0)
    }

    unsafe extern "system" fn win_event_proc(
        _h_win_event_hook: HWINEVENTHOOK,
        event: u32,
        _hwnd: HWND,
        _id_object: i32,
        _id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        let instance = S_INSTANCE.load(Ordering::SeqCst);
        if !instance.is_null() && event == EVENT_SYSTEM_FOREGROUND {
            (*instance).refresh_foreground_mode();
            (*instance).sync_watchdog_timer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, PeekMessageW, RegisterClassExW,
        UnregisterClassW, HWND_MESSAGE, MSG, PM_REMOVE, WHEEL_DELTA, WNDCLASSEXW,
    };

    fn default_mouse_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.mouse_shortcuts = vec![
            MouseShortcutBinding {
                button: MouseButtonTrigger::XButton1,
                modifiers: MOUSE_MOD_NONE,
                target: MouseChordTarget::Brightness,
                step_override: 0,
                invert: false,
            },
            MouseShortcutBinding {
                button: MouseButtonTrigger::XButton2,
                modifiers: MOUSE_MOD_NONE,
                target: MouseChordTarget::Volume,
                step_override: 0,
                invert: false,
            },
        ];
        cfg
    }

    fn ev(
        event_type: MouseChordEventType,
        button: MouseButtonTrigger,
        wheel_delta: i32,
        now_ms: u64,
        extra_info: usize,
        modifiers: u8,
    ) -> MouseChordInput {
        MouseChordInput {
            event_type,
            button,
            wheel_delta,
            now_ms,
            extra_info,
            modifiers,
        }
    }

    #[test]
    fn test_mouse_chord_processor_and_excluded_processes() {
        let default_bindings = default_mouse_config().mouse_shortcuts;
        let wd = WHEEL_DELTA as i32;

        // 1. Single tap X1 & X2 -> pass-through (never swallowed, never replayed) while tracking hold state
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            let d1 = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!d1.swallow);
            assert_eq!(d1.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );
            assert!(proc.has_active_hold());

            let u1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                1050,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u1.swallow);
            assert_eq!(u1.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Idle
            );
            assert!(!proc.has_active_hold());

            // Injected passthrough must never be swallowed or alter state
            let inj_down = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1060,
                MouseChordProcessor::INJECTED_EXTRA_INFO,
                MOUSE_MOD_NONE,
            ));
            let inj_up = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                1061,
                MouseChordProcessor::INJECTED_EXTRA_INFO,
                MOUSE_MOD_NONE,
            ));
            assert!(!inj_down.swallow);
            assert_eq!(inj_down.replay_tap, MouseButtonTrigger::None);
            assert!(!inj_up.swallow);
            assert!(!proc.has_active_hold());

            // Single tap X2
            let d2 = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                1100,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!d2.swallow);
            assert_eq!(d2.replay_tap, MouseButtonTrigger::None);
            let u2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                1120,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u2.swallow);
            assert_eq!(u2.replay_tap, MouseButtonTrigger::None);
        }

        // 2. Hold + Wheel -> ChordActive, wheel swallowed & routed, generation increments per hold
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            let d1 = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                2000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!d1.swallow);
            let gen1 = proc.get_chord_generation(MouseButtonTrigger::XButton1);
            assert!(gen1 > 0);

            let w1 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                2020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w1.swallow);
            assert_eq!(w1.wheel_target, MouseChordTarget::Brightness);
            assert_eq!(w1.wheel_delta, wd);
            assert_eq!(w1.chord_generation, gen1);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );

            let u1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                2080,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u1.swallow);
            assert_eq!(u1.replay_tap, MouseButtonTrigger::None);
            assert!(!proc.has_active_hold());

            // Second hold gets a new generation
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                2200,
                0,
                MOUSE_MOD_NONE,
            ));
            let gen2 = proc.get_chord_generation(MouseButtonTrigger::XButton1);
            assert!(gen2 > gen1);
            let w2 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                -40,
                2210,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w2.swallow);
            assert_eq!(w2.wheel_target, MouseChordTarget::Brightness);
            assert_eq!(w2.wheel_delta, -40);
            assert_eq!(w2.chord_generation, gen2);
            proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                2250,
                0,
                MOUSE_MOD_NONE,
            ));

            // X2 controls Volume
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                2300,
                0,
                MOUSE_MOD_NONE,
            ));
            let w_vol = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                2310,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w_vol.swallow);
            assert_eq!(w_vol.wheel_target, MouseChordTarget::Volume);
            let u2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                2350,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u2.swallow);
            assert_eq!(u2.replay_tap, MouseButtonTrigger::None);

            // Plain wheel when idle passes through
            let w_idle = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                2400,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!w_idle.swallow);
            assert_eq!(w_idle.wheel_target, MouseChordTarget::None);
        }

        // 3. Simultaneous X1 + X2 hold
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                3000,
                0,
                MOUSE_MOD_NONE,
            ));
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                3010,
                0,
                MOUSE_MOD_NONE,
            ));
            let w_both = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                3020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w_both.swallow);
            assert_eq!(w_both.wheel_target, MouseChordTarget::Volume);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton2),
                ChordButtonState::ChordActive
            );

            let u2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                3040,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u2.swallow);
            assert_eq!(u2.replay_tap, MouseButtonTrigger::None);

            let w_x1 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                -wd,
                3060,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w_x1.swallow);
            assert_eq!(w_x1.wheel_target, MouseChordTarget::Brightness);

            let u1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                3080,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u1.swallow);
            assert_eq!(u1.replay_tap, MouseButtonTrigger::None);

            // X1 ChordActive, X2 pressed & released without scrolling -> X1 stays ChordActive
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                3100,
                0,
                MOUSE_MOD_NONE,
            ));
            proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                3110,
                0,
                MOUSE_MOD_NONE,
            ));
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                3120,
                0,
                MOUSE_MOD_NONE,
            ));
            let u2_tap = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                3130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u2_tap.swallow);
            assert_eq!(u2_tap.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );
            proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                3140,
                0,
                MOUSE_MOD_NONE,
            ));
        }

        // 4. Mid-hold bypass resets cleanly
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                4000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(proc.has_active_hold());

            proc.set_bypassed(true);
            assert!(!proc.has_active_hold());
            assert!(proc.is_bypassed());

            let up_bypassed = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                4020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!up_bypassed.swallow);
            assert_eq!(up_bypassed.replay_tap, MouseButtonTrigger::None);

            let down_bypassed = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                4030,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!down_bypassed.swallow);
            let wheel_bypassed = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                4040,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!wheel_bypassed.swallow);

            proc.set_bypassed(false);
            assert!(!proc.is_bypassed());
        }

        // 5. 10s safety timeout (boundary 9999 vs 10000 ms)
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1000,
                0,
                MOUSE_MOD_NONE,
            ));
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                5000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!proc.check_timeout(10999));
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton2),
                ChordButtonState::Pending
            );

            assert!(proc.check_timeout(11000));
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Idle
            );
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton2),
                ChordButtonState::Pending
            );

            let late_up = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                11050,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!late_up.swallow);
            assert_eq!(late_up.replay_tap, MouseButtonTrigger::None);

            assert!(!proc.check_timeout(14999));
            assert!(proc.check_timeout(15000));
            assert!(!proc.has_active_hold());

            // Active wheel scrolling refreshes the 10s inactivity watchdog
            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                20000,
                0,
                MOUSE_MOD_NONE,
            ));
            proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                26000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!proc.check_timeout(30000));
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );
            assert!(!proc.check_timeout(35999));
            assert!(proc.check_timeout(36000));
            assert!(!proc.has_active_hold());
        }

        // 6. Custom & swapped arbitrary bindings + modifiers
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(vec![
                MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton1,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Volume,
                    step_override: 8,
                    invert: true,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton2,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Brightness,
                    step_override: 15,
                    invert: false,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::Middle,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Volume,
                    step_override: 3,
                    invert: false,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::Right,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Brightness,
                    step_override: 1,
                    invert: true,
                },
            ]);

            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1000,
                0,
                MOUSE_MOD_NONE,
            ));
            let w_swap1 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                1010,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(w_swap1.swallow);
            assert_eq!(w_swap1.wheel_target, MouseChordTarget::Volume);
            assert_eq!(w_swap1.step_override, 8);
            assert_eq!(w_swap1.wheel_delta, -wd);
            proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                1020,
                0,
                MOUSE_MOD_NONE,
            ));

            let md = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::Middle,
                0,
                2000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!md.swallow);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::Middle),
                ChordButtonState::Pending
            );
            let mu = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::Middle,
                0,
                2020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!mu.swallow);
            assert_eq!(mu.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::Middle),
                ChordButtonState::Idle
            );

            proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::Middle,
                0,
                2100,
                0,
                MOUSE_MOD_NONE,
            ));
            let mw = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                2110,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(mw.swallow);
            assert_eq!(mw.wheel_target, MouseChordTarget::Volume);
            assert_eq!(mw.step_override, 3);
            let mu_chord = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::Middle,
                0,
                2120,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!mu_chord.swallow);
            assert_eq!(mu_chord.replay_tap, MouseButtonTrigger::None);

            let rd = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::Right,
                0,
                3000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!rd.swallow);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::Right),
                ChordButtonState::Pending
            );
            let rw = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                3010,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(rw.swallow);
            assert_eq!(rw.wheel_target, MouseChordTarget::Brightness);
            assert_eq!(rw.step_override, 1);
            assert_eq!(rw.wheel_delta, -wd);
            assert!(proc.check_timeout(13010));
            assert!(!proc.has_active_hold());

            // Modifier-only chord & modifier+button specificity
            let mut mod_proc = MouseChordProcessor::new();
            mod_proc.set_bindings(vec![
                MouseShortcutBinding {
                    button: MouseButtonTrigger::None,
                    modifiers: MOUSE_MOD_CTRL,
                    target: MouseChordTarget::Volume,
                    step_override: 4,
                    invert: false,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton1,
                    modifiers: MOUSE_MOD_CTRL,
                    target: MouseChordTarget::Brightness,
                    step_override: 10,
                    invert: false,
                },
            ]);
            assert!(mod_proc.uses_modifiers());

            let bare_x1 = mod_proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                4000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!bare_x1.swallow);
            assert!(!mod_proc.has_active_hold());

            let ctrl_wheel = mod_proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                4010,
                0,
                MOUSE_MOD_CTRL,
            ));
            assert!(ctrl_wheel.swallow);
            assert_eq!(ctrl_wheel.wheel_target, MouseChordTarget::Volume);
            assert_eq!(ctrl_wheel.step_override, 4);

            let ctrl_alt_wheel = mod_proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                4020,
                0,
                MOUSE_MOD_CTRL | MOUSE_MOD_ALT,
            ));
            assert!(!ctrl_alt_wheel.swallow);

            let ctrl_x1_down = mod_proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                4030,
                0,
                MOUSE_MOD_CTRL,
            ));
            assert!(!ctrl_x1_down.swallow);
            assert_eq!(
                mod_proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );
            let ctrl_x1_wheel = mod_proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                4040,
                0,
                MOUSE_MOD_CTRL,
            ));
            assert!(ctrl_x1_wheel.swallow);
            assert_eq!(ctrl_x1_wheel.wheel_target, MouseChordTarget::Brightness);
            assert_eq!(ctrl_x1_wheel.step_override, 10);
            mod_proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                4050,
                0,
                MOUSE_MOD_CTRL,
            ));

            mod_proc.set_bindings(Vec::new());
            assert!(!mod_proc.has_any_binding());
            assert!(
                !mod_proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::XButton1,
                        0,
                        5000,
                        0,
                        MOUSE_MOD_CTRL
                    ))
                    .swallow
            );
            assert!(
                !mod_proc
                    .process_event(&ev(
                        MouseChordEventType::MouseWheel,
                        MouseButtonTrigger::None,
                        wd,
                        5010,
                        0,
                        MOUSE_MOD_CTRL
                    ))
                    .swallow
            );
        }

        // 7. UI binding manipulation helpers
        {
            let mut cfg = default_mouse_config();

            assign_target_button(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Volume,
                MouseButtonTrigger::XButton1,
            );
            let b_bright =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap();
            let b_vol =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume)
                    .unwrap();
            assert_eq!(b_bright.button, MouseButtonTrigger::XButton2);
            assert_eq!(b_vol.button, MouseButtonTrigger::XButton1);

            swap_target_bindings(&mut cfg.mouse_shortcuts);
            assert_eq!(
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap()
                    .button,
                MouseButtonTrigger::XButton1
            );
            assert_eq!(
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume)
                    .unwrap()
                    .button,
                MouseButtonTrigger::XButton2
            );

            assign_target_button(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MouseButtonTrigger::None,
            );
            assert!(find_primary_binding_for_target(
                &cfg.mouse_shortcuts,
                MouseChordTarget::Brightness
            )
            .is_none());
            assign_target_button(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MouseButtonTrigger::XButton2,
            );
            assert_eq!(
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap()
                    .button,
                MouseButtonTrigger::XButton2
            );
            assert!(find_primary_binding_for_target(
                &cfg.mouse_shortcuts,
                MouseChordTarget::Volume
            )
            .is_none());

            toggle_target_invert(&mut cfg.mouse_shortcuts, MouseChordTarget::Brightness);
            assert!(find_primary_binding_for_target(
                &cfg.mouse_shortcuts,
                MouseChordTarget::Brightness
            )
            .unwrap()
            .invert);

            cfg.mouse_shortcuts[0].step_override = 12;
            assert_eq!(
                get_effective_target_step(&cfg, MouseChordTarget::Brightness),
                12
            );
            set_target_step(&mut cfg, MouseChordTarget::Brightness, 80);
            assert_eq!(cfg.mouse_brightness_step, 50);
            assert_eq!(
                get_effective_target_step(&cfg, MouseChordTarget::Brightness),
                50
            );
            set_target_step(&mut cfg, MouseChordTarget::Volume, 0);
            assert_eq!(cfg.mouse_volume_step, 1);
            assert_eq!(get_effective_target_step(&cfg, MouseChordTarget::Volume), 1);

            cfg.mouse_shortcuts = vec![
                MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton1,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Brightness,
                    step_override: 12,
                    invert: true,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::None,
                    modifiers: MOUSE_MOD_CTRL,
                    target: MouseChordTarget::Brightness,
                    step_override: 3,
                    invert: false,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton2,
                    modifiers: MOUSE_MOD_CTRL,
                    target: MouseChordTarget::Volume,
                    step_override: 4,
                    invert: false,
                },
            ];
            set_target_step(&mut cfg, MouseChordTarget::Brightness, 10);
            assert_eq!(cfg.mouse_brightness_step, 10);
            assert_eq!(cfg.mouse_shortcuts[0].step_override, 0);
            assert_eq!(cfg.mouse_shortcuts[1].step_override, 3);

            assign_target_button(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Volume,
                MouseButtonTrigger::XButton1,
            );
            assert_eq!(cfg.mouse_shortcuts.len(), 3);
            let b_primary_bright =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap();
            let b_primary_vol =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume)
                    .unwrap();
            assert_eq!(b_primary_vol.button, MouseButtonTrigger::XButton1);
            assert_eq!(b_primary_vol.modifiers, MOUSE_MOD_NONE);
            assert_eq!(b_primary_vol.step_override, 4);
            assert_eq!(b_primary_bright.button, MouseButtonTrigger::XButton2);
            assert_eq!(b_primary_bright.modifiers, MOUSE_MOD_CTRL);
            assert!(b_primary_bright.invert);

            cfg.mouse_shortcuts.clear();
            toggle_target_modifier(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MOUSE_MOD_CTRL,
            );
            let b_bright =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap();
            assert_eq!(b_bright.button, MouseButtonTrigger::None);
            assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

            set_target_button_keep_modifiers(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MouseButtonTrigger::XButton1,
            );
            let b_bright =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap();
            assert_eq!(b_bright.button, MouseButtonTrigger::XButton1);
            assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

            set_target_button_keep_modifiers(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MouseButtonTrigger::None,
            );
            let b_bright =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
                    .unwrap();
            assert_eq!(b_bright.button, MouseButtonTrigger::None);
            assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

            toggle_target_modifier(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Brightness,
                MOUSE_MOD_CTRL,
            );
            assert!(find_primary_binding_for_target(
                &cfg.mouse_shortcuts,
                MouseChordTarget::Brightness
            )
            .is_none());

            set_target_button_keep_modifiers(
                &mut cfg.mouse_shortcuts,
                MouseChordTarget::Volume,
                MouseButtonTrigger::None,
            );
            let b_vol =
                find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume)
                    .unwrap();
            assert_eq!(b_vol.button, MouseButtonTrigger::None);
            assert_eq!(b_vol.modifiers, MOUSE_MOD_CTRL);

            // Bit-packing roundtrip for WM_APP_MOUSE_CHORD_WHEEL
            let packed_target_step = makeword(MouseChordTarget::Volume as u8, 17);
            let wp = makewparam(packed_target_step, ((-wd) as i16) as u16);
            let lp: isize = 42;
            let unpacked_target_step = (wp & 0xFFFF) as u16;
            assert_eq!((unpacked_target_step & 0xFF) as u8, MouseChordTarget::Volume as u8);
            assert_eq!((unpacked_target_step >> 8) as i32, 17);
            assert_eq!(((wp >> 16) as u16) as i16 as i32, -wd);
            assert_eq!(lp as u32, 42);

            assert_eq!(
                format_mouse_trigger_display(&MouseShortcutBinding {
                    button: MouseButtonTrigger::XButton1,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Brightness,
                    step_override: 0,
                    invert: false,
                }),
                "Mouse 4"
            );
            assert_eq!(
                format_mouse_trigger_display(&MouseShortcutBinding {
                    button: MouseButtonTrigger::None,
                    modifiers: MOUSE_MOD_CTRL | MOUSE_MOD_SHIFT,
                    target: MouseChordTarget::Volume,
                    step_override: 0,
                    invert: false,
                }),
                "Ctrl + Shift + Wheel"
            );
        }

        // 8. Excluded process path matching
        {
            let excluded = vec!["discord.exe".to_string(), r"C:\Games\cs2.exe".to_string()];
            assert!(is_process_path_excluded(
                r"C:\Users\Test\AppData\Local\Discord\app-1.0\Discord.exe",
                &excluded
            ));
            assert!(is_process_path_excluded(r"c:\games\cs2.exe", &excluded));
            assert!(!is_process_path_excluded(r"C:\Other\cs2.exe", &excluded));
            assert!(!is_process_path_excluded(
                r"C:\Windows\System32\cs.exe",
                &excluded
            ));
            assert!(!is_process_path_excluded(
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                &excluded
            ));
            assert!(!is_process_path_excluded("", &excluded));
            assert!(!is_process_path_excluded(r"C:\Discord.exe", &[]));
        }

        // 9. Deferred-Tap mode for XButton1/XButton2 & pass-through for Middle/Right/Games
        {
            let mut proc = MouseChordProcessor::new();
            proc.set_bindings(default_bindings.clone());
            proc.set_deferred_tap_enabled(true);
            assert!(proc.is_deferred_tap_enabled());
            assert!(MouseChordProcessor::is_deferrable_button(
                MouseButtonTrigger::XButton1
            ));
            assert!(MouseChordProcessor::is_deferrable_button(
                MouseButtonTrigger::XButton2
            ));
            assert!(!MouseChordProcessor::is_deferrable_button(
                MouseButtonTrigger::Middle
            ));
            assert!(!MouseChordProcessor::is_deferrable_button(
                MouseButtonTrigger::Right
            ));

            // 9a. Tap X1 without scrolling -> swallow DOWN/UP, replay X1
            let d1 = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(d1.swallow);
            assert_eq!(d1.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );

            let inj_down = proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1010,
                MouseChordProcessor::INJECTED_EXTRA_INFO,
                MOUSE_MOD_NONE,
            ));
            let inj_up = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                1011,
                MouseChordProcessor::INJECTED_EXTRA_INFO,
                MOUSE_MOD_NONE,
            ));
            assert!(!inj_down.swallow);
            assert_eq!(inj_down.replay_tap, MouseButtonTrigger::None);
            assert!(!inj_up.swallow);
            assert_eq!(inj_up.replay_tap, MouseButtonTrigger::None);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );

            let u1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                1050,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u1.swallow);
            assert_eq!(u1.replay_tap, MouseButtonTrigger::XButton1);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Idle
            );
            assert!(!proc.has_active_hold());

            // 9b. Tap X2 without scrolling
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    1100,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            let u2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                1130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u2.swallow);
            assert_eq!(u2.replay_tap, MouseButtonTrigger::XButton2);
            assert!(!proc.has_active_hold());

            // 9c. Hold X1/X2 + Wheel -> NO replayTap
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    2000,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            let wc1 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                2020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(wc1.swallow);
            assert_eq!(wc1.wheel_target, MouseChordTarget::Brightness);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );
            let uc1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                2080,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(uc1.swallow);
            assert_eq!(uc1.replay_tap, MouseButtonTrigger::None);

            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    2100,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            let wc2 = proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                -wd,
                2120,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(wc2.swallow);
            assert_eq!(wc2.wheel_target, MouseChordTarget::Volume);
            let uc2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                2160,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(uc2.swallow);
            assert_eq!(uc2.replay_tap, MouseButtonTrigger::None);

            // 9d. Middle & Right stay 0ms Pass-Through
            let mut mr_proc = MouseChordProcessor::new();
            mr_proc.set_bindings(vec![
                MouseShortcutBinding {
                    button: MouseButtonTrigger::Middle,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Brightness,
                    step_override: 0,
                    invert: false,
                },
                MouseShortcutBinding {
                    button: MouseButtonTrigger::Right,
                    modifiers: MOUSE_MOD_NONE,
                    target: MouseChordTarget::Volume,
                    step_override: 0,
                    invert: false,
                },
            ]);
            mr_proc.set_deferred_tap_enabled(true);
            assert!(
                !mr_proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::Middle,
                        0,
                        3000,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            let mu = mr_proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::Middle,
                0,
                3020,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!mu.swallow);
            assert_eq!(mu.replay_tap, MouseButtonTrigger::None);

            assert!(
                !mr_proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::Right,
                        0,
                        3100,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            let rw = mr_proc.process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                wd,
                3110,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(rw.swallow);
            assert_eq!(rw.wheel_target, MouseChordTarget::Volume);
            let ru = mr_proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::Right,
                0,
                3130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!ru.swallow);
            assert_eq!(ru.replay_tap, MouseButtonTrigger::None);

            // 9e. 10s timeout preserves swallowedDown
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    4000,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc.check_timeout(14000));
            assert!(!proc.has_active_hold());
            assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            let ut = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                14050,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(ut.swallow);
            assert_eq!(ut.replay_tap, MouseButtonTrigger::None);
            assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            let ut2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                14080,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!ut2.swallow);
            assert_eq!(ut2.replay_tap, MouseButtonTrigger::None);

            // Reset(true) preserves swallowedDown
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    4200,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            proc.reset(true);
            assert!(!proc.has_active_hold());
            assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton2));
            let u_reset = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                4250,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_reset.swallow);
            assert_eq!(u_reset.replay_tap, MouseButtonTrigger::None);
            assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton2));

            // Missed ButtonUp after timeout + non-matching ButtonDown clears stale swallowedDown
            let mut mod_timeout_proc = MouseChordProcessor::new();
            mod_timeout_proc.set_bindings(vec![MouseShortcutBinding {
                button: MouseButtonTrigger::XButton1,
                modifiers: MOUSE_MOD_CTRL,
                target: MouseChordTarget::Brightness,
                step_override: 5,
                invert: false,
            }]);
            mod_timeout_proc.set_deferred_tap_enabled(true);
            assert!(mod_timeout_proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    1000,
                    0,
                    MOUSE_MOD_CTRL
                ))
                .swallow);
            assert!(mod_timeout_proc.check_timeout(11000));
            assert!(mod_timeout_proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            let bare_next_down = mod_timeout_proc.process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                12000,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!bare_next_down.swallow);
            assert!(!mod_timeout_proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            assert!(
                !mod_timeout_proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonUp,
                        MouseButtonTrigger::XButton1,
                        0,
                        12050,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );

            // 9f. Mid-hold mode switch
            proc.set_deferred_tap_enabled(true);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    5000,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            proc.set_deferred_tap_enabled(false);
            let u_switch1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                5030,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_switch1.swallow);
            assert_eq!(u_switch1.replay_tap, MouseButtonTrigger::XButton1);

            assert!(
                !proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::XButton1,
                        0,
                        5100,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            proc.set_deferred_tap_enabled(true);
            let u_switch2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                5130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(!u_switch2.swallow);
            assert_eq!(u_switch2.replay_tap, MouseButtonTrigger::None);

            // 9g. Simultaneous X1 + X2 in Deferred-Tap mode
            proc.set_deferred_tap_enabled(true);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    6000,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::MouseWheel,
                    MouseButtonTrigger::None,
                    wd,
                    6010,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    6020,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            let u_x2_tap = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                6030,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_x2_tap.swallow);
            assert_eq!(u_x2_tap.replay_tap, MouseButtonTrigger::XButton2);
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::ChordActive
            );
            let u_x1_done = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                6040,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_x1_done.swallow);
            assert_eq!(u_x1_done.replay_tap, MouseButtonTrigger::None);

            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    6100,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    6110,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::MouseWheel,
                    MouseButtonTrigger::None,
                    wd,
                    6120,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            let ub2 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                6130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(ub2.swallow);
            assert_eq!(ub2.replay_tap, MouseButtonTrigger::None);
            let ub1 = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                6140,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(ub1.swallow);
            assert_eq!(ub1.replay_tap, MouseButtonTrigger::None);

            // 9h. Modifier + Mouse4 (Ctrl + X1)
            let mut mod_defer_proc = MouseChordProcessor::new();
            mod_defer_proc.set_bindings(vec![MouseShortcutBinding {
                button: MouseButtonTrigger::XButton1,
                modifiers: MOUSE_MOD_CTRL,
                target: MouseChordTarget::Brightness,
                step_override: 5,
                invert: false,
            }]);
            mod_defer_proc.set_deferred_tap_enabled(true);
            assert!(
                !mod_defer_proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::XButton1,
                        0,
                        7000,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            assert!(!mod_defer_proc.has_active_hold());
            assert!(mod_defer_proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    7100,
                    0,
                    MOUSE_MOD_CTRL
                ))
                .swallow);
            assert!(mod_defer_proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    7110,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert_eq!(
                mod_defer_proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Pending
            );
            let mod_up = mod_defer_proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                7120,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(mod_up.swallow);
            assert_eq!(mod_up.replay_tap, MouseButtonTrigger::XButton1);

            // 9i. Bypass or clearing bindings mid-hold swallows orphaned ButtonUp cleanly
            proc.set_deferred_tap_enabled(true);
            proc.set_bypassed(false);
            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton1,
                    0,
                    8000,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            proc.set_bypassed(true);
            assert!(!proc.has_active_hold());
            assert_eq!(
                proc.get_button_state(MouseButtonTrigger::XButton1),
                ChordButtonState::Idle
            );
            assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            let u_orphan_bypass = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                8030,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_orphan_bypass.swallow);
            assert_eq!(u_orphan_bypass.replay_tap, MouseButtonTrigger::None);
            assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton1));
            assert!(
                !proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonDown,
                        MouseButtonTrigger::XButton1,
                        0,
                        8040,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            assert!(
                !proc
                    .process_event(&ev(
                        MouseChordEventType::ButtonUp,
                        MouseButtonTrigger::XButton1,
                        0,
                        8050,
                        0,
                        MOUSE_MOD_NONE
                    ))
                    .swallow
            );
            proc.set_bypassed(false);

            assert!(proc
                .process_event(&ev(
                    MouseChordEventType::ButtonDown,
                    MouseButtonTrigger::XButton2,
                    0,
                    8100,
                    0,
                    MOUSE_MOD_NONE
                ))
                .swallow);
            proc.set_bindings(Vec::new());
            assert!(!proc.has_active_hold());
            assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton2));
            let u_orphan_clear = proc.process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton2,
                0,
                8130,
                0,
                MOUSE_MOD_NONE,
            ));
            assert!(u_orphan_clear.swallow);
            assert_eq!(u_orphan_clear.replay_tap, MouseButtonTrigger::None);
            assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton2));
        }

        // 10. Foreground mode evaluation
        {
            let excluded = vec!["discord.exe".to_string()];
            let passthrough = vec!["valorant.exe".to_string(), r"C:\Games\cs2.exe".to_string()];

            let d_desktop = evaluate_foreground_mouse_mode(
                MouseButtonMode::Auto,
                true,
                r"C:\Program Files\Google\Chrome\chrome.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(!d_desktop.bypassed && d_desktop.deferred_tap);

            let d_fullscreen = evaluate_foreground_mouse_mode(
                MouseButtonMode::Auto,
                true,
                r"C:\Games\Cyberpunk2077.exe",
                &excluded,
                &passthrough,
                true,
            );
            assert!(!d_fullscreen.bypassed && !d_fullscreen.deferred_tap);

            let d_borderless = evaluate_foreground_mouse_mode(
                MouseButtonMode::Auto,
                true,
                r"C:\Riot Games\VALORANT\live\valorant.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(!d_borderless.bypassed && !d_borderless.deferred_tap);

            let d_excluded = evaluate_foreground_mouse_mode(
                MouseButtonMode::Auto,
                true,
                r"C:\Users\Test\Discord.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(d_excluded.bypassed && !d_excluded.deferred_tap);

            let d_always_defer_game = evaluate_foreground_mouse_mode(
                MouseButtonMode::AlwaysDefer,
                true,
                r"C:\Riot Games\VALORANT\live\valorant.exe",
                &excluded,
                &passthrough,
                true,
            );
            assert!(!d_always_defer_game.bypassed && d_always_defer_game.deferred_tap);

            let d_always_defer_excl = evaluate_foreground_mouse_mode(
                MouseButtonMode::AlwaysDefer,
                true,
                r"C:\Users\Test\Discord.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(d_always_defer_excl.bypassed && !d_always_defer_excl.deferred_tap);

            let d_always_pt = evaluate_foreground_mouse_mode(
                MouseButtonMode::AlwaysPassThrough,
                true,
                r"C:\Program Files\Google\Chrome\chrome.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(!d_always_pt.bypassed && !d_always_pt.deferred_tap);

            let d_no_bind = evaluate_foreground_mouse_mode(
                MouseButtonMode::AlwaysDefer,
                false,
                r"C:\Users\Test\Discord.exe",
                &excluded,
                &passthrough,
                false,
            );
            assert!(!d_no_bind.bypassed && !d_no_bind.deferred_tap);
        }
    }

    static TEST_HOOK_PTR: AtomicPtr<GlobalMouseHook> = AtomicPtr::new(ptr::null_mut());

    #[test]
    fn test_unified_global_mouse_hook_part() {
        let h_inst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let class_name = w!("LumaTray_TestUnifiedHookHost_Rust");
        unsafe extern "system" fn test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wnd_proc),
            hInstance: h_inst.into(),
            lpszClassName: class_name,
            ..WNDCLASSEXW::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                class_name,
                w!(""),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(h_inst.into()),
                None,
            )
            .unwrap()
        };
        assert!(!hwnd.is_invalid());

        let mut mouse_hook = GlobalMouseHook::new();
        let mut cfg = default_mouse_config();
        assert!(mouse_hook.initialize(hwnd, &cfg, Box::new(|_, _, _| false)));
        assert!(mouse_hook.is_hook_active());
        assert!(!mouse_hook.has_active_hold());
        assert!(!mouse_hook.handle_timer(WPARAM(9999), 1000));
        assert!(mouse_hook.handle_timer(WPARAM(GlobalMouseHook::WATCHDOG_TIMER_ID), 1000));

        // Exercise MouseButtonMode config updates & safe HandleReplayMessage(None)
        cfg.mouse_button_mode = MouseButtonMode::AlwaysDefer;
        cfg.mouse_excluded_processes = vec!["discord.exe".to_string()];
        cfg.mouse_passthrough_processes = vec!["valorant.exe".to_string()];
        mouse_hook.update_config(&cfg);
        assert!(mouse_hook.is_hook_active());
        cfg.mouse_button_mode = MouseButtonMode::AlwaysPassThrough;
        mouse_hook.update_config(&cfg);
        assert!(mouse_hook.is_hook_active());
        cfg.mouse_button_mode = MouseButtonMode::Auto;
        mouse_hook.update_config(&cfg);
        assert!(mouse_hook.is_hook_active());
        mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::None as usize));
        mouse_hook.flush_latency_logs();

        // Verify INJECTED_EXTRA_INFO fits in 32 bits
        assert!(MouseChordProcessor::INJECTED_EXTRA_INFO <= 0xFFFF_FFFF);

        // Verify QPC latency record formatter math
        {
            let rec = MouseTapLatencyRecord {
                button: MouseButtonTrigger::XButton1,
                configured_mode: MouseButtonMode::Auto,
                deferred_tap: true,
                swallowed_down: true,
                swallowed_up: true,
                replayed: true,
                down_tick64: 1000,
                up_tick64: 1125,
                down_queue_lag_ms: 1,
                up_queue_lag_ms: 2,
                qpc_freq: 10_000_000,
                qpc_down_enter: 10_000,
                qpc_down_refresh_end: 15_000,
                qpc_down_exit: 16_000,
                qpc_up_enter: 20_000,
                qpc_up_post_replay: 21_000,
                qpc_up_exit: 21_500,
                qpc_replay_enter: 23_000,
                qpc_send_input_start: 23_100,
                qpc_inj_down_enter: 24_000,
                qpc_inj_down_exit: 24_500,
                qpc_inj_up_enter: 25_000,
                qpc_inj_up_exit: 26_000,
                qpc_send_input_end: 26_100,
                send_input_sent: 2,
                inj_fallback_matched: true,
                ..MouseTapLatencyRecord::default()
            };
            let line = format_mouse_tap_latency_record(&rec);
            assert!(line.contains("btn=XButton1"));
            assert!(line.contains("hold_ms=125"));
            assert!(line.contains("refresh_fg_us=500"));
            assert!(line.contains("post_to_replay_us=200"));
            assert!(line.contains("sendinput_us=300"));
            assert!(line.contains("send_to_inj_down_us=140"));
            assert!(line.contains("send_to_inj_up_us=290"));
            assert!(line.contains("release_to_inj_up_us=600"));
            assert!(line.contains("sent=2"));
            assert!(line.contains("inj_fallback=1"));
            assert!(line.contains("raw_up_to_inj_up_ms=2.600"));
        }

        // Regression: HandleReplayMessage synchronous LowLevelMouseProc dispatch & partial/failed SendInput
        {
            TEST_HOOK_PTR.store(&mut mouse_hook, Ordering::SeqCst);

            cfg.mouse_button_mode = MouseButtonMode::AlwaysDefer;
            cfg.mouse_latency_log = true;
            mouse_hook.update_config(&cfg);

            let trigger_tap = |hook: &mut GlobalMouseHook, btn: MouseButtonTrigger| {
                let x_btn = if btn == MouseButtonTrigger::XButton1 {
                    XBUTTON1
                } else {
                    XBUTTON2
                };
                let ms_down = MSLLHOOKSTRUCT {
                    mouseData: (x_btn as u32) << 16,
                    time: unsafe { GetTickCount() },
                    ..MSLLHOOKSTRUCT::default()
                };
                assert!(hook.dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &ms_down));
                let ms_up = MSLLHOOKSTRUCT {
                    mouseData: (x_btn as u32) << 16,
                    time: unsafe { GetTickCount() },
                    ..MSLLHOOKSTRUCT::default()
                };
                assert!(hook.dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONUP as usize), &ms_up));
            };

            // Case A: sent == 2 with synchronous LowLevelMouseProc erasing from pending_replay_traces
            fn replay_case_a(btn: MouseButtonTrigger) -> u32 {
                let ptr = TEST_HOOK_PTR.load(Ordering::SeqCst);
                let x_btn = if btn == MouseButtonTrigger::XButton1 {
                    XBUTTON1
                } else {
                    XBUTTON2
                };
                let inj_down = MSLLHOOKSTRUCT {
                    flags: LLMHF_INJECTED,
                    mouseData: (x_btn as u32) << 16,
                    dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                    ..MSLLHOOKSTRUCT::default()
                };
                let inj_up = MSLLHOOKSTRUCT {
                    flags: LLMHF_INJECTED,
                    mouseData: (x_btn as u32) << 16,
                    dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                    ..MSLLHOOKSTRUCT::default()
                };
                unsafe {
                    (*ptr).dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &inj_down);
                    (*ptr).dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONUP as usize), &inj_up);
                }
                2
            }
            mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_a));
            trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
            mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
            assert_eq!(
                mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert_eq!(
                mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert!(!mouse_hook.completed_latency_logs_for_test().is_empty());
            let rec = mouse_hook.completed_latency_logs_for_test().last().unwrap();
            assert_eq!(rec.send_input_sent, 2);
            assert!(rec.qpc_send_input_end >= rec.qpc_inj_up_exit);
            assert!(rec.qpc_inj_down_exit > 0);
            assert!(rec.qpc_inj_up_exit > 0);

            // Case B: sent == 0
            fn replay_case_b(_: MouseButtonTrigger) -> u32 {
                0
            }
            mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_b));
            let before_zero = mouse_hook.completed_latency_logs_for_test().len();
            trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
            mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
            assert_eq!(
                mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert_eq!(
                mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert_eq!(
                mouse_hook.completed_latency_logs_for_test().len(),
                before_zero + 1
            );
            assert_eq!(
                mouse_hook
                    .completed_latency_logs_for_test()
                    .last()
                    .unwrap()
                    .send_input_sent,
                0
            );

            // Case C: sent == 1
            fn replay_case_c(btn: MouseButtonTrigger) -> u32 {
                let ptr = TEST_HOOK_PTR.load(Ordering::SeqCst);
                let x_btn = if btn == MouseButtonTrigger::XButton1 {
                    XBUTTON1
                } else {
                    XBUTTON2
                };
                let inj_down = MSLLHOOKSTRUCT {
                    flags: LLMHF_INJECTED,
                    mouseData: (x_btn as u32) << 16,
                    dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                    ..MSLLHOOKSTRUCT::default()
                };
                unsafe {
                    (*ptr).dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &inj_down);
                }
                1
            }
            mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_c));
            let before_one = mouse_hook.completed_latency_logs_for_test().len();
            trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
            mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
            assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
            assert_eq!(
                mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert_eq!(
                mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
                0
            );
            assert_eq!(
                mouse_hook.completed_latency_logs_for_test().len(),
                before_one + 1
            );
            assert_eq!(
                mouse_hook
                    .completed_latency_logs_for_test()
                    .last()
                    .unwrap()
                    .send_input_sent,
                1
            );

            mouse_hook.set_replay_tap_fn_for_test(None);
            let mut msg = MSG::default();
            unsafe {
                while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {}
            }
            TEST_HOOK_PTR.store(ptr::null_mut(), Ordering::SeqCst);
        }

        // Disable latency log before shutdown so this standalone branch doesn't hit
        // ConfigManager::get_mouse_latency_log_path() skeleton todo!().
        cfg.mouse_latency_log = false;
        mouse_hook.update_config(&cfg);

        // Disabling all mouse shortcuts unhooks when tray hover is not requested
        assert!(mouse_hook.set_tray_hover_hook_needed(true));
        cfg.mouse_shortcuts.clear();
        mouse_hook.update_config(&cfg);
        assert!(mouse_hook.is_hook_active()); // still hovering
        assert!(!mouse_hook.set_tray_hover_hook_needed(false));
        assert!(!mouse_hook.is_hook_active()); // hover stopped -> unhooked

        mouse_hook.shutdown();
        assert!(!mouse_hook.is_hook_active());

        unsafe {
            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));
        }
    }
}
