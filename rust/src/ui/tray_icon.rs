//! System tray icon, context menu, and hover wheel accumulator.
//! Mirror of `src/ui/tray_icon.h`.

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::UI::Input::RAWMOUSE;
use windows::Win32::UI::WindowsAndMessaging::{MSLLHOOKSTRUCT, WHEEL_DELTA};

use crate::core::types::AppConfig;

#[allow(non_camel_case_types)]
pub mod menu_id {
    pub const IDM_MODE_ABSOLUTE: u32 = 2001;
    pub const IDM_MODE_RELATIVE: u32 = 2002;
    pub const IDM_TOGGLE_OSD: u32 = 2003;
    pub const IDM_TOGGLE_INSPECTOR: u32 = 2005;
    pub const IDM_OPEN_INSPECTOR_LOG: u32 = 2006;
    pub const IDM_OPEN_CONFIG: u32 = 2007;
    pub const IDM_REFRESH_MONITORS: u32 = 2008;
    pub const IDM_TOGGLE_STARTUP: u32 = 2009;
    pub const IDM_EXIT: u32 = 2010;
    pub const IDM_RUN_AS_ADMIN: u32 = 2011;
    pub const IDM_RELOAD_CONFIG: u32 = 2014;

    pub const IDM_MOUSE_BRIGHTNESS_NONE: u32 = 2100;
    pub const IDM_MOUSE_BRIGHTNESS_X1: u32 = 2101;
    pub const IDM_MOUSE_BRIGHTNESS_X2: u32 = 2102;
    pub const IDM_MOUSE_BRIGHTNESS_MIDDLE: u32 = 2103;
    pub const IDM_MOUSE_BRIGHTNESS_RIGHT: u32 = 2104;
    pub const IDM_MOUSE_BRIGHTNESS_WHEEL: u32 = 2105;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_CTRL: u32 = 2106;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_ALT: u32 = 2107;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_SHIFT: u32 = 2108;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_WIN: u32 = 2109;

    pub const IDM_MOUSE_VOLUME_NONE: u32 = 2110;
    pub const IDM_MOUSE_VOLUME_X1: u32 = 2111;
    pub const IDM_MOUSE_VOLUME_X2: u32 = 2112;
    pub const IDM_MOUSE_VOLUME_MIDDLE: u32 = 2113;
    pub const IDM_MOUSE_VOLUME_RIGHT: u32 = 2114;
    pub const IDM_MOUSE_VOLUME_WHEEL: u32 = 2115;
    pub const IDM_MOUSE_VOLUME_MOD_CTRL: u32 = 2116;
    pub const IDM_MOUSE_VOLUME_MOD_ALT: u32 = 2117;
    pub const IDM_MOUSE_VOLUME_MOD_SHIFT: u32 = 2118;
    pub const IDM_MOUSE_VOLUME_MOD_WIN: u32 = 2119;

    pub const IDM_MOUSE_BRIGHTNESS_STEP_1: u32 = 2120;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_2: u32 = 2121;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_3: u32 = 2122;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_5: u32 = 2123;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_10: u32 = 2124;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_15: u32 = 2125;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_20: u32 = 2126;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC: u32 = 2127;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC: u32 = 2128;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC5: u32 = 2129;

    pub const IDM_MOUSE_VOLUME_STEP_1: u32 = 2130;
    pub const IDM_MOUSE_VOLUME_STEP_2: u32 = 2131;
    pub const IDM_MOUSE_VOLUME_STEP_3: u32 = 2132;
    pub const IDM_MOUSE_VOLUME_STEP_5: u32 = 2133;
    pub const IDM_MOUSE_VOLUME_STEP_10: u32 = 2134;
    pub const IDM_MOUSE_VOLUME_STEP_15: u32 = 2135;
    pub const IDM_MOUSE_VOLUME_STEP_20: u32 = 2136;
    pub const IDM_MOUSE_VOLUME_STEP_INC: u32 = 2137;
    pub const IDM_MOUSE_VOLUME_STEP_DEC: u32 = 2138;
    pub const IDM_MOUSE_VOLUME_STEP_INC5: u32 = 2139;

    pub const IDM_MOUSE_SWAP_TARGETS: u32 = 2140;
    pub const IDM_MOUSE_INVERT_BRIGHTNESS: u32 = 2141;
    pub const IDM_MOUSE_INVERT_VOLUME: u32 = 2142;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC5: u32 = 2143;
    pub const IDM_MOUSE_VOLUME_STEP_DEC5: u32 = 2144;

    pub const IDM_MOUSE_BTN_MODE_AUTO: u32 = 2145;
    pub const IDM_MOUSE_BTN_MODE_DEFER: u32 = 2146;
    pub const IDM_MOUSE_BTN_MODE_PASSTHROUGH: u32 = 2147;
    pub const IDM_MOUSE_TOGGLE_LATENCY_LOG: u32 = 2148;
    pub const IDM_MOUSE_OPEN_LATENCY_LOG: u32 = 2149;
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WheelDeltaAccumulator {
    remainder: i32,
}

impl WheelDeltaAccumulator {
    pub const WHEEL_DELTA_PER_NOTCH: i32 = WHEEL_DELTA as i32;
    pub const DEFAULT_STEP_PER_NOTCH: i32 = 5;

    pub fn new() -> Self {
        Self { remainder: 0 }
    }

