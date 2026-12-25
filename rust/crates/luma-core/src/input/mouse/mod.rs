//! Pure mouse chord state machine, binding helpers, foreground mode evaluation,
//! and QPC latency trace formatting.
//!
//! Zero `windows` dependency; `#![forbid(unsafe_code)]` enforced by `luma-core`.

pub mod bindings;
pub mod latency;
pub mod processor;

#[cfg(test)]
mod bindings_tests;
#[cfg(test)]
mod processor_tests;

pub use bindings::{
    ForegroundModeDecision, assign_target_button, assign_target_trigger, button_from_slot_index,
    button_mode_name, button_trigger_name, evaluate_foreground_mouse_mode,
    find_primary_binding_for_target, format_mouse_button_name, format_mouse_trigger_display,
    get_effective_target_step, hiword, is_process_path_excluded, makeword, makewparam,
    set_target_button_keep_modifiers, set_target_step, swap_target_bindings, toggle_target_invert,
    toggle_target_modifier, trace_slot_index,
};
pub use latency::{
    COMPLETED_LOG_CAP, FixedTraceBuffer, MouseTapLatencyRecord, PENDING_TRACE_CAP,
    format_mouse_tap_latency_record, format_mouse_tap_latency_record_into, qpc_delta_us,
};
pub use processor::{
    ChordButtonState, MouseChordEventType, MouseChordInput, MouseChordOutput, MouseChordProcessor,
};
