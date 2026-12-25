//! Global low-level mouse hook (`WH_MOUSE_LL`), foreground WinEventHook, watchdog timer,
//! `SendInput` replay, and allocation-free QPC latency trace buffering.
//!
//! Pure mouse chord logic, binding helpers, foreground mode evaluation, and latency
//! formatting live in `luma_core::input::mouse` and are re-exported here for
//! compatibility.

use std::fmt;
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::{GetTickCount, GetTickCount64};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetWindowThreadProcessId,
    HC_ACTION, HHOOK, IsWindow, KillTimer, LLMHF_INJECTED, MSLLHOOKSTRUCT, PostMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT, WM_MBUTTONDOWN,
    WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
    WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};
use windows::core::PWSTR;

use crate::types::{
    AppConfig, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
    MouseButtonMode, MouseButtonTrigger, MouseChordTarget, WM_APP_MOUSE_CHORD_REPLAY,
    WM_APP_MOUSE_CHORD_WHEEL, WM_APP_MOUSE_LATENCY_FLUSH,
};

pub use luma_core::input::mouse::*;

mod replay;
use replay::ExpectedReplayGuard;

#[cfg(test)]
mod tests;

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

fn is_foreground_fullscreen_game() -> bool {
    // SAFETY: `SHQueryUserNotificationState` takes no pointers and is safe to call from any thread.
    let Ok(state) = (unsafe { SHQueryUserNotificationState() }) else {
        return false;
    };
    state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY || state == QUNS_PRESENTATION_MODE
}

#[inline]
fn query_qpc_now() -> i64 {
    let mut li = 0i64;
    // SAFETY: `li` is a valid, properly aligned local `i64`.
    unsafe {
        let _ = QueryPerformanceCounter(&mut li);
    }
    li
}

#[inline]
fn query_qpc_freq() -> i64 {
    let mut li = 0i64;
    // SAFETY: `li` is a valid, properly aligned local `i64`.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut li);
    }
    li
}

#[inline]
fn is_valid_window(hwnd: HWND) -> bool {
    if hwnd.is_invalid() {
        return false;
    }
    // SAFETY: `IsWindow` accepts any HWND handle value safely.
    unsafe { IsWindow(Some(hwnd)).as_bool() }
}

#[inline]
fn post_msg(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) {
    if is_valid_window(hwnd) {
        // SAFETY: `hwnd` was just validated with `IsWindow`; message payload is plain integer data.
        unsafe {
            let _ = PostMessageW(Some(hwnd), msg, wparam, lparam);
        }
    }
}

pub type TrayLowLevelMouseCallback = Box<dyn FnMut(i32, WPARAM, &MSLLHOOKSTRUCT) -> bool>;
pub type ReplayTapFn = fn(MouseButtonTrigger) -> u32;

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
    fg_path_buf: String,
    active_traces: [MouseTapLatencyRecord; 4],
    replay_guards: [ExpectedReplayGuard; 4],
    pending_replay_traces: FixedTraceBuffer<PENDING_TRACE_CAP>,
    completed_latency_logs: FixedTraceBuffer<COMPLETED_LOG_CAP>,
    replay_tap_fn: ReplayTapFn,
    next_trace_id: u64,
    qpc_freq: i64,
    latency_log_enabled: bool,
    initialized: bool,
    tray_hover_requested: bool,
    watchdog_timer_active: bool,
}

