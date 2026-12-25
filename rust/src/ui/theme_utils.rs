//! Windows theme & accent color helpers (registry reads).
//! Mirror of `src/ui/theme_utils.h`.

use windows::Win32::Foundation::COLORREF;
use windows::Win32::System::Registry::HKEY;

pub fn read_reg_dword(_root: HKEY, _subkey: &str, _value: &str) -> Option<u32> {
    todo!("port ReadRegDword")
}

pub fn system_uses_light_theme() -> bool {
    todo!("port SystemUsesLightTheme")
}

pub fn apps_use_light_theme() -> bool {
    todo!("port AppsUseLightTheme")
}

pub fn get_windows_accent_color() -> COLORREF {
    todo!("port GetWindowsAccentColor")
}
