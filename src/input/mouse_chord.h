#pragma once

#include "core/types.h"

#include <array>
#include <cstdint>
#include <functional>
#include <string>
#include <string_view>
#include <vector>

namespace luma {

enum class ChordButtonState : uint8_t {
    Idle = 0,
    Pending,
    ChordActive
};

enum class MouseChordEventType : uint8_t {
    ButtonDown = 0,
    ButtonUp,
    MouseWheel
};

struct MouseChordInput {
    MouseChordEventType type = MouseChordEventType::MouseWheel;
    MouseButtonTrigger button = MouseButtonTrigger::None;
    int wheelDelta = 0;
    uint64_t nowMs = 0;
    uintptr_t extraInfo = 0;
    uint8_t modifiers = MouseMod_None;
};

struct MouseChordOutput {
    bool swallow = false;
    MouseButtonTrigger replayTap = MouseButtonTrigger::None;
    MouseChordTarget wheelTarget = MouseChordTarget::None;
    int wheelDelta = 0;
    int stepOverride = 0;
    uint32_t chordGeneration = 0;
};

bool IsProcessPathExcluded(std::wstring_view processPath, const std::vector<std::wstring>& excludedList) noexcept;

struct ForegroundModeDecision {
    bool bypassed = false;
    bool deferredTap = false;
};

struct MouseTapLatencyRecord {
    MouseButtonTrigger button = MouseButtonTrigger::None;
    MouseButtonMode configuredMode = MouseButtonMode::Auto;
    bool deferredTap = false;
    bool bypassed = false;
    bool swallowedDown = false;
    bool swallowedUp = false;
    bool replayed = false;
    bool hasWheel = false;
    bool injFallbackMatched = false;
    uint32_t sendInputSent = 0;
    uint32_t downFlags = 0;
    uint32_t upFlags = 0;
    uint32_t injDownFlags = 0;
    uint32_t injUpFlags = 0;
    uintptr_t downExtraInfo = 0;
    uintptr_t upExtraInfo = 0;
    uintptr_t injDownExtraInfo = 0;
    uintptr_t injUpExtraInfo = 0;
    uint64_t downTick64 = 0;
    uint64_t upTick64 = 0;
    int32_t downQueueLagMs = 0;
    int32_t upQueueLagMs = 0;
    int64_t qpcFreq = 0;
    int64_t qpcDownEnter = 0;
    int64_t qpcDownRefreshEnd = 0;
    int64_t qpcDownExit = 0;
    int64_t qpcUpEnter = 0;
    int64_t qpcUpPostReplay = 0;
    int64_t qpcUpExit = 0;
    int64_t qpcReplayEnter = 0;
    int64_t qpcSendInputStart = 0;
    int64_t qpcSendInputEnd = 0;
    int64_t qpcInjDownEnter = 0;
    int64_t qpcInjDownExit = 0;
    int64_t qpcInjUpEnter = 0;
    int64_t qpcInjUpExit = 0;
    uint64_t traceId = 0;
    bool active = false;
};

std::string FormatMouseTapLatencyRecord(const MouseTapLatencyRecord& rec);

ForegroundModeDecision EvaluateForegroundMouseMode(
    MouseButtonMode mode,
    bool hasAnyBinding,
    std::wstring_view foregroundProcessPath,
    const std::vector<std::wstring>& excludedProcesses,
    const std::vector<std::wstring>& passthroughProcesses,
    bool isFullscreenGame) noexcept;

// Binding query / manipulation helpers for UI & config
const MouseShortcutBinding* FindPrimaryBindingForTarget(
    const std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target) noexcept;
void AssignTargetTrigger(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton,
    uint8_t newModifiers);
void AssignTargetButton(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton);
void SetTargetButtonKeepModifiers(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton);
void ToggleTargetModifier(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    uint8_t modFlag);
void SwapTargetBindings(std::vector<MouseShortcutBinding>& bindings);
void ToggleTargetInvert(std::vector<MouseShortcutBinding>& bindings, MouseChordTarget target);
void SetTargetStep(AppConfig& config, MouseChordTarget target, int step) noexcept;
int GetEffectiveTargetStep(const AppConfig& config, MouseChordTarget target) noexcept;
std::wstring FormatMouseButtonName(MouseButtonTrigger btn);
std::wstring FormatMouseTriggerDisplay(const MouseShortcutBinding& binding);

// Pure state machine for arbitrary Mouse Button / Modifier + Wheel chord detection.
// Supports 0ms pass-through mode (for games/middle/right) and deferred-tap mode
// (swallows XButton1/XButton2 press and replays an atomic tap on release if no wheel chord occurred).
class MouseChordProcessor {
public:
    static constexpr uintptr_t kInjectedExtraInfo = static_cast<uintptr_t>(0x4D434844u);
    static constexpr uint64_t kMaxHoldDurationMs = 10000;

