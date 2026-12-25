//! Application controller coordinating Win32 host window, services, and UI.
//!
//! OS callbacks enqueue typed [`AppEvent`] values via [`EventSender`], waking
//! the UI thread with a single coalesced [`WM_APP_EVENT_WAKE`] message.

#![allow(unsafe_code)]

use std::fmt;

use luma_platform::audio::AudioController;
use luma_platform::config::ConfigManager;
use luma_platform::input::hid_device::{HidListener, HidTriggeredAction};
use luma_platform::input::mouse_hook::GlobalMouseHook;
use luma_platform::input::power::PowerListener;
use luma_platform::msg::{
    WM_APP_AUDIO_ENDPOINT_CHANGED, WM_APP_MONITORS_UPDATED, WM_APP_MOUSE_CHORD_REPLAY,
    WM_APP_MOUSE_CHORD_WHEEL, WM_APP_MOUSE_LATENCY_FLUSH, WM_APP_SHOW_FLYOUT, WM_APP_TRAY,
    WM_APP_TRAY_HOVER_CHECK, WM_APP_TRAY_WHEEL, hibyte, hiword, lobyte, loword,
};
use luma_platform::startup::StartupManager;
use luma_platform::sync_engine::SyncEngine;
use luma_platform::timer::kill_timer;
use luma_platform::types::{AppConfig, MouseChordTarget};
use luma_platform::wide::{equals_wide_ignore_case, to_wide_null};
use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Gdi::PtInRect;
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetMessageW, GetWindowLongPtrW, GetWindowRect, LoadIconW, MSG, PBT_APMRESUMEAUTOMATIC,
    PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PostQuitMessage, RegisterClassExW, SetWindowLongPtrW,
    TranslateMessage, WM_DESTROY, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_ENDSESSION,
    WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_NCCREATE, WM_NCDESTROY, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::PCWSTR;

use crate::services::monitor_manager::MonitorManager;
use crate::ui::flyout::{FlyoutCallbacks, FlyoutWindow};
use crate::ui::osd::OsdWindow;
use crate::ui::tray_icon::{TrayCallbacks, TrayIcon, WheelDeltaAccumulator};

use super::events::{AppEvent, EventReceiver, EventSender, WM_APP_EVENT_WAKE, event_channel};

pub const HOST_CLASS_NAME: &str = "LumaTray_HostWindow";
pub const HOST_WINDOW_TITLE: &str = "LumaTrayHost";
pub const REFRESH_DEBOUNCE_TIMER_ID: usize = 4001;
const IDI_APP_ICON: u16 = 101;

fn debug_log(msg: &str) {
    let w = to_wide_null(msg);
    // SAFETY: `w` is a null-terminated UTF-16 buffer alive for the call.
    unsafe { OutputDebugStringW(PCWSTR(w.as_ptr())) };
}

/// Top-level application controller owning services, UI windows, and event queue.
pub struct AppController {
    pub(crate) h_inst: HINSTANCE,
    pub(crate) host_hwnd: HWND,
    pub(crate) config: AppConfig,
    pub(crate) sync_engine: Option<SyncEngine>,
    pub(crate) monitor_manager: MonitorManager,
    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    pub(crate) flyout: FlyoutWindow,
    pub(crate) osd: OsdWindow,
    pub(crate) audio: AudioController,
    pub(crate) hid: HidListener,
    pub(crate) mouse_hook: GlobalMouseHook,
    power: PowerListener,
    pub(crate) tray: TrayIcon,
    pub(crate) brightness_chord_accum: WheelDeltaAccumulator,
    pub(crate) volume_chord_accum: WheelDeltaAccumulator,
    pub(crate) last_brightness_chord_gen: u32,
    pub(crate) last_volume_chord_gen: u32,
    pub(crate) on_request_elevate: Option<Box<dyn FnMut() -> bool>>,
    event_tx: Option<EventSender>,
    event_rx: Option<EventReceiver>,
}

