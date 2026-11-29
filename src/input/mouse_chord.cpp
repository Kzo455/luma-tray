#include "input/mouse_chord.h"

#include <algorithm>
#include <cwctype>
#include <iterator>
#include <limits>

namespace luma {
namespace {

std::wstring_view TrimView(std::wstring_view s) noexcept {
    while (!s.empty() && std::iswspace(s.front())) {
        s.remove_prefix(1);
    }
    while (!s.empty() && std::iswspace(s.back())) {
        s.remove_suffix(1);
    }
    return s;
}

bool EqualsIgnoreCase(std::wstring_view a, std::wstring_view b) noexcept {
    if (a.size() != b.size()) {
        return false;
    }
    for (size_t i = 0; i < a.size(); ++i) {
        if (std::towlower(a[i]) != std::towlower(b[i])) {
            return false;
        }
    }
    return true;
}

std::wstring_view ExtractBaseName(std::wstring_view path) noexcept {
    const size_t slashPos = path.find_last_of(L"\\/");
    if (slashPos == std::wstring_view::npos) {
        return path;
    }
    return path.substr(slashPos + 1);
}

MouseButtonTrigger MapXButton(WORD xBtn) noexcept {
    if (xBtn == XBUTTON1) return MouseButtonTrigger::XButton1;
    if (xBtn == XBUTTON2) return MouseButtonTrigger::XButton2;
    return MouseButtonTrigger::None;
}

int ModifierSpecificity(uint8_t mask) noexcept {
    int count = 0;
    if (mask & MouseMod_Ctrl) ++count;
    if (mask & MouseMod_Alt) ++count;
    if (mask & MouseMod_Shift) ++count;
    if (mask & MouseMod_Win) ++count;
    return count;
}

bool IsValidBinding(const MouseShortcutBinding& b) noexcept {
    return b.target != MouseChordTarget::None &&
           (b.button != MouseButtonTrigger::None || b.modifiers != MouseMod_None);
}

} // namespace

bool IsProcessPathExcluded(std::wstring_view processPath, const std::vector<std::wstring>& excludedList) noexcept {
    const std::wstring_view fullPath = TrimView(processPath);
    if (fullPath.empty() || excludedList.empty()) {
        return false;
    }
    const std::wstring_view baseName = ExtractBaseName(fullPath);

    for (const auto& rawEntry : excludedList) {
        const std::wstring_view entry = TrimView(rawEntry);
        if (entry.empty()) {
            continue;
        }
        if (entry.find_first_of(L"\\/") != std::wstring_view::npos) {
            if (EqualsIgnoreCase(fullPath, entry)) {
                return true;
            }
        } else {
            if (EqualsIgnoreCase(baseName, entry)) {
                return true;
            }
        }
    }
    return false;
}

namespace {

size_t FindPrimaryBindingIndexForTarget(
    const std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target) noexcept
{
    if (target == MouseChordTarget::None) {
        return std::numeric_limits<size_t>::max();
    }
    size_t fallback = std::numeric_limits<size_t>::max();
    for (size_t i = 0; i < bindings.size(); ++i) {
        const auto& b = bindings[i];
        if (b.target != target || !IsValidBinding(b)) {
            continue;
        }
        if (b.modifiers == MouseMod_None) {
            return i;
        }
        if (fallback == std::numeric_limits<size_t>::max()) {
            fallback = i;
        }
    }
    return fallback;
}

} // namespace

const MouseShortcutBinding* FindPrimaryBindingForTarget(
    const std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target) noexcept
{
    const size_t idx = FindPrimaryBindingIndexForTarget(bindings, target);
    return (idx < bindings.size()) ? &bindings[idx] : nullptr;
}

void AssignTargetTrigger(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton,
    uint8_t newModifiers)
{
    if (target == MouseChordTarget::None) {
        return;
    }

    if (newButton == MouseButtonTrigger::None && newModifiers == MouseMod_None) {
        std::erase_if(bindings, [target](const MouseShortcutBinding& b) {
            return b.target == target;
        });
        return;
    }

    const size_t selfIdx = FindPrimaryBindingIndexForTarget(bindings, target);
    const bool hasSelf = (selfIdx < bindings.size());
    const MouseButtonTrigger oldSelfBtn = hasSelf ? bindings[selfIdx].button : MouseButtonTrigger::None;
    const uint8_t oldSelfMods = hasSelf ? bindings[selfIdx].modifiers : MouseMod_None;

    if (hasSelf && oldSelfBtn == newButton && oldSelfMods == newModifiers) {
        return;
    }

    // Handle conflict with another binding that already uses (newButton, newModifiers)
    for (size_t i = 0; i < bindings.size(); ++i) {
        if (i == selfIdx) {
            continue;
        }
        auto& other = bindings[i];
        if (!IsValidBinding(other)) {
            continue;
        }
        if (other.button == newButton && other.modifiers == newModifiers) {
            if (other.target == target) {
                // Target already has a secondary binding on the exact new trigger: remove duplicate
                other.target = MouseChordTarget::None;
            } else if (hasSelf) {
                other.button = oldSelfBtn;
                other.modifiers = oldSelfMods;
            } else {
                other.target = MouseChordTarget::None;
            }
        }
    }

    if (hasSelf) {
        bindings[selfIdx].button = newButton;
        bindings[selfIdx].modifiers = newModifiers;
    } else {
        bindings.push_back(MouseShortcutBinding{newButton, newModifiers, target, 0, false});
    }

    std::erase_if(bindings, [](const MouseShortcutBinding& b) {
        return !IsValidBinding(b);
    });
}

void AssignTargetButton(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton)
{
    AssignTargetTrigger(bindings, target, newButton, MouseMod_None);
}

void SetTargetButtonKeepModifiers(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    MouseButtonTrigger newButton)
{
    if (target == MouseChordTarget::None) {
        return;
    }
    const MouseShortcutBinding* primary = FindPrimaryBindingForTarget(bindings, target);
    uint8_t mods = primary ? primary->modifiers : MouseMod_None;
    if (newButton == MouseButtonTrigger::None && mods == MouseMod_None) {
        mods = MouseMod_Ctrl;
    }
    AssignTargetTrigger(bindings, target, newButton, mods);
}

void ToggleTargetModifier(
    std::vector<MouseShortcutBinding>& bindings,
    MouseChordTarget target,
    uint8_t modFlag)
{
    if (target == MouseChordTarget::None || modFlag == MouseMod_None) {
        return;
    }
    const MouseShortcutBinding* primary = FindPrimaryBindingForTarget(bindings, target);
    if (!primary) {
        AssignTargetTrigger(bindings, target, MouseButtonTrigger::None, modFlag);
        return;
    }
    const uint8_t nextMods = static_cast<uint8_t>(primary->modifiers ^ modFlag);
    AssignTargetTrigger(bindings, target, primary->button, nextMods);
}

void SwapTargetBindings(std::vector<MouseShortcutBinding>& bindings) {
    for (auto& b : bindings) {
        if (b.target == MouseChordTarget::Brightness) {
            b.target = MouseChordTarget::Volume;
        } else if (b.target == MouseChordTarget::Volume) {
            b.target = MouseChordTarget::Brightness;
        }
    }
}

void ToggleTargetInvert(std::vector<MouseShortcutBinding>& bindings, MouseChordTarget target) {
    const size_t idx = FindPrimaryBindingIndexForTarget(bindings, target);
    if (idx < bindings.size()) {
        bindings[idx].invert = !bindings[idx].invert;
    }
}

void SetTargetStep(AppConfig& config, MouseChordTarget target, int step) noexcept {
    const int clamped = std::clamp(step, 1, 50);
    if (target == MouseChordTarget::Brightness) {
        config.mouseBrightnessStep = clamped;
    } else if (target == MouseChordTarget::Volume) {
        config.mouseVolumeStep = clamped;
    } else {
        return;
    }

    const size_t primaryIdx = FindPrimaryBindingIndexForTarget(config.mouseShortcuts, target);
    if (primaryIdx < config.mouseShortcuts.size()) {
        config.mouseShortcuts[primaryIdx].stepOverride = 0;
    }
}

int GetEffectiveTargetStep(const AppConfig& config, MouseChordTarget target) noexcept {
    if (const auto* b = FindPrimaryBindingForTarget(config.mouseShortcuts, target)) {
        if (b->stepOverride > 0) {
            return std::clamp(b->stepOverride, 1, 50);
        }
    }
    if (target == MouseChordTarget::Brightness) {
        return std::clamp(config.mouseBrightnessStep, 1, 50);
    }
    if (target == MouseChordTarget::Volume) {
        return std::clamp(config.mouseVolumeStep, 1, 50);
    }
    return 1;
}

std::wstring FormatMouseButtonName(MouseButtonTrigger btn) {
    switch (btn) {
        case MouseButtonTrigger::XButton1: return L"Mouse 4";
        case MouseButtonTrigger::XButton2: return L"Mouse 5";
        case MouseButtonTrigger::Middle:   return L"Middle";
        case MouseButtonTrigger::Right:    return L"Right";
        default:                           return L"Disabled";
    }
}

std::wstring FormatMouseTriggerDisplay(const MouseShortcutBinding& binding) {
    if (!IsValidBinding(binding)) {
        return L"Disabled";
    }
    std::wstring out;
    auto appendPart = [&out](const wchar_t* part) {
        if (!out.empty()) out += L" + ";
        out += part;
    };
    if (binding.modifiers & MouseMod_Ctrl) appendPart(L"Ctrl");
    if (binding.modifiers & MouseMod_Alt) appendPart(L"Alt");
    if (binding.modifiers & MouseMod_Shift) appendPart(L"Shift");
    if (binding.modifiers & MouseMod_Win) appendPart(L"Win");

    if (binding.button != MouseButtonTrigger::None) {
        const std::wstring btnName = FormatMouseButtonName(binding.button);
        appendPart(btnName.c_str());
    } else {
        appendPart(L"Wheel");
    }
    return out;
}

size_t MouseChordProcessor::SlotIndex(MouseButtonTrigger btn) noexcept {
    switch (btn) {
        case MouseButtonTrigger::XButton1: return 0;
        case MouseButtonTrigger::XButton2: return 1;
        case MouseButtonTrigger::Middle:   return 2;
        case MouseButtonTrigger::Right:    return 3;
        default:                           return std::numeric_limits<size_t>::max();
    }
}

MouseButtonTrigger MouseChordProcessor::ButtonFromSlotIndex(size_t idx) noexcept {
    switch (idx) {
        case 0:  return MouseButtonTrigger::XButton1;
        case 1:  return MouseButtonTrigger::XButton2;
        case 2:  return MouseButtonTrigger::Middle;
        case 3:  return MouseButtonTrigger::Right;
        default: return MouseButtonTrigger::None;
    }
}

void MouseChordProcessor::SetBindings(std::vector<MouseShortcutBinding> bindings) {
    bindings_.clear();
    usesModifiers_ = false;
    for (auto& b : bindings) {
        if (!IsValidBinding(b)) {
            continue;
        }
        b.stepOverride = std::clamp(b.stepOverride, 0, 50);
        if (b.modifiers != MouseMod_None) {
            usesModifiers_ = true;
        }
        bindings_.push_back(b);
    }

    for (size_t i = 0; i < kButtonSlotCount; ++i) {
        if (!HasBindingForButton(ButtonFromSlotIndex(i))) {
            slots_[i] = {};
        }
    }
}

bool MouseChordProcessor::HasAnyBinding() const noexcept {
    return !bindings_.empty();
}

bool MouseChordProcessor::HasBindingForButton(MouseButtonTrigger btn) const noexcept {
    if (btn == MouseButtonTrigger::None) {
        return false;
    }
    for (const auto& b : bindings_) {
        if (b.button == btn && b.target != MouseChordTarget::None) {
            return true;
        }
    }
    return false;
}

void MouseChordProcessor::SetBypassed(bool bypassed) noexcept {
    bypassed_ = bypassed;
    if (bypassed_) {
        Reset();
    }
}

void MouseChordProcessor::Reset() noexcept {
    slots_ = {};
    lastModWheelModifiers_ = 0;
    lastModWheelGeneration_ = 0;
}

MouseChordProcessor::ButtonSlot* MouseChordProcessor::SlotFor(MouseButtonTrigger btn) noexcept {
    const size_t idx = SlotIndex(btn);
    return (idx < kButtonSlotCount) ? &slots_[idx] : nullptr;
}

const MouseChordProcessor::ButtonSlot* MouseChordProcessor::SlotFor(MouseButtonTrigger btn) const noexcept {
    const size_t idx = SlotIndex(btn);
    return (idx < kButtonSlotCount) ? &slots_[idx] : nullptr;
}

bool MouseChordProcessor::HasMatchingBindingForButtonDown(MouseButtonTrigger btn, uint8_t modifiers) const noexcept {
    if (btn == MouseButtonTrigger::None) {
        return false;
    }
    for (const auto& b : bindings_) {
        if (b.button != btn || b.target == MouseChordTarget::None) {
            continue;
        }
        if (b.modifiers == MouseMod_None || (modifiers & b.modifiers) == b.modifiers) {
            return true;
        }
    }
    return false;
}

const MouseShortcutBinding* MouseChordProcessor::FindBestBindingForButtonWheel(
    MouseButtonTrigger btn,
    uint8_t modifiers) const noexcept
{
    if (btn == MouseButtonTrigger::None) {
        return nullptr;
    }
    const MouseShortcutBinding* best = nullptr;
    int bestSpec = -1;
    for (const auto& b : bindings_) {
        if (b.button != btn || b.target == MouseChordTarget::None) {
            continue;
        }
        if (b.modifiers != MouseMod_None && (modifiers & b.modifiers) != b.modifiers) {
            continue;
        }
        const int spec = ModifierSpecificity(b.modifiers);
        if (spec > bestSpec) {
            best = &b;
            bestSpec = spec;
        }
    }
    return best;
}

const MouseShortcutBinding* MouseChordProcessor::FindModifierOnlyBindingForWheel(uint8_t modifiers) const noexcept {
    if (modifiers == MouseMod_None) {
        return nullptr;
    }
    for (const auto& b : bindings_) {
        if (b.button == MouseButtonTrigger::None && b.target != MouseChordTarget::None && b.modifiers == modifiers) {
            return &b;
        }
    }
    return nullptr;
}

MouseChordOutput MouseChordProcessor::ProcessEvent(const MouseChordInput& input) noexcept {
    MouseChordOutput out{};

    if (input.extraInfo == kInjectedExtraInfo) {
        return out;
    }

    if (input.type == MouseChordEventType::ButtonDown) {
        ButtonSlot* slot = SlotFor(input.button);
        if (!slot) {
            return out;
        }
        if (bypassed_ || !HasMatchingBindingForButtonDown(input.button, input.modifiers)) {
            *slot = {};
            return out;
        }
        if (slot->state == ChordButtonState::Idle) {
            slot->state = ChordButtonState::Pending;
            slot->pressStartMs = input.nowMs;
            slot->pressOrder = ++pressOrderCounter_;
            slot->generation = ++generationCounter_;
        }
        return out;
    }

    if (input.type == MouseChordEventType::ButtonUp) {
        ButtonSlot* slot = SlotFor(input.button);
        if (!slot || slot->state == ChordButtonState::Idle) {
            return out;
        }
        *slot = {};
        return out;
    }

    // MouseChordEventType::MouseWheel
    if (bypassed_ || input.wheelDelta == 0) {
        return out;
    }

    // Check held buttons ordered from most recently pressed to oldest
    std::array<size_t, kButtonSlotCount> heldOrder{};
    size_t heldCount = 0;
    for (size_t i = 0; i < kButtonSlotCount; ++i) {
        if (slots_[i].state != ChordButtonState::Idle) {
            heldOrder[heldCount++] = i;
        }
    }
    std::sort(heldOrder.begin(), heldOrder.begin() + static_cast<std::ptrdiff_t>(heldCount), [&](size_t a, size_t b) {
        return slots_[a].pressOrder > slots_[b].pressOrder;
    });

    const MouseShortcutBinding* matched = nullptr;
    size_t matchedSlotIdx = std::numeric_limits<size_t>::max();
    for (size_t i = 0; i < heldCount; ++i) {
        const size_t slotIdx = heldOrder[i];
        const MouseButtonTrigger btn = ButtonFromSlotIndex(slotIdx);
        const MouseShortcutBinding* candidate = FindBestBindingForButtonWheel(btn, input.modifiers);
        if (candidate != nullptr) {
            matched = candidate;
            matchedSlotIdx = slotIdx;
            break;
        }
    }

    if (matched != nullptr) {
        for (size_t i = 0; i < heldCount; ++i) {
            ButtonSlot& heldSlot = slots_[heldOrder[i]];
            heldSlot.pressStartMs = input.nowMs;
            if (heldSlot.state == ChordButtonState::Pending) {
                heldSlot.state = ChordButtonState::ChordActive;
            }
        }
        out.swallow = true;
        out.wheelTarget = matched->target;
        out.wheelDelta = matched->invert ? -input.wheelDelta : input.wheelDelta;
        out.stepOverride = matched->stepOverride;
        out.chordGeneration = slots_[matchedSlotIdx].generation;
        return out;
    }

    // Fallback: modifier-only wheel binding (e.g., Ctrl + Wheel)
    if (const MouseShortcutBinding* modMatched = FindModifierOnlyBindingForWheel(input.modifiers)) {
        if (lastModWheelGeneration_ == 0 || lastModWheelModifiers_ != input.modifiers) {
            lastModWheelModifiers_ = input.modifiers;
            lastModWheelGeneration_ = ++generationCounter_;
        }
        out.swallow = true;
        out.wheelTarget = modMatched->target;
        out.wheelDelta = modMatched->invert ? -input.wheelDelta : input.wheelDelta;
        out.stepOverride = modMatched->stepOverride;
        out.chordGeneration = lastModWheelGeneration_;
        return out;
    }

    return out;
}

bool MouseChordProcessor::CheckTimeout(uint64_t nowMs) noexcept {
    bool timedOut = false;
    for (auto& slot : slots_) {
        if (slot.state != ChordButtonState::Idle && nowMs >= slot.pressStartMs &&
            (nowMs - slot.pressStartMs) >= kMaxHoldDurationMs) {
            slot = {};
            timedOut = true;
        }
    }
    return timedOut;
}

bool MouseChordProcessor::HasActiveHold() const noexcept {
    for (const auto& slot : slots_) {
        if (slot.state != ChordButtonState::Idle) {
            return true;
        }
    }
    return false;
}

ChordButtonState MouseChordProcessor::GetButtonState(MouseButtonTrigger btn) const noexcept {
    const ButtonSlot* slot = SlotFor(btn);
    return slot ? slot->state : ChordButtonState::Idle;
}

uint32_t MouseChordProcessor::GetChordGeneration(MouseButtonTrigger btn) const noexcept {
    const ButtonSlot* slot = SlotFor(btn);
    return slot ? slot->generation : 0;
}

GlobalMouseHook* GlobalMouseHook::s_instance = nullptr;

GlobalMouseHook::~GlobalMouseHook() {
    Shutdown();
}

bool GlobalMouseHook::Initialize(HWND hostHwnd, const AppConfig& config, TrayLowLevelMouseCallback onTrayMouseEvent) {
    Shutdown();
    if (!hostHwnd) {
        return false;
    }
    hostHwnd_ = hostHwnd;
    onTrayMouseEvent_ = std::move(onTrayMouseEvent);
    initialized_ = true;
    UpdateConfig(config);
    return true;
}

void GlobalMouseHook::Shutdown() noexcept {
    initialized_ = false;
    trayHoverRequested_ = false;
    processor_.Reset();
    processor_.SetBypassed(false);

    if (watchdogTimerActive_ && hostHwnd_ && IsWindow(hostHwnd_)) {
        KillTimer(hostHwnd_, kWatchdogTimerId);
    }
    watchdogTimerActive_ = false;

    if (winEventHook_) {
        UnhookWinEvent(winEventHook_);
        winEventHook_ = nullptr;
    }
    if (mouseHook_) {
        UnhookWindowsHookEx(mouseHook_);
        mouseHook_ = nullptr;
    }
    if (s_instance == this) {
        s_instance = nullptr;
    }
    hostHwnd_ = nullptr;
    onTrayMouseEvent_ = nullptr;
    excludedProcesses_.clear();
}

void GlobalMouseHook::UpdateConfig(const AppConfig& config) {
    excludedProcesses_ = config.mouseExcludedProcesses;
    processor_.SetBindings(config.mouseShortcuts);

    if (!initialized_) {
        return;
    }

    SyncWinEventHook();
    RefreshForegroundBypass();
    SyncHooks();
    SyncWatchdogTimer();
}

bool GlobalMouseHook::SetTrayHoverHookNeeded(bool needed) {
    trayHoverRequested_ = needed;
    if (!initialized_) {
        return false;
    }
    SyncHooks();
    return IsHookActive();
}

void GlobalMouseHook::ResetHolds() noexcept {
    processor_.Reset();
    SyncWatchdogTimer();
}

bool GlobalMouseHook::HandleTimer(WPARAM timerId, uint64_t nowMs) noexcept {
    if (timerId != kWatchdogTimerId) {
        return false;
    }
    processor_.CheckTimeout(nowMs);
    SyncWatchdogTimer();
    return true;
}

void GlobalMouseHook::HandleReplayMessage(WPARAM wParam) noexcept {
    const auto btn = static_cast<MouseButtonTrigger>(wParam);
    if (btn != MouseButtonTrigger::None) {
        ReplayButtonTap(btn);
    }
}

void GlobalMouseHook::ReplayButtonTap(MouseButtonTrigger btn) noexcept {
    INPUT inputs[2]{};
    inputs[0].type = INPUT_MOUSE;
    inputs[0].mi.dwExtraInfo = MouseChordProcessor::kInjectedExtraInfo;
    inputs[1].type = INPUT_MOUSE;
    inputs[1].mi.dwExtraInfo = MouseChordProcessor::kInjectedExtraInfo;

    switch (btn) {
        case MouseButtonTrigger::XButton1:
            inputs[0].mi.dwFlags = MOUSEEVENTF_XDOWN;
            inputs[0].mi.mouseData = XBUTTON1;
            inputs[1].mi.dwFlags = MOUSEEVENTF_XUP;
            inputs[1].mi.mouseData = XBUTTON1;
            break;
        case MouseButtonTrigger::XButton2:
            inputs[0].mi.dwFlags = MOUSEEVENTF_XDOWN;
            inputs[0].mi.mouseData = XBUTTON2;
            inputs[1].mi.dwFlags = MOUSEEVENTF_XUP;
            inputs[1].mi.mouseData = XBUTTON2;
            break;
        case MouseButtonTrigger::Middle:
            inputs[0].mi.dwFlags = MOUSEEVENTF_MIDDLEDOWN;
            inputs[1].mi.dwFlags = MOUSEEVENTF_MIDDLEUP;
            break;
        case MouseButtonTrigger::Right:
            inputs[0].mi.dwFlags = MOUSEEVENTF_RIGHTDOWN;
            inputs[1].mi.dwFlags = MOUSEEVENTF_RIGHTUP;
            break;
        default:
            return;
    }

    SendInput(2, inputs, sizeof(INPUT));
}

uint8_t GlobalMouseHook::QueryCurrentModifiers() noexcept {
    uint8_t mods = MouseMod_None;
    if ((GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0) mods |= MouseMod_Ctrl;
    if ((GetAsyncKeyState(VK_MENU) & 0x8000) != 0) mods |= MouseMod_Alt;
    if ((GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0) mods |= MouseMod_Shift;
    if (((GetAsyncKeyState(VK_LWIN) & 0x8000) != 0) || ((GetAsyncKeyState(VK_RWIN) & 0x8000) != 0)) {
        mods |= MouseMod_Win;
    }
    return mods;
}

bool GlobalMouseHook::ShouldInstallMouseHook() const noexcept {
    return processor_.HasAnyBinding() || trayHoverRequested_;
}

void GlobalMouseHook::SyncHooks() noexcept {
    const bool needHook = initialized_ && ShouldInstallMouseHook();
    if (needHook) {
        if (!mouseHook_) {
            if (s_instance != nullptr && s_instance != this) {
                s_instance->Shutdown();
            }
            s_instance = this;
            HMODULE mod = GetModuleHandleW(nullptr);
            mouseHook_ = SetWindowsHookExW(WH_MOUSE_LL, GlobalMouseHook::LowLevelMouseProc, mod, 0);
            if (!mouseHook_ && s_instance == this) {
                s_instance = nullptr;
            }
        }
    } else {
        processor_.Reset();
        SyncWatchdogTimer();
        if (mouseHook_) {
            UnhookWindowsHookEx(mouseHook_);
            mouseHook_ = nullptr;
        }
        if (s_instance == this) {
            s_instance = nullptr;
        }
    }
}

void GlobalMouseHook::SyncWinEventHook() noexcept {
    const bool needWinEvent = initialized_ && processor_.HasAnyBinding() && !excludedProcesses_.empty();
    if (needWinEvent) {
        if (!winEventHook_) {
            if (s_instance != nullptr && s_instance != this) {
                s_instance->Shutdown();
            }
            s_instance = this;
            winEventHook_ = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                nullptr,
                GlobalMouseHook::WinEventProc,
                0,
                0,
                WINEVENT_OUTOFCONTEXT);
        }
    } else {
        if (winEventHook_) {
            UnhookWinEvent(winEventHook_);
            winEventHook_ = nullptr;
        }
        processor_.SetBypassed(false);
    }
}

void GlobalMouseHook::SyncWatchdogTimer() noexcept {
    if (!hostHwnd_ || !IsWindow(hostHwnd_)) {
        watchdogTimerActive_ = false;
        return;
    }
    const bool needTimer = initialized_ && processor_.HasActiveHold();
    if (needTimer && !watchdogTimerActive_) {
        if (SetTimer(hostHwnd_, kWatchdogTimerId, kWatchdogIntervalMs, nullptr) != 0) {
            watchdogTimerActive_ = true;
        }
    } else if (!needTimer && watchdogTimerActive_) {
        KillTimer(hostHwnd_, kWatchdogTimerId);
        watchdogTimerActive_ = false;
    }
}

void GlobalMouseHook::RefreshForegroundBypass() noexcept {
    if (excludedProcesses_.empty() || !processor_.HasAnyBinding()) {
        processor_.SetBypassed(false);
        return;
    }
    HWND fg = GetForegroundWindow();
    if (!fg) {
        processor_.SetBypassed(false);
        return;
    }
    DWORD pid = 0;
    GetWindowThreadProcessId(fg, &pid);
    if (pid == 0 || pid == GetCurrentProcessId()) {
        processor_.SetBypassed(false);
        return;
    }
    bool excluded = false;
    HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (hProc) {
        wchar_t pathBuf[1024]{};
        DWORD len = static_cast<DWORD>(std::size(pathBuf));
        if (QueryFullProcessImageNameW(hProc, 0, pathBuf, &len) && len > 0) {
            excluded = IsProcessPathExcluded(std::wstring_view(pathBuf, len), excludedProcesses_);
        }
        CloseHandle(hProc);
    }
    processor_.SetBypassed(excluded);
}

LRESULT CALLBACK GlobalMouseHook::LowLevelMouseProc(int nCode, WPARAM wParam, LPARAM lParam) {
    if (nCode != HC_ACTION || s_instance == nullptr || lParam == 0) {
        return CallNextHookEx(nullptr, nCode, wParam, lParam);
    }

    const auto* ms = reinterpret_cast<const MSLLHOOKSTRUCT*>(lParam);

    // Zero-overhead fast path for WM_MOUSEMOVE when tray icon is not being hovered
    if (wParam == WM_MOUSEMOVE) {
        if (s_instance->trayHoverRequested_ && s_instance->onTrayMouseEvent_) {
            if (s_instance->onTrayMouseEvent_(nCode, wParam, ms)) {
                return 1;
            }
        }
        return CallNextHookEx(nullptr, nCode, wParam, lParam);
    }

    MouseButtonTrigger btn = MouseButtonTrigger::None;
    bool isButtonEvent = false;
    bool isDown = false;
    if (wParam == WM_XBUTTONDOWN || wParam == WM_XBUTTONUP) {
        btn = MapXButton(HIWORD(ms->mouseData));
        isButtonEvent = true;
        isDown = (wParam == WM_XBUTTONDOWN);
    } else if (wParam == WM_MBUTTONDOWN || wParam == WM_MBUTTONUP) {
        btn = MouseButtonTrigger::Middle;
        isButtonEvent = true;
        isDown = (wParam == WM_MBUTTONDOWN);
    } else if (wParam == WM_RBUTTONDOWN || wParam == WM_RBUTTONUP) {
        btn = MouseButtonTrigger::Right;
        isButtonEvent = true;
        isDown = (wParam == WM_RBUTTONDOWN);
    }

    if (isButtonEvent) {
        if (btn == MouseButtonTrigger::None ||
            (!s_instance->processor_.HasBindingForButton(btn) &&
             s_instance->processor_.GetButtonState(btn) == ChordButtonState::Idle)) {
            return CallNextHookEx(nullptr, nCode, wParam, lParam);
        }

        MouseChordInput in{};
        in.type = isDown ? MouseChordEventType::ButtonDown : MouseChordEventType::ButtonUp;
        in.button = btn;
        in.nowMs = GetTickCount64();
        in.extraInfo = ms->dwExtraInfo;
        in.modifiers = s_instance->processor_.UsesModifiers() ? QueryCurrentModifiers() : MouseMod_None;

        const MouseChordOutput out = s_instance->processor_.ProcessEvent(in);
        s_instance->SyncWatchdogTimer();

        if (out.replayTap != MouseButtonTrigger::None && s_instance->hostHwnd_ && IsWindow(s_instance->hostHwnd_)) {
            PostMessageW(s_instance->hostHwnd_, WM_APP_MOUSE_CHORD_REPLAY, static_cast<WPARAM>(out.replayTap), 0);
        }
        if (out.swallow) {
            return 1;
        }
        return CallNextHookEx(nullptr, nCode, wParam, lParam);
    }

    if (wParam == WM_MOUSEWHEEL) {
        const int wheelDelta = static_cast<short>(HIWORD(ms->mouseData));
        MouseChordInput in{};
        in.type = MouseChordEventType::MouseWheel;
        in.wheelDelta = wheelDelta;
        in.nowMs = GetTickCount64();
        in.extraInfo = ms->dwExtraInfo;
        in.modifiers = s_instance->processor_.UsesModifiers() ? QueryCurrentModifiers() : MouseMod_None;

        const MouseChordOutput out = s_instance->processor_.ProcessEvent(in);
        if (out.swallow) {
            if (out.wheelTarget != MouseChordTarget::None && s_instance->hostHwnd_ && IsWindow(s_instance->hostHwnd_)) {
                const WORD targetAndStep = MAKEWORD(
                    static_cast<uint8_t>(out.wheelTarget),
                    static_cast<uint8_t>(std::clamp(out.stepOverride, 0, 50)));
                PostMessageW(
                    s_instance->hostHwnd_,
                    WM_APP_MOUSE_CHORD_WHEEL,
                    MAKEWPARAM(targetAndStep, static_cast<WORD>(static_cast<short>(out.wheelDelta))),
                    static_cast<LPARAM>(out.chordGeneration));
            }
            return 1;
        }

        if (s_instance->trayHoverRequested_ && s_instance->onTrayMouseEvent_) {
            if (s_instance->onTrayMouseEvent_(nCode, wParam, ms)) {
                return 1;
            }
        }
        return CallNextHookEx(nullptr, nCode, wParam, lParam);
    }

    return CallNextHookEx(nullptr, nCode, wParam, lParam);
}

void CALLBACK GlobalMouseHook::WinEventProc(
    HWINEVENTHOOK,
    DWORD event,
    HWND,
    LONG,
    LONG,
    DWORD,
    DWORD)
{
    if (s_instance != nullptr && event == EVENT_SYSTEM_FOREGROUND) {
        s_instance->RefreshForegroundBypass();
        s_instance->SyncWatchdogTimer();
    }
}

} // namespace luma
