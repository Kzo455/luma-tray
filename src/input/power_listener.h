#pragma once

#include "core/types.h"

#include <functional>

namespace luma {

class PowerListener {
public:
    using BrightnessCallback = std::function<void(int brightness)>;
    using WakeCallback = std::function<void()>;

    PowerListener() = default;
    ~PowerListener();

    PowerListener(const PowerListener&) = delete;
    PowerListener& operator=(const PowerListener&) = delete;

    bool Initialize(HWND hwnd, BrightnessCallback onBrightness, WakeCallback onWake);
    void Shutdown();

    bool HandlePowerBroadcast(WPARAM wParam, LPARAM lParam);

private:
    HPOWERNOTIFY brightnessNotify_ = nullptr;
    BrightnessCallback onBrightness_;
    WakeCallback onWake_;
};

} // namespace luma