impl fmt::Debug for AppController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppController")
            .field("host_hwnd", &self.host_hwnd)
            .field("config", &self.config)
            .field("last_brightness_chord_gen", &self.last_brightness_chord_gen)
            .field("last_volume_chord_gen", &self.last_volume_chord_gen)
            .field("has_event_channel", &self.event_tx.is_some())
            .finish_non_exhaustive()
    }
}

impl Default for AppController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AppController {
    /// Construct an uninitialized [`AppController`].
    pub fn new() -> Self {
        Self {
            h_inst: HINSTANCE::default(),
            host_hwnd: HWND::default(),
            config: AppConfig::default(),
            sync_engine: None,
            monitor_manager: MonitorManager::new(),
            d2d_factory: None,
            dwrite_factory: None,
            flyout: FlyoutWindow::new(),
            osd: OsdWindow::new(),
            audio: AudioController::new(),
            hid: HidListener::new(),
            mouse_hook: GlobalMouseHook::new(),
            power: PowerListener::new(),
            tray: TrayIcon::new(),
            brightness_chord_accum: WheelDeltaAccumulator::new(),
            volume_chord_accum: WheelDeltaAccumulator::new(),
            last_brightness_chord_gen: 0,
            last_volume_chord_gen: 0,
            on_request_elevate: None,
            event_tx: None,
            event_rx: None,
        }
    }

    /// Install the callback invoked when the user requests UAC elevation.
    pub fn set_elevate_callback(&mut self, cb: Box<dyn FnMut() -> bool>) {
        self.on_request_elevate = Some(cb);
    }

    /// Create the hidden host window, initialize UI/services, and wire typed event routing.
    ///
    /// # Safety
    /// Must be called on the UI thread with a valid module `HINSTANCE`.
    /// The `AppController` must stay pinned at the same memory address (e.g.
    /// inside a `Box`) until [`Self::shutdown`] completes because the Win32
    /// window procedure stores `self as *mut AppController` in `GWLP_USERDATA`.
    pub unsafe fn initialize(&mut self, h_inst: HINSTANCE) -> bool {
        let self_ptr: *mut AppController = self;
        self.h_inst = h_inst;
        self.config = ConfigManager::load_or_create_default(None);
        self.sync_engine = Some(SyncEngine::new(self.config.clone()));

        let class_name_w = to_wide_null(HOST_CLASS_NAME);
        let window_title_w = to_wide_null(HOST_WINDOW_TITLE);

        // SAFETY: `LoadIconW` takes an integer resource ID with the caller's module handle.
        let icon = unsafe {
            LoadIconW(Some(h_inst), PCWSTR(IDI_APP_ICON as usize as *const u16)).unwrap_or_default()
        };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(Self::host_wnd_proc),
            hInstance: h_inst,
            hIcon: icon,
            lpszClassName: PCWSTR(class_name_w.as_ptr()),
            ..Default::default()
        };

        // SAFETY: `wc` points to a valid null-terminated class name for the duration of the call.
        let registered = unsafe { RegisterClassExW(&wc) };
        // SAFETY: `GetLastError` has no preconditions.
        if registered == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS {
            return false;
        }