    pub fn accumulate(&mut self, raw_wheel_delta: i32, step_per_notch: i32) -> i32 {
        if raw_wheel_delta == 0 || step_per_notch <= 0 {
            return 0;
        }
        if (raw_wheel_delta > 0 && self.remainder < 0)
            || (raw_wheel_delta < 0 && self.remainder > 0)
        {
            self.remainder = 0;
        }
        self.remainder += raw_wheel_delta;
        let notches = self.remainder / Self::WHEEL_DELTA_PER_NOTCH;
        self.remainder %= Self::WHEEL_DELTA_PER_NOTCH;
        notches * step_per_notch
    }

    pub fn reset(&mut self) {
        self.remainder = 0;
    }

    pub fn remainder(&self) -> i32 {
        self.remainder
    }
}

#[derive(Default)]
pub struct TrayCallbacks {
    pub on_left_click: Option<Box<dyn FnMut()>>,
    pub on_menu_command: Option<Box<dyn FnMut(u32)>>,
    pub on_mouse_wheel: Option<Box<dyn FnMut(i32)>>,
    pub can_intercept_wheel_at: Option<Box<dyn FnMut(POINT) -> bool>>,
    pub is_startup_enabled: Option<Box<dyn FnMut() -> bool>>,
    pub acquire_external_hover_hook: Option<Box<dyn FnMut() -> bool>>,
    pub release_external_hover_hook: Option<Box<dyn FnMut()>>,
    pub is_external_hover_hook_active: Option<Box<dyn Fn() -> bool>>,
}

#[derive(Default)]
pub struct TrayIcon {
    wheel_step: i32,
}

impl TrayIcon {
    pub const HOVER_CHECK_TIMER_ID: usize = 2001;
    pub const HOVER_CHECK_INTERVAL_MS: u32 = 100;

    pub fn new() -> Self {
        Self {
            wheel_step: WheelDeltaAccumulator::DEFAULT_STEP_PER_NOTCH,
        }
    }

    pub fn initialize(&mut self, _h_inst: HINSTANCE, _hwnd: HWND, _callbacks: TrayCallbacks) -> bool {
        todo!("port TrayIcon::Initialize")
    }

    pub fn shutdown(&mut self) {
        todo!("port TrayIcon::Shutdown")
    }

    pub fn re_add(&mut self) -> bool {
        todo!("port TrayIcon::ReAdd")
    }

    pub fn update_theme_icon(&mut self) {
        todo!("port TrayIcon::UpdateThemeIcon")
    }

    pub fn update_tooltip(&mut self, _tip: &str) {
        todo!("port TrayIcon::UpdateTooltip")
    }

    pub fn handle_tray_message(
        &mut self,
        _wparam: WPARAM,
        _lparam: LPARAM,
        _cfg: &AppConfig,
        _startup_enabled: bool,
    ) -> bool {
        todo!("port TrayIcon::HandleTrayMessage")
    }

    pub fn handle_taskbar_created(&mut self, _msg: u32) -> bool {
        todo!("port TrayIcon::HandleTaskbarCreated")
    }

    pub fn handle_timer(&mut self, _timer_id: WPARAM) -> bool {
        todo!("port TrayIcon::HandleTimer")
    }

    pub fn handle_wheel_message(&mut self, _wparam: WPARAM, _step_override: i32) {
        todo!("port TrayIcon::HandleWheelMessage")
    }

    pub fn set_wheel_step(&mut self, step: i32) {
        self.wheel_step = step;
    }

    pub fn wheel_step(&self) -> i32 {
        self.wheel_step
    }

    pub fn handle_hover_check_message(&mut self) {
        todo!("port TrayIcon::HandleHoverCheckMessage")
    }

    pub fn handle_raw_input(&mut self, _lparam: LPARAM) -> bool {
        todo!("port TrayIcon::HandleRawInput")
    }

    pub fn handle_raw_mouse_data(
        &mut self,
        _mouse: &RAWMOUSE,
        _cursor_pt: POINT,
        _foreground_higher_integrity: bool,
        _check_tray_window: bool,
    ) -> bool {
        todo!("port TrayIcon::HandleRawMouseData")
    }

    pub fn get_icon_rect(&self) -> Option<RECT> {
        todo!("port TrayIcon::GetIconRect")
    }

    pub fn is_hover_tracking(&self) -> bool {
        todo!("port TrayIcon::IsHoverTracking")
    }

    pub fn has_hover_hook(&self) -> bool {
        todo!("port TrayIcon::HasHoverHook")
    }

    pub fn is_raw_mouse_sink_active(&self) -> bool {
        todo!("port TrayIcon::IsRawMouseSinkActive")
    }

    pub fn is_in_context_menu_for_test(&self) -> bool {
        todo!("port TrayIcon::IsInContextMenuForTest")
    }

    pub fn should_intercept_wheel_at(&mut self, _screen_pt: POINT) -> bool {
        todo!("port TrayIcon::ShouldInterceptWheelAt")
    }

    pub fn handle_low_level_mouse_event(
        &mut self,
        _n_code: i32,
        _wparam: WPARAM,
        _ms: &MSLLHOOKSTRUCT,
    ) -> bool {
        todo!("port TrayIcon::HandleLowLevelMouseEvent")
    }

    pub fn activate_hover_for_test(&mut self, _icon_rect: RECT, _using_fallback: bool) -> bool {
        todo!("port TrayIcon::ActivateHoverForTest")
    }

    pub fn disable_hover_hook_for_test(&mut self) {
        todo!("port TrayIcon::DisableHoverHookForTest")
    }

    pub fn is_non_tray_explorer_class(_class_name: &str) -> bool {
        todo!("port TrayIcon::IsNonTrayExplorerClass")
    }

    pub fn taskbar_created_message(&self) -> u32 {
        todo!("port TrayIcon::TaskbarCreatedMessage")
    }
}
