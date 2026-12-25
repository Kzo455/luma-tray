//! Windows theme & accent color helpers (registry reads).
//! Mirror of `src/ui/theme_utils.h`.

use windows::Win32::Foundation::COLORREF;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ};
use windows::core::{PCWSTR, w};

use crate::registry::RegKey;

const PERSONALIZE_SUBKEY_W: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
const DWM_SUBKEY_W: PCWSTR = w!(r"Software\Microsoft\Windows\DWM");
const SYSTEM_USES_LIGHT_THEME_W: PCWSTR = w!("SystemUsesLightTheme");
const APPS_USE_LIGHT_THEME_W: PCWSTR = w!("AppsUseLightTheme");
const ACCENT_COLOR_W: PCWSTR = w!("AccentColor");

/// Fluent Blue fallback: RGB(0, 120, 212) = 0x00D47800 (COLORREF is 0x00BBGGRR).
const FLUENT_BLUE_FALLBACK: COLORREF = COLORREF((120 << 8) | (212 << 16));

pub fn read_reg_dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let key = RegKey::open(root, subkey, KEY_READ.0).ok()?;
    key.get_dword(value).ok()
}

fn read_hkcu_dword_static(subkey: PCWSTR, value: PCWSTR) -> Option<u32> {
    // SAFETY: All callers pass static `w!(...)` NUL-terminated UTF-16 literals.
    let key = unsafe { RegKey::open_pcwstr(HKEY_CURRENT_USER, subkey, KEY_READ.0, "") }.ok()?;
    // SAFETY: All callers pass static `w!(...)` NUL-terminated UTF-16 literals.
    unsafe { key.get_dword_pcwstr(value, "") }.ok()
}

pub fn system_uses_light_theme() -> bool {
    read_hkcu_dword_static(PERSONALIZE_SUBKEY_W, SYSTEM_USES_LIGHT_THEME_W)
        .map(|v| v != 0)
        .unwrap_or(false)
}

pub fn apps_use_light_theme() -> bool {
    read_hkcu_dword_static(PERSONALIZE_SUBKEY_W, APPS_USE_LIGHT_THEME_W)
        .map(|v| v != 0)
        .unwrap_or(false)
}

pub fn get_windows_accent_color() -> COLORREF {
    // HKCU\Software\Microsoft\Windows\DWM\AccentColor is stored as 0xAABBGGRR
    // (COLORREF with alpha in high byte).
    if let Some(abgr) = read_hkcu_dword_static(DWM_SUBKEY_W, ACCENT_COLOR_W) {
        COLORREF(abgr & 0x00FF_FFFF)
    } else {
        FLUENT_BLUE_FALLBACK
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_helpers_do_not_panic() {
        let _sys_light = system_uses_light_theme();
        let _app_light = apps_use_light_theme();
        let accent = get_windows_accent_color();
        // High byte (alpha) must always be masked off in COLORREF.
        assert_eq!(accent.0 & 0xFF00_0000, 0);
    }

    #[test]
    fn read_reg_dword_missing_key_returns_none() {
        let res = read_reg_dword(
            HKEY_CURRENT_USER,
            r"Software\LumaTray\__NonExistent_Test_Key__",
            "MissingValue",
        );
        assert_eq!(res, None);
    }

    #[test]
    fn fluent_blue_fallback_matches_rgb_0_120_212() {
        assert_eq!(FLUENT_BLUE_FALLBACK.0 & 0xFF, 0);
        assert_eq!((FLUENT_BLUE_FALLBACK.0 >> 8) & 0xFF, 120);
        assert_eq!((FLUENT_BLUE_FALLBACK.0 >> 16) & 0xFF, 212);
    }
}
