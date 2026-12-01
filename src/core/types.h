#pragma once

#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

#include <cstdint>
#include <string>
#include <vector>

namespace luma {

enum class BackendType : uint8_t {
    None = 0,
    Wmi,
    DdcCi,
    SdrWhiteLevel
};

inline const wchar_t* BackendTypeName(BackendType type) noexcept {
    switch (type) {
        case BackendType::Wmi:           return L"WMI";
        case BackendType::DdcCi:         return L"DDC/CI";
        case BackendType::SdrWhiteLevel: return L"HDR";
        default:                         return L"None";
    }
}

struct MonitorInfo {
    std::wstring id;
    std::wstring name;
    std::wstring gdiDeviceName;
    std::wstring devicePath;
    std::wstring wmiInstanceName;
    HMONITOR hMonitor = nullptr;
    LUID adapterId{};
    uint32_t targetId = 0;
    bool isInternal = false;
    BackendType backend = BackendType::None;
    int brightness = 50; // 0..100
    bool supportsBrightness = false;
};

enum class SyncMode : uint8_t {
    Absolute = 0,
    Relative = 1
};

enum class HidAction : uint8_t {
    None = 0,
    BrightnessUp,
    BrightnessDown
};

enum class MouseButtonTrigger : uint8_t {
    None = 0,
    XButton1 = 1, // Mouse 4 (Back)
    XButton2 = 2, // Mouse 5 (Forward)
    Middle = 3,   // Mouse 3 (Middle Click)
    Right = 4     // Mouse 2 (Right Click)
};

enum MouseModifierFlags : uint8_t {
    MouseMod_None  = 0,
    MouseMod_Ctrl  = 1u << 0u,
    MouseMod_Alt   = 1u << 1u,
    MouseMod_Shift = 1u << 2u,
    MouseMod_Win   = 1u << 3u
};

enum class MouseChordTarget : uint8_t {
    None = 0,
    Brightness = 1,
    Volume = 2
};

enum class MouseButtonMode : uint8_t {
    Auto = 0,             // Deferred-Tap for XButtons on desktop; 0ms Pass-Through in games/fullscreen
    AlwaysDefer = 1,      // Always Deferred-Tap for XButtons (except excluded_processes)
    AlwaysPassThrough = 2 // Always 0ms Pass-Through (legacy behavior)
};

struct MouseShortcutBinding {
    MouseButtonTrigger button = MouseButtonTrigger::None;
    uint8_t modifiers = MouseMod_None;
    MouseChordTarget target = MouseChordTarget::None;
    int stepOverride = 0; // 0 = use global mouseBrightnessStep / mouseVolumeStep
    bool invert = false;
};

enum class HidValueMode : uint8_t {
    Button = 0,       // Usage bit / press (e.g., Consumer 0x6F / 0x70)
    RelativeDelta,    // Signed delta value (e.g., rotary dial +/-)
    AbsoluteValue     // Value comparison
};

struct HidBinding {
    uint16_t usagePage = 0x0C;
    uint16_t usage = 0;
    HidAction action = HidAction::None;
    HidValueMode mode = HidValueMode::Button;
    int32_t stepOverride = 0; // 0 = use global hidStep
    uint16_t vendorId = 0;    // 0 = any
    uint16_t productId = 0;   // 0 = any
};

struct AppConfig {
    SyncMode syncMode = SyncMode::Absolute;
    int hidStep = 10;
    bool showOsd = true;
    bool hidInspector = false;
    int mouseBrightnessStep = 5;
    int mouseVolumeStep = 2;
    std::vector<MouseShortcutBinding> mouseShortcuts;
    MouseButtonMode mouseButtonMode = MouseButtonMode::Auto;
    bool mouseLatencyLog = true;
    std::vector<std::wstring> mouseExcludedProcesses;
    std::vector<std::wstring> mousePassthroughProcesses;
    std::vector<HidBinding> hidBindings;
};

struct HidInspectorLogEntry {
    uint16_t vendorId = 0;
    uint16_t productId = 0;
    uint16_t usagePage = 0;
    uint16_t usage = 0;
    int32_t value = 0;
    bool isButton = true;
    bool pressed = false;
    std::wstring deviceName;
};

// Window messages posted to Main/UI window
inline constexpr UINT WM_APP_TRAY                  = WM_APP + 1;
inline constexpr UINT WM_APP_MONITORS_UPDATED      = WM_APP + 2;
inline constexpr UINT WM_APP_BRIGHTNESS_CHANGED    = WM_APP + 3;
inline constexpr UINT WM_APP_SHOW_OSD              = WM_APP + 4;
inline constexpr UINT WM_APP_HID_INSPECTOR_EVENT   = WM_APP + 5;
inline constexpr UINT WM_APP_TRAY_WHEEL            = WM_APP + 6;
inline constexpr UINT WM_APP_TRAY_HOVER_CHECK      = WM_APP + 7;
inline constexpr UINT WM_APP_MOUSE_CHORD_WHEEL     = WM_APP + 8;
inline constexpr UINT WM_APP_MOUSE_CHORD_REPLAY    = WM_APP + 9;
inline constexpr UINT WM_APP_AUDIO_ENDPOINT_CHANGED = WM_APP + 10;
inline constexpr UINT WM_APP_MOUSE_LATENCY_FLUSH   = WM_APP + 11;
inline constexpr UINT WM_APP_SHOW_FLYOUT           = WM_APP + 50;

inline int ClampBrightness(int val, int minVal = 0, int maxVal = 100) noexcept {
    if (val < minVal) return minVal;
    if (val > maxVal) return maxVal;
    return val;
}

} // namespace luma