impl fmt::Debug for GlobalMouseHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlobalMouseHook")
            .field("initialized", &self.initialized)
            .field("hook_active", &self.is_hook_active())
            .field("button_mode", &self.button_mode)
            .field("tray_hover_requested", &self.tray_hover_requested)
            .field("watchdog_timer_active", &self.watchdog_timer_active)
            .field("latency_log_enabled", &self.latency_log_enabled)
            .field("pending_replay_traces", &self.pending_replay_traces.len())
            .field("completed_latency_logs", &self.completed_latency_logs.len())
            .field("processor", &self.processor)
            .finish()
    }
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
            fg_path_buf: String::with_capacity(260),
            active_traces: [MouseTapLatencyRecord::default(); 4],
            replay_guards: [ExpectedReplayGuard::default(); 4],
            pending_replay_traces: FixedTraceBuffer::new(),
            completed_latency_logs: FixedTraceBuffer::new(),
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

        if self.watchdog_timer_active && is_valid_window(self.host_hwnd) {
            // SAFETY: `self.host_hwnd` is validated and we own `WATCHDOG_TIMER_ID`.
            unsafe {
                let _ = KillTimer(Some(self.host_hwnd), Self::WATCHDOG_TIMER_ID);
            }
        }
        self.watchdog_timer_active = false;

        if !self.win_event_hook.is_invalid() {
            // SAFETY: `self.win_event_hook` was returned by `SetWinEventHook` and has not been unhooked.
            unsafe {
                let _ = UnhookWinEvent(self.win_event_hook);
            }
            self.win_event_hook = HWINEVENTHOOK::default();
        }
        if !self.mouse_hook.is_invalid() {
            // SAFETY: `self.mouse_hook` was returned by `SetWindowsHookExW` and has not been unhooked.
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
        self.fg_path_buf.clear();
        self.active_traces = [MouseTapLatencyRecord::default(); 4];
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
            self.active_traces = [MouseTapLatencyRecord::default(); 4];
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
        self.active_traces = [MouseTapLatencyRecord::default(); 4];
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

    fn query_current_modifiers() -> u8 {
        let mut mods = MOUSE_MOD_NONE;
        // SAFETY: `GetAsyncKeyState` takes integer virtual key codes and has no preconditions.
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
                    // SAFETY: `prev` was stored by a live `GlobalMouseHook` on the UI thread and is cleared in `shutdown`/`drop`.
                    unsafe {
                        (*prev).shutdown();
                    }
                }
                S_INSTANCE.store(self_ptr, Ordering::SeqCst);
                // SAFETY: `GetModuleHandleW(None)` returns the current executable module handle.
                let hmod = unsafe { GetModuleHandleW(None).unwrap_or_default() };
                // SAFETY: `low_level_mouse_proc` matches `HOOKPROC` ABI and `hmod` is valid.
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
                // SAFETY: `self.mouse_hook` is a valid hook handle returned by `SetWindowsHookExW`.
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
                    // SAFETY: `prev` was stored by a live `GlobalMouseHook` on the UI thread and is cleared in `shutdown`/`drop`.
                    unsafe {
                        (*prev).shutdown();
                    }
                }
                S_INSTANCE.store(self_ptr, Ordering::SeqCst);
                // SAFETY: `win_event_proc` matches `WINEVENTPROC` ABI for out-of-context foreground events.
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
                // SAFETY: `self.win_event_hook` was returned by `SetWinEventHook` and has not been unhooked.
                unsafe {
                    let _ = UnhookWinEvent(self.win_event_hook);
                }
                self.win_event_hook = HWINEVENTHOOK::default();
            }
            self.processor.set_bypassed(false);
        }
    }

    fn sync_watchdog_timer(&mut self) {
        if !is_valid_window(self.host_hwnd) {
            self.watchdog_timer_active = false;
            return;
        }
        let need_timer = self.initialized && self.processor.has_active_hold();
        if need_timer && !self.watchdog_timer_active {
            // SAFETY: `self.host_hwnd` was validated with `IsWindow`.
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
            // SAFETY: `self.host_hwnd` was validated and `WATCHDOG_TIMER_ID` is active.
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

        self.fg_path_buf.clear();
        if need_process_path {
            // SAFETY: `GetForegroundWindow` takes no arguments and returns a handle or null.
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_invalid() {
                let mut pid = 0u32;
                // SAFETY: `fg` is non-null and `pid` is a valid mutable local `u32`.
                unsafe {
                    GetWindowThreadProcessId(fg, Some(&mut pid));
                }
                // SAFETY: `GetCurrentProcessId` takes no arguments and always succeeds.
                if pid != 0 && pid != unsafe { GetCurrentProcessId() } {
                    let h_proc =
                        // SAFETY: Opening a process with `PROCESS_QUERY_LIMITED_INFORMATION` is read-only.
                        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
                    if let Ok(h_proc) = h_proc {
                        let mut path_buf = [0u16; 1024];
                        let mut len = path_buf.len() as u32;
                        // SAFETY: `h_proc` is a valid handle and `path_buf` has capacity `len`.
                        let ok = unsafe {
                            QueryFullProcessImageNameW(
                                h_proc,
                                PROCESS_NAME_WIN32,
                                PWSTR(path_buf.as_mut_ptr()),
                                &mut len,
                            )
                        };
                        if ok.is_ok() && len > 0 {
                            for ch in char::decode_utf16(path_buf[..len as usize].iter().copied()) {
                                self.fg_path_buf
                                    .push(ch.unwrap_or(char::REPLACEMENT_CHARACTER));
                            }
                        }
                        // SAFETY: `h_proc` was returned by `OpenProcess` and is closed exactly once.
                        unsafe {
                            let _ = CloseHandle(h_proc);
                        }
                    }
                }
            }
        }

        let fullscreen_game = self.button_mode == MouseButtonMode::Auto
            && !is_process_path_excluded(&self.fg_path_buf, &self.excluded_processes)
            && !is_process_path_excluded(&self.fg_path_buf, &self.passthrough_processes)
            && is_foreground_fullscreen_game();

        let decision = evaluate_foreground_mouse_mode(
            self.button_mode,
            true,
            &self.fg_path_buf,
            &self.excluded_processes,
            &self.passthrough_processes,
            fullscreen_game,
        );
        self.processor.set_bypassed(decision.bypassed);
        self.processor
            .set_deferred_tap_enabled(decision.deferred_tap);
    }

    unsafe extern "system" fn low_level_mouse_proc(
        n_code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let instance = S_INSTANCE.load(Ordering::Acquire);
        if n_code != HC_ACTION as i32 || instance.is_null() || lparam.0 == 0 {
            // SAFETY: Forwarding unhandled hook events via `CallNextHookEx` is required by Win32.
            return unsafe { CallNextHookEx(None, n_code, wparam, lparam) };
        }
        // SAFETY: For `WH_MOUSE_LL` with `n_code == HC_ACTION`, Win32 guarantees `lparam` points to a valid `MSLLHOOKSTRUCT`.
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        // SAFETY: `S_INSTANCE` points to the active `GlobalMouseHook` on the hook thread until unhooked.
        let res = unsafe { (*instance).process_low_level_mouse(n_code, wparam, ms) };
        if res.0 != 0 {
            return res;
        }
        // SAFETY: Event was not swallowed; forward to the next hook in the chain.
        unsafe { CallNextHookEx(None, n_code, wparam, lparam) }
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
            if self.tray_hover_requested
                && let Some(cb) = self.on_tray_mouse_event.as_mut()
                && cb(n_code, wparam, ms)
            {
                return LRESULT(1);
            }
            return LRESULT(0);
        }

        let (btn, is_button_event, is_down) = if msg == WM_XBUTTONDOWN || msg == WM_XBUTTONUP {
            (
                map_x_button(hiword(ms.mouseData)),
                true,
                msg == WM_XBUTTONDOWN,
            )
        } else if msg == WM_MBUTTONDOWN || msg == WM_MBUTTONUP {
            (MouseButtonTrigger::Middle, true, msg == WM_MBUTTONDOWN)
        } else if msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP {
            (MouseButtonTrigger::Right, true, msg == WM_RBUTTONDOWN)
        } else {
            (MouseButtonTrigger::None, false, false)
        };

        if is_button_event {
            return self.handle_button_event(btn, is_down, ms);
        }

        if msg == WM_MOUSEWHEEL {
            return self.handle_wheel_event(n_code, wparam, ms);
        }

        LRESULT(0)
    }

    fn handle_button_event(
        &mut self,
        btn: MouseButtonTrigger,
        is_down: bool,
        ms: &MSLLHOOKSTRUCT,
    ) -> LRESULT {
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
        if exact_extra || (injected_flag && consumed_expected) {
            if log_enabled {
                self.record_injected_trace(btn, is_down, exact_extra, qpc_enter, ms);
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

        // SAFETY: `GetTickCount64` takes no pointers and always succeeds.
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
        if out.replay_tap != MouseButtonTrigger::None {
            post_msg(
                self.host_hwnd,
                WM_APP_MOUSE_CHORD_REPLAY,
                WPARAM(out.replay_tap as usize),
                LPARAM(0),
            );
            if log_enabled {
                qpc_post_replay = query_qpc_now();
            }
        }

        if log_enabled {
            let qpc_exit = query_qpc_now();
            // SAFETY: `GetTickCount` takes no pointers and always succeeds.
            let queue_lag = unsafe { GetTickCount().wrapping_sub(ms.time) as i32 };
            if track_physical_down {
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
                tr.up_queue_lag_ms = queue_lag;
                tr.qpc_up_enter = qpc_enter;
                tr.qpc_up_post_replay = qpc_post_replay;
                tr.qpc_up_exit = qpc_exit;
                if tr.replayed {
                    tr.trace_id = self.alloc_trace_id();
                    self.pending_replay_traces.push_drop_oldest(tr);
                } else {
                    self.completed_latency_logs.try_push(tr);
                    post_msg(
                        self.host_hwnd,
                        WM_APP_MOUSE_LATENCY_FLUSH,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }

        LRESULT(if out.swallow { 1 } else { 0 })
    }

    fn handle_wheel_event(&mut self, n_code: i32, wparam: WPARAM, ms: &MSLLHOOKSTRUCT) -> LRESULT {
        let wheel_delta = hiword(ms.mouseData) as i16 as i32;
        // SAFETY: `GetTickCount64` takes no pointers and always succeeds.
        let now_ms = unsafe { GetTickCount64() };
        let input = MouseChordInput {
            event_type: MouseChordEventType::MouseWheel,
            button: MouseButtonTrigger::None,
            wheel_delta,
            now_ms,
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
            if out.wheel_target != MouseChordTarget::None {
                let target_and_step =
                    makeword(out.wheel_target as u8, out.step_override.clamp(0, 50) as u8);
                let wparam_packed = makewparam(target_and_step, (out.wheel_delta as i16) as u16);
                post_msg(
                    self.host_hwnd,
                    WM_APP_MOUSE_CHORD_WHEEL,
                    WPARAM(wparam_packed),
                    LPARAM(out.chord_generation as isize),
                );
            }
            return LRESULT(1);
        }

        if self.tray_hover_requested
            && let Some(cb) = self.on_tray_mouse_event.as_mut()
            && cb(n_code, wparam, ms)
        {
            return LRESULT(1);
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
        let instance = S_INSTANCE.load(Ordering::Acquire);
        if !instance.is_null() && event == EVENT_SYSTEM_FOREGROUND {
            // SAFETY: `S_INSTANCE` points to the active `GlobalMouseHook` on the hook thread until unhooked.
            unsafe {
                (*instance).refresh_foreground_mode();
                (*instance).sync_watchdog_timer();
            }
        }
    }
}
