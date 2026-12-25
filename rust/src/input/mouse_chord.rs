//! Mouse button/modifier + wheel chord state machine and global LL mouse hook.
//! Mirror of `src/input/mouse_chord.h`.

use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::MSLLHOOKSTRUCT;

use crate::core::types::{
    AppConfig, MouseButtonMode, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding,
    MOUSE_MOD_NONE,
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

pub fn is_process_path_excluded(_process_path: &str, _excluded_list: &[String]) -> bool {
    todo!("port IsProcessPathExcluded")
}

pub fn format_mouse_tap_latency_record(_rec: &MouseTapLatencyRecord) -> String {
    todo!("port FormatMouseTapLatencyRecord")
}

pub fn evaluate_foreground_mouse_mode(
    _mode: MouseButtonMode,
    _has_any_binding: bool,
    _foreground_process_path: &str,
    _excluded_processes: &[String],
    _passthrough_processes: &[String],
    _is_fullscreen_game: bool,
) -> ForegroundModeDecision {
    todo!("port EvaluateForegroundMouseMode")
}

pub fn find_primary_binding_for_target(
    _bindings: &[MouseShortcutBinding],
    _target: MouseChordTarget,
) -> Option<&MouseShortcutBinding> {
    todo!("port FindPrimaryBindingForTarget")
}

pub fn assign_target_trigger(
    _bindings: &mut Vec<MouseShortcutBinding>,
    _target: MouseChordTarget,
    _new_button: MouseButtonTrigger,
    _new_modifiers: u8,
) {
    todo!("port AssignTargetTrigger")
}

pub fn assign_target_button(
    _bindings: &mut Vec<MouseShortcutBinding>,
    _target: MouseChordTarget,
    _new_button: MouseButtonTrigger,
) {
    todo!("port AssignTargetButton")
}

pub fn set_target_button_keep_modifiers(
    _bindings: &mut Vec<MouseShortcutBinding>,
    _target: MouseChordTarget,
    _new_button: MouseButtonTrigger,
) {
    todo!("port SetTargetButtonKeepModifiers")
}

pub fn toggle_target_modifier(
    _bindings: &mut Vec<MouseShortcutBinding>,
    _target: MouseChordTarget,
    _mod_flag: u8,
) {
    todo!("port ToggleTargetModifier")
}

pub fn swap_target_bindings(_bindings: &mut Vec<MouseShortcutBinding>) {
    todo!("port SwapTargetBindings")
}

pub fn toggle_target_invert(_bindings: &mut Vec<MouseShortcutBinding>, _target: MouseChordTarget) {
    todo!("port ToggleTargetInvert")
}

pub fn set_target_step(_config: &mut AppConfig, _target: MouseChordTarget, _step: i32) {
    todo!("port SetTargetStep")
}

pub fn get_effective_target_step(_config: &AppConfig, _target: MouseChordTarget) -> i32 {
    todo!("port GetEffectiveTargetStep")
}

pub fn format_mouse_button_name(_btn: MouseButtonTrigger) -> String {
    todo!("port FormatMouseButtonName")
}

pub fn format_mouse_trigger_display(_binding: &MouseShortcutBinding) -> String {
    todo!("port FormatMouseTriggerDisplay")
}

#[derive(Default)]
pub struct MouseChordProcessor {
    bindings: Vec<MouseShortcutBinding>,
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

    pub fn set_bindings(&mut self, bindings: Vec<MouseShortcutBinding>) {
        self.bindings = bindings;
    }

    pub fn bindings(&self) -> &[MouseShortcutBinding] {
        &self.bindings
    }

    pub fn has_any_binding(&self) -> bool {
        todo!("port MouseChordProcessor::HasAnyBinding")
    }

    pub fn uses_modifiers(&self) -> bool {
        todo!("port MouseChordProcessor::UsesModifiers")
    }

    pub fn has_binding_for_button(&self, _btn: MouseButtonTrigger) -> bool {
        todo!("port MouseChordProcessor::HasBindingForButton")
    }

    pub fn set_bypassed(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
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

    pub fn reset(&mut self, _preserve_swallowed_down: bool) {
        todo!("port MouseChordProcessor::Reset")
    }

    pub fn process_event(&mut self, _input: &MouseChordInput) -> MouseChordOutput {
        todo!("port MouseChordProcessor::ProcessEvent")
    }

    pub fn check_timeout(&mut self, _now_ms: u64) -> bool {
        todo!("port MouseChordProcessor::CheckTimeout")
    }

    pub fn has_active_hold(&self) -> bool {
        todo!("port MouseChordProcessor::HasActiveHold")
    }

    pub fn get_button_state(&self, _btn: MouseButtonTrigger) -> ChordButtonState {
        todo!("port MouseChordProcessor::GetButtonState")
    }

    pub fn has_swallowed_down(&self, _btn: MouseButtonTrigger) -> bool {
        todo!("port MouseChordProcessor::HasSwallowedDown")
    }

    pub fn get_chord_generation(&self, _btn: MouseButtonTrigger) -> u32 {
        todo!("port MouseChordProcessor::GetChordGeneration")
    }
}

pub type TrayLowLevelMouseCallback = Box<dyn FnMut(i32, WPARAM, &MSLLHOOKSTRUCT) -> bool>;
pub type ReplayTapFn = fn(MouseButtonTrigger) -> u32;

#[derive(Default)]
pub struct GlobalMouseHook {
    _private: (),
}

impl GlobalMouseHook {
    pub const WATCHDOG_TIMER_ID: usize = 5001;
    pub const WATCHDOG_INTERVAL_MS: u32 = 1000;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn initialize(
        &mut self,
        _host_hwnd: HWND,
        _config: &AppConfig,
        _on_tray_mouse_event: TrayLowLevelMouseCallback,
    ) -> bool {
        todo!("port GlobalMouseHook::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port GlobalMouseHook::Shutdown")
    }

    pub fn update_config(&mut self, _config: &AppConfig) {
        todo!("port GlobalMouseHook::UpdateConfig")
    }

    pub fn set_tray_hover_hook_needed(&mut self, _needed: bool) -> bool {
        todo!("port GlobalMouseHook::SetTrayHoverHookNeeded")
    }

    pub fn is_hook_active(&self) -> bool {
        todo!("port GlobalMouseHook::IsHookActive")
    }

    pub fn has_active_hold(&self) -> bool {
        todo!("port GlobalMouseHook::HasActiveHold")
    }

    pub fn reset_holds(&mut self) {
        todo!("port GlobalMouseHook::ResetHolds")
    }

    pub fn handle_timer(&mut self, _timer_id: WPARAM, _now_ms: u64) -> bool {
        todo!("port GlobalMouseHook::HandleTimer")
    }

    pub fn handle_replay_message(&mut self, _wparam: WPARAM) {
        todo!("port GlobalMouseHook::HandleReplayMessage")
    }

    pub fn flush_latency_logs(&mut self) {
        todo!("port GlobalMouseHook::FlushLatencyLogs")
    }

    pub fn replay_button_tap(_btn: MouseButtonTrigger) -> u32 {
        todo!("port GlobalMouseHook::ReplayButtonTap")
    }

    pub fn set_replay_tap_fn_for_test(&mut self, _fn: Option<ReplayTapFn>) {
        todo!("port GlobalMouseHook::SetReplayTapFnForTest")
    }

    pub fn dispatch_low_level_mouse_for_test(&mut self, _wparam: WPARAM, _ms: &MSLLHOOKSTRUCT) -> bool {
        todo!("port GlobalMouseHook::DispatchLowLevelMouseForTest")
    }

    pub fn pending_replay_trace_count_for_test(&self) -> usize {
        todo!("port GlobalMouseHook::PendingReplayTraceCountForTest")
    }

    pub fn completed_latency_logs_for_test(&self) -> &[MouseTapLatencyRecord] {
        todo!("port GlobalMouseHook::CompletedLatencyLogsForTest")
    }

    pub fn pending_guard_down_for_test(&self, _btn: MouseButtonTrigger) -> i32 {
        todo!("port GlobalMouseHook::PendingGuardDownForTest")
    }

    pub fn pending_guard_up_for_test(&self, _btn: MouseButtonTrigger) -> i32 {
        todo!("port GlobalMouseHook::PendingGuardUpForTest")
    }
}