        // Top-level invisible window (must NOT be HWND_MESSAGE to receive WM_POWERBROADCAST & TaskbarCreated).
        // SAFETY: All pointers are valid for the duration of `CreateWindowExW`;
        // `self_ptr` remains valid until `shutdown()` destroys the window.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class_name_w.as_ptr()),
                PCWSTR(window_title_w.as_ptr()),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(h_inst),
                Some(self_ptr.cast()),
            )
        };
        let Ok(hwnd) = hwnd else {
            return false;
        };
        if hwnd.is_invalid() {
            return false;
        }
        self.host_hwnd = hwnd;

        let (tx, rx) = event_channel(self.host_hwnd);
        self.event_tx = Some(tx.clone());
        self.event_rx = Some(rx);

        let tx_set_bright = tx.clone();
        let tx_sync_all = tx.clone();
        let tx_toggle_sync = tx.clone();
        let tx_refresh = tx.clone();
        let flyout_cb = FlyoutCallbacks {
            on_set_monitor_brightness: Some(Box::new(move |id: &str, val: i32| {
                tx_set_bright.send(AppEvent::SetMonitorBrightness {
                    monitor_id: id.to_string(),
                    value: val,
                });
            })),
            on_sync_all: Some(Box::new(move || {
                tx_sync_all.send(AppEvent::SyncAllMonitors);
            })),
            on_toggle_sync_mode: Some(Box::new(move || {
                tx_toggle_sync.send(AppEvent::ToggleSyncMode);
            })),
            on_refresh_monitors: Some(Box::new(move || {
                tx_refresh.send(AppEvent::ReloadConfig);
            })),
        };

        // SAFETY: Creating single-threaded D2D1 and shared DirectWrite factories
        // on the UI thread after COM initialization.
        let d2d_factory: ID2D1Factory =
            match unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) } {
                Ok(f) => f,
                Err(_) => {
                    self.shutdown();
                    return false;
                }
            };
        // SAFETY: Shared DirectWrite factory creation has no pointer preconditions.
        let dwrite_factory: IDWriteFactory =
            match unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) } {
                Ok(f) => f,
                Err(_) => {
                    self.shutdown();
                    return false;
                }
            };

        if !self
            .flyout
            .initialize(h_inst, flyout_cb, Some(&d2d_factory), Some(&dwrite_factory))
            || !self
                .osd
                .initialize(h_inst, Some(&d2d_factory), Some(&dwrite_factory))
        {
            self.shutdown();
            return false;
        }
        self.d2d_factory = Some(d2d_factory);
        self.dwrite_factory = Some(dwrite_factory);

        if !self.audio.initialize(self.host_hwnd) {
            debug_log(
                "LumaTray: AudioController initialization failed; volume shortcuts unavailable.\n",
            );
        }

        let tx_click = tx.clone();
        let tx_menu = tx.clone();
        let tx_wheel = tx.clone();
        let tray_cb = TrayCallbacks {
            on_left_click: Some(Box::new(move || {
                tx_click.send(AppEvent::TrayLeftClick);
            })),
            on_menu_command: Some(Box::new(move |id: u32| {
                tx_menu.send(AppEvent::MenuCommand { id });
            })),
            on_mouse_wheel: Some(Box::new(move |brightness_delta: i32| {
                tx_wheel.send(AppEvent::TrayWheel {
                    delta: brightness_delta,
                });
            })),
            can_intercept_wheel_at: Some(Box::new(move |pt: POINT| {
                // SAFETY: Runs synchronously on the UI thread while `self_ptr` is alive.
                let app = unsafe { &*self_ptr };
                if app.flyout.is_visible() && !app.flyout.hwnd().is_invalid() {
                    let mut flyout_rect = RECT::default();
                    // SAFETY: `flyout_rect` is valid writable memory; HWND checked non-invalid.
                    let got_rect =
                        unsafe { GetWindowRect(app.flyout.hwnd(), &mut flyout_rect) }.is_ok();
                    // SAFETY: `flyout_rect` is a valid local `RECT`.
                    if got_rect && unsafe { PtInRect(&flyout_rect, pt) }.as_bool() {
                        return false;
                    }
                }
                true
            })),
            is_startup_enabled: Some(Box::new(StartupManager::is_enabled)),
            acquire_external_hover_hook: Some(Box::new(move || {
                // SAFETY: Runs synchronously on the UI thread while `self_ptr` is alive.
                unsafe { (&mut *self_ptr).mouse_hook.set_tray_hover_hook_needed(true) }
            })),
            release_external_hover_hook: Some(Box::new(move || {
                // SAFETY: Runs synchronously on the UI thread while `self_ptr` is alive.
                unsafe {
                    (&mut *self_ptr)
                        .mouse_hook
                        .set_tray_hover_hook_needed(false)
                };
            })),
            is_external_hover_hook_active: Some(Box::new(move || {
                // SAFETY: Runs synchronously on the UI thread while `self_ptr` is alive.
                unsafe { (&*self_ptr).mouse_hook.is_hook_active() }
            })),
        };

        StartupManager::migrate_legacy_startup_if_needed();
        if !self.tray.initialize(h_inst, self.host_hwnd, tray_cb) {
            debug_log(
                "LumaTray: TrayIcon::initialize did not add icon immediately; waiting for TaskbarCreated.\n",
            );
        }
        self.tray.set_wheel_step(self.config.mouse_brightness_step);

        if !self.mouse_hook.initialize(
            self.host_hwnd,
            &self.config,
            Box::new(move |n_code, wparam, ms| {
                // SAFETY: Runs synchronously on the UI thread while `self_ptr` is alive.
                unsafe {
                    (&mut *self_ptr)
                        .tray
                        .handle_low_level_mouse_event(n_code, wparam, ms)
                }
            }),
        ) {
            self.shutdown();
            return false;
        }

        let tx_hid = tx.clone();
        if !self.hid.initialize(
            self.host_hwnd,
            &self.config,
            Box::new(move |act: &HidTriggeredAction| {
                // Compute signed delta here so `AppEvent::HidAction` remains `luma_core`-typed.
                let delta = if act.step_override > 0 {
                    match act.action {
                        luma_platform::types::HidAction::BrightnessUp => act.step_override,
                        luma_platform::types::HidAction::BrightnessDown => -act.step_override,
                        _ => 0,
                    }
                } else {
                    match act.action {
                        luma_platform::types::HidAction::BrightnessUp => 1,
                        luma_platform::types::HidAction::BrightnessDown => -1,
                        _ => 0,
                    }
                };
                if act.is_absolute || delta != 0 {
                    tx_hid.send(AppEvent::HidAction {
                        delta,
                        is_absolute: act.is_absolute,
                        value: act.absolute_value,
                    });
                }
            }),
            None,
        ) {
            debug_log("LumaTray: HidListener initialization failed; HID shortcuts unavailable.\n");
        }

        let tx_power_bright = tx.clone();
        let tx_power_wake = tx;
        if !self.power.initialize(
            self.host_hwnd,
            Box::new(move |internal_pct: i32| {
                tx_power_bright.send(AppEvent::InternalPowerBrightness {
                    percent: internal_pct,
                });
            }),
            Box::new(move || {
                tx_power_wake.send(AppEvent::PowerStateChanged);
            }),
        ) {
            debug_log("LumaTray: PowerListener initialization failed.\n");
        }

        self.monitor_manager.start(self.host_hwnd);
        true
    }

    /// Tear down hooks, services, UI windows, and the host window.
    pub fn shutdown(&mut self) {
        kill_timer(self.host_hwnd, REFRESH_DEBOUNCE_TIMER_ID);
        self.event_tx = None;
        self.event_rx = None;
        self.mouse_hook.shutdown();
        self.audio.shutdown();
        self.hid.shutdown();
        self.power.shutdown();
        self.tray.shutdown();
        self.flyout.shutdown();
        self.osd.shutdown();
        self.dwrite_factory = None;
        self.d2d_factory = None;
        self.monitor_manager.stop();
        if !self.host_hwnd.is_invalid() {
            let hwnd = self.host_hwnd;
            self.host_hwnd = HWND::default();
            // SAFETY: Destroys the host window owned by this controller on the UI thread.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    /// Run the standard Win32 message loop until `WM_QUIT` is received.
    pub fn run_message_loop(&self) -> i32 {
        let mut msg = MSG::default();
        // SAFETY: Runs on the UI thread that created the host window; `msg` is valid memory.
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        msg.wParam.0 as i32
    }

    /// Drain all queued [`AppEvent`]s and dispatch them sequentially on the UI thread.
    pub(crate) fn drain_events(&mut self) {
        let mut pending = Vec::new();
        if let Some(rx) = self.event_rx.as_ref() {
            rx.drain(|ev| pending.push(ev));
        }
        for ev in pending {
            self.dispatch_event(ev);
        }
    }

    pub(crate) fn dispatch_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::TrayLeftClick | AppEvent::ShowFlyout => self.toggle_flyout(),
            AppEvent::TrayWheel { delta } => self.adjust_brightness_by_delta(delta),
            AppEvent::TrayHoverCheck => self.tray.handle_hover_check_message(),
            AppEvent::MenuCommand { id } => self.handle_menu_command(id),
            AppEvent::SetMonitorBrightness { monitor_id, value } => {
                self.set_monitor_brightness(&monitor_id, value);
            }
            AppEvent::SyncAllMonitors => self.sync_all_monitors(),
            AppEvent::SetSyncMode { mode } => self.set_sync_mode(mode),
            AppEvent::ToggleSyncMode => self.toggle_sync_mode(),
            AppEvent::RefreshMonitors | AppEvent::ReloadConfig => self.reload_config_and_refresh(),
            AppEvent::MonitorsUpdated => self.handle_monitors_updated(),
            AppEvent::MouseChordWheel {
                target,
                step_override,
                raw_wheel_delta,
                generation,
            } => self.handle_mouse_chord_wheel(target, step_override, raw_wheel_delta, generation),
            AppEvent::MouseChordReplay { code } => {
                self.mouse_hook.handle_replay_message(WPARAM(code));
            }
            AppEvent::MouseLatencyFlush => self.mouse_hook.flush_latency_logs(),
            AppEvent::AudioEndpointChanged => self.audio.handle_endpoint_changed_message(),
            AppEvent::HidAction {
                delta,
                is_absolute,
                value,
            } => self.handle_hid_action(delta, is_absolute, value),
            AppEvent::InternalPowerBrightness { percent } => {
                self.handle_internal_power_brightness(percent);
            }
            AppEvent::PowerStateChanged => self.schedule_refresh_debounce(1200),
            AppEvent::DisplayChanged => self.schedule_refresh_debounce(800),
            AppEvent::ThemeChanged => {
                self.tray.update_theme_icon();
                self.flyout.on_theme_changed();
                self.osd.on_theme_changed();
            }
            AppEvent::RequestElevate => self.handle_request_elevate(),
            // SAFETY: Posts WM_QUIT on the UI thread to exit the message loop cleanly.
            AppEvent::Exit => unsafe { PostQuitMessage(0) },
        }
    }

    unsafe extern "system" fn host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let self_ptr: *mut AppController = if msg == WM_NCCREATE {
            // SAFETY: During `WM_NCCREATE`, Win32 passes a valid `*const CREATESTRUCTW` in `lparam`.
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let ptr = cs.lpCreateParams as *mut AppController;
            // SAFETY: Storing controller pointer in this window's user data slot.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize) };
            if !ptr.is_null() {
                // SAFETY: `ptr` was passed by `initialize` and is valid for the window's lifetime.
                unsafe { (*ptr).host_hwnd = hwnd };
            }
            ptr
        } else {
            // SAFETY: Reading the pointer previously stored during `WM_NCCREATE`.
            unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppController }
        };

        if !self_ptr.is_null() {
            // SAFETY: `self_ptr` points to the live pinned `AppController` until `WM_NCDESTROY`.
            return unsafe { (*self_ptr).handle_message(hwnd, msg, wparam, lparam) };
        }
        // SAFETY: Forwarding unhandled messages to `DefWindowProcW`.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    unsafe fn handle_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if self.tray.handle_taskbar_created(msg) {
            return LRESULT(0);
        }

        match msg {
            WM_APP_EVENT_WAKE => {
                self.drain_events();
                LRESULT(0)
            }
            WM_APP_TRAY => {
                self.tray
                    .handle_tray_message(wparam, lparam, &self.config, false);
                LRESULT(0)
            }
            WM_APP_TRAY_WHEEL => {
                self.tray.handle_wheel_message(wparam, 0);
                LRESULT(0)
            }
            WM_APP_TRAY_HOVER_CHECK => {
                self.dispatch_event(AppEvent::TrayHoverCheck);
                LRESULT(0)
            }
            WM_APP_MOUSE_CHORD_WHEEL => {
                let target_and_step = loword(wparam.0);
                let target_raw = lobyte(target_and_step);
                let step_override = hibyte(target_and_step) as i32;
                let raw_wheel_delta = hiword(wparam.0) as i16 as i32;
                let generation = lparam.0 as u32;

                let target = if target_raw == MouseChordTarget::Brightness as u8 {
                    Some(MouseChordTarget::Brightness)
                } else if target_raw == MouseChordTarget::Volume as u8 {
                    Some(MouseChordTarget::Volume)
                } else {
                    None
                };
                if let Some(target) = target {
                    self.dispatch_event(AppEvent::MouseChordWheel {
                        target,
                        step_override,
                        raw_wheel_delta,
                        generation,
                    });
                }
                LRESULT(0)
            }
            WM_APP_MOUSE_CHORD_REPLAY => {
                self.dispatch_event(AppEvent::MouseChordReplay { code: wparam.0 });
                LRESULT(0)
            }
            WM_APP_MOUSE_LATENCY_FLUSH => {
                self.dispatch_event(AppEvent::MouseLatencyFlush);
                LRESULT(0)
            }
            WM_APP_AUDIO_ENDPOINT_CHANGED => {
                self.dispatch_event(AppEvent::AudioEndpointChanged);
                LRESULT(0)
            }
            WM_APP_SHOW_FLYOUT => {
                self.dispatch_event(AppEvent::ShowFlyout);
                LRESULT(0)
            }
            WM_APP_MONITORS_UPDATED => {
                self.dispatch_event(AppEvent::MonitorsUpdated);
                LRESULT(0)
            }
            WM_INPUT => {
                // SAFETY: `GetTickCount64` has no preconditions.
                let now = unsafe { GetTickCount64() };
                if !self.hid.handle_raw_input(lparam, now) && !self.mouse_hook.has_active_hold() {
                    self.tray.handle_raw_input(lparam);
                }
                // SAFETY: Forwarding `WM_INPUT` to `DefWindowProcW` for cleanup per Win32 docs.
                unsafe { DefWindowProcW(self.host_hwnd, msg, wparam, lparam) }
            }
            WM_INPUT_DEVICE_CHANGE => {
                self.hid.handle_device_change(wparam, lparam);
                LRESULT(0)
            }
            WM_TIMER => {
                // SAFETY: `GetTickCount64` has no preconditions.
                let now = unsafe { GetTickCount64() };
                if wparam.0 == REFRESH_DEBOUNCE_TIMER_ID {
                    kill_timer(self.host_hwnd, REFRESH_DEBOUNCE_TIMER_ID);
                    self.monitor_manager.request_refresh();
                    return LRESULT(0);
                }
                if self.mouse_hook.handle_timer(wparam, now) {
                    return LRESULT(0);
                }
                if self.tray.handle_timer(wparam) {
                    return LRESULT(0);
                }
                self.hid.handle_timer(wparam, now);
                LRESULT(0)
            }
            WM_POWERBROADCAST => {
                let ev = wparam.0 as u32;
                if ev == PBT_APMSUSPEND
                    || ev == PBT_APMRESUMEAUTOMATIC
                    || ev == PBT_APMRESUMESUSPEND
                {
                    self.mouse_hook.reset_holds();
                }
                if self.power.handle_power_broadcast(wparam, lparam) {
                    return LRESULT(1);
                }
                // SAFETY: Forwarding unhandled `WM_POWERBROADCAST` to `DefWindowProcW`.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_DISPLAYCHANGE => {
                self.dispatch_event(AppEvent::DisplayChanged);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                // SAFETY: Win32 passes a null-terminated UTF-16 string pointer (or 0) in `lparam`.
                if unsafe { equals_wide_ignore_case(lparam, "ImmersiveColorSet") } {
                    self.dispatch_event(AppEvent::ThemeChanged);
                }
                LRESULT(0)
            }
            WM_DWMCOLORIZATIONCOLORCHANGED => {
                self.flyout.on_theme_changed();
                self.osd.on_theme_changed();
                LRESULT(0)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    self.shutdown();
                }
                LRESULT(1)
            }
            WM_DESTROY => {
                // SAFETY: Posts WM_QUIT when the host window is destroyed.
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            WM_NCDESTROY => {
                // SAFETY: Clearing controller pointer before the window finishes tearing down.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                if self.host_hwnd == hwnd {
                    self.host_hwnd = HWND::default();
                }
                LRESULT(0)
            }
            // SAFETY: Forwarding unhandled messages to `DefWindowProcW`.
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }
}
