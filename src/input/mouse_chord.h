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
// Uses pass-through mode for button down/up (0ms latency) while tracking hold state
// internally and swallowing MouseWheel when a chord is active.
class MouseChordProcessor {
public:
    static constexpr uintptr_t kInjectedExtraInfo = static_cast<uintptr_t>(0x4C554D414D434844ULL);
    static constexpr uint64_t kMaxHoldDurationMs = 10000;

    void SetBindings(std::vector<MouseShortcutBinding> bindings);
    const std::vector<MouseShortcutBinding>& Bindings() const noexcept { return bindings_; }
    bool HasAnyBinding() const noexcept;
    bool UsesModifiers() const noexcept { return usesModifiers_; }
    bool HasBindingForButton(MouseButtonTrigger btn) const noexcept;

    void SetBypassed(bool bypassed) noexcept;
    bool IsBypassed() const noexcept { return bypassed_; }

    void Reset() noexcept;

    MouseChordOutput ProcessEvent(const MouseChordInput& input) noexcept;
    bool CheckTimeout(uint64_t nowMs) noexcept;

    bool HasActiveHold() const noexcept;
    ChordButtonState GetButtonState(MouseButtonTrigger btn) const noexcept;
    uint32_t GetChordGeneration(MouseButtonTrigger btn) const noexcept;

private:
    struct ButtonSlot {
        ChordButtonState state = ChordButtonState::Idle;
        uint64_t pressStartMs = 0;
        uint64_t pressOrder = 0;
        uint32_t generation = 0;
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
    void HandleReplayMessage(WPARAM wParam) noexcept;

    static void ReplayButtonTap(MouseButtonTrigger btn) noexcept;

private:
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
    void RefreshForegroundBypass() noexcept;

    static GlobalMouseHook* s_instance;

    HWND hostHwnd_ = nullptr;
    HHOOK mouseHook_ = nullptr;
    HWINEVENTHOOK winEventHook_ = nullptr;
    TrayLowLevelMouseCallback onTrayMouseEvent_;
    MouseChordProcessor processor_;
    std::vector<std::wstring> excludedProcesses_;
    bool initialized_ = false;
    bool trayHoverRequested_ = false;
    bool watchdogTimerActive_ = false;
};

} // namespace luma