    static bool IsDeferrableButton(MouseButtonTrigger btn) noexcept {
        return btn == MouseButtonTrigger::XButton1 || btn == MouseButtonTrigger::XButton2;
    }

    void SetBindings(std::vector<MouseShortcutBinding> bindings);
    const std::vector<MouseShortcutBinding>& Bindings() const noexcept { return bindings_; }
    bool HasAnyBinding() const noexcept;
    bool UsesModifiers() const noexcept { return usesModifiers_; }
    bool HasBindingForButton(MouseButtonTrigger btn) const noexcept;

    void SetBypassed(bool bypassed) noexcept;
    bool IsBypassed() const noexcept { return bypassed_; }

    void SetDeferredTapEnabled(bool enabled) noexcept;
    bool IsDeferredTapEnabled() const noexcept { return deferredTapEnabled_; }

    void Reset(bool preserveSwallowedDown = false) noexcept;

    MouseChordOutput ProcessEvent(const MouseChordInput& input) noexcept;
    bool CheckTimeout(uint64_t nowMs) noexcept;

    bool HasActiveHold() const noexcept;
    ChordButtonState GetButtonState(MouseButtonTrigger btn) const noexcept;
    bool HasSwallowedDown(MouseButtonTrigger btn) const noexcept;
    uint32_t GetChordGeneration(MouseButtonTrigger btn) const noexcept;

private:
    struct ButtonSlot {
        ChordButtonState state = ChordButtonState::Idle;
        uint64_t pressStartMs = 0;
        uint64_t pressOrder = 0;
        uint32_t generation = 0;
        bool swallowedDown = false;
    };

    static constexpr size_t kButtonSlotCount = 4; // XButton1, XButton2, Middle, Right
    static size_t SlotIndex(MouseButtonTrigger btn) noexcept;
    static MouseButtonTrigger ButtonFromSlotIndex(size_t idx) noexcept;

    ButtonSlot* SlotFor(MouseButtonTrigger btn) noexcept;
    const ButtonSlot* SlotFor(MouseButtonTrigger btn) const noexcept;
    bool HasMatchingBindingForButtonDown(MouseButtonTrigger btn, uint8_t modifiers) const noexcept;
    const MouseShortcutBinding* FindBestBindingForButtonWheel(MouseButtonTrigger btn, uint8_t modifiers) const noexcept;
    const MouseShortcutBinding* FindModifierOnlyBindingForWheel(uint8_t modifiers) const noexcept;

    std::vector<MouseShortcutBinding> bindings_;
    std::array<ButtonSlot, kButtonSlotCount> slots_{};
    uint64_t pressOrderCounter_ = 0;
    uint32_t generationCounter_ = 0;
    uint8_t lastModWheelModifiers_ = 0;
    uint32_t lastModWheelGeneration_ = 0;
    bool usesModifiers_ = false;
    bool bypassed_ = false;
    bool deferredTapEnabled_ = false;
};

class GlobalMouseHook {
public:
    static constexpr UINT_PTR kWatchdogTimerId = 5001;
    static constexpr UINT kWatchdogIntervalMs = 1000;

    using TrayLowLevelMouseCallback = std::function<bool(int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms)>;

