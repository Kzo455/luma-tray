//! Pure core types, enums, config structures, and domain traits/seams.
//!
//! Win32-specific fields (`HMONITOR`, `LUID`, `WM_APP_*`) intentionally do NOT
//! live in `luma-core`; they live in `luma-platform`.

use std::fmt;
use std::str::FromStr;

use bitflags::bitflags;

use crate::error::{ConfigError, CoreError};

/// Clamped percentage value in the inclusive range `0..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Percent(u8);

impl Percent {
    pub const MIN: Self = Self(0);
    pub const MAX: Self = Self(100);

    #[inline]
    pub const fn new_clamped(value: i32) -> Self {
        Self(clamp_brightness(value, 0, 100) as u8)
    }

    #[inline]
    pub fn try_new(value: i32) -> Result<Self, CoreError> {
        if (0..=100).contains(&value) {
            Ok(Self(value as u8))
        } else {
            Err(CoreError::BrightnessOutOfRange(value))
        }
    }

    #[inline]
    pub const fn get(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn as_i32(self) -> i32 {
        self.0 as i32
    }

    #[inline]
    pub const fn saturating_add_delta(self, delta: i32) -> Self {
        Self::new_clamped(self.0 as i32 + delta)
    }
}

/// Monotonic millisecond clock seam for deterministic unit tests.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Abstraction over a monitor brightness backend (WMI, DDC/CI, HDR SDR white level, or fake).
pub trait BrightnessBackend: Send {
    fn backend_type(&self) -> BackendType;
    fn read_brightness(&mut self, monitor_id: &str) -> Result<Percent, CoreError>;
    fn write_brightness(&mut self, monitor_id: &str, value: Percent) -> Result<(), CoreError>;
}

/// Result of a master volume adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VolumeState {
    pub percent: Percent,
    pub muted: bool,
}

/// Abstraction over system master volume control.
pub trait VolumeControl: Send {
    fn get_volume(&mut self) -> Result<VolumeState, CoreError>;
    fn adjust_volume(
        &mut self,
        delta: i32,
        unmute_if_raising: bool,
    ) -> Result<VolumeState, CoreError>;
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BackendType {
    #[default]
    None = 0,
    Wmi = 1,
    DdcCi = 2,
    SdrWhiteLevel = 3,
}

impl fmt::Display for BackendType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(backend_type_name(*self))
    }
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

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncMode {
    #[default]
    Absolute = 0,
    Relative = 1,
}

impl fmt::Display for SyncMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Absolute => f.write_str("absolute"),
            Self::Relative => f.write_str("relative"),
        }
    }
}

impl FromStr for SyncMode {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "absolute" | "abs" => Ok(Self::Absolute),
            "relative" | "rel" => Ok(Self::Relative),
            _ => Err(ConfigError::UnknownSyncMode(s.trim().to_string())),
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HidAction {
    #[default]
    None = 0,
    BrightnessUp = 1,
    BrightnessDown = 2,
}

impl fmt::Display for HidAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BrightnessUp => f.write_str("up"),
            Self::BrightnessDown => f.write_str("down"),
            Self::None => f.write_str("none"),
        }
    }
}

impl FromStr for HidAction {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "up" | "inc" | "increment" | "brightness_up" => Ok(Self::BrightnessUp),
            "down" | "dec" | "decrement" | "brightness_down" => Ok(Self::BrightnessDown),
            "none" | "disabled" | "off" => Ok(Self::None),
            _ => Err(ConfigError::UnknownHidAction(s.trim().to_string())),
        }
    }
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

impl fmt::Display for MouseButtonTrigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::XButton1 => f.write_str("mouse4"),
            Self::XButton2 => f.write_str("mouse5"),
            Self::Middle => f.write_str("middle"),
            Self::Right => f.write_str("right"),
            Self::None => f.write_str("none"),
        }
    }
}

impl FromStr for MouseButtonTrigger {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "x1" | "xbutton1" | "mouse4" | "mb4" | "back" => Ok(Self::XButton1),
            "x2" | "xbutton2" | "mouse5" | "mb5" | "forward" => Ok(Self::XButton2),
            "middle" | "mbutton" | "mouse3" | "mb3" => Ok(Self::Middle),
            "right" | "rbutton" | "mouse2" | "mb2" => Ok(Self::Right),
            "none" | "disabled" | "off" => Ok(Self::None),
            _ => Err(ConfigError::UnknownMouseButtonTrigger(s.trim().to_string())),
        }
    }
}

bitflags! {
    /// Keyboard modifier bitmask for mouse chord shortcuts.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct MouseModifiers: u8 {
        const NONE  = 0;
        const CTRL  = 1 << 0;
        const ALT   = 1 << 1;
        const SHIFT = 1 << 2;
        const WIN   = 1 << 3;
    }
}

impl MouseModifiers {
    /// Convert a raw `u8` bitmask into `MouseModifiers`, discarding unknown bits.
    #[inline]
    pub const fn from_raw_bits(bits: u8) -> Self {
        Self::from_bits_truncate(bits)
    }

