#include "ui/tray_icon.h"

#include "core/elevation.h"
#include "input/mouse_chord.h"
#include "resource.h"
#include "ui/theme_utils.h"

#include <windowsx.h>

#include <algorithm>
#include <iterator>
#include <vector>

namespace luma {

TrayIcon* TrayIcon::s_hookInstance = nullptr;

TrayIcon::~TrayIcon() {
    Shutdown();
}

bool TrayIcon::Initialize(HINSTANCE hInst, HWND hwnd, Callbacks callbacks) {
    hInst_ = hInst;
    hwnd_ = hwnd;
    callbacks_ = std::move(callbacks);
    taskbarCreatedMsg_ = RegisterWindowMessageW(L"TaskbarCreated");
    AllowTrayMessagesAcrossUipi(hwnd_, taskbarCreatedMsg_);
    return ReAdd();
}

void TrayIcon::Shutdown() {
    if (inContextMenu_) {
        EndMenu();
    }
    StopHoverTracking();
    if (added_ && hwnd_) {
        NOTIFYICONDATAW nid{};
        nid.cbSize = sizeof(nid);
        nid.hWnd = hwnd_;
        nid.uID = kTrayIconId;
        Shell_NotifyIconW(NIM_DELETE, &nid);
        added_ = false;
    }
    if (hIcon_) {
        DestroyIcon(hIcon_);
        hIcon_ = nullptr;
    }
    hwnd_ = nullptr;
    hInst_ = nullptr;
    callbacks_ = {};
}

HICON TrayIcon::LoadThemedIcon() const {
    const UINT resId = SystemUsesLightTheme() ? IDI_ICON_DARK : IDI_ICON_LIGHT;
    const int cx = GetSystemMetrics(SM_CXSMICON);
    const int cy = GetSystemMetrics(SM_CYSMICON);
    HICON icon = reinterpret_cast<HICON>(LoadImageW(
        hInst_,
        MAKEINTRESOURCEW(resId),
        IMAGE_ICON,
        cx > 0 ? cx : 16,
        cy > 0 ? cy : 16,
        LR_DEFAULTCOLOR));
    if (!icon) {
        icon = LoadIconW(hInst_, MAKEINTRESOURCEW(resId));
    }
    return icon;
}

bool TrayIcon::ReAdd() {
    if (!hwnd_ || !hInst_) return false;
    StopHoverTracking();
    AllowTrayMessagesAcrossUipi(hwnd_, taskbarCreatedMsg_);

    if (hIcon_) {
        DestroyIcon(hIcon_);
        hIcon_ = nullptr;
    }
    hIcon_ = LoadThemedIcon();

    NOTIFYICONDATAW nid{};
    nid.cbSize = sizeof(nid);
    nid.hWnd = hwnd_;
    nid.uID = kTrayIconId;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = hIcon_;
    wcsncpy_s(nid.szTip, L"LumaTray — Brightness Control", _TRUNCATE);

    if (!Shell_NotifyIconW(NIM_ADD, &nid)) {
        return false;
    }

    nid.uVersion = NOTIFYICON_VERSION_4;
    version4_ = (Shell_NotifyIconW(NIM_SETVERSION, &nid) == TRUE);
    added_ = true;
    return true;
}

void TrayIcon::UpdateThemeIcon() {
    if (!added_ || !hwnd_) return;
    HICON newIcon = LoadThemedIcon();
    if (!newIcon) return;

    if (hIcon_) {
        DestroyIcon(hIcon_);
    }
    hIcon_ = newIcon;

    NOTIFYICONDATAW nid{};
    nid.cbSize = sizeof(nid);
    nid.hWnd = hwnd_;
    nid.uID = kTrayIconId;
    nid.uFlags = NIF_ICON | NIF_SHOWTIP;
    nid.hIcon = hIcon_;
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

void TrayIcon::UpdateTooltip(const std::wstring& tip) {
    if (!added_ || !hwnd_) return;
    NOTIFYICONDATAW nid{};
    nid.cbSize = sizeof(nid);
    nid.hWnd = hwnd_;
    nid.uID = kTrayIconId;
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;
    wcsncpy_s(nid.szTip, tip.c_str(), _TRUNCATE);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

bool TrayIcon::GetIconRect(RECT& outRect) const {
    if (!hwnd_ || !added_) return false;
    NOTIFYICONIDENTIFIER nii{};
    nii.cbSize = sizeof(nii);
    nii.hWnd = hwnd_;
    nii.uID = kTrayIconId;
    return SUCCEEDED(Shell_NotifyIconGetRect(&nii, &outRect));
}

bool TrayIcon::HandleTaskbarCreated(UINT msg) {
    if (taskbarCreatedMsg_ != 0 && msg == taskbarCreatedMsg_) {
        StopHoverTracking();
        added_ = false;
        return ReAdd();
    }
    return false;
}

bool TrayIcon::HandleTrayMessage(WPARAM wParam, LPARAM lParam, const AppConfig& cfg, bool startupEnabled) {
    const UINT evt = version4_ ? LOWORD(lParam) : static_cast<UINT>(lParam);
    switch (evt) {
        case WM_MOUSEMOVE:
            OnTrayMouseMove();
            return true;

        case NIN_SELECT:
        case NIN_KEYSELECT:
            if (callbacks_.onLeftClick) {
                callbacks_.onLeftClick();
            }
            return true;

        case WM_LBUTTONUP:
            if (!version4_ && callbacks_.onLeftClick) {
                callbacks_.onLeftClick();
            }
            return true;

        case WM_CONTEXTMENU: {
            if (inContextMenu_) {
                return true;
            }
            POINT pt{};
            pt.x = GET_X_LPARAM(wParam);
            pt.y = GET_Y_LPARAM(wParam);
            if (pt.x == 0 && pt.y == 0) {
                GetCursorPos(&pt);
            }
            const bool effectiveStartup = callbacks_.isStartupEnabled ? callbacks_.isStartupEnabled() : startupEnabled;
            ShowContextMenu(pt, cfg, effectiveStartup);
            return true;
        }

        case WM_RBUTTONUP: {
            if (!version4_ && !inContextMenu_) {
                POINT pt{};
                GetCursorPos(&pt);
                const bool effectiveStartup = callbacks_.isStartupEnabled ? callbacks_.isStartupEnabled() : startupEnabled;
                ShowContextMenu(pt, cfg, effectiveStartup);
            }
            return true;
        }
        default:
            return false;
    }
}

bool TrayIcon::HandleTimer(WPARAM timerId) {
    if (timerId != kHoverCheckTimerId) {
        return false;
    }
    if (!hoverActive_ || !added_ || !hwnd_ || inContextMenu_) {
        StopHoverTracking();
        return true;
    }

    POINT pt{};
    if (!GetCursorPos(&pt)) {
        StopHoverTracking();
        return true;
    }

    RECT rect{};
    if (GetIconRect(rect) && !IsRectEmpty(&rect)) {
        hoverIconRect_ = rect;
        usingFallbackRect_ = false;
        lastRectQueryMs_ = GetTickCount64();
    } else if (!usingFallbackRect_) {
        StopHoverTracking();
        return true;
    }

    if (!PtInRect(&hoverIconRect_, pt)) {
        StopHoverTracking();
        return true;
    }

    if (callbacks_.canInterceptWheelAt && !callbacks_.canInterceptWheelAt(pt)) {
        StopHoverTracking();
        return true;
    }

    if (!IsCursorOverTrayWindow(pt)) {
        StopHoverTracking();
        return true;
    }

    return true;
}

void TrayIcon::SetWheelStep(int step) noexcept {
    wheelStep_ = std::clamp(step, 1, 50);
}

void TrayIcon::HandleWheelMessage(WPARAM wParam, int stepOverride) {
    const int rawDelta = GET_WHEEL_DELTA_WPARAM(wParam);
    const int effectiveStep = (stepOverride > 0) ? std::clamp(stepOverride, 1, 50) : wheelStep_;
    const int brightnessDelta = wheelAccumulator_.Accumulate(rawDelta, effectiveStep);
    if (brightnessDelta != 0 && callbacks_.onMouseWheel) {
        callbacks_.onMouseWheel(brightnessDelta);
    }
}

void TrayIcon::HandleHoverCheckMessage() {
    hoverCheckPosted_ = false;
    if (!hoverActive_ || !added_ || !hwnd_ || inContextMenu_) {
        StopHoverTracking();
        return;
    }

    POINT pt{};
    if (!GetCursorPos(&pt) || !ShouldInterceptWheelAt(pt) || !IsCursorOverTrayWindow(pt)) {
        StopHoverTracking();
    }
}

bool TrayIcon::HandleRawMouseData(
    const RAWMOUSE& mouse,
    POINT cursorPt,
    bool foregroundHigherIntegrity,
    bool checkTrayWindow)
{
    if (!hoverActive_ || inContextMenu_ || !added_) {
        return false;
    }
    if (HasHoverHook() && !foregroundHigherIntegrity) {
        return false;
    }
    if ((mouse.usButtonFlags & RI_MOUSE_WHEEL) == 0) {
        return false;
    }
    const int wheelDelta = static_cast<short>(mouse.usButtonData);
    if (wheelDelta == 0) {
        return false;
    }
    if (!ShouldInterceptWheelAt(cursorPt)) {
        return false;
    }
    if (checkTrayWindow && !IsCursorOverTrayWindow(cursorPt)) {
        return false;
    }
    HandleWheelMessage(MAKEWPARAM(0, static_cast<WORD>(static_cast<short>(wheelDelta))));
    return true;
}

bool TrayIcon::HandleRawInput(LPARAM lParam) {
    if (!hoverActive_ || inContextMenu_ || !added_ || !lParam) {
        return false;
    }

    RAWINPUT stackRaw{};
    std::vector<uint8_t> heapBuf;
    const RAWINPUT* raw = nullptr;

    UINT size = sizeof(stackRaw);
    const UINT copied = GetRawInputData(
        reinterpret_cast<HRAWINPUT>(lParam),
        RID_INPUT,
        &stackRaw,
        &size,
        sizeof(RAWINPUTHEADER));
    if (copied != static_cast<UINT>(-1)) {
        if (copied < sizeof(RAWINPUTHEADER)) {
            return false;
        }
        raw = &stackRaw;
    } else {
        if (GetLastError() != ERROR_INSUFFICIENT_BUFFER) {
            return false;
        }
        UINT requiredSize = 0;
        if (GetRawInputData(reinterpret_cast<HRAWINPUT>(lParam), RID_INPUT, nullptr, &requiredSize, sizeof(RAWINPUTHEADER)) != 0 ||
            requiredSize < sizeof(RAWINPUTHEADER)) {
            return false;
        }
        heapBuf.resize(requiredSize);
        if (GetRawInputData(reinterpret_cast<HRAWINPUT>(lParam), RID_INPUT, heapBuf.data(), &requiredSize, sizeof(RAWINPUTHEADER)) != requiredSize) {
            return false;
        }
        raw = reinterpret_cast<const RAWINPUT*>(heapBuf.data());
    }

    if (raw->header.dwType != RIM_TYPEMOUSE) {
        return false;
    }
    if ((raw->data.mouse.usButtonFlags & RI_MOUSE_WHEEL) == 0) {
        return false;
    }
    if (static_cast<short>(raw->data.mouse.usButtonData) == 0) {
        return false;
    }

    const bool hasHook = HasHoverHook();
    const bool higherIl = hasHook ? IsForegroundWindowHigherIntegrity() : false;
    if (hasHook && !higherIl) {
        return false;
    }

    POINT cursorPt{};
    if (!GetCursorPos(&cursorPt)) {
        return false;
    }
    return HandleRawMouseData(raw->data.mouse, cursorPt, higherIl, true);
}

bool TrayIcon::ShouldInterceptWheelAt(POINT screenPt) const {
    if (!hoverActive_ || inContextMenu_ || !added_) {
        return false;
    }
    if (!PtInRect(&hoverIconRect_, screenPt)) {
        return false;
    }
    if (callbacks_.canInterceptWheelAt && !callbacks_.canInterceptWheelAt(screenPt)) {
        return false;
    }
    return true;
}

bool TrayIcon::HandleLowLevelMouseEvent(int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms) {
    if (nCode != HC_ACTION || ms == nullptr || !hoverActive_ || inContextMenu_ || !added_) {
        return false;
    }
    if (wParam == WM_MOUSEWHEEL) {
        if (ShouldInterceptWheelAt(ms->pt)) {
            const int wheelDelta = static_cast<short>(HIWORD(ms->mouseData));
            if (wheelDelta != 0 && hwnd_ && IsWindow(hwnd_)) {
                PostMessageW(
                    hwnd_,
                    WM_APP_TRAY_WHEEL,
                    MAKEWPARAM(0, static_cast<WORD>(static_cast<short>(wheelDelta))),
                    0);
                return true;
            }
        }
        return false;
    }
    if (wParam == WM_MOUSEMOVE) {
        if (!ShouldInterceptWheelAt(ms->pt) && !hoverCheckPosted_ && hwnd_ && IsWindow(hwnd_)) {
            if (PostMessageW(hwnd_, WM_APP_TRAY_HOVER_CHECK, 0, 0)) {
                hoverCheckPosted_ = true;
            }
        }
    }
    return false;
}

LRESULT CALLBACK TrayIcon::LowLevelMouseProc(int nCode, WPARAM wParam, LPARAM lParam) {
    if (nCode == HC_ACTION && s_hookInstance != nullptr) {
        const auto* ms = reinterpret_cast<const MSLLHOOKSTRUCT*>(lParam);
        if (s_hookInstance->HandleLowLevelMouseEvent(nCode, wParam, ms)) {
            return 1;
        }
    }
    return CallNextHookEx(nullptr, nCode, wParam, lParam);
}

bool TrayIcon::IsNonTrayExplorerClass(const wchar_t* className) noexcept {
    if (!className || className[0] == L'\0') {
        return false;
    }
    return lstrcmpiW(className, L"Progman") == 0 ||
           lstrcmpiW(className, L"WorkerW") == 0 ||
           lstrcmpiW(className, L"CabinetWClass") == 0 ||
           lstrcmpiW(className, L"ExploreWClass") == 0 ||
           lstrcmpiW(className, L"#32768") == 0 ||
           lstrcmpiW(className, L"#32770") == 0 ||
           lstrcmpiW(className, L"OperationStatusWindow") == 0 ||
           lstrcmpiW(className, L"TaskListThumbnailWnd") == 0 ||
           lstrcmpiW(className, L"MultitaskingViewFrame") == 0;
}

bool TrayIcon::IsCursorOverTrayWindow(POINT pt) const noexcept {
    HWND taskbar = FindWindowW(L"Shell_TrayWnd", nullptr);
    if (!taskbar) {
        return true;
    }

    HWND wndAtPt = WindowFromPoint(pt);
    if (!wndAtPt) {
        return false;
    }
    HWND root = GetAncestor(wndAtPt, GA_ROOT);
    if (!root) {
        root = wndAtPt;
    }

    DWORD taskbarPid = 0;
    DWORD rootPid = 0;
    GetWindowThreadProcessId(taskbar, &taskbarPid);
    GetWindowThreadProcessId(root, &rootPid);
    if (taskbarPid == 0 || rootPid != taskbarPid) {
        return false;
    }

    wchar_t cls[128]{};
    if (GetClassNameW(root, cls, static_cast<int>(std::size(cls))) > 0 && IsNonTrayExplorerClass(cls)) {
        return false;
    }
    return true;
}

void TrayIcon::OnTrayMouseMove() {
    if (!added_ || !hwnd_ || inContextMenu_) {
        return;
    }

    POINT cursorPt{};
    if (!GetCursorPos(&cursorPt)) {
        return;
    }

    const uint64_t now = GetTickCount64();
    if (!hoverActive_ || usingFallbackRect_ || !PtInRect(&hoverIconRect_, cursorPt) || (now - lastRectQueryMs_ >= 250)) {
        RECT rect{};
        const bool hasRect = GetIconRect(rect) && !IsRectEmpty(&rect);
        lastRectQueryMs_ = now;
        if (hasRect) {
            if (!PtInRect(&rect, cursorPt)) {
                StopHoverTracking();
                return;
            }
            hoverIconRect_ = rect;
            usingFallbackRect_ = false;
        } else {
            const UINT dpi = (hwnd_ && IsWindow(hwnd_)) ? GetDpiForWindow(hwnd_) : 96;
            const int scaledHalf = MulDiv(16, static_cast<int>(dpi > 0 ? dpi : 96), 96);
            const int half = std::max(16, std::max(scaledHalf, GetSystemMetrics(SM_CXSMICON)));
            hoverIconRect_ = RECT{cursorPt.x - half, cursorPt.y - half, cursorPt.x + half, cursorPt.y + half};
            usingFallbackRect_ = true;
        }
    }

    if (callbacks_.canInterceptWheelAt && !callbacks_.canInterceptWheelAt(cursorPt)) {
        StopHoverTracking();
        return;
    }

    if (!IsCursorOverTrayWindow(cursorPt)) {
        StopHoverTracking();
        return;
    }

    hoverActive_ = true;
    const bool hasHook = EnsureHoverHook();
    const bool hasRawSink = EnsureRawMouseSink();
    if (!hasHook && !hasRawSink) {
        StopHoverTracking();
        return;
    }

    if (!hoverTimerActive_) {
        if (SetTimer(hwnd_, kHoverCheckTimerId, kHoverCheckIntervalMs, nullptr) != 0) {
            hoverTimerActive_ = true;
        }
    }
}

bool TrayIcon::ActivateHoverForTest(RECT iconRect, bool usingFallback) {
    if (!hwnd_ || IsRectEmpty(&iconRect)) {
        return false;
    }
    StopHoverTracking();
    added_ = true;
    hoverIconRect_ = iconRect;
    usingFallbackRect_ = usingFallback;
    lastRectQueryMs_ = GetTickCount64();
    hoverActive_ = true;
    const bool hasHook = EnsureHoverHook();
    const bool hasRawSink = EnsureRawMouseSink();
    if (!hasHook && !hasRawSink) {
        StopHoverTracking();
        return false;
    }
    if (SetTimer(hwnd_, kHoverCheckTimerId, kHoverCheckIntervalMs, nullptr) != 0) {
        hoverTimerActive_ = true;
    }
    return true;
}

void TrayIcon::DisableHoverHookForTest() noexcept {
    if (hoverHook_) {
        UnhookWindowsHookEx(hoverHook_);
        hoverHook_ = nullptr;
    }
    if (s_hookInstance == this) {
        s_hookInstance = nullptr;
    }
}

bool TrayIcon::EnsureHoverHook() {
    if (callbacks_.acquireExternalHoverHook) {
        return callbacks_.acquireExternalHoverHook();
    }
    if (hoverHook_) {
        return true;
    }
    if (s_hookInstance != nullptr && s_hookInstance != this) {
        s_hookInstance->StopHoverTracking();
    }
    s_hookInstance = this;
    HMODULE mod = hInst_ ? hInst_ : GetModuleHandleW(nullptr);
    hoverHook_ = SetWindowsHookExW(WH_MOUSE_LL, TrayIcon::LowLevelMouseProc, mod, 0);
    if (!hoverHook_) {
        if (s_hookInstance == this) {
            s_hookInstance = nullptr;
        }
        return false;
    }
    return true;
}

bool TrayIcon::EnsureRawMouseSink() noexcept {
    if (rawMouseSinkActive_) {
        return true;
    }
    if (!hwnd_) {
        return false;
    }
    RAWINPUTDEVICE rid{};
    rid.usUsagePage = 0x01;
    rid.usUsage = 0x02;
    rid.dwFlags = RIDEV_INPUTSINK;
    rid.hwndTarget = hwnd_;
    if (!RegisterRawInputDevices(&rid, 1, sizeof(rid))) {
        return false;
    }
    rawMouseSinkActive_ = true;
    return true;
}

void TrayIcon::StopRawMouseSink() noexcept {
    if (!rawMouseSinkActive_) {
        return;
    }
    RAWINPUTDEVICE rid{};
    rid.usUsagePage = 0x01;
    rid.usUsage = 0x02;
    rid.dwFlags = RIDEV_REMOVE;
    rid.hwndTarget = nullptr;
    RegisterRawInputDevices(&rid, 1, sizeof(rid));
    rawMouseSinkActive_ = false;
}

void TrayIcon::StopHoverTracking() noexcept {
    hoverActive_ = false;
    hoverCheckPosted_ = false;
    usingFallbackRect_ = false;
    hoverIconRect_ = {};
    wheelAccumulator_.Reset();
    if (hoverTimerActive_ && hwnd_ && IsWindow(hwnd_)) {
        KillTimer(hwnd_, kHoverCheckTimerId);
    }
    hoverTimerActive_ = false;
    StopRawMouseSink();
    if (callbacks_.releaseExternalHoverHook) {
        try {
            callbacks_.releaseExternalHoverHook();
        } catch (...) {
            OutputDebugStringW(L"LumaTray: releaseExternalHoverHook threw during StopHoverTracking.\n");
        }
    }
    if (hoverHook_) {
        UnhookWindowsHookEx(hoverHook_);
        hoverHook_ = nullptr;
    }
    if (s_hookInstance == this) {
        s_hookInstance = nullptr;
    }
}

void TrayIcon::ShowContextMenu(POINT pt, const AppConfig& cfg, bool startupEnabled) {
    if (inContextMenu_ || !hwnd_ || !IsWindow(hwnd_)) {
        return;
    }
    HMENU menu = CreatePopupMenu();
    if (!menu) return;

    inContextMenu_ = true;
    StopHoverTracking();

    HMENU syncSub = CreatePopupMenu();
    AppendMenuW(syncSub, MF_STRING | (cfg.syncMode == SyncMode::Absolute ? MF_CHECKED : 0),
                IDM_MODE_ABSOLUTE, L"Absolute (Sync % to Internal)");
    AppendMenuW(syncSub, MF_STRING | (cfg.syncMode == SyncMode::Relative ? MF_CHECKED : 0),
                IDM_MODE_RELATIVE, L"Relative (Keep Offsets)");

    AppendMenuW(menu, MF_POPUP, reinterpret_cast<UINT_PTR>(syncSub), L"Sync Mode");
    AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);

    const MouseShortcutBinding* brightBinding = FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Brightness);
    const MouseShortcutBinding* volBinding = FindPrimaryBindingForTarget(cfg.mouseShortcuts, MouseChordTarget::Volume);

    auto buildTriggerSubmenu = [](const MouseShortcutBinding* binding,
                                  UINT idNone,
                                  UINT idX1,
                                  UINT idX2,
                                  UINT idMiddle,
                                  UINT idRight,
                                  UINT idWheelOnly,
                                  UINT idModCtrl,
                                  UINT idModAlt,
                                  UINT idModShift,
                                  UINT idModWin) -> HMENU {
        HMENU sub = CreatePopupMenu();
        if (!sub) return nullptr;
        const bool hasBinding = (binding != nullptr);
        const MouseButtonTrigger activeBtn = hasBinding ? binding->button : MouseButtonTrigger::None;
        const uint8_t activeMods = hasBinding ? binding->modifiers : MouseMod_None;

        AppendMenuW(sub, MF_STRING | (!hasBinding ? MF_CHECKED : 0), idNone, L"Disabled");
        AppendMenuW(sub, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(sub, MF_STRING | (hasBinding && activeBtn == MouseButtonTrigger::XButton1 ? MF_CHECKED : 0),
                    idX1, L"Mouse 4 (Back / X1)");
        AppendMenuW(sub, MF_STRING | (hasBinding && activeBtn == MouseButtonTrigger::XButton2 ? MF_CHECKED : 0),
                    idX2, L"Mouse 5 (Forward / X2)");
        AppendMenuW(sub, MF_STRING | (hasBinding && activeBtn == MouseButtonTrigger::Middle ? MF_CHECKED : 0),
                    idMiddle, L"Middle Button (Mouse 3)");
        AppendMenuW(sub, MF_STRING | (hasBinding && activeBtn == MouseButtonTrigger::Right ? MF_CHECKED : 0),
                    idRight, L"Right Button (Mouse 2)");
        AppendMenuW(sub, MF_STRING | (hasBinding && activeBtn == MouseButtonTrigger::None ? MF_CHECKED : 0),
                    idWheelOnly, L"Wheel Only (with Modifier)");
        AppendMenuW(sub, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(sub, MF_STRING | ((activeMods & MouseMod_Ctrl) ? MF_CHECKED : 0),
                    idModCtrl, L"Modifier: Ctrl");
        AppendMenuW(sub, MF_STRING | ((activeMods & MouseMod_Alt) ? MF_CHECKED : 0),
                    idModAlt, L"Modifier: Alt");
        AppendMenuW(sub, MF_STRING | ((activeMods & MouseMod_Shift) ? MF_CHECKED : 0),
                    idModShift, L"Modifier: Shift");
        AppendMenuW(sub, MF_STRING | ((activeMods & MouseMod_Win) ? MF_CHECKED : 0),
                    idModWin, L"Modifier: Win");
        return sub;
    };

    auto buildStepSubmenu = [](int currentStep,
                               UINT id1,
                               UINT id2,
                               UINT id3,
                               UINT id5,
                               UINT id10,
                               UINT id15,
                               UINT id20,
                               UINT idInc,
                               UINT idDec,
                               UINT idInc5,
                               UINT idDec5) -> HMENU {
        HMENU sub = CreatePopupMenu();
        if (!sub) return nullptr;
        struct Preset {
            int step;
            UINT id;
            const wchar_t* label;
        };
        const Preset presets[] = {
            {1,  id1,  L"1% per notch"},
            {2,  id2,  L"2% per notch"},
            {3,  id3,  L"3% per notch"},
            {5,  id5,  L"5% per notch"},
            {10, id10, L"10% per notch"},
            {15, id15, L"15% per notch"},
            {20, id20, L"20% per notch"},
        };
        bool matchedPreset = false;
        for (const auto& p : presets) {
            const bool checked = (currentStep == p.step);
            if (checked) matchedPreset = true;
            AppendMenuW(sub, MF_STRING | (checked ? MF_CHECKED : 0), p.id, p.label);
        }
        if (!matchedPreset) {
            const std::wstring customStepLabel = std::to_wstring(currentStep) + L"% per notch (Custom)";
            AppendMenuW(sub, MF_STRING | MF_CHECKED | MF_GRAYED, 0, customStepLabel.c_str());
        }
        AppendMenuW(sub, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(sub, MF_STRING | (currentStep >= 50 ? MF_GRAYED : 0), idInc, L"+1% (Increase)");
        AppendMenuW(sub, MF_STRING | (currentStep <= 1 ? MF_GRAYED : 0), idDec, L"-1% (Decrease)");
        AppendMenuW(sub, MF_STRING | (currentStep >= 50 ? MF_GRAYED : 0), idInc5, L"+5%");
        AppendMenuW(sub, MF_STRING | (currentStep <= 1 ? MF_GRAYED : 0), idDec5, L"-5%");
        return sub;
    };

    HMENU mouseSub = CreatePopupMenu();
    if (mouseSub) {
        HMENU brightBtnSub = buildTriggerSubmenu(
            brightBinding,
            IDM_MOUSE_BRIGHTNESS_NONE,
            IDM_MOUSE_BRIGHTNESS_X1,
            IDM_MOUSE_BRIGHTNESS_X2,
            IDM_MOUSE_BRIGHTNESS_MIDDLE,
            IDM_MOUSE_BRIGHTNESS_RIGHT,
            IDM_MOUSE_BRIGHTNESS_WHEEL,
            IDM_MOUSE_BRIGHTNESS_MOD_CTRL,
            IDM_MOUSE_BRIGHTNESS_MOD_ALT,
            IDM_MOUSE_BRIGHTNESS_MOD_SHIFT,
            IDM_MOUSE_BRIGHTNESS_MOD_WIN);
        const std::wstring brightLabel =
            L"Brightness Trigger: " + (brightBinding ? FormatMouseTriggerDisplay(*brightBinding) : std::wstring(L"Disabled"));
        if (brightBtnSub) {
            AppendMenuW(mouseSub, MF_POPUP, reinterpret_cast<UINT_PTR>(brightBtnSub), brightLabel.c_str());
        }

        HMENU volBtnSub = buildTriggerSubmenu(
            volBinding,
            IDM_MOUSE_VOLUME_NONE,
            IDM_MOUSE_VOLUME_X1,
            IDM_MOUSE_VOLUME_X2,
            IDM_MOUSE_VOLUME_MIDDLE,
            IDM_MOUSE_VOLUME_RIGHT,
            IDM_MOUSE_VOLUME_WHEEL,
            IDM_MOUSE_VOLUME_MOD_CTRL,
            IDM_MOUSE_VOLUME_MOD_ALT,
            IDM_MOUSE_VOLUME_MOD_SHIFT,
            IDM_MOUSE_VOLUME_MOD_WIN);
        const std::wstring volLabel =
            L"Volume Trigger: " + (volBinding ? FormatMouseTriggerDisplay(*volBinding) : std::wstring(L"Disabled"));
        if (volBtnSub) {
            AppendMenuW(mouseSub, MF_POPUP, reinterpret_cast<UINT_PTR>(volBtnSub), volLabel.c_str());
        }

        AppendMenuW(mouseSub, MF_SEPARATOR, 0, nullptr);

        const int brightStep = GetEffectiveTargetStep(cfg, MouseChordTarget::Brightness);
        HMENU brightStepSub = buildStepSubmenu(
            brightStep,
            IDM_MOUSE_BRIGHTNESS_STEP_1,
            IDM_MOUSE_BRIGHTNESS_STEP_2,
            IDM_MOUSE_BRIGHTNESS_STEP_3,
            IDM_MOUSE_BRIGHTNESS_STEP_5,
            IDM_MOUSE_BRIGHTNESS_STEP_10,
            IDM_MOUSE_BRIGHTNESS_STEP_15,
            IDM_MOUSE_BRIGHTNESS_STEP_20,
            IDM_MOUSE_BRIGHTNESS_STEP_INC,
            IDM_MOUSE_BRIGHTNESS_STEP_DEC,
            IDM_MOUSE_BRIGHTNESS_STEP_INC5,
            IDM_MOUSE_BRIGHTNESS_STEP_DEC5);
        const std::wstring brightStepLabel = L"Brightness Step: " + std::to_wstring(brightStep) + L"%";
        if (brightStepSub) {
            AppendMenuW(mouseSub, MF_POPUP, reinterpret_cast<UINT_PTR>(brightStepSub), brightStepLabel.c_str());
        }

        const int volStep = GetEffectiveTargetStep(cfg, MouseChordTarget::Volume);
        HMENU volStepSub = buildStepSubmenu(
            volStep,
            IDM_MOUSE_VOLUME_STEP_1,
            IDM_MOUSE_VOLUME_STEP_2,
            IDM_MOUSE_VOLUME_STEP_3,
            IDM_MOUSE_VOLUME_STEP_5,
            IDM_MOUSE_VOLUME_STEP_10,
            IDM_MOUSE_VOLUME_STEP_15,
            IDM_MOUSE_VOLUME_STEP_20,
            IDM_MOUSE_VOLUME_STEP_INC,
            IDM_MOUSE_VOLUME_STEP_DEC,
            IDM_MOUSE_VOLUME_STEP_INC5,
            IDM_MOUSE_VOLUME_STEP_DEC5);
        const std::wstring volStepLabel = L"Volume Step: " + std::to_wstring(volStep) + L"%";
        if (volStepSub) {
            AppendMenuW(mouseSub, MF_POPUP, reinterpret_cast<UINT_PTR>(volStepSub), volStepLabel.c_str());
        }

        AppendMenuW(mouseSub, MF_SEPARATOR, 0, nullptr);
        AppendMenuW(mouseSub, MF_STRING | ((brightBinding || volBinding) ? 0 : MF_GRAYED),
                    IDM_MOUSE_SWAP_TARGETS, L"Swap Brightness && Volume");
        AppendMenuW(mouseSub,
                    MF_STRING | (brightBinding && brightBinding->invert ? MF_CHECKED : 0) | (brightBinding ? 0 : MF_GRAYED),
                    IDM_MOUSE_INVERT_BRIGHTNESS, L"Invert Brightness Scroll");
        AppendMenuW(mouseSub,
                    MF_STRING | (volBinding && volBinding->invert ? MF_CHECKED : 0) | (volBinding ? 0 : MF_GRAYED),
                    IDM_MOUSE_INVERT_VOLUME, L"Invert Volume Scroll");

        AppendMenuW(mouseSub, MF_SEPARATOR, 0, nullptr);
        HMENU btnModeSub = CreatePopupMenu();
        if (btnModeSub) {
            AppendMenuW(btnModeSub,
                        MF_STRING | (cfg.mouseButtonMode == MouseButtonMode::Auto ? MF_CHECKED : 0),
                        IDM_MOUSE_BTN_MODE_AUTO,
                        L"Auto (Defer Desktop, Pass-Through Games)");
            AppendMenuW(btnModeSub,
                        MF_STRING | (cfg.mouseButtonMode == MouseButtonMode::AlwaysDefer ? MF_CHECKED : 0),
                        IDM_MOUSE_BTN_MODE_DEFER,
                        L"Always Defer Until Release");
            AppendMenuW(btnModeSub,
                        MF_STRING | (cfg.mouseButtonMode == MouseButtonMode::AlwaysPassThrough ? MF_CHECKED : 0),
                        IDM_MOUSE_BTN_MODE_PASSTHROUGH,
                        L"Always Pass-Through (0ms)");

            const wchar_t* modeTag = L"Auto";
            if (cfg.mouseButtonMode == MouseButtonMode::AlwaysDefer) {
                modeTag = L"Always Defer";
            } else if (cfg.mouseButtonMode == MouseButtonMode::AlwaysPassThrough) {
                modeTag = L"Pass-Through";
            }
            const std::wstring btnModeLabel = std::wstring(L"Click Behavior (Mouse 4/5): ") + modeTag;
            AppendMenuW(mouseSub, MF_POPUP, reinterpret_cast<UINT_PTR>(btnModeSub), btnModeLabel.c_str());
        }

        AppendMenuW(mouseSub, MF_STRING | (cfg.mouseLatencyLog ? MF_CHECKED : 0),
                    IDM_MOUSE_TOGGLE_LATENCY_LOG, L"Log Tap Latency (QPC)");
        AppendMenuW(mouseSub, MF_STRING, IDM_MOUSE_OPEN_LATENCY_LOG, L"Open Mouse Latency Log...");

        AppendMenuW(menu, MF_POPUP, reinterpret_cast<UINT_PTR>(mouseSub), L"Mouse + Wheel Shortcuts");
    }

    AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(menu, MF_STRING | (cfg.showOsd ? MF_CHECKED : 0),
                IDM_TOGGLE_OSD, L"Show OSD on Shortcuts");
    AppendMenuW(menu, MF_STRING | (cfg.hidInspector ? MF_CHECKED : 0),
                IDM_TOGGLE_INSPECTOR, L"HID Inspector (Log Input)");
    AppendMenuW(menu, MF_STRING, IDM_OPEN_INSPECTOR_LOG, L"Open HID Inspector Log...");
    AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(menu, MF_STRING, IDM_REFRESH_MONITORS, L"Refresh Monitors");
    AppendMenuW(menu, MF_STRING, IDM_OPEN_CONFIG, L"Open config.ini...");
    AppendMenuW(menu, MF_STRING, IDM_RELOAD_CONFIG, L"Reload config.ini");
    AppendMenuW(menu, MF_STRING | (startupEnabled ? MF_CHECKED : 0),
                IDM_TOGGLE_STARTUP, L"Run at Windows Startup");
    if (IsProcessElevated()) {
        AppendMenuW(menu, MF_STRING | MF_CHECKED | MF_GRAYED, IDM_RUN_AS_ADMIN, L"Running as Administrator");
    } else {
        AppendMenuW(menu, MF_STRING, IDM_RUN_AS_ADMIN, L"Run as Administrator");
    }
    AppendMenuW(menu, MF_SEPARATOR, 0, nullptr);
    AppendMenuW(menu, MF_STRING, IDM_EXIT, L"Exit");

    SetForegroundWindow(hwnd_);
    const UINT cmd = TrackPopupMenuEx(
        menu,
        TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
        pt.x,
        pt.y,
        hwnd_,
        nullptr);
    if (hwnd_ && IsWindow(hwnd_)) {
        PostMessageW(hwnd_, WM_NULL, 0, 0);
    }

    DestroyMenu(menu);
    inContextMenu_ = false;

    if (cmd != 0 && hwnd_ && callbacks_.onMenuCommand) {
        callbacks_.onMenuCommand(cmd);
    }
}

} // namespace luma
