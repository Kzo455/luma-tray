#include "input/power_listener.h"

namespace luma {
namespace {

// GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS: {8FFEE2C6-2D01-46BE-ADB9-398ADDC5B4FF}
constexpr GUID kGuidVideoCurrentMonitorBrightness = {
    0x8ffee2c6, 0x2d01, 0x46be, {0xad, 0xb9, 0x39, 0x8a, 0xdd, 0xc5, 0xb4, 0xff}
};

} // namespace

PowerListener::~PowerListener() {
    Shutdown();
}

bool PowerListener::Initialize(HWND hwnd, BrightnessCallback onBrightness, WakeCallback onWake) {
    Shutdown();
    onBrightness_ = std::move(onBrightness);
    onWake_ = std::move(onWake);

    if (!hwnd) return false;
    brightnessNotify_ = RegisterPowerSettingNotification(
        hwnd,
        &kGuidVideoCurrentMonitorBrightness,
        DEVICE_NOTIFY_WINDOW_HANDLE);
    return brightnessNotify_ != nullptr;
}

void PowerListener::Shutdown() {
    if (brightnessNotify_) {
        UnregisterPowerSettingNotification(brightnessNotify_);
        brightnessNotify_ = nullptr;
    }
}

bool PowerListener::HandlePowerBroadcast(WPARAM wParam, LPARAM lParam) {
    if (wParam == PBT_POWERSETTINGCHANGE && lParam != 0) {
        const auto* pbs = reinterpret_cast<const POWERBROADCAST_SETTING*>(lParam);
        if (IsEqualGUID(pbs->PowerSetting, kGuidVideoCurrentMonitorBrightness) &&
            pbs->DataLength >= sizeof(DWORD)) {
            const DWORD val = *reinterpret_cast<const DWORD*>(pbs->Data);
            if (onBrightness_) {
                onBrightness_(ClampBrightness(static_cast<int>(val), 0, 100));
            }
            return true;
        }
    } else if (wParam == PBT_APMRESUMEAUTOMATIC || wParam == PBT_APMRESUMESUSPEND) {
        if (onWake_) {
            onWake_();
        }
        return true;
    }
    return false;
}

} // namespace luma
