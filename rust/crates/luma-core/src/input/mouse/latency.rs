//! QPC latency trace records, allocation-free fixed buffers, and formatter.

use std::fmt::Write as _;

use super::bindings::{button_mode_name, button_trigger_name};
use crate::types::{MouseButtonMode, MouseButtonTrigger};

pub const PENDING_TRACE_CAP: usize = 16;
pub const COMPLETED_LOG_CAP: usize = 64;

#[derive(Debug, Clone, Copy, Default)]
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
pub fn qpc_delta_us(start: i64, end: i64, freq: i64) -> i64 {
    if start <= 0 || end <= 0 || end < start || freq <= 0 {
        return -1;
    }
    ((end - start) as i128 * 1_000_000i128 / freq as i128) as i64
}

pub fn format_mouse_tap_latency_record_into(rec: &MouseTapLatencyRecord, out: &mut String) {
    let refresh_fg_us = qpc_delta_us(rec.qpc_down_enter, rec.qpc_down_refresh_end, rec.qpc_freq);
    let down_hook_us = qpc_delta_us(rec.qpc_down_enter, rec.qpc_down_exit, rec.qpc_freq);
    let up_hook_us = qpc_delta_us(rec.qpc_up_enter, rec.qpc_up_exit, rec.qpc_freq);
    let post_to_replay_us =
        qpc_delta_us(rec.qpc_up_post_replay, rec.qpc_replay_enter, rec.qpc_freq);
    let send_input_us = qpc_delta_us(
        rec.qpc_send_input_start,
        rec.qpc_send_input_end,
        rec.qpc_freq,
    );
    let send_to_inj_down_us = qpc_delta_us(
        rec.qpc_send_input_start,
        rec.qpc_inj_down_exit,
        rec.qpc_freq,
    );
    let send_to_inj_up_us =
        qpc_delta_us(rec.qpc_send_input_start, rec.qpc_inj_up_exit, rec.qpc_freq);
    let release_to_inj_up_us = qpc_delta_us(rec.qpc_up_enter, rec.qpc_inj_up_exit, rec.qpc_freq);
    let hold_ms = if rec.up_tick64 >= rec.down_tick64 && rec.down_tick64 > 0 {
        rec.up_tick64 - rec.down_tick64
    } else {
        0
    };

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
}

pub fn format_mouse_tap_latency_record(rec: &MouseTapLatencyRecord) -> String {
    let mut out = String::with_capacity(384);
    format_mouse_tap_latency_record_into(rec, &mut out);
    out
}

/// Fixed-capacity inline buffer for latency traces so the WH_MOUSE_LL hot path
/// never performs heap allocations.
#[derive(Debug, Clone)]
pub struct FixedTraceBuffer<const N: usize> {
    items: [MouseTapLatencyRecord; N],
    len: usize,
}

impl<const N: usize> Default for FixedTraceBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> FixedTraceBuffer<N> {
    pub const fn new() -> Self {
        Self {
            items: [MouseTapLatencyRecord {
                button: MouseButtonTrigger::None,
                configured_mode: MouseButtonMode::Auto,
                deferred_tap: false,
                bypassed: false,
                swallowed_down: false,
                swallowed_up: false,
                replayed: false,
                has_wheel: false,
                inj_fallback_matched: false,
                send_input_sent: 0,
                down_flags: 0,
                up_flags: 0,
                inj_down_flags: 0,
                inj_up_flags: 0,
                down_extra_info: 0,
                up_extra_info: 0,
                inj_down_extra_info: 0,
                inj_up_extra_info: 0,
                down_tick64: 0,
                up_tick64: 0,
                down_queue_lag_ms: 0,
                up_queue_lag_ms: 0,
                qpc_freq: 0,
                qpc_down_enter: 0,
                qpc_down_refresh_end: 0,
                qpc_down_exit: 0,
                qpc_up_enter: 0,
                qpc_up_post_replay: 0,
                qpc_up_exit: 0,
                qpc_replay_enter: 0,
                qpc_send_input_start: 0,
                qpc_send_input_end: 0,
                qpc_inj_down_enter: 0,
                qpc_inj_down_exit: 0,
                qpc_inj_up_enter: 0,
                qpc_inj_up_exit: 0,
                trace_id: 0,
                active: false,
            }; N],
            len: 0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    #[inline]
    pub fn as_slice(&self) -> &[MouseTapLatencyRecord] {
        &self.items[..self.len]
    }

    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [MouseTapLatencyRecord] {
        &mut self.items[..self.len]
    }

    /// Push a record, dropping the oldest if full.
    #[inline]
    pub fn push_drop_oldest(&mut self, rec: MouseTapLatencyRecord) {
        if N == 0 {
            return;
        }
        if self.len >= N {
            self.items.copy_within(1..N, 0);
            self.items[N - 1] = rec;
        } else {
            self.items[self.len] = rec;
            self.len += 1;
        }
    }

    /// Push a record if capacity remains; returns `true` if inserted.
    #[inline]
    pub fn try_push(&mut self, rec: MouseTapLatencyRecord) -> bool {
        if self.len >= N {
            return false;
        }
        self.items[self.len] = rec;
        self.len += 1;
        true
    }

    /// Remove and return the item at `idx`, preserving order.
    #[inline]
    pub fn remove(&mut self, idx: usize) -> MouseTapLatencyRecord {
        debug_assert!(idx < self.len);
        let removed = self.items[idx];
        let last = self.len - 1;
        if idx < last {
            self.items.copy_within((idx + 1)..self.len, idx);
        }
        self.len = last;
        removed
    }

    /// Drain all records into a caller-supplied `Vec` (used only off the hot path during flush).
    pub fn drain_into(&mut self, out: &mut Vec<MouseTapLatencyRecord>) {
        out.extend_from_slice(&self.items[..self.len]);
        self.len = 0;
    }
}
