#![windows_subsystem = "windows"]

use std::fs;
use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::Graphics::Gdi::PtInRect;
use windows::Win32::System::Diagnostics::Debug::OutputDebugStringW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{ReleaseMutex, Sleep};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, FindWindowW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, KillTimer, LoadIconW, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_YESNO, MSG, MessageBoxW, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PostMessageW, PostQuitMessage, RegisterClassExW, SW_SHOWNORMAL, SetTimer, SetWindowLongPtrW,
    TranslateMessage, WM_DISPLAYCHANGE, WM_DWMCOLORIZATIONCOLORCHANGED, WM_ENDSESSION,
    WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_NCCREATE, WM_NCDESTROY, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP,
    WM_DESTROY, IDYES,
};

use luma_tray::audio::audio_controller::AudioController;
use luma_tray::core::com_utils::ComInitGuard;
use luma_tray::core::config::ConfigManager;
use luma_tray::core::elevation::{
    create_single_instance_mutex, is_process_elevated, relaunch_elevated,
};
use luma_tray::core::sync_engine::SyncEngine;
use luma_tray::core::types::{
    AppConfig, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN, MouseButtonMode,
    MouseButtonTrigger, MouseChordTarget, SyncMode, WM_APP_AUDIO_ENDPOINT_CHANGED,
    WM_APP_MONITORS_UPDATED, WM_APP_MOUSE_CHORD_REPLAY, WM_APP_MOUSE_CHORD_WHEEL,
    WM_APP_MOUSE_LATENCY_FLUSH, WM_APP_SHOW_FLYOUT, WM_APP_TRAY, WM_APP_TRAY_HOVER_CHECK,
    WM_APP_TRAY_WHEEL,
};
use luma_tray::display::monitor_manager::MonitorManager;
use luma_tray::input::hid_listener::{HidListener, HidTriggeredAction};
use luma_tray::input::mouse_chord::{
    GlobalMouseHook, assign_target_button, get_effective_target_step,
    set_target_button_keep_modifiers, set_target_step, swap_target_bindings,
    toggle_target_invert, toggle_target_modifier,
};
use luma_tray::input::power_listener::PowerListener;
use luma_tray::ui::flyout_window::{FlyoutCallbacks, FlyoutWindow};
use luma_tray::ui::osd_window::OsdWindow;
use luma_tray::ui::startup::StartupManager;
use luma_tray::ui::tray_icon::{TrayCallbacks, TrayIcon, WheelDeltaAccumulator, menu_id};

const MUTEX_NAME: &str = r"Local\LumaTray_SingleInstance_Mutex";
const HOST_CLASS_NAME: &str = "LumaTray_HostWindow";
const HOST_WINDOW_TITLE: &str = "LumaTrayHost";
const REFRESH_DEBOUNCE_TIMER_ID: usize = 4001;
const IDI_APP_ICON: u16 = 101;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn debug_log(msg: &str) {
    let w = to_wide_null(msg);
    unsafe { OutputDebugStringW(PCWSTR(w.as_ptr())) };
}

fn open_path_with_shell(path: &Path) {
    let path_str = path.to_string_lossy();
    let op = to_wide_null("open");
    let target = to_wide_null(&path_str);
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn equals_wide_ignore_case(lparam: LPARAM, expected: &str) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    unsafe {
        let mut p = lparam.0 as *const u16;
        let mut units = Vec::new();
        while *p != 0 && units.len() < 128 {
            units.push(*p);
            p = p.add(1);
        }
        String::from_utf16_lossy(&units).eq_ignore_ascii_case(expected)
    }
}

#[inline]
fn loword(val: usize) -> u16 {
    (val & 0xFFFF) as u16
}

#[inline]
fn hiword(val: usize) -> u16 {
    ((val >> 16) & 0xFFFF) as u16
}

#[inline]
fn lobyte(val: u16) -> u8 {
    (val & 0xFF) as u8
}

#[inline]
fn hibyte(val: u16) -> u8 {
    ((val >> 8) & 0xFF) as u8
}