    /// Parse a single modifier token (`ctrl`, `alt`, `shift`, `win`, and aliases).
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Self::CTRL),
            "alt" | "menu" => Some(Self::ALT),
            "shift" => Some(Self::SHIFT),
            "win" | "super" | "lwin" | "rwin" => Some(Self::WIN),
            _ => None,
        }
    }

    /// Collect canonical modifier names in display order.
    pub fn push_names(self, out: &mut Vec<&'static str>) {
        if self.contains(Self::CTRL) {
            out.push("ctrl");
        }
        if self.contains(Self::ALT) {
            out.push("alt");
        }
        if self.contains(Self::SHIFT) {
            out.push("shift");
        }
        if self.contains(Self::WIN) {
            out.push("win");
        }
    }
}

#[allow(non_upper_case_globals)]
pub mod mouse_mod {
    pub const NONE: u8 = super::MouseModifiers::NONE.bits();
    pub const CTRL: u8 = super::MouseModifiers::CTRL.bits();
    pub const ALT: u8 = super::MouseModifiers::ALT.bits();
    pub const SHIFT: u8 = super::MouseModifiers::SHIFT.bits();
    pub const WIN: u8 = super::MouseModifiers::WIN.bits();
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

impl fmt::Display for MouseChordTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Brightness => f.write_str("brightness"),
            Self::Volume => f.write_str("volume"),
            Self::None => f.write_str("none"),
        }
    }
}

impl FromStr for MouseChordTarget {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "brightness" | "bright" | "luma" | "display" => Ok(Self::Brightness),
            "volume" | "vol" | "audio" | "sound" => Ok(Self::Volume),
            "none" | "disabled" | "off" => Ok(Self::None),
            _ => Err(ConfigError::UnknownMouseChordTarget(s.trim().to_string())),
        }
    }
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

impl fmt::Display for MouseButtonMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::AlwaysDefer => f.write_str("defer"),
            Self::AlwaysPassThrough => f.write_str("passthrough"),
        }
    }
}

impl FromStr for MouseButtonMode {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "defer" | "deferred" | "always_defer" | "always-defer" => Ok(Self::AlwaysDefer),
            "passthrough"
            | "pass_through"
            | "pass-through"
            | "always_passthrough"
            | "always_pass_through"
            | "always-passthrough"
            | "always-pass-through"
            | "0ms" => Ok(Self::AlwaysPassThrough),
            _ => Err(ConfigError::UnknownMouseButtonMode(s.trim().to_string())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MouseShortcutBinding {
    pub button: MouseButtonTrigger,
    pub modifiers: u8,
    pub target: MouseChordTarget,
    pub step_override: i32, // 0 = use global mouse_brightness_step / mouse_volume_step
    pub invert: bool,
}

impl MouseShortcutBinding {
    /// Return the typed [`MouseModifiers`] view of `self.modifiers`.
    #[inline]
    pub const fn modifier_flags(&self) -> MouseModifiers {
        MouseModifiers::from_raw_bits(self.modifiers)
    }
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

impl fmt::Display for HidValueMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Button => f.write_str("button"),
            Self::RelativeDelta => f.write_str("delta"),
            Self::AbsoluteValue => f.write_str("abs"),
        }
    }
}

impl FromStr for HidValueMode {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "button" | "btn" => Ok(Self::Button),
            "delta" | "relative" | "rel" => Ok(Self::RelativeDelta),
            "abs" | "absolute" => Ok(Self::AbsoluteValue),
            _ => Err(ConfigError::UnknownHidValueMode(s.trim().to_string())),
        }
    }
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
    pub locked_monitors: Vec<String>,
    pub mouse_brightness_step: i32,
    pub mouse_volume_step: i32,
    pub mouse_shortcuts: Vec<MouseShortcutBinding>,
    pub mouse_button_mode: MouseButtonMode,
    pub mouse_latency_log: bool,
    pub mouse_excluded_processes: Vec<String>,
    pub mouse_passthrough_processes: Vec<String>,
    pub hid_bindings: Vec<HidBinding>,
}

impl AppConfig {
    /// Returns `true` if `monitor_id` is currently locked from brightness changes.
    pub fn is_monitor_locked(&self, monitor_id: &str) -> bool {
        let needle = monitor_id.trim();
        !needle.is_empty() && self.locked_monitors.iter().any(|id| id == needle)
    }

    /// Toggles lock state for `monitor_id`, returning `true` if the monitor is now locked.
    pub fn toggle_monitor_lock(&mut self, monitor_id: &str) -> bool {
        let needle = monitor_id.trim();
        if needle.is_empty() {
            return false;
        }
        if let Some(pos) = self.locked_monitors.iter().position(|id| id == needle) {
            self.locked_monitors.remove(pos);
            false
        } else {
            self.locked_monitors.push(needle.to_string());
            true
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            sync_mode: SyncMode::Absolute,
            hid_step: 10,
            show_osd: true,
            hid_inspector: false,
            locked_monitors: Vec::new(),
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
