#include "audio/audio_controller.h"
#include "core/com_utils.h"
#include "core/config.h"
#include "core/elevation.h"
#include "core/sync_engine.h"
#include "core/types.h"
#include "display/monitor_manager.h"
#include "input/hid_listener.h"
#include "input/mouse_chord.h"
#include "input/power_listener.h"
#include "resource.h"
#include "ui/flyout_window.h"
#include "ui/osd_window.h"
#include "ui/startup.h"
#include "ui/tray_icon.h"

#include <shellapi.h>

#include <algorithm>
#include <filesystem>
#include <fstream>
#include <functional>
#include <memory>
#include <string>

namespace luma {
namespace {

constexpr const wchar_t* kMutexName = L"Local\\LumaTray_SingleInstance_Mutex";
constexpr const wchar_t* kHostClassName = L"LumaTray_HostWindow";
constexpr UINT_PTR kRefreshDebounceTimerId = 4001;

class AppController {
public:
    ~AppController() {
        Shutdown();
    }

    void SetElevateCallback(std::function<bool()> cb) {
        onRequestElevate_ = std::move(cb);
    }

    bool Initialize(HINSTANCE hInst) {
        hInst_ = hInst;
        config_ = ConfigManager::LoadOrCreateDefault();
        syncEngine_ = std::make_unique<SyncEngine>(config_);

        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = AppController::HostWndProc;
        wc.hInstance = hInst_;
        wc.hIcon = LoadIconW(hInst_, MAKEINTRESOURCEW(IDI_APP_ICON));
        wc.lpszClassName = kHostClassName;
        if (RegisterClassExW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
            return false;
        }

        // Top-level invisible window (must NOT be HWND_MESSAGE to receive WM_POWERBROADCAST & TaskbarCreated)
        hostHwnd_ = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            kHostClassName,
            L"LumaTrayHost",
            WS_POPUP,
            0, 0, 0, 0,
            nullptr,
            nullptr,
            hInst_,
            this);
        if (!hostHwnd_) return false;

        FlyoutWindow::Callbacks flyoutCb{};
        flyoutCb.onSetMonitorBrightness = [this](const std::wstring& id, int val) {
            auto res = syncEngine_->SetMonitorBrightness(id, val, GetTickCount64());
            monitorManager_.EnqueueWrites(res.writes);
            flyout_.UpdateData(syncEngine_->Monitors(), config_);
        };
        flyoutCb.onSyncAll = [this]() {
            int target = 50;
            const auto& mons = syncEngine_->Monitors();
            bool foundInternal = false;
            int sum = 0, cnt = 0;
            for (const auto& m : mons) {
                if (!m.supportsBrightness) continue;
                if (m.isInternal) {
                    target = m.brightness;
                    foundInternal = true;
                    break;
                }
                sum += m.brightness;
                ++cnt;
            }
            if (!foundInternal && cnt > 0) {
                target = sum / cnt;
            }
            auto res = syncEngine_->SetAllBrightness(target, GetTickCount64());
            monitorManager_.EnqueueWrites(res.writes);
            flyout_.UpdateData(syncEngine_->Monitors(), config_);
        };
        flyoutCb.onToggleSyncMode = [this]() {
            SetSyncMode(config_.syncMode == SyncMode::Absolute ? SyncMode::Relative : SyncMode::Absolute);
        };
        flyoutCb.onRefreshMonitors = [this]() {
            ReloadConfigAndRefresh();
        };

        if (FAILED(D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, d2dFactory_.ReleaseAndGetAddressOf()))) {
            Shutdown();
            return false;
        }
        if (FAILED(DWriteCreateFactory(
                DWRITE_FACTORY_TYPE_SHARED,
                __uuidof(IDWriteFactory),
                reinterpret_cast<IUnknown**>(dwriteFactory_.ReleaseAndGetAddressOf())))) {
            Shutdown();
            return false;
        }

        if (!flyout_.Initialize(hInst_, std::move(flyoutCb), d2dFactory_.Get(), dwriteFactory_.Get()) ||
            !osd_.Initialize(hInst_, d2dFactory_.Get(), dwriteFactory_.Get())) {
            Shutdown();
            return false;
        }
        if (!audio_.Initialize(hostHwnd_)) {
            OutputDebugStringW(L"LumaTray: AudioController initialization failed; volume shortcuts unavailable.\n");
        }

