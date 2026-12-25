//! Windows theme & accent color helpers (registry reads).
//! Mirror of `src/ui/theme_utils.h`.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::PCWSTR;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    REG_VALUE_TYPE,
};

const PERSONALIZE_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const DWM_SUBKEY: &str = r"Software\Microsoft\Windows\DWM";
const SYSTEM_USES_LIGHT_THEME_VALUE: &str = "SystemUsesLightTheme";
const APPS_USE_LIGHT_THEME_VALUE: &str = "AppsUseLightTheme";
const ACCENT_COLOR_VALUE: &str = "AccentColor";

/// Fluent Blue fallback: RGB(0, 120, 212) = 0x00D47800 (COLORREF is 0x00BBGGRR).
const FLUENT_BLUE_FALLBACK: COLORREF = COLORREF(0 | (120 << 8) | (212 << 16));

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn read_reg_dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let subkey_w = to_wide_null(subkey);
    let value_w = to_wide_null(value);
    let mut hkey = HKEY::default();

    unsafe {
        let rc = RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        );
        if rc.is_err() {
            return None;
        }

        let mut reg_type = REG_VALUE_TYPE::default();
        let mut out: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut reg_type),
            Some((&mut out as *mut u32).cast::<u8>()),
            Some(&mut size),
        );
        let _ = RegCloseKey(hkey);

        if rc.is_ok() && reg_type == REG_DWORD {
            Some(out)
        } else {
            None
        }
    }
}

pub fn system_uses_light_theme() -> bool {
    read_reg_dword(
        HKEY_CURRENT_USER,
        PERSONALIZE_SUBKEY,
        SYSTEM_USES_LIGHT_THEME_VALUE,
    )
    .map(|v| v != 0)
    .unwrap_or(false)
}

pub fn apps_use_light_theme() -> bool {
    read_reg_dword(
        HKEY_CURRENT_USER,
        PERSONALIZE_SUBKEY,
        APPS_USE_LIGHT_THEME_VALUE,
    )
    .map(|v| v != 0)
    .unwrap_or(false)
}

pub fn get_windows_accent_color() -> COLORREF {
    // HKCU\Software\Microsoft\Windows\DWM\AccentColor is stored as 0xAABBGGRR
    // (COLORREF with alpha in high byte).
    if let Some(abgr) = read_reg_dword(HKEY_CURRENT_USER, DWM_SUBKEY, ACCENT_COLOR_VALUE) {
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
