//! Deferred-tap replay guard, `SendInput` replay, and QPC latency trace buffering/flush.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetTickCount64};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
    SendInput,
};
use windows::Win32::UI::WindowsAndMessaging::{HC_ACTION, MSLLHOOKSTRUCT, XBUTTON1, XBUTTON2};

use super::{GlobalMouseHook, post_msg, query_qpc_now};
use crate::config::ConfigManager;
use crate::types::{MouseButtonTrigger, WM_APP_MOUSE_LATENCY_FLUSH};
use luma_core::input::mouse::{
    MouseChordProcessor, MouseTapLatencyRecord, format_mouse_tap_latency_record_into,
    trace_slot_index,
};

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ExpectedReplayGuard {
    pub(super) pending_down: i32,
    pub(super) pending_up: i32,
    pub(super) last_armed_qpc: i64,
}

impl GlobalMouseHook {
    pub(super) fn alloc_trace_id(&mut self) -> u64 {
        let id = self.next_trace_id;
        self.next_trace_id = self.next_trace_id.wrapping_add(1);
        if self.next_trace_id == 0 {
            self.next_trace_id = 1;
        }
        id
    }

    #[inline]
    fn replay_guard_window(&self) -> i64 {
        if self.qpc_freq > 0 {
            self.qpc_freq / 2
        } else {
            5_000_000
        }
    }

    pub(super) fn try_consume_expected_replay(
        &mut self,
        btn: MouseButtonTrigger,
        is_down: bool,
        now_qpc: i64,
    ) -> bool {
        let idx = trace_slot_index(btn);
        if idx >= self.replay_guards.len() {
            return false;
        }
        let max_window = self.replay_guard_window();
        let guard = &mut self.replay_guards[idx];
        if guard.last_armed_qpc <= 0 {
            return false;
        }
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

        let max_window = self.replay_guard_window();
        let guard_idx = trace_slot_index(btn);
        if guard_idx < self.replay_guards.len() {
            let guard = &mut self.replay_guards[guard_idx];
            if guard.last_armed_qpc > 0 && (qpc_enter - guard.last_armed_qpc) > max_window {
                *guard = ExpectedReplayGuard::default();
            }
            guard.pending_down += 1;
            guard.pending_up += 1;
            guard.last_armed_qpc = qpc_enter;
        }

        let mut matched_trace_id = 0u64;
        if self.latency_log_enabled {
            let next_id = self.alloc_trace_id();
            for trace in self.pending_replay_traces.as_mut_slice() {
                if trace.button == btn && trace.qpc_replay_enter == 0 {
                    if trace.trace_id == 0 {
                        trace.trace_id = next_id;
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
            if let Some(pos) = self
                .pending_replay_traces
                .as_slice()
                .iter()
                .position(|t| t.trace_id == matched_trace_id)
            {
                let tr = &mut self.pending_replay_traces.as_mut_slice()[pos];
                tr.qpc_send_input_end = qpc_end;
                tr.send_input_sent = sent;
                if sent < 2 {
                    let trace = self.pending_replay_traces.remove(pos);
                    self.completed_latency_logs.try_push(trace);
                    post_msg(
                        self.host_hwnd,
                        WM_APP_MOUSE_LATENCY_FLUSH,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            } else {
                for rec in self.completed_latency_logs.as_mut_slice().iter_mut().rev() {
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

        // SAFETY: `GetTickCount64` takes no pointers and always succeeds.
        let now_ms = unsafe { GetTickCount64() };
        let mut i = 0;
        while i < self.pending_replay_traces.len() {
            let up_tick = self.pending_replay_traces.as_slice()[i].up_tick64;
            if up_tick > 0 && now_ms >= up_tick && (now_ms - up_tick) > 2000 {
                let expired = self.pending_replay_traces.remove(i);
                self.completed_latency_logs.try_push(expired);
            } else {
                i += 1;
            }
        }

        if self.completed_latency_logs.is_empty() {
            return;
        }

        let mut to_write = Vec::with_capacity(self.completed_latency_logs.len());
        self.completed_latency_logs.drain_into(&mut to_write);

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

        // SAFETY: `GetLocalTime` returns a plain `SYSTEMTIME` value with no preconditions.
        let st = unsafe { GetLocalTime() };
        let mut line_buf = String::with_capacity(448);
        for rec in &to_write {
            line_buf.clear();
            let _ = write!(
                line_buf,
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} ",
                st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
            );
            format_mouse_tap_latency_record_into(rec, &mut line_buf);
            line_buf.push('\n');
            let _ = out.write_all(line_buf.as_bytes());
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

        // SAFETY: `inputs` is a properly initialized slice of 2 `INPUT` structs with matching size.
        unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) }
    }

    pub(super) fn record_injected_trace(
        &mut self,
        btn: MouseButtonTrigger,
        is_down: bool,
        exact_extra: bool,
        qpc_enter: i64,
        ms: &MSLLHOOKSTRUCT,
    ) {
        let qpc_exit = query_qpc_now();
        let mut remove_idx = None;
        for (idx, tr) in self
            .pending_replay_traces
            .as_mut_slice()
            .iter_mut()
            .enumerate()
        {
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
            self.completed_latency_logs.try_push(done);
            post_msg(
                self.host_hwnd,
                WM_APP_MOUSE_LATENCY_FLUSH,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    pub fn set_replay_tap_fn_for_test(&mut self, func: Option<super::ReplayTapFn>) {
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
        self.completed_latency_logs.as_slice()
    }

    pub fn pending_guard_down_for_test(&self, btn: MouseButtonTrigger) -> i32 {
        let idx = trace_slot_index(btn);
        self.replay_guards
            .get(idx)
            .map(|g| g.pending_down)
            .unwrap_or(0)
    }

    pub fn pending_guard_up_for_test(&self, btn: MouseButtonTrigger) -> i32 {
        let idx = trace_slot_index(btn);
        self.replay_guards
            .get(idx)
            .map(|g| g.pending_up)
            .unwrap_or(0)
    }
}
