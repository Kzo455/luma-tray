#pragma once

#include "core/types.h"

#include <shellapi.h>

#include <functional>

namespace luma {

enum TrayMenuId : UINT {
    IDM_MODE_ABSOLUTE = 2001,
    IDM_MODE_RELATIVE = 2002,
    IDM_TOGGLE_OSD = 2003,
    IDM_TOGGLE_INSPECTOR = 2005,
    IDM_OPEN_INSPECTOR_LOG = 2006,
    IDM_OPEN_CONFIG = 2007,
    IDM_REFRESH_MONITORS = 2008,
    IDM_TOGGLE_STARTUP = 2009,
    IDM_EXIT = 2010,
    IDM_RUN_AS_ADMIN = 2011,
    IDM_RELOAD_CONFIG = 2014,

    IDM_MOUSE_BRIGHTNESS_NONE = 2100,
    IDM_MOUSE_BRIGHTNESS_X1 = 2101,
    IDM_MOUSE_BRIGHTNESS_X2 = 2102,
    IDM_MOUSE_BRIGHTNESS_MIDDLE = 2103,
    IDM_MOUSE_BRIGHTNESS_RIGHT = 2104,
    IDM_MOUSE_BRIGHTNESS_WHEEL = 2105,
    IDM_MOUSE_BRIGHTNESS_MOD_CTRL = 2106,
    IDM_MOUSE_BRIGHTNESS_MOD_ALT = 2107,
    IDM_MOUSE_BRIGHTNESS_MOD_SHIFT = 2108,
    IDM_MOUSE_BRIGHTNESS_MOD_WIN = 2109,

    IDM_MOUSE_VOLUME_NONE = 2110,
    IDM_MOUSE_VOLUME_X1 = 2111,
    IDM_MOUSE_VOLUME_X2 = 2112,
    IDM_MOUSE_VOLUME_MIDDLE = 2113,
    IDM_MOUSE_VOLUME_RIGHT = 2114,
    IDM_MOUSE_VOLUME_WHEEL = 2115,
    IDM_MOUSE_VOLUME_MOD_CTRL = 2116,
    IDM_MOUSE_VOLUME_MOD_ALT = 2117,
    IDM_MOUSE_VOLUME_MOD_SHIFT = 2118,
    IDM_MOUSE_VOLUME_MOD_WIN = 2119,

    IDM_MOUSE_BRIGHTNESS_STEP_1 = 2120,
    IDM_MOUSE_BRIGHTNESS_STEP_2 = 2121,
    IDM_MOUSE_BRIGHTNESS_STEP_3 = 2122,
    IDM_MOUSE_BRIGHTNESS_STEP_5 = 2123,
    IDM_MOUSE_BRIGHTNESS_STEP_10 = 2124,
    IDM_MOUSE_BRIGHTNESS_STEP_15 = 2125,
    IDM_MOUSE_BRIGHTNESS_STEP_20 = 2126,
    IDM_MOUSE_BRIGHTNESS_STEP_INC = 2127,
    IDM_MOUSE_BRIGHTNESS_STEP_DEC = 2128,
    IDM_MOUSE_BRIGHTNESS_STEP_INC5 = 2129,

    IDM_MOUSE_VOLUME_STEP_1 = 2130,
    IDM_MOUSE_VOLUME_STEP_2 = 2131,
    IDM_MOUSE_VOLUME_STEP_3 = 2132,
    IDM_MOUSE_VOLUME_STEP_5 = 2133,
    IDM_MOUSE_VOLUME_STEP_10 = 2134,
    IDM_MOUSE_VOLUME_STEP_15 = 2135,
    IDM_MOUSE_VOLUME_STEP_20 = 2136,
    IDM_MOUSE_VOLUME_STEP_INC = 2137,
    IDM_MOUSE_VOLUME_STEP_DEC = 2138,
    IDM_MOUSE_VOLUME_STEP_INC5 = 2139,

    IDM_MOUSE_SWAP_TARGETS = 2140,
    IDM_MOUSE_INVERT_BRIGHTNESS = 2141,
    IDM_MOUSE_INVERT_VOLUME = 2142,
    IDM_MOUSE_BRIGHTNESS_STEP_DEC5 = 2143,
    IDM_MOUSE_VOLUME_STEP_DEC5 = 2144,

    IDM_MOUSE_BTN_MODE_AUTO = 2145,
    IDM_MOUSE_BTN_MODE_DEFER = 2146,
    IDM_MOUSE_BTN_MODE_PASSTHROUGH = 2147,
    IDM_MOUSE_TOGGLE_LATENCY_LOG = 2148,
    IDM_MOUSE_OPEN_LATENCY_LOG = 2149
};

class WheelDeltaAccumulator {
public:
    static constexpr int kWheelDeltaPerNotch = WHEEL_DELTA;
    static constexpr int kDefaultStepPerNotch = 5;