        TrayIcon::Callbacks trayCb{};
        trayCb.onLeftClick = [this]() {
            ToggleFlyout();
        };
        trayCb.onMenuCommand = [this](UINT id) {
            HandleMenuCommand(id);
        };
        trayCb.onMouseWheel = [this](int brightnessDelta) {
            const uint64_t now = GetTickCount64();
            auto res = syncEngine_->AdjustBrightnessByDelta(brightnessDelta, now);
            if (!res.writes.empty()) {
                monitorManager_.EnqueueWrites(res.writes);
                flyout_.UpdateData(syncEngine_->Monitors(), config_);
            }
            if (res.shouldShowOsd && !flyout_.IsVisible() && res.osdBrightness >= 0) {
                osd_.ShowBrightness(res.osdBrightness);
            }
        };
        trayCb.canInterceptWheelAt = [this](POINT pt) {
            if (flyout_.IsVisible() && flyout_.Hwnd()) {
                RECT flyoutRect{};
                if (GetWindowRect(flyout_.Hwnd(), &flyoutRect) && PtInRect(&flyoutRect, pt)) {
                    return false;
                }
            }
            return true;
        };
        trayCb.isStartupEnabled = []() {
            return StartupManager::IsEnabled();
        };
        trayCb.acquireExternalHoverHook = [this]() {
            return mouseHook_.SetTrayHoverHookNeeded(true);
        };
        trayCb.releaseExternalHoverHook = [this]() {
            mouseHook_.SetTrayHoverHookNeeded(false);
        };
        trayCb.isExternalHoverHookActive = [this]() {
            return mouseHook_.IsHookActive();
        };
        StartupManager::MigrateLegacyStartupIfNeeded();
        if (!tray_.Initialize(hInst_, hostHwnd_, std::move(trayCb))) {
            // Explorer taskbar may not be ready yet at logon; TaskbarCreated will re-add the icon.
            OutputDebugStringW(L"LumaTray: TrayIcon::Initialize did not add icon immediately; waiting for TaskbarCreated.\n");
        }
        tray_.SetWheelStep(config_.mouseBrightnessStep);

        if (!mouseHook_.Initialize(
                hostHwnd_,
                config_,
                [this](int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms) {
                    return tray_.HandleLowLevelMouseEvent(nCode, wParam, ms);
                })) {
            Shutdown();
            return false;
        }

        if (!hid_.Initialize(
                hostHwnd_,
                config_,
                [this](const HidTriggeredAction& act) {
                    const uint64_t now = GetTickCount64();
                    SyncResult res{};
                    if (act.isAbsolute) {
                        res = syncEngine_->HandleHidAbsolute(act.absoluteValue, now);
                    } else {
                        res = syncEngine_->HandleHidAction(act.action, act.stepOverride, now);
                    }
                    if (!res.writes.empty()) {
                        monitorManager_.EnqueueWrites(res.writes);
                        flyout_.UpdateData(syncEngine_->Monitors(), config_);
                    }
                    if (res.shouldShowOsd && !flyout_.IsVisible() && res.osdBrightness >= 0) {
                        osd_.ShowBrightness(res.osdBrightness);
                    }
                })) {
            OutputDebugStringW(L"LumaTray: HidListener initialization failed; HID shortcuts unavailable.\n");
        }

        if (!power_.Initialize(
                hostHwnd_,
                [this](int internalPct) {
                    auto res = syncEngine_->HandleInternalPowerBrightness(internalPct, GetTickCount64());
                    if (!res.writes.empty()) {
                        monitorManager_.EnqueueWrites(res.writes);
                    }
                    flyout_.UpdateData(syncEngine_->Monitors(), config_);
                },
                [this]() {
                    ScheduleRefreshDebounce(1200);
                })) {
            OutputDebugStringW(L"LumaTray: PowerListener initialization failed.\n");
        }

        monitorManager_.Start(hostHwnd_);
        return true;
    }

