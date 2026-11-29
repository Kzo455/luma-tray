#pragma once

#include "core/types.h"

namespace luma {

inline bool ReadRegDword(HKEY root, const wchar_t* subkey, const wchar_t* value, DWORD& out) noexcept {
    HKEY hKey = nullptr;
    if (RegOpenKeyExW(root, subkey, 0, KEY_READ, &hKey) != ERROR_SUCCESS) {
        return false;
    }
    DWORD type = 0;
    DWORD size = sizeof(DWORD);
    const LONG rc = RegQueryValueExW(hKey, value, nullptr, &type, reinterpret_cast<BYTE*>(&out), &size);
    RegCloseKey(hKey);
    return rc == ERROR_SUCCESS && type == REG_DWORD;
}

inline bool SystemUsesLightTheme() noexcept {
    DWORD val = 0;
    if (ReadRegDword(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", L"SystemUsesLightTheme", val)) {
        return val != 0;
    }
    return false;
}

inline bool AppsUseLightTheme() noexcept {
    DWORD val = 0;
    if (ReadRegDword(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize", L"AppsUseLightTheme", val)) {
        return val != 0;
    }
    return false;
}

inline COLORREF GetWindowsAccentColor() noexcept {
    // HKCU\Software\Microsoft\Windows\DWM\AccentColor is stored as 0xAABBGGRR (COLORREF with alpha in high byte)
    DWORD abgr = 0;
    if (ReadRegDword(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\DWM", L"AccentColor", abgr)) {
        return static_cast<COLORREF>(abgr & 0x00FFFFFFu);
    }
    return RGB(0, 120, 212); // Fluent Blue fallback
}

} // namespace luma
