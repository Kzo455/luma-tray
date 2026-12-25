//! Win32 message bit-packing helpers and application message IDs.
//!
//! All `WM_APP_*` values must match C++ `src/core/types.h` exactly.

use windows::Win32::UI::WindowsAndMessaging::WM_APP;

#[inline]
pub const fn loword(val: usize) -> u16 {
    (val & 0xFFFF) as u16
}

#[inline]
pub const fn hiword(val: usize) -> u16 {
    ((val >> 16) & 0xFFFF) as u16
}

#[inline]
pub const fn lobyte(val: u16) -> u8 {
    (val & 0xFF) as u8
}

#[inline]
pub const fn hibyte(val: u16) -> u8 {
    ((val >> 8) & 0xFF) as u8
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
