//! Core types, enums, config structures, and window message constants.
//! Direct port of `src/core/types.h`.

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::UI::WindowsAndMessaging::WM_APP;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendType {
    #[default]
    None = 0,
    Wmi = 1,
    DdcCi = 2,
    SdrWhiteLevel = 3,
}

pub const fn backend_type_name(backend: BackendType) -> &'static str {
    match backend {
        BackendType::Wmi => "WMI",
        BackendType::DdcCi => "DDC/CI",
        BackendType::SdrWhiteLevel => "HDR",
        BackendType::None => "None",
    }
}

#[allow(non_snake_case)]
#[inline]
pub const fn BackendTypeName(backend: BackendType) -> &'static str {
    backend_type_name(backend)
}

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub gdi_device_name: String,
    pub device_path: String,
    pub wmi_instance_name: String,
    pub h_monitor: HMONITOR,
    pub adapter_id: LUID,
    pub target_id: u32,
    pub is_internal: bool,
    pub backend: BackendType,
    pub brightness: i32, // 0..100
    pub supports_brightness: bool,
}

impl Default for MonitorInfo {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            gdi_device_name: String::new(),
            device_path: String::new(),
            wmi_instance_name: String::new(),
            h_monitor: HMONITOR::default(),
            adapter_id: LUID::default(),
            target_id: 0,
            is_internal: false,
            backend: BackendType::None,
            brightness: 50,
            supports_brightness: false,
        }
    }
}

// HMONITOR is an opaque Win32 handle safe to send between threads when used as an identifier.
unsafe impl Send for MonitorInfo {}
unsafe impl Sync for MonitorInfo {}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncMode {
    #[default]
    Absolute = 0,
    Relative = 1,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HidAction {
    #[default]
    None = 0,
    BrightnessUp = 1,
    BrightnessDown = 2,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseButtonTrigger {
    #[default]
    None = 0,
    XButton1 = 1, // Mouse 4 (Back)
    XButton2 = 2, // Mouse 5 (Forward)
    Middle = 3,   // Mouse 3 (Middle Click)
    Right = 4,    // Mouse 2 (Right Click)
}

#[allow(non_upper_case_globals)]
pub mod mouse_mod {
    pub const NONE: u8 = 0;
    pub const CTRL: u8 = 1 << 0;
    pub const ALT: u8 = 1 << 1;
    pub const SHIFT: u8 = 1 << 2;
    pub const WIN: u8 = 1 << 3;
}

pub const MOUSE_MOD_NONE: u8 = mouse_mod::NONE;
pub const MOUSE_MOD_CTRL: u8 = mouse_mod::CTRL;
pub const MOUSE_MOD_ALT: u8 = mouse_mod::ALT;
pub const MOUSE_MOD_SHIFT: u8 = mouse_mod::SHIFT;
pub const MOUSE_MOD_WIN: u8 = mouse_mod::WIN;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseChordTarget {
    #[default]
    None = 0,
    Brightness = 1,
    Volume = 2,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseButtonMode {
    /// Deferred-Tap for XButtons on desktop; 0ms Pass-Through in games/fullscreen.
    #[default]
    Auto = 0,
    /// Always Deferred-Tap for XButtons (except excluded_processes).
    AlwaysDefer = 1,
    /// Always 0ms Pass-Through (legacy behavior).
    AlwaysPassThrough = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseShortcutBinding {
    pub button: MouseButtonTrigger,
    pub modifiers: u8,
    pub target: MouseChordTarget,
    pub step_override: i32, // 0 = use global mouse_brightness_step / mouse_volume_step
    pub invert: bool,
}

impl Default for MouseShortcutBinding {
    fn default() -> Self {
        Self {
            button: MouseButtonTrigger::None,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::None,
            step_override: 0,
            invert: false,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HidValueMode {
    /// Usage bit / press (e.g., Consumer 0x6F / 0x70).
    #[default]
    Button = 0,
    /// Signed delta value (e.g., rotary dial +/-).
    RelativeDelta = 1,
    /// Value comparison.
    AbsoluteValue = 2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidBinding {
    pub usage_page: u16,
    pub usage: u16,
    pub action: HidAction,
    pub mode: HidValueMode,
    pub step_override: i32, // 0 = use global hid_step
    pub vendor_id: u16,     // 0 = any
    pub product_id: u16,    // 0 = any
}

impl Default for HidBinding {
    fn default() -> Self {
        Self {
            usage_page: 0x0C,
            usage: 0,
            action: HidAction::None,
            mode: HidValueMode::Button,
            step_override: 0,
            vendor_id: 0,
            product_id: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub sync_mode: SyncMode,
    pub hid_step: i32,
    pub show_osd: bool,
    pub hid_inspector: bool,
    pub mouse_brightness_step: i32,
    pub mouse_volume_step: i32,
    pub mouse_shortcuts: Vec<MouseShortcutBinding>,
    pub mouse_button_mode: MouseButtonMode,
    pub mouse_latency_log: bool,
    pub mouse_excluded_processes: Vec<String>,
    pub mouse_passthrough_processes: Vec<String>,
    pub hid_bindings: Vec<HidBinding>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            sync_mode: SyncMode::Absolute,
            hid_step: 10,
            show_osd: true,
            hid_inspector: false,
            mouse_brightness_step: 5,
            mouse_volume_step: 2,
            mouse_shortcuts: Vec::new(),
            mouse_button_mode: MouseButtonMode::Auto,
            mouse_latency_log: true,
            mouse_excluded_processes: Vec::new(),
            mouse_passthrough_processes: Vec::new(),
            hid_bindings: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HidInspectorLogEntry {
    pub vendor_id: u16,
    pub product_id: u16,
    pub usage_page: u16,
    pub usage: u16,
    pub value: i32,
    pub is_button: bool,
    pub pressed: bool,
    pub device_name: String,
}

// Window messages posted to Main/UI window (must match C++ src/core/types.h exactly)
pub const WM_APP_TRAY: u32 = WM_APP + 1;
pub const WM_APP_MONITORS_UPDATED: u32 = WM_APP + 2;
pub const WM_APP_BRIGHTNESS_CHANGED: u32 = WM_APP + 3;
pub const WM_APP_SHOW_OSD: u32 = WM_APP + 4;
pub const WM_APP_HID_INSPECTOR_EVENT: u32 = WM_APP + 5;
pub const WM_APP_TRAY_WHEEL: u32 = WM_APP + 6;
pub const WM_APP_TRAY_HOVER_CHECK: u32 = WM_APP + 7;
pub const WM_APP_MOUSE_CHORD_WHEEL: u32 = WM_APP + 8;
pub const WM_APP_MOUSE_CHORD_REPLAY: u32 = WM_APP + 9;
pub const WM_APP_AUDIO_ENDPOINT_CHANGED: u32 = WM_APP + 10;
pub const WM_APP_MOUSE_LATENCY_FLUSH: u32 = WM_APP + 11;
pub const WM_APP_SHOW_FLYOUT: u32 = WM_APP + 50;

#[inline]
pub const fn clamp_brightness(val: i32, min_val: i32, max_val: i32) -> i32 {
    if val < min_val {
        min_val
    } else if val > max_val {
        max_val
    } else {
        val
    }
}

#[allow(non_snake_case)]
#[inline]
pub const fn ClampBrightness(val: i32) -> i32 {
    clamp_brightness(val, 0, 100)
}