struct AppController {
    h_inst: HINSTANCE,
    host_hwnd: HWND,
    config: AppConfig,
    sync_engine: Option<SyncEngine>,
    monitor_manager: MonitorManager,
    d2d_factory: Option<ID2D1Factory>,
    dwrite_factory: Option<IDWriteFactory>,
    flyout: FlyoutWindow,
    osd: OsdWindow,
    audio: AudioController,
    hid: HidListener,
    mouse_hook: GlobalMouseHook,
    power: PowerListener,
    tray: TrayIcon,
    brightness_chord_accum: WheelDeltaAccumulator,
    volume_chord_accum: WheelDeltaAccumulator,
    last_brightness_chord_gen: u32,
    last_volume_chord_gen: u32,
    on_request_elevate: Option<Box<dyn FnMut() -> bool>>,
}

impl Drop for AppController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl AppController {
    fn new() -> Self {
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
        }
    }

    fn set_elevate_callback(&mut self, cb: Box<dyn FnMut() -> bool>) {
        self.on_request_elevate = Some(cb);
    }

    unsafe fn initialize(&mut self, h_inst: HINSTANCE) -> bool {
        let self_ptr: *mut AppController = self;
        self.h_inst = h_inst;
        self.config = ConfigManager::load_or_create_default(None);
        self.sync_engine = Some(SyncEngine::new(self.config.clone()));

        let class_name_w = to_wide_null(HOST_CLASS_NAME);
        let window_title_w = to_wide_null(HOST_WINDOW_TITLE);

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(Self::host_wnd_proc),
            hInstance: h_inst,
            hIcon: LoadIconW(Some(h_inst), PCWSTR(IDI_APP_ICON as usize as *const u16))
                .unwrap_or_default(),
            lpszClassName: PCWSTR(class_name_w.as_ptr()),
            ..Default::default()
        };

        if RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return false;
        }

        // Top-level invisible window (must NOT be HWND_MESSAGE to receive WM_POWERBROADCAST & TaskbarCreated)
        let hwnd = CreateWindowExW(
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
        );
        let Ok(hwnd) = hwnd else {
            return false;
        };
        if hwnd.is_invalid() {
            return false;
        }
        self.host_hwnd = hwnd;

        let flyout_cb = FlyoutCallbacks {
            on_set_monitor_brightness: Some(Box::new(move |id: &str, val: i32| {
                let app = &mut *self_ptr;
                if let Some(engine) = app.sync_engine.as_mut() {
                    let res = engine.set_monitor_brightness(id, val, GetTickCount64());
                    app.monitor_manager.enqueue_writes(&res.writes);
                    app.flyout.update_data(engine.monitors(), &app.config);
                }
            })),
            on_sync_all: Some(Box::new(move || {
                let app = &mut *self_ptr;
                if let Some(engine) = app.sync_engine.as_mut() {
                    let mut target = 50;
                    let mut found_internal = false;
                    let mut sum = 0;
                    let mut cnt = 0;
                    for m in engine.monitors() {
                        if !m.supports_brightness {
                            continue;
                        }
                        if m.is_internal {
                            target = m.brightness;
                            found_internal = true;
                            break;
                        }
                        sum += m.brightness;
                        cnt += 1;
                    }
                    if !found_internal && cnt > 0 {
                        target = sum / cnt;
                    }
                    let res = engine.set_all_brightness(target, GetTickCount64());
                    app.monitor_manager.enqueue_writes(&res.writes);
                    app.flyout.update_data(engine.monitors(), &app.config);
                }
            })),
            on_toggle_sync_mode: Some(Box::new(move || {
                let app = &mut *self_ptr;
                let next = if app.config.sync_mode == SyncMode::Absolute {
                    SyncMode::Relative
                } else {
                    SyncMode::Absolute
                };
                app.set_sync_mode(next);
            })),
            on_refresh_monitors: Some(Box::new(move || {
                (&mut *self_ptr).reload_config_and_refresh();
            })),
        };

        let d2d_factory: ID2D1Factory = match D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
            Ok(f) => f,
            Err(_) => {
                self.shutdown();
                return false;
            }
        };
        let dwrite_factory: IDWriteFactory = match DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) {
            Ok(f) => f,
            Err(_) => {
                self.shutdown();
                return false;
            }
        };

        if !self.flyout.initialize(h_inst, flyout_cb, Some(&d2d_factory), Some(&dwrite_factory))
            || !self.osd.initialize(h_inst, Some(&d2d_factory), Some(&dwrite_factory))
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

        let tray_cb = TrayCallbacks {
            on_left_click: Some(Box::new(move || {
                (&mut *self_ptr).toggle_flyout();
            })),
            on_menu_command: Some(Box::new(move |id: u32| {
                (&mut *self_ptr).handle_menu_command(id);
            })),
            on_mouse_wheel: Some(Box::new(move |brightness_delta: i32| {
                let app = &mut *self_ptr;
                if let Some(engine) = app.sync_engine.as_mut() {
                    let res = engine.adjust_brightness_by_delta(brightness_delta, GetTickCount64());
                    if !res.writes.is_empty() {
                        app.monitor_manager.enqueue_writes(&res.writes);
                        app.flyout.update_data(engine.monitors(), &app.config);
                    }
                    if res.should_show_osd && !app.flyout.is_visible() && res.osd_brightness >= 0 {
                        app.osd.show_brightness(res.osd_brightness);
                    }
                }
            })),
            can_intercept_wheel_at: Some(Box::new(move |pt: POINT| {
                let app = &*self_ptr;
                if app.flyout.is_visible() && !app.flyout.hwnd().is_invalid() {
                    let mut flyout_rect = RECT::default();
                    if GetWindowRect(app.flyout.hwnd(), &mut flyout_rect).is_ok()
                        && PtInRect(&flyout_rect, pt).as_bool()
                    {
                        return false;
                    }
                }
                true
            })),
            is_startup_enabled: Some(Box::new(|| StartupManager::is_enabled())),
            acquire_external_hover_hook: Some(Box::new(move || {
                (&mut *self_ptr).mouse_hook.set_tray_hover_hook_needed(true)
            })),
            release_external_hover_hook: Some(Box::new(move || {
                (&mut *self_ptr).mouse_hook.set_tray_hover_hook_needed(false);
            })),
            is_external_hover_hook_active: Some(Box::new(move || {
                (&*self_ptr).mouse_hook.is_hook_active()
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
                (&mut *self_ptr)
                    .tray
                    .handle_low_level_mouse_event(n_code, wparam, ms)
            }),
        ) {
            self.shutdown();
            return false;
        }

        if !self.hid.initialize(
            self.host_hwnd,
            &self.config,
            Box::new(move |act: &HidTriggeredAction| {
                let app = &mut *self_ptr;
                if let Some(engine) = app.sync_engine.as_mut() {
                    let now = GetTickCount64();
                    let res = if act.is_absolute {
                        engine.handle_hid_absolute(act.absolute_value, now)
                    } else {
                        engine.handle_hid_action(act.action, act.step_override, now)
                    };
                    if !res.writes.is_empty() {
                        app.monitor_manager.enqueue_writes(&res.writes);
                        app.flyout.update_data(engine.monitors(), &app.config);
                    }
                    if res.should_show_osd && !app.flyout.is_visible() && res.osd_brightness >= 0 {
                        app.osd.show_brightness(res.osd_brightness);
                    }
                }
            }),
            None,
        ) {
            debug_log(
                "LumaTray: HidListener initialization failed; HID shortcuts unavailable.\n",
            );
        }

        if !self.power.initialize(
            self.host_hwnd,
            Box::new(move |internal_pct: i32| {
                let app = &mut *self_ptr;
                if let Some(engine) = app.sync_engine.as_mut() {
                    let res =
                        engine.handle_internal_power_brightness(internal_pct, GetTickCount64());
                    if !res.writes.is_empty() {
                        app.monitor_manager.enqueue_writes(&res.writes);
                    }
                    app.flyout.update_data(engine.monitors(), &app.config);
                }
            }),
            Box::new(move || {
                (&mut *self_ptr).schedule_refresh_debounce(1200);
            }),
        ) {
            debug_log("LumaTray: PowerListener initialization failed.\n");
        }

        self.monitor_manager.start(self.host_hwnd);
        true
    }

    fn shutdown(&mut self) {
        if !self.host_hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(self.host_hwnd), REFRESH_DEBOUNCE_TIMER_ID);
            }
        }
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
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }

    fn run_message_loop(&self) -> i32 {
        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        msg.wParam.0 as i32
    }

    unsafe extern "system" fn host_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let self_ptr: *mut AppController = if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let ptr = cs.lpCreateParams as *mut AppController;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            if !ptr.is_null() {
                (*ptr).host_hwnd = hwnd;
            }
            ptr
        } else {
            GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppController
        };

        if !self_ptr.is_null() {
            return (*self_ptr).handle_message(hwnd, msg, wparam, lparam);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn toggle_flyout(&mut self) {
        if self.flyout.is_visible() {
            self.flyout.hide();
            return;
        }
        if self
            .flyout
            .was_recently_dismissed(unsafe { GetTickCount64() }, 250)
        {
            return;
        }
        self.osd.hide();
        if let Some(engine) = self.sync_engine.as_ref() {
            self.flyout.update_data(engine.monitors(), &self.config);
        }
        let anchor = self.tray.get_icon_rect();
        self.flyout.show_near_anchor(anchor.as_ref());
    }

    fn set_sync_mode(&mut self, mode: SyncMode) {
        self.config.sync_mode = mode;
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.update_config(self.config.clone());
        }
        ConfigManager::save_to_file(&ConfigManager::get_default_config_path(), &self.config);
        if mode == SyncMode::Absolute {
            if let Some(engine) = self.sync_engine.as_mut() {
                let res = engine.sync_externals_to_internal(unsafe { GetTickCount64() });
                self.monitor_manager.enqueue_writes(&res.writes);
            }
        }
        if let Some(engine) = self.sync_engine.as_ref() {
            self.flyout.update_data(engine.monitors(), &self.config);
        }
    }

    fn reload_config_and_refresh(&mut self) {
        if let Some(loaded) = ConfigManager::load_from_file(&ConfigManager::get_default_config_path())
        {
            self.config = loaded;
            if let Some(engine) = self.sync_engine.as_mut() {
                engine.update_config(self.config.clone());
            }
            self.hid.update_config(&self.config);
            self.mouse_hook.update_config(&self.config);
            self.tray.set_wheel_step(self.config.mouse_brightness_step);
            if let Some(engine) = self.sync_engine.as_ref() {
                self.flyout.update_data(engine.monitors(), &self.config);
            }
        }
        self.monitor_manager.request_refresh();
    }

    fn apply_mouse_shortcut_change(&mut self) {
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.update_config(self.config.clone());
            self.flyout.update_data(engine.monitors(), &self.config);
        }
        self.mouse_hook.update_config(&self.config);
        self.tray.set_wheel_step(self.config.mouse_brightness_step);
        ConfigManager::save_to_file(&ConfigManager::get_default_config_path(), &self.config);
    }

    fn schedule_refresh_debounce(&self, delay_ms: u32) {
        if !self.host_hwnd.is_invalid() {
            unsafe {
                let _ = SetTimer(Some(self.host_hwnd), REFRESH_DEBOUNCE_TIMER_ID, delay_ms, None);
            }
        }
    }

    fn handle_menu_command(&mut self, id: u32) {
        match id {
            menu_id::IDM_MODE_ABSOLUTE => self.set_sync_mode(SyncMode::Absolute),
            menu_id::IDM_MODE_RELATIVE => self.set_sync_mode(SyncMode::Relative),

            menu_id::IDM_MOUSE_BRIGHTNESS_NONE => {
                assign_target_button(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::None,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_X1 => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::XButton1,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_X2 => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::XButton2,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_MIDDLE => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::Middle,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_RIGHT => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::Right,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_WHEEL => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MouseButtonTrigger::None,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_MOD_CTRL => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MOUSE_MOD_CTRL,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_MOD_ALT => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MOUSE_MOD_ALT,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_MOD_SHIFT => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MOUSE_MOD_SHIFT,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_MOD_WIN => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                    MOUSE_MOD_WIN,
                );
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_VOLUME_NONE => {
                assign_target_button(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::None,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_X1 => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::XButton1,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_X2 => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::XButton2,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_MIDDLE => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::Middle,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_RIGHT => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::Right,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_WHEEL => {
                set_target_button_keep_modifiers(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MouseButtonTrigger::None,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_MOD_CTRL => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MOUSE_MOD_CTRL,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_MOD_ALT => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MOUSE_MOD_ALT,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_MOD_SHIFT => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MOUSE_MOD_SHIFT,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_MOD_WIN => {
                toggle_target_modifier(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Volume,
                    MOUSE_MOD_WIN,
                );
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_1 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 1);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_2 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 2);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_3 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 3);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_5 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 5);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_10 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 10);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_15 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 15);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_20 => {
                set_target_step(&mut self.config, MouseChordTarget::Brightness, 20);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Brightness) + 1;
                set_target_step(&mut self.config, MouseChordTarget::Brightness, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Brightness) - 1;
                set_target_step(&mut self.config, MouseChordTarget::Brightness, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC5 => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Brightness) + 5;
                set_target_step(&mut self.config, MouseChordTarget::Brightness, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC5 => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Brightness) - 5;
                set_target_step(&mut self.config, MouseChordTarget::Brightness, s);
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_VOLUME_STEP_1 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 1);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_2 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 2);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_3 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 3);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_5 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 5);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_10 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 10);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_15 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 15);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_20 => {
                set_target_step(&mut self.config, MouseChordTarget::Volume, 20);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_INC => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Volume) + 1;
                set_target_step(&mut self.config, MouseChordTarget::Volume, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_DEC => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Volume) - 1;
                set_target_step(&mut self.config, MouseChordTarget::Volume, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_INC5 => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Volume) + 5;
                set_target_step(&mut self.config, MouseChordTarget::Volume, s);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_VOLUME_STEP_DEC5 => {
                let s = get_effective_target_step(&self.config, MouseChordTarget::Volume) - 5;
                set_target_step(&mut self.config, MouseChordTarget::Volume, s);
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_SWAP_TARGETS => {
                swap_target_bindings(&mut self.config.mouse_shortcuts);
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_INVERT_BRIGHTNESS => {
                toggle_target_invert(
                    &mut self.config.mouse_shortcuts,
                    MouseChordTarget::Brightness,
                );
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_INVERT_VOLUME => {
                toggle_target_invert(&mut self.config.mouse_shortcuts, MouseChordTarget::Volume);
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_BTN_MODE_AUTO => {
                self.config.mouse_button_mode = MouseButtonMode::Auto;
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BTN_MODE_DEFER => {
                self.config.mouse_button_mode = MouseButtonMode::AlwaysDefer;
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_BTN_MODE_PASSTHROUGH => {
                self.config.mouse_button_mode = MouseButtonMode::AlwaysPassThrough;
                self.apply_mouse_shortcut_change();
            }

            menu_id::IDM_MOUSE_TOGGLE_LATENCY_LOG => {
                self.config.mouse_latency_log = !self.config.mouse_latency_log;
                self.apply_mouse_shortcut_change();
            }
            menu_id::IDM_MOUSE_OPEN_LATENCY_LOG => {
                self.mouse_hook.flush_latency_logs();
                let log_path = ConfigManager::get_mouse_latency_log_path();
                if let Some(parent) = log_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !log_path.exists() {
                    let _ = fs::write(
                        &log_path,
                        "# LumaTray Mouse Chord QPC Latency Log (us = microseconds, ms = milliseconds)\n",
                    );
                }
                open_path_with_shell(&log_path);
            }

            menu_id::IDM_TOGGLE_OSD => {
                self.config.show_osd = !self.config.show_osd;
                if let Some(engine) = self.sync_engine.as_mut() {
                    engine.update_config(self.config.clone());
                }
                ConfigManager::save_to_file(
                    &ConfigManager::get_default_config_path(),
                    &self.config,
                );
            }
            menu_id::IDM_TOGGLE_INSPECTOR => {
                self.config.hid_inspector = !self.config.hid_inspector;
                if let Some(engine) = self.sync_engine.as_mut() {
                    engine.update_config(self.config.clone());
                }
                ConfigManager::save_to_file(
                    &ConfigManager::get_default_config_path(),
                    &self.config,
                );
                self.hid.update_config(&self.config);
            }
            menu_id::IDM_OPEN_INSPECTOR_LOG => {
                let log_path = ConfigManager::get_inspector_log_path();
                if let Some(parent) = log_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !log_path.exists() {
                    let _ = fs::write(&log_path, "# LumaTray HID Inspector Log\n");
                }
                open_path_with_shell(&log_path);
            }
            menu_id::IDM_OPEN_CONFIG => {
                let cfg_path = ConfigManager::get_default_config_path();
                if !cfg_path.exists() {
                    ConfigManager::save_to_file(&cfg_path, &self.config);
                }
                open_path_with_shell(&cfg_path);
            }
            menu_id::IDM_RELOAD_CONFIG | menu_id::IDM_REFRESH_MONITORS => {
                self.reload_config_and_refresh();
            }
            menu_id::IDM_TOGGLE_STARTUP => {
                let want_enabled = !StartupManager::is_enabled();
                if !StartupManager::set_enabled(want_enabled) {
                    if !want_enabled
                        && !is_process_elevated()
                        && StartupManager::is_scheduled_task_enabled("LumaTray")
                    {
                        if let Some(cb) = self.on_request_elevate.as_mut() {
                            let text = to_wide_null(
                                "An elevated startup task already exists and cannot be modified without Administrator privileges.\n\nRelaunch LumaTray as Administrator?",
                            );
                            let title = to_wide_null("LumaTray");
                            let choice = unsafe {
                                MessageBoxW(
                                    Some(self.host_hwnd),
                                    PCWSTR(text.as_ptr()),
                                    PCWSTR(title.as_ptr()),
                                    MB_YESNO | MB_ICONINFORMATION,
                                )
                            };
                            if choice == IDYES && cb() {
                                unsafe { PostQuitMessage(0) };
                            }
                        }
                    } else {
                        let text =
                            to_wide_null("Failed to update Windows startup configuration.");
                        let title = to_wide_null("LumaTray");
                        unsafe {
                            let _ = MessageBoxW(
                                Some(self.host_hwnd),
                                PCWSTR(text.as_ptr()),
                                PCWSTR(title.as_ptr()),
                                MB_OK | MB_ICONWARNING,
                            );
                        }
                    }
                }
            }
            menu_id::IDM_RUN_AS_ADMIN => {
                if !is_process_elevated() {
                    if let Some(cb) = self.on_request_elevate.as_mut() {
                        if cb() {
                            unsafe { PostQuitMessage(0) };
                        }
                    }
                }
            }
            menu_id::IDM_EXIT => unsafe { PostQuitMessage(0) },
            _ => {}
        }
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
                self.tray.handle_hover_check_message();
                LRESULT(0)
            }
            WM_APP_MOUSE_CHORD_WHEEL => {
                let target_and_step = loword(wparam.0);
                let target = lobyte(target_and_step);
                let step_override = hibyte(target_and_step) as i32;
                let raw_wheel_delta = hiword(wparam.0) as i16 as i32;
                let gen = lparam.0 as u32;

                if target == MouseChordTarget::Brightness as u8 {
                    if gen != self.last_brightness_chord_gen {
                        self.brightness_chord_accum.reset();
                        self.last_brightness_chord_gen = gen;
                    }
                    let step = if step_override > 0 {
                        step_override
                    } else {
                        self.config.mouse_brightness_step
                    }
                    .clamp(1, 50);
                    let delta = self
                        .brightness_chord_accum
                        .accumulate(raw_wheel_delta, step);
                    if delta != 0 {
                        if let Some(engine) = self.sync_engine.as_mut() {
                            let res = engine.adjust_brightness_by_delta(delta, GetTickCount64());
                            if !res.writes.is_empty() {
                                self.monitor_manager.enqueue_writes(&res.writes);
                                self.flyout.update_data(engine.monitors(), &self.config);
                            }
                            if res.should_show_osd
                                && !self.flyout.is_visible()
                                && res.osd_brightness >= 0
                            {
                                self.osd.show_brightness(res.osd_brightness);
                            }
                        }
                    }
                } else if target == MouseChordTarget::Volume as u8 {
                    if gen != self.last_volume_chord_gen {
                        self.volume_chord_accum.reset();
                        self.last_volume_chord_gen = gen;
                    }
                    let step = if step_override > 0 {
                        step_override
                    } else {
                        self.config.mouse_volume_step
                    }
                    .clamp(1, 50);
                    let delta = self.volume_chord_accum.accumulate(raw_wheel_delta, step);
                    if delta != 0 {
                        let vol_res = self.audio.adjust_volume_by_delta(delta, true);
                        if vol_res.ok && self.config.show_osd {
                            self.osd
                                .show_volume(vol_res.volume_percent, vol_res.muted);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_APP_MOUSE_CHORD_REPLAY => {
                self.mouse_hook.handle_replay_message(wparam);
                LRESULT(0)
            }
            WM_APP_MOUSE_LATENCY_FLUSH => {
                self.mouse_hook.flush_latency_logs();
                LRESULT(0)
            }
            WM_APP_AUDIO_ENDPOINT_CHANGED => {
                self.audio.handle_endpoint_changed_message();
                LRESULT(0)
            }
            WM_APP_SHOW_FLYOUT => {
                self.toggle_flyout();
                LRESULT(0)
            }
            WM_APP_MONITORS_UPDATED => {
                let mons = self.monitor_manager.get_monitors_snapshot();
                if let Some(engine) = self.sync_engine.as_mut() {
                    engine.set_monitors(mons);
                    self.flyout.update_data(engine.monitors(), &self.config);
                    let active_count = engine
                        .monitors()
                        .iter()
                        .filter(|m| m.supports_brightness)
                        .count();
                    let tip = if active_count == 1 {
                        "LumaTray (1 display)".to_string()
                    } else {
                        format!("LumaTray ({active_count} displays)")
                    };
                    self.tray.update_tooltip(&tip);
                }
                LRESULT(0)
            }
            WM_INPUT => {
                if !self.hid.handle_raw_input(lparam, GetTickCount64())
                    && !self.mouse_hook.has_active_hold()
                {
                    self.tray.handle_raw_input(lparam);
                }
                DefWindowProcW(self.host_hwnd, msg, wparam, lparam)
            }
            WM_INPUT_DEVICE_CHANGE => {
                self.hid.handle_device_change(wparam, lparam);
                LRESULT(0)
            }
            WM_TIMER => {
                let now = GetTickCount64();
                if wparam.0 == REFRESH_DEBOUNCE_TIMER_ID {
                    let _ = KillTimer(Some(self.host_hwnd), REFRESH_DEBOUNCE_TIMER_ID);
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
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DISPLAYCHANGE => {
                self.schedule_refresh_debounce(800);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                if equals_wide_ignore_case(lparam, "ImmersiveColorSet") {
                    self.tray.update_theme_icon();
                    self.flyout.on_theme_changed();
                    self.osd.on_theme_changed();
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
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if self.host_hwnd == hwnd {
                    self.host_hwnd = HWND::default();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn main() {
    let is_elevated_relaunch = std::env::args().any(|a| a.contains("--elevated-relaunch"));

    let (mut h_mutex, mut already_exists, mut access_denied) =
        create_single_instance_mutex(MUTEX_NAME);
    if is_elevated_relaunch && (already_exists || access_denied) {
        for _ in 0..60 {
            if !(already_exists || access_denied) {
                break;
            }
            if !h_mutex.is_invalid() {
                unsafe {
                    let _ = CloseHandle(h_mutex);
                }
            }
            unsafe { Sleep(50) };
            let next = create_single_instance_mutex(MUTEX_NAME);
            h_mutex = next.0;
            already_exists = next.1;
            access_denied = next.2;
        }
    }

    if already_exists || (h_mutex.is_invalid() && access_denied) {
        let cls_w = to_wide_null(HOST_CLASS_NAME);
        let title_w = to_wide_null(HOST_WINDOW_TITLE);
        if let Ok(existing) = unsafe { FindWindowW(PCWSTR(cls_w.as_ptr()), PCWSTR(title_w.as_ptr())) }
        {
            if !existing.is_invalid() {
                let mut pid: u32 = 0;
                unsafe {
                    GetWindowThreadProcessId(existing, Some(&mut pid));
                    if pid != 0 {
                        let _ = AllowSetForegroundWindow(pid);
                    }
                    let _ = PostMessageW(Some(existing), WM_APP_SHOW_FLYOUT, WPARAM(0), LPARAM(0));
                }
            }
        }
        if !h_mutex.is_invalid() {
            unsafe {
                let _ = CloseHandle(h_mutex);
            }
        }
        return;
    }

    let _com_init = ComInitGuard::apartment_threaded();

    let h_inst = HINSTANCE(unsafe { GetModuleHandleW(None) }.unwrap_or_default().0);
    let mut mutex_holder = h_mutex;
    let mutex_ptr: *mut HANDLE = &mut mutex_holder;

    let mut app = Box::new(AppController::new());
    app.set_elevate_callback(Box::new(move || {
        if !relaunch_elevated("--elevated-relaunch") {
            return false;
        }
        unsafe {
            let h = *mutex_ptr;
            if !h.is_invalid() {
                let _ = ReleaseMutex(h);
                let _ = CloseHandle(h);
                *mutex_ptr = HANDLE::default();
            }
        }
        true
    }));

    let mut _exit_code = 0;
    if unsafe { app.initialize(h_inst) } {
        _exit_code = app.run_message_loop();
    }
    app.shutdown();
    drop(app);

    if !mutex_holder.is_invalid() {
        unsafe {
            let _ = ReleaseMutex(mutex_holder);
            let _ = CloseHandle(mutex_holder);
        }
    }
}