    int Accumulate(int rawWheelDelta, int stepPerNotch = kDefaultStepPerNotch) noexcept {
        if (rawWheelDelta == 0 || stepPerNotch <= 0) {
            return 0;
        }
        if ((rawWheelDelta > 0 && remainder_ < 0) || (rawWheelDelta < 0 && remainder_ > 0)) {
            remainder_ = 0;
        }
        remainder_ += rawWheelDelta;
        const int notches = remainder_ / kWheelDeltaPerNotch;
        remainder_ %= kWheelDeltaPerNotch;
        return notches * stepPerNotch;
    }

    void Reset() noexcept { remainder_ = 0; }
    int Remainder() const noexcept { return remainder_; }

private:
    int remainder_ = 0;
};

class TrayIcon {
public:
    static constexpr UINT_PTR kHoverCheckTimerId = 2001;
    static constexpr UINT kHoverCheckIntervalMs = 100;

    struct Callbacks {
        std::function<void()> onLeftClick;
        std::function<void(UINT menuId)> onMenuCommand;
        std::function<void(int brightnessDelta)> onMouseWheel;
        std::function<bool(POINT screenPt)> canInterceptWheelAt;
        std::function<bool()> isStartupEnabled;
        std::function<bool()> acquireExternalHoverHook;
        std::function<void()> releaseExternalHoverHook;
        std::function<bool()> isExternalHoverHookActive;
    };

    TrayIcon() = default;
    ~TrayIcon();

    TrayIcon(const TrayIcon&) = delete;
    TrayIcon& operator=(const TrayIcon&) = delete;

    bool Initialize(HINSTANCE hInst, HWND hwnd, Callbacks callbacks);
    void Shutdown();

    bool ReAdd();
    void UpdateThemeIcon();
    void UpdateTooltip(const std::wstring& tip);

    bool HandleTrayMessage(WPARAM wParam, LPARAM lParam, const AppConfig& cfg, bool startupEnabled);
    bool HandleTaskbarCreated(UINT msg);
    bool HandleTimer(WPARAM timerId);
    void HandleWheelMessage(WPARAM wParam, int stepOverride = 0);
    void SetWheelStep(int step) noexcept;
    int WheelStep() const noexcept { return wheelStep_; }
    void HandleHoverCheckMessage();
    bool HandleRawInput(LPARAM lParam);
    bool HandleRawMouseData(
        const RAWMOUSE& mouse,
        POINT cursorPt,
        bool foregroundHigherIntegrity,
        bool checkTrayWindow = true);
    bool GetIconRect(RECT& outRect) const;

    bool IsHoverTracking() const noexcept { return hoverActive_; }
    bool HasHoverHook() const {
        return hoverHook_ != nullptr ||
               (callbacks_.isExternalHoverHookActive && callbacks_.isExternalHoverHookActive());
    }
    bool IsRawMouseSinkActive() const noexcept { return rawMouseSinkActive_; }
    bool IsInContextMenuForTest() const noexcept { return inContextMenu_; }
    bool ShouldInterceptWheelAt(POINT screenPt) const;
    bool HandleLowLevelMouseEvent(int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms);
    bool ActivateHoverForTest(RECT iconRect, bool usingFallback = false);
    void DisableHoverHookForTest() noexcept;
    static bool IsNonTrayExplorerClass(const wchar_t* className) noexcept;
    UINT TaskbarCreatedMessage() const noexcept { return taskbarCreatedMsg_; }

private:
    static LRESULT CALLBACK LowLevelMouseProc(int nCode, WPARAM wParam, LPARAM lParam);

    HICON LoadThemedIcon() const;
    void ShowContextMenu(POINT pt, const AppConfig& cfg, bool startupEnabled);
    void OnTrayMouseMove();
    bool IsCursorOverTrayWindow(POINT pt) const noexcept;
    bool EnsureHoverHook();
    bool EnsureRawMouseSink() noexcept;
    void StopRawMouseSink() noexcept;
    void StopHoverTracking() noexcept;

    static TrayIcon* s_hookInstance;

    HINSTANCE hInst_ = nullptr;
    HWND hwnd_ = nullptr;
    HICON hIcon_ = nullptr;
    HHOOK hoverHook_ = nullptr;
    UINT taskbarCreatedMsg_ = 0;
    Callbacks callbacks_;
    bool added_ = false;
    bool version4_ = false;
    bool hoverActive_ = false;
    bool hoverTimerActive_ = false;
    bool hoverCheckPosted_ = false;
    bool usingFallbackRect_ = false;
    bool rawMouseSinkActive_ = false;
    bool inContextMenu_ = false;
    RECT hoverIconRect_{};
    uint64_t lastRectQueryMs_ = 0;
    int wheelStep_ = WheelDeltaAccumulator::kDefaultStepPerNotch;
    WheelDeltaAccumulator wheelAccumulator_;
    static constexpr UINT kTrayIconId = 1;
};

} // namespace luma