    void Shutdown() {
        if (hostHwnd_) {
            KillTimer(hostHwnd_, kRefreshDebounceTimerId);
        }
        mouseHook_.Shutdown();
        audio_.Shutdown();
        hid_.Shutdown();
        power_.Shutdown();
        tray_.Shutdown();
        flyout_.Shutdown();
        osd_.Shutdown();
        dwriteFactory_.Reset();
        d2dFactory_.Reset();
        monitorManager_.Stop();
        if (hostHwnd_) {
            HWND hwnd = hostHwnd_;
            hostHwnd_ = nullptr;
            DestroyWindow(hwnd);
        }
    }

    int RunMessageLoop() {
        MSG msg{};
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        return static_cast<int>(msg.wParam);
    }

private:
    static LRESULT CALLBACK HostWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
        AppController* self = nullptr;
        if (msg == WM_NCCREATE) {
            const auto* cs = reinterpret_cast<const CREATESTRUCTW*>(lParam);
            self = reinterpret_cast<AppController*>(cs->lpCreateParams);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(self));
            self->hostHwnd_ = hwnd;
        } else {
            self = reinterpret_cast<AppController*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
        }

        if (self) {
            return self->HandleMessage(hwnd, msg, wParam, lParam);
        }
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }

    void ToggleFlyout() {
        if (flyout_.IsVisible()) {
            flyout_.Hide();
            return;
        }
        if (flyout_.WasRecentlyDismissed(GetTickCount64())) {
            return;
        }
        osd_.Hide();
        flyout_.UpdateData(syncEngine_->Monitors(), config_);
        RECT anchor{};
        const bool hasAnchor = tray_.GetIconRect(anchor);
        flyout_.ShowNearAnchor(hasAnchor ? &anchor : nullptr);
    }

    void SetSyncMode(SyncMode mode) {
        config_.syncMode = mode;
        syncEngine_->UpdateConfig(config_);
        ConfigManager::SaveToFile(ConfigManager::GetDefaultConfigPath(), config_);
        if (mode == SyncMode::Absolute) {
            auto res = syncEngine_->SyncExternalsToInternal(GetTickCount64());
            monitorManager_.EnqueueWrites(res.writes);
        }
        flyout_.UpdateData(syncEngine_->Monitors(), config_);
    }

    void ReloadConfigAndRefresh() {
        AppConfig loaded{};
        if (ConfigManager::LoadFromFile(ConfigManager::GetDefaultConfigPath(), loaded)) {
            config_ = loaded;
            syncEngine_->UpdateConfig(config_);
            hid_.UpdateConfig(config_);
            mouseHook_.UpdateConfig(config_);
            tray_.SetWheelStep(config_.mouseBrightnessStep);
            flyout_.UpdateData(syncEngine_->Monitors(), config_);
        }
        monitorManager_.RequestRefresh();
    }

    void ApplyMouseShortcutChange() {
        syncEngine_->UpdateConfig(config_);
        mouseHook_.UpdateConfig(config_);
        tray_.SetWheelStep(config_.mouseBrightnessStep);
        flyout_.UpdateData(syncEngine_->Monitors(), config_);
        ConfigManager::SaveToFile(ConfigManager::GetDefaultConfigPath(), config_);
    }

    void ScheduleRefreshDebounce(UINT delayMs) {
        if (hostHwnd_) {
            SetTimer(hostHwnd_, kRefreshDebounceTimerId, delayMs, nullptr);
        }
    }

    void HandleMenuCommand(UINT id) {
        switch (id) {
            case IDM_MODE_ABSOLUTE:
                SetSyncMode(SyncMode::Absolute);
                break;
            case IDM_MODE_RELATIVE:
                SetSyncMode(SyncMode::Relative);
                break;

            case IDM_MOUSE_BRIGHTNESS_NONE:
                AssignTargetButton(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::None);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_X1:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::XButton1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_X2:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::XButton2);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_MIDDLE:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::Middle);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_RIGHT:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::Right);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_WHEEL:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseButtonTrigger::None);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_MOD_CTRL:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseMod_Ctrl);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_MOD_ALT:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseMod_Alt);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_MOD_SHIFT:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseMod_Shift);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_MOD_WIN:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Brightness, MouseMod_Win);
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_VOLUME_NONE:
                AssignTargetButton(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::None);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_X1:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::XButton1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_X2:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::XButton2);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_MIDDLE:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::Middle);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_RIGHT:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::Right);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_WHEEL:
                SetTargetButtonKeepModifiers(config_.mouseShortcuts, MouseChordTarget::Volume, MouseButtonTrigger::None);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_MOD_CTRL:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Volume, MouseMod_Ctrl);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_MOD_ALT:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Volume, MouseMod_Alt);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_MOD_SHIFT:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Volume, MouseMod_Shift);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_MOD_WIN:
                ToggleTargetModifier(config_.mouseShortcuts, MouseChordTarget::Volume, MouseMod_Win);
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_BRIGHTNESS_STEP_1:
                SetTargetStep(config_, MouseChordTarget::Brightness, 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_2:
                SetTargetStep(config_, MouseChordTarget::Brightness, 2);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_3:
                SetTargetStep(config_, MouseChordTarget::Brightness, 3);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_5:
                SetTargetStep(config_, MouseChordTarget::Brightness, 5);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_10:
                SetTargetStep(config_, MouseChordTarget::Brightness, 10);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_15:
                SetTargetStep(config_, MouseChordTarget::Brightness, 15);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_20:
                SetTargetStep(config_, MouseChordTarget::Brightness, 20);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_INC:
                SetTargetStep(config_, MouseChordTarget::Brightness,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Brightness) + 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_DEC:
                SetTargetStep(config_, MouseChordTarget::Brightness,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Brightness) - 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_INC5:
                SetTargetStep(config_, MouseChordTarget::Brightness,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Brightness) + 5);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BRIGHTNESS_STEP_DEC5:
                SetTargetStep(config_, MouseChordTarget::Brightness,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Brightness) - 5);
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_VOLUME_STEP_1:
                SetTargetStep(config_, MouseChordTarget::Volume, 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_2:
                SetTargetStep(config_, MouseChordTarget::Volume, 2);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_3:
                SetTargetStep(config_, MouseChordTarget::Volume, 3);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_5:
                SetTargetStep(config_, MouseChordTarget::Volume, 5);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_10:
                SetTargetStep(config_, MouseChordTarget::Volume, 10);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_15:
                SetTargetStep(config_, MouseChordTarget::Volume, 15);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_20:
                SetTargetStep(config_, MouseChordTarget::Volume, 20);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_INC:
                SetTargetStep(config_, MouseChordTarget::Volume,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Volume) + 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_DEC:
                SetTargetStep(config_, MouseChordTarget::Volume,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Volume) - 1);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_INC5:
                SetTargetStep(config_, MouseChordTarget::Volume,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Volume) + 5);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_VOLUME_STEP_DEC5:
                SetTargetStep(config_, MouseChordTarget::Volume,
                              GetEffectiveTargetStep(config_, MouseChordTarget::Volume) - 5);
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_SWAP_TARGETS:
                SwapTargetBindings(config_.mouseShortcuts);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_INVERT_BRIGHTNESS:
                ToggleTargetInvert(config_.mouseShortcuts, MouseChordTarget::Brightness);
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_INVERT_VOLUME:
                ToggleTargetInvert(config_.mouseShortcuts, MouseChordTarget::Volume);
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_BTN_MODE_AUTO:
                config_.mouseButtonMode = MouseButtonMode::Auto;
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BTN_MODE_DEFER:
                config_.mouseButtonMode = MouseButtonMode::AlwaysDefer;
                ApplyMouseShortcutChange();
                break;
            case IDM_MOUSE_BTN_MODE_PASSTHROUGH:
                config_.mouseButtonMode = MouseButtonMode::AlwaysPassThrough;
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_TOGGLE_LATENCY_LOG:
                config_.mouseLatencyLog = !config_.mouseLatencyLog;
                ApplyMouseShortcutChange();
                break;

            case IDM_MOUSE_OPEN_LATENCY_LOG: {
                mouseHook_.FlushLatencyLogs();
                const std::wstring logPath = ConfigManager::GetMouseLatencyLogPath();
                std::error_code ec;
                std::filesystem::create_directories(std::filesystem::path(logPath).parent_path(), ec);
                if (!std::filesystem::exists(std::filesystem::path(logPath), ec)) {
                    std::ofstream f{std::filesystem::path(logPath), std::ios::binary};
                    f << "# LumaTray Mouse Chord QPC Latency Log (us = microseconds, ms = milliseconds)\n";
                }
                ShellExecuteW(nullptr, L"open", logPath.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
                break;
            }

            case IDM_TOGGLE_OSD:
                config_.showOsd = !config_.showOsd;
                syncEngine_->UpdateConfig(config_);
                ConfigManager::SaveToFile(ConfigManager::GetDefaultConfigPath(), config_);
                break;
            case IDM_TOGGLE_INSPECTOR:
                config_.hidInspector = !config_.hidInspector;
                syncEngine_->UpdateConfig(config_);
                ConfigManager::SaveToFile(ConfigManager::GetDefaultConfigPath(), config_);
                hid_.UpdateConfig(config_);
                break;
            case IDM_OPEN_INSPECTOR_LOG: {
                const std::wstring logPath = ConfigManager::GetInspectorLogPath();
                std::error_code ec;
                std::filesystem::create_directories(std::filesystem::path(logPath).parent_path(), ec);
                if (!std::filesystem::exists(std::filesystem::path(logPath), ec)) {
                    std::ofstream f{std::filesystem::path(logPath), std::ios::binary};
                    f << "# LumaTray HID Inspector Log\n";
                }
                ShellExecuteW(nullptr, L"open", logPath.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
                break;
            }
            case IDM_OPEN_CONFIG: {
                const std::wstring cfgPath = ConfigManager::GetDefaultConfigPath();
                std::error_code ec;
                if (!std::filesystem::exists(std::filesystem::path(cfgPath), ec)) {
                    ConfigManager::SaveToFile(cfgPath, config_);
                }
                ShellExecuteW(nullptr, L"open", cfgPath.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
                break;
            }
            case IDM_RELOAD_CONFIG:
            case IDM_REFRESH_MONITORS:
                ReloadConfigAndRefresh();
                break;
            case IDM_TOGGLE_STARTUP: {
                const bool wantEnabled = !StartupManager::IsEnabled();
                if (!StartupManager::SetEnabled(wantEnabled)) {
                    if (!wantEnabled && !IsProcessElevated() &&
                        StartupManager::IsScheduledTaskEnabled() && onRequestElevate_) {
                        const int choice = MessageBoxW(
                            hostHwnd_,
                            L"An elevated startup task already exists and cannot be modified without Administrator privileges.\n\nRelaunch LumaTray as Administrator?",
                            L"LumaTray",
                            MB_YESNO | MB_ICONINFORMATION);
                        if (choice == IDYES && onRequestElevate_()) {
                            PostQuitMessage(0);
                        }
                    } else {
                        MessageBoxW(
                            hostHwnd_,
                            L"Failed to update Windows startup configuration.",
                            L"LumaTray",
                            MB_OK | MB_ICONWARNING);
                    }
                }
                break;
            }
            case IDM_RUN_AS_ADMIN:
                if (!IsProcessElevated() && onRequestElevate_ && onRequestElevate_()) {
                    PostQuitMessage(0);
                }
                break;
            case IDM_EXIT:
                PostQuitMessage(0);
                break;
            default:
                break;
        }
    }

    LRESULT HandleMessage(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
        if (tray_.HandleTaskbarCreated(msg)) {
            return 0;
        }

        switch (msg) {
            case WM_APP_TRAY:
                tray_.HandleTrayMessage(wParam, lParam, config_, false);
                return 0;

            case WM_APP_TRAY_WHEEL:
                tray_.HandleWheelMessage(wParam);
                return 0;

            case WM_APP_TRAY_HOVER_CHECK:
                tray_.HandleHoverCheckMessage();
                return 0;

            case WM_APP_MOUSE_CHORD_WHEEL: {
                const WORD targetAndStep = LOWORD(wParam);
                const auto target = static_cast<MouseChordTarget>(LOBYTE(targetAndStep));
                const int stepOverride = static_cast<int>(HIBYTE(targetAndStep));
                const int rawWheelDelta = static_cast<short>(HIWORD(wParam));
                const uint32_t gen = static_cast<uint32_t>(lParam);
                if (target == MouseChordTarget::Brightness) {
                    if (gen != lastBrightnessChordGen_) {
                        brightnessChordAccum_.Reset();
                        lastBrightnessChordGen_ = gen;
                    }
                    const int step = std::clamp((stepOverride > 0) ? stepOverride : config_.mouseBrightnessStep, 1, 50);
                    const int delta = brightnessChordAccum_.Accumulate(rawWheelDelta, step);
                    if (delta != 0) {
                        const uint64_t now = GetTickCount64();
                        auto res = syncEngine_->AdjustBrightnessByDelta(delta, now);
                        if (!res.writes.empty()) {
                            monitorManager_.EnqueueWrites(res.writes);
                            flyout_.UpdateData(syncEngine_->Monitors(), config_);
                        }
                        if (res.shouldShowOsd && !flyout_.IsVisible() && res.osdBrightness >= 0) {
                            osd_.ShowBrightness(res.osdBrightness);
                        }
                    }
                } else if (target == MouseChordTarget::Volume) {
                    if (gen != lastVolumeChordGen_) {
                        volumeChordAccum_.Reset();
                        lastVolumeChordGen_ = gen;
                    }
                    const int step = std::clamp((stepOverride > 0) ? stepOverride : config_.mouseVolumeStep, 1, 50);
                    const int delta = volumeChordAccum_.Accumulate(rawWheelDelta, step);
                    if (delta != 0) {
                        const auto volRes = audio_.AdjustVolumeByDelta(delta, true);
                        if (volRes.ok && config_.showOsd) {
                            osd_.ShowVolume(volRes.volumePercent, volRes.muted);
                        }
                    }
                }
                return 0;
            }

            case WM_APP_MOUSE_CHORD_REPLAY:
                mouseHook_.HandleReplayMessage(wParam);
                return 0;

            case WM_APP_MOUSE_LATENCY_FLUSH:
                mouseHook_.FlushLatencyLogs();
                return 0;

            case WM_APP_AUDIO_ENDPOINT_CHANGED:
                audio_.HandleEndpointChangedMessage();
                return 0;

            case WM_APP_SHOW_FLYOUT:
                ToggleFlyout();
                return 0;

            case WM_APP_MONITORS_UPDATED: {
                auto mons = monitorManager_.GetMonitorsSnapshot();
                syncEngine_->SetMonitors(std::move(mons));
                flyout_.UpdateData(syncEngine_->Monitors(), config_);

                int activeCount = 0;
                for (const auto& m : syncEngine_->Monitors()) {
                    if (m.supportsBrightness) ++activeCount;
                }
                const std::wstring tip = L"LumaTray (" + std::to_wstring(activeCount) +
                                         (activeCount == 1 ? L" display)" : L" displays)");
                tray_.UpdateTooltip(tip);
                return 0;
            }

            case WM_INPUT:
                if (!hid_.HandleRawInput(lParam, GetTickCount64())) {
                    if (!mouseHook_.HasActiveHold()) {
                        tray_.HandleRawInput(lParam);
                    }
                }
                return DefWindowProcW(hostHwnd_, msg, wParam, lParam);

            case WM_INPUT_DEVICE_CHANGE:
                hid_.HandleDeviceChange(wParam, lParam);
                return 0;

            case WM_TIMER:
                if (wParam == kRefreshDebounceTimerId) {
                    KillTimer(hostHwnd_, kRefreshDebounceTimerId);
                    monitorManager_.RequestRefresh();
                    return 0;
                }
                if (mouseHook_.HandleTimer(wParam, GetTickCount64())) {
                    return 0;
                }
                if (tray_.HandleTimer(wParam)) {
                    return 0;
                }
                hid_.HandleTimer(wParam, GetTickCount64());
                return 0;

            case WM_POWERBROADCAST:
                if (wParam == PBT_APMSUSPEND || wParam == PBT_APMRESUMEAUTOMATIC || wParam == PBT_APMRESUMESUSPEND) {
                    mouseHook_.ResetHolds();
                }
                if (power_.HandlePowerBroadcast(wParam, lParam)) {
                    return TRUE;
                }
                break;

            case WM_DISPLAYCHANGE:
                ScheduleRefreshDebounce(800);
                return 0;

            case WM_SETTINGCHANGE:
                if (lParam != 0 && lstrcmpiW(reinterpret_cast<LPCWSTR>(lParam), L"ImmersiveColorSet") == 0) {
                    tray_.UpdateThemeIcon();
                    flyout_.OnThemeChanged();
                    osd_.OnThemeChanged();
                }
                return 0;

            case WM_DWMCOLORIZATIONCOLORCHANGED:
                flyout_.OnThemeChanged();
                osd_.OnThemeChanged();
                return 0;

            case WM_ENDSESSION:
            case WM_QUERYENDSESSION:
                if (msg == WM_ENDSESSION && wParam) {
                    Shutdown();
                }
                return TRUE;

            case WM_DESTROY:
                PostQuitMessage(0);
                return 0;

            case WM_NCDESTROY:
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                if (hostHwnd_ == hwnd) {
                    hostHwnd_ = nullptr;
                }
                return 0;

            default:
                break;
        }
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }

    HINSTANCE hInst_ = nullptr;
    HWND hostHwnd_ = nullptr;
    AppConfig config_{};
    std::unique_ptr<SyncEngine> syncEngine_;
    MonitorManager monitorManager_;
    ComPtr<ID2D1Factory> d2dFactory_;
    ComPtr<IDWriteFactory> dwriteFactory_;
    FlyoutWindow flyout_;
    OsdWindow osd_;
    AudioController audio_;
    HidListener hid_;
    GlobalMouseHook mouseHook_;
    PowerListener power_;
    TrayIcon tray_;
    WheelDeltaAccumulator brightnessChordAccum_;
    WheelDeltaAccumulator volumeChordAccum_;
    uint32_t lastBrightnessChordGen_ = 0;
    uint32_t lastVolumeChordGen_ = 0;
    std::function<bool()> onRequestElevate_;
};

} // namespace
} // namespace luma