    GlobalMouseHook() = default;
    ~GlobalMouseHook();

    GlobalMouseHook(const GlobalMouseHook&) = delete;
    GlobalMouseHook& operator=(const GlobalMouseHook&) = delete;

    bool Initialize(HWND hostHwnd, const AppConfig& config, TrayLowLevelMouseCallback onTrayMouseEvent);
    void Shutdown() noexcept;

    void UpdateConfig(const AppConfig& config);

    bool SetTrayHoverHookNeeded(bool needed);
    bool IsHookActive() const noexcept { return mouseHook_ != nullptr; }
    bool HasActiveHold() const noexcept { return processor_.HasActiveHold(); }
    void ResetHolds() noexcept;

    bool HandleTimer(WPARAM timerId, uint64_t nowMs) noexcept;
    void HandleReplayMessage(WPARAM wParam);
    void FlushLatencyLogs();

    static UINT ReplayButtonTap(MouseButtonTrigger btn) noexcept;

    using ReplayTapFn = UINT(*)(MouseButtonTrigger) noexcept;
    void SetReplayTapFnForTest(ReplayTapFn fn) noexcept {
        replayTapFn_ = fn ? fn : &GlobalMouseHook::ReplayButtonTap;
    }
    bool DispatchLowLevelMouseForTest(WPARAM wParam, const MSLLHOOKSTRUCT& ms);
    size_t PendingReplayTraceCountForTest() const noexcept { return pendingReplayTraces_.size(); }
    const std::vector<MouseTapLatencyRecord>& CompletedLatencyLogsForTest() const noexcept {
        return completedLatencyLogs_;
    }
    int PendingGuardDownForTest(MouseButtonTrigger btn) const noexcept;
    int PendingGuardUpForTest(MouseButtonTrigger btn) const noexcept;

private:
    struct ExpectedReplayGuard {
        int pendingDown = 0;
        int pendingUp = 0;
        int64_t lastArmedQpc = 0;
    };

    bool TryConsumeExpectedReplay(MouseButtonTrigger btn, bool isDown, int64_t nowQpc) noexcept;
    LRESULT ProcessLowLevelMouse(int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms);
    static LRESULT CALLBACK LowLevelMouseProc(int nCode, WPARAM wParam, LPARAM lParam);
    static void CALLBACK WinEventProc(
        HWINEVENTHOOK hWinEventHook,
        DWORD event,
        HWND hwnd,
        LONG idObject,
        LONG idChild,
        DWORD idEventThread,
        DWORD dwmsEventTime);
    static uint8_t QueryCurrentModifiers() noexcept;

    bool ShouldInstallMouseHook() const noexcept;
    void SyncHooks() noexcept;
    void SyncWinEventHook() noexcept;
    void SyncWatchdogTimer() noexcept;
    void RefreshForegroundMode() noexcept;

    static GlobalMouseHook* s_instance;

    HWND hostHwnd_ = nullptr;
    HHOOK mouseHook_ = nullptr;
    HWINEVENTHOOK winEventHook_ = nullptr;
    TrayLowLevelMouseCallback onTrayMouseEvent_;
    MouseChordProcessor processor_;
    MouseButtonMode buttonMode_ = MouseButtonMode::Auto;
    std::vector<std::wstring> excludedProcesses_;
    std::vector<std::wstring> passthroughProcesses_;
    std::array<MouseTapLatencyRecord, 4> activeTraces_{};
    std::array<ExpectedReplayGuard, 4> replayGuards_{};
    std::vector<MouseTapLatencyRecord> pendingReplayTraces_;
    std::vector<MouseTapLatencyRecord> completedLatencyLogs_;
    ReplayTapFn replayTapFn_ = &GlobalMouseHook::ReplayButtonTap;
    uint64_t nextTraceId_ = 1;
    int64_t qpcFreq_ = 0;
    bool latencyLogEnabled_ = true;
    bool initialized_ = false;
    bool trayHoverRequested_ = false;
    bool watchdogTimerActive_ = false;
};

} // namespace luma