int WINAPI wWinMain(HINSTANCE hInstance, HINSTANCE, PWSTR pCmdLine, int) {
    const bool isElevatedRelaunch = (pCmdLine != nullptr && wcsstr(pCmdLine, L"--elevated-relaunch") != nullptr);

    bool alreadyExists = false;
    bool accessDenied = false;
    HANDLE hMutex = luma::CreateSingleInstanceMutex(luma::kMutexName, alreadyExists, accessDenied);
    if (isElevatedRelaunch && (alreadyExists || accessDenied)) {
        for (int attempt = 0; attempt < 60 && (alreadyExists || accessDenied); ++attempt) {
            if (hMutex) {
                CloseHandle(hMutex);
                hMutex = nullptr;
            }
            Sleep(50);
            hMutex = luma::CreateSingleInstanceMutex(luma::kMutexName, alreadyExists, accessDenied);
        }
    }

    if (alreadyExists || (!hMutex && accessDenied)) {
        if (HWND existing = FindWindowW(luma::kHostClassName, L"LumaTrayHost")) {
            DWORD pid = 0;
            GetWindowThreadProcessId(existing, &pid);
            if (pid != 0) {
                AllowSetForegroundWindow(pid);
            }
            PostMessageW(existing, luma::WM_APP_SHOW_FLYOUT, 0, 0);
        }
        if (hMutex) {
            CloseHandle(hMutex);
        }
        return 0;
    }

    luma::ComInitGuard comInit(COINIT_APARTMENTTHREADED);

    luma::AppController app;
    app.SetElevateCallback([&]() -> bool {
        if (!luma::RelaunchElevated(L"--elevated-relaunch")) {
            return false;
        }
        if (hMutex) {
            ReleaseMutex(hMutex);
            CloseHandle(hMutex);
            hMutex = nullptr;
        }
        return true;
    });

    int exitCode = 0;
    if (app.Initialize(hInstance)) {
        exitCode = app.RunMessageLoop();
    }
    app.Shutdown();

    if (hMutex) {
        ReleaseMutex(hMutex);
        CloseHandle(hMutex);
    }
    return exitCode;
}
