#include "input/mouse_chord.h"
#include "core/config.h"

#include <shellapi.h>

#include <algorithm>
#include <cwctype>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <iterator>
#include <limits>
#include <sstream>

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
    path.remove_prefix(slashPos + 1);
    return path;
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

bool IsForegroundFullscreenGame() noexcept {
    QUERY_USER_NOTIFICATION_STATE state = QUNS_ACCEPTS_NOTIFICATIONS;
    if (FAILED(SHQueryUserNotificationState(&state))) {
        return false;
    }
    return state == QUNS_RUNNING_D3D_FULL_SCREEN ||
           state == QUNS_BUSY ||
           state == QUNS_PRESENTATION_MODE;
}

int64_t QueryQpcNow() noexcept {
    LARGE_INTEGER li{};
    QueryPerformanceCounter(&li);
    return li.QuadPart;
}

int64_t QueryQpcFreq() noexcept {
    LARGE_INTEGER li{};
    QueryPerformanceFrequency(&li);
    return li.QuadPart;
}

int64_t QpcDeltaUs(int64_t start, int64_t end, int64_t freq) noexcept {
    if (start <= 0 || end <= 0 || end < start || freq <= 0) {
        return -1;
    }
    return ((end - start) * 1000000LL) / freq;
}

const char* ButtonTriggerName(MouseButtonTrigger btn) noexcept {
    switch (btn) {
        case MouseButtonTrigger::XButton1: return "XButton1";
        case MouseButtonTrigger::XButton2: return "XButton2";
        case MouseButtonTrigger::Middle:   return "Middle";
        case MouseButtonTrigger::Right:    return "Right";
        case MouseButtonTrigger::None:
        default:                           return "None";
    }
}

const char* ButtonModeName(MouseButtonMode mode) noexcept {
    switch (mode) {
        case MouseButtonMode::AlwaysDefer:       return "defer";
        case MouseButtonMode::AlwaysPassThrough: return "passthrough";
        case MouseButtonMode::Auto:
        default:                                 return "auto";
    }
}

size_t TraceSlotIndex(MouseButtonTrigger btn) noexcept {
    switch (btn) {
        case MouseButtonTrigger::XButton1: return 0;
        case MouseButtonTrigger::XButton2: return 1;
        case MouseButtonTrigger::Middle:   return 2;
        case MouseButtonTrigger::Right:    return 3;
        default:                           return 4;
    }
}

} // namespace

std::string FormatMouseTapLatencyRecord(const MouseTapLatencyRecord& rec) {
    const int64_t refreshFgUs = QpcDeltaUs(rec.qpcDownEnter, rec.qpcDownRefreshEnd, rec.qpcFreq);
    const int64_t downHookUs = QpcDeltaUs(rec.qpcDownEnter, rec.qpcDownExit, rec.qpcFreq);
    const int64_t upHookUs = QpcDeltaUs(rec.qpcUpEnter, rec.qpcUpExit, rec.qpcFreq);
    const int64_t postToReplayUs = QpcDeltaUs(rec.qpcUpPostReplay, rec.qpcReplayEnter, rec.qpcFreq);
    const int64_t sendInputUs = QpcDeltaUs(rec.qpcSendInputStart, rec.qpcSendInputEnd, rec.qpcFreq);
    const int64_t sendToInjDownUs = QpcDeltaUs(rec.qpcSendInputStart, rec.qpcInjDownExit, rec.qpcFreq);
    const int64_t sendToInjUpUs = QpcDeltaUs(rec.qpcSendInputStart, rec.qpcInjUpExit, rec.qpcFreq);
    const int64_t releaseToInjUpUs = QpcDeltaUs(rec.qpcUpEnter, rec.qpcInjUpExit, rec.qpcFreq);
    const uint64_t holdMs = (rec.upTick64 >= rec.downTick64 && rec.downTick64 > 0)
        ? (rec.upTick64 - rec.downTick64)
        : 0;

    std::ostringstream oss;
    oss << "btn=" << ButtonTriggerName(rec.button)
        << " mode=" << ButtonModeName(rec.configuredMode)
        << " deferred=" << (rec.deferredTap ? 1 : 0)
        << " bypassed=" << (rec.bypassed ? 1 : 0)
        << " swallow_down=" << (rec.swallowedDown ? 1 : 0)
        << " swallow_up=" << (rec.swallowedUp ? 1 : 0)
        << " replayed=" << (rec.replayed ? 1 : 0)
        << " wheel=" << (rec.hasWheel ? 1 : 0)
        << " hold_ms=" << holdMs
        << " down_q_lag_ms=" << rec.downQueueLagMs
        << " refresh_fg_us=" << refreshFgUs
        << " down_hook_us=" << downHookUs
        << " up_q_lag_ms=" << rec.upQueueLagMs
        << " up_hook_us=" << upHookUs
        << " post_to_replay_us=" << postToReplayUs
        << " sendinput_us=" << sendInputUs
        << " send_to_inj_down_us=" << sendToInjDownUs
        << " send_to_inj_up_us=" << sendToInjUpUs
        << " release_to_inj_up_us=" << releaseToInjUpUs
        << " sent=" << rec.sendInputSent
        << " inj_fallback=" << (rec.injFallbackMatched ? 1 : 0)
        << " down_flags=0x" << std::hex << rec.downFlags
        << " down_extra=0x" << rec.downExtraInfo
        << " up_flags=0x" << rec.upFlags
        << " up_extra=0x" << rec.upExtraInfo
        << " inj_down_extra=0x" << rec.injDownExtraInfo
        << " inj_up_extra=0x" << rec.injUpExtraInfo
        << std::dec;
    if (releaseToInjUpUs >= 0) {
        const double releaseMs = static_cast<double>(releaseToInjUpUs) / 1000.0;
        const double totalFromDriverUpMs = static_cast<double>(rec.upQueueLagMs) + releaseMs;
        oss << std::fixed << std::setprecision(3)
            << " release_to_inj_up_ms=" << releaseMs
            << " raw_up_to_inj_up_ms=" << totalFromDriverUpMs;
    }
    return oss.str();
}

ForegroundModeDecision EvaluateForegroundMouseMode(
    MouseButtonMode mode,
    bool hasAnyBinding,
    std::wstring_view foregroundProcessPath,
    const std::vector<std::wstring>& excludedProcesses,
    const std::vector<std::wstring>& passthroughProcesses,
    bool isFullscreenGame) noexcept
{
    if (!hasAnyBinding) {
        return {};
    }
    if (IsProcessPathExcluded(foregroundProcessPath, excludedProcesses)) {
        return {true, false};
    }
    switch (mode) {
        case MouseButtonMode::AlwaysPassThrough:
            return {false, false};
        case MouseButtonMode::AlwaysDefer:
            return {false, true};
        case MouseButtonMode::Auto:
        default: {
            const bool passthrough =
                isFullscreenGame ||
                IsProcessPathExcluded(foregroundProcessPath, passthroughProcesses);
            return {false, !passthrough};
        }
    }
}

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
            if (other.target != target && hasSelf) {
                other.button = oldSelfBtn;
                other.modifiers = oldSelfMods;
            } else {
                // Target already has a secondary binding on the exact new trigger, or self had none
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
            const bool keepSwallowedDown = slots_[i].swallowedDown;
            slots_[i] = {};
            slots_[i].swallowedDown = keepSwallowedDown;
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
        for (auto& slot : slots_) {
            const bool keepSwallowedDown = slot.swallowedDown;
            slot = {};
            slot.swallowedDown = keepSwallowedDown;
        }
        lastModWheelModifiers_ = 0;
        lastModWheelGeneration_ = 0;
    }
}

void MouseChordProcessor::SetDeferredTapEnabled(bool enabled) noexcept {
    deferredTapEnabled_ = enabled;
}

void MouseChordProcessor::Reset(bool preserveSwallowedDown) noexcept {
    if (preserveSwallowedDown) {
        for (auto& slot : slots_) {
            const bool keepSwallowedDown = slot.swallowedDown;
            slot = {};
            slot.swallowedDown = keepSwallowedDown;
        }
    } else {
        slots_ = {};
    }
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
        if (bypassed_) {
            *slot = {};
            return out;
        }
        if (slot->state == ChordButtonState::Idle) {
            if (!HasMatchingBindingForButtonDown(input.button, input.modifiers)) {
                slot->swallowedDown = false;
                return out;
            }
            slot->state = ChordButtonState::Pending;
            slot->pressStartMs = input.nowMs;
            slot->pressOrder = ++pressOrderCounter_;
            slot->generation = ++generationCounter_;
            slot->swallowedDown = deferredTapEnabled_ && IsDeferrableButton(input.button);
        }
        out.swallow = slot->swallowedDown;
        return out;
    }

    if (input.type == MouseChordEventType::ButtonUp) {
        ButtonSlot* slot = SlotFor(input.button);
        if (!slot) {
            return out;
        }
        if (slot->state == ChordButtonState::Idle) {
            if (slot->swallowedDown) {
                slot->swallowedDown = false;
                out.swallow = true;
            }
            return out;
        }
        const ChordButtonState prevState = slot->state;
        const bool wasSwallowedDown = slot->swallowedDown;
        *slot = {};
        if (wasSwallowedDown) {
            out.swallow = true;
            if (prevState == ChordButtonState::Pending) {
                out.replayTap = input.button;
            }
        }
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
            const bool keepSwallowedDown = slot.swallowedDown;
            slot = {};
            slot.swallowedDown = keepSwallowedDown;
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

bool MouseChordProcessor::HasSwallowedDown(MouseButtonTrigger btn) const noexcept {
    const ButtonSlot* slot = SlotFor(btn);
    return slot ? slot->swallowedDown : false;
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
    qpcFreq_ = QueryQpcFreq();
    initialized_ = true;
    UpdateConfig(config);
    return true;
}

void GlobalMouseHook::Shutdown() noexcept {
    try {
        FlushLatencyLogs();
    } catch (...) {
        OutputDebugStringW(L"LumaTray: FlushLatencyLogs threw during Shutdown.\n");
    }
    initialized_ = false;
    trayHoverRequested_ = false;
    processor_.Reset();
    processor_.SetBypassed(false);
    processor_.SetDeferredTapEnabled(false);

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
    buttonMode_ = MouseButtonMode::Auto;
    latencyLogEnabled_ = true;
    excludedProcesses_.clear();
    passthroughProcesses_.clear();
    activeTraces_ = {};
    replayGuards_ = {};
    pendingReplayTraces_.clear();
    completedLatencyLogs_.clear();
    replayTapFn_ = &GlobalMouseHook::ReplayButtonTap;
}

void GlobalMouseHook::UpdateConfig(const AppConfig& config) {
    buttonMode_ = config.mouseButtonMode;
    latencyLogEnabled_ = config.mouseLatencyLog;
    excludedProcesses_ = config.mouseExcludedProcesses;
    passthroughProcesses_ = config.mousePassthroughProcesses;
    processor_.SetBindings(config.mouseShortcuts);
    if (!latencyLogEnabled_) {
        activeTraces_ = {};
        pendingReplayTraces_.clear();
        completedLatencyLogs_.clear();
    }

    if (!initialized_) {
        return;
    }

    SyncWinEventHook();
    RefreshForegroundMode();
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
    processor_.Reset(true);
    activeTraces_ = {};
    replayGuards_ = {};
    SyncWatchdogTimer();
}

bool GlobalMouseHook::HandleTimer(WPARAM timerId, uint64_t nowMs) noexcept {
    if (timerId != kWatchdogTimerId) {
        return false;
    }
    if (processor_.CheckTimeout(nowMs)) {
        for (size_t i = 0; i < activeTraces_.size(); ++i) {
            if (activeTraces_[i].active &&
                processor_.GetButtonState(static_cast<MouseButtonTrigger>(i + 1)) == ChordButtonState::Idle) {
                activeTraces_[i] = {};
            }
        }
    }
    SyncWatchdogTimer();
    return true;
}

bool GlobalMouseHook::TryConsumeExpectedReplay(MouseButtonTrigger btn, bool isDown, int64_t nowQpc) noexcept {
    const size_t idx = TraceSlotIndex(btn);
    if (idx >= replayGuards_.size()) {
        return false;
    }
    ExpectedReplayGuard& guard = replayGuards_[idx];
    if (guard.lastArmedQpc <= 0) {
        return false;
    }
    const int64_t maxWindow = (qpcFreq_ > 0) ? (qpcFreq_ / 2) : 5000000LL;
    if (nowQpc < guard.lastArmedQpc || (nowQpc - guard.lastArmedQpc) > maxWindow) {
        guard = {};
        return false;
    }
    if (isDown && guard.pendingDown > 0) {
        --guard.pendingDown;
        return true;
    }
    if (!isDown && guard.pendingUp > 0) {
        --guard.pendingUp;
        return true;
    }
    return false;
}

void GlobalMouseHook::HandleReplayMessage(WPARAM wParam) {
    const int64_t qpcEnter = QueryQpcNow();
    const auto btn = static_cast<MouseButtonTrigger>(wParam);
    if (btn == MouseButtonTrigger::None) {
        return;
    }

    const size_t guardIdx = TraceSlotIndex(btn);
    if (guardIdx < replayGuards_.size()) {
        ExpectedReplayGuard& guard = replayGuards_[guardIdx];
        const int64_t maxWindow = (qpcFreq_ > 0) ? (qpcFreq_ / 2) : 5000000LL;
        if (guard.lastArmedQpc > 0 && (qpcEnter - guard.lastArmedQpc) > maxWindow) {
            guard = {};
        }
        ++guard.pendingDown;
        ++guard.pendingUp;
        guard.lastArmedQpc = qpcEnter;
    }

    uint64_t matchedTraceId = 0;
    if (latencyLogEnabled_) {
        for (auto& trace : pendingReplayTraces_) {
            if (trace.button == btn && trace.qpcReplayEnter == 0) {
                if (trace.traceId == 0) {
                    trace.traceId = nextTraceId_++;
                    if (nextTraceId_ == 0) nextTraceId_ = 1;
                }
                trace.qpcReplayEnter = qpcEnter;
                trace.qpcSendInputStart = QueryQpcNow();
                matchedTraceId = trace.traceId;
                break;
            }
        }
    }

    const UINT sent = replayTapFn_(btn);
    const int64_t qpcEnd = latencyLogEnabled_ ? QueryQpcNow() : 0;

    if (sent < 2 && guardIdx < replayGuards_.size()) {
        ExpectedReplayGuard& guard = replayGuards_[guardIdx];
        if (sent == 0 && guard.pendingDown > 0) {
            --guard.pendingDown;
        }
        if (guard.pendingUp > 0) {
            --guard.pendingUp;
        }
        if (guard.pendingDown == 0 && guard.pendingUp == 0) {
            guard.lastArmedQpc = 0;
        }
    }

    if (latencyLogEnabled_ && matchedTraceId != 0) {
        bool updated = false;
        for (auto it = pendingReplayTraces_.begin(); it != pendingReplayTraces_.end(); ++it) {
            if (it->traceId == matchedTraceId) {
                it->qpcSendInputEnd = qpcEnd;
                it->sendInputSent = sent;
                if (sent < 2) {
                    if (completedLatencyLogs_.size() < 64) {
                        completedLatencyLogs_.push_back(*it);
                    }
                    pendingReplayTraces_.erase(it);
                    if (hostHwnd_ && IsWindow(hostHwnd_)) {
                        PostMessageW(hostHwnd_, WM_APP_MOUSE_LATENCY_FLUSH, 0, 0);
                    }
                }
                updated = true;
                break;
            }
        }
        if (!updated) {
            for (auto it = completedLatencyLogs_.rbegin(); it != completedLatencyLogs_.rend(); ++it) {
                if (it->traceId == matchedTraceId) {
                    it->qpcSendInputEnd = qpcEnd;
                    it->sendInputSent = sent;
                    break;
                }
            }
        }
    }
}

bool GlobalMouseHook::DispatchLowLevelMouseForTest(WPARAM wParam, const MSLLHOOKSTRUCT& ms) {
    return ProcessLowLevelMouse(HC_ACTION, wParam, &ms) == 1;
}

int GlobalMouseHook::PendingGuardDownForTest(MouseButtonTrigger btn) const noexcept {
    const size_t idx = TraceSlotIndex(btn);
    return (idx < replayGuards_.size()) ? replayGuards_[idx].pendingDown : 0;
}

int GlobalMouseHook::PendingGuardUpForTest(MouseButtonTrigger btn) const noexcept {
    const size_t idx = TraceSlotIndex(btn);
    return (idx < replayGuards_.size()) ? replayGuards_[idx].pendingUp : 0;
}

void GlobalMouseHook::FlushLatencyLogs() {
    if (!latencyLogEnabled_) {
        completedLatencyLogs_.clear();
        return;
    }

    const uint64_t nowMs = GetTickCount64();
    for (auto it = pendingReplayTraces_.begin(); it != pendingReplayTraces_.end();) {
        if (it->upTick64 > 0 && nowMs >= it->upTick64 && (nowMs - it->upTick64) > 2000) {
            completedLatencyLogs_.push_back(*it);
            it = pendingReplayTraces_.erase(it);
        } else {
            ++it;
        }
    }

    if (completedLatencyLogs_.empty()) {
        return;
    }

    auto toWrite = std::move(completedLatencyLogs_);
    completedLatencyLogs_.clear();

    const std::wstring logPath = ConfigManager::GetMouseLatencyLogPath();
    std::error_code ec;
    std::filesystem::create_directories(std::filesystem::path(logPath).parent_path(), ec);

    const bool writeHeader = !std::filesystem::exists(std::filesystem::path(logPath), ec) ||
                             std::filesystem::file_size(std::filesystem::path(logPath), ec) == 0;

    std::ofstream out{std::filesystem::path(logPath), std::ios::app | std::ios::binary};
    if (!out.is_open()) {
        return;
    }
    if (writeHeader) {
        out << "# LumaTray Mouse Chord QPC Latency Log (us = microseconds, ms = milliseconds)\n";
    }

    SYSTEMTIME st{};
    GetLocalTime(&st);
    for (const auto& rec : toWrite) {
        out << std::setfill('0')
            << std::setw(4) << st.wYear << "-"
            << std::setw(2) << st.wMonth << "-"
            << std::setw(2) << st.wDay << " "
            << std::setw(2) << st.wHour << ":"
            << std::setw(2) << st.wMinute << ":"
            << std::setw(2) << st.wSecond << "."
            << std::setw(3) << st.wMilliseconds << " "
            << FormatMouseTapLatencyRecord(rec) << "\n";
    }
}

UINT GlobalMouseHook::ReplayButtonTap(MouseButtonTrigger btn) noexcept {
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
            return 0;
    }

    return SendInput(2, inputs, sizeof(INPUT));
}

uint8_t GlobalMouseHook::QueryCurrentModifiers() noexcept {
    uint8_t mods = MouseMod_None;
    if ((static_cast<uint16_t>(GetAsyncKeyState(VK_CONTROL)) & 0x8000u) != 0) mods |= MouseMod_Ctrl;
    if ((static_cast<uint16_t>(GetAsyncKeyState(VK_MENU)) & 0x8000u) != 0) mods |= MouseMod_Alt;
    if ((static_cast<uint16_t>(GetAsyncKeyState(VK_SHIFT)) & 0x8000u) != 0) mods |= MouseMod_Shift;
    if (((static_cast<uint16_t>(GetAsyncKeyState(VK_LWIN)) & 0x8000u) != 0) ||
        ((static_cast<uint16_t>(GetAsyncKeyState(VK_RWIN)) & 0x8000u) != 0)) {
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
    const bool needWinEvent = initialized_ && processor_.HasAnyBinding() &&
                              (!excludedProcesses_.empty() || buttonMode_ == MouseButtonMode::Auto);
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

void GlobalMouseHook::RefreshForegroundMode() noexcept {
    if (!processor_.HasAnyBinding()) {
        processor_.SetBypassed(false);
        processor_.SetDeferredTapEnabled(false);
        return;
    }

    const bool needProcessPath =
        !excludedProcesses_.empty() ||
        (buttonMode_ == MouseButtonMode::Auto && !passthroughProcesses_.empty());

    wchar_t pathBuf[1024]{};
    std::wstring_view processPath;
    if (needProcessPath) {
        HWND fg = GetForegroundWindow();
        if (fg) {
            DWORD pid = 0;
            GetWindowThreadProcessId(fg, &pid);
            if (pid != 0 && pid != GetCurrentProcessId()) {
                HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
                if (hProc) {
                    DWORD len = static_cast<DWORD>(std::size(pathBuf));
                    if (QueryFullProcessImageNameW(hProc, 0, pathBuf, &len) && len > 0) {
                        processPath = std::wstring_view(pathBuf, len);
                    }
                    CloseHandle(hProc);
                }
            }
        }
    }

    bool fullscreenGame = false;
    if (buttonMode_ == MouseButtonMode::Auto &&
        !IsProcessPathExcluded(processPath, excludedProcesses_) &&
        !IsProcessPathExcluded(processPath, passthroughProcesses_)) {
        fullscreenGame = IsForegroundFullscreenGame();
    }

    const ForegroundModeDecision decision = EvaluateForegroundMouseMode(
        buttonMode_,
        true,
        processPath,
        excludedProcesses_,
        passthroughProcesses_,
        fullscreenGame);
    processor_.SetBypassed(decision.bypassed);
    processor_.SetDeferredTapEnabled(decision.deferredTap);
}

LRESULT CALLBACK GlobalMouseHook::LowLevelMouseProc(int nCode, WPARAM wParam, LPARAM lParam) {
    if (nCode != HC_ACTION || s_instance == nullptr || lParam == 0) {
        return CallNextHookEx(nullptr, nCode, wParam, lParam);
    }
    const auto* ms = reinterpret_cast<const MSLLHOOKSTRUCT*>(lParam);
    const LRESULT res = s_instance->ProcessLowLevelMouse(nCode, wParam, ms);
    if (res != 0) {
        return res;
    }
    return CallNextHookEx(nullptr, nCode, wParam, lParam);
}

LRESULT GlobalMouseHook::ProcessLowLevelMouse(int nCode, WPARAM wParam, const MSLLHOOKSTRUCT* ms) {
    if (nCode != HC_ACTION || ms == nullptr) {
        return 0;
    }

    // Zero-overhead fast path for WM_MOUSEMOVE when tray icon is not being hovered
    if (wParam == WM_MOUSEMOVE) {
        if (trayHoverRequested_ && onTrayMouseEvent_) {
            if (onTrayMouseEvent_(nCode, wParam, ms)) {
                return 1;
            }
        }
        return 0;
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
            (!processor_.HasBindingForButton(btn) &&
             processor_.GetButtonState(btn) == ChordButtonState::Idle &&
             !processor_.HasSwallowedDown(btn))) {
            return 0;
        }

        const bool logEnabled = latencyLogEnabled_;
        const int64_t qpcEnter = QueryQpcNow();
        const bool exactExtra = (ms->dwExtraInfo == MouseChordProcessor::kInjectedExtraInfo);
        const bool injectedFlag = (ms->flags & LLMHF_INJECTED) != 0;
        const bool consumedExpected =
            (exactExtra || injectedFlag) ? TryConsumeExpectedReplay(btn, isDown, qpcEnter) : false;
        const bool isSelfInjected = exactExtra || (injectedFlag && consumedExpected);

        if (isSelfInjected) {
            if (logEnabled) {
                const int64_t qpcExit = QueryQpcNow();
                for (auto it = pendingReplayTraces_.begin(); it != pendingReplayTraces_.end(); ++it) {
                    if (it->button != btn || it->qpcReplayEnter == 0) {
                        continue;
                    }
                    if (isDown && it->qpcInjDownEnter == 0) {
                        it->qpcInjDownEnter = qpcEnter;
                        it->qpcInjDownExit = qpcExit;
                        it->injDownFlags = ms->flags;
                        it->injDownExtraInfo = ms->dwExtraInfo;
                        if (!exactExtra) {
                            it->injFallbackMatched = true;
                        }
                        break;
                    }
                    if (!isDown && it->qpcInjUpEnter == 0) {
                        it->qpcInjUpEnter = qpcEnter;
                        it->qpcInjUpExit = qpcExit;
                        it->injUpFlags = ms->flags;
                        it->injUpExtraInfo = ms->dwExtraInfo;
                        if (!exactExtra) {
                            it->injFallbackMatched = true;
                        }
                        if (completedLatencyLogs_.size() < 64) {
                            completedLatencyLogs_.push_back(*it);
                        }
                        pendingReplayTraces_.erase(it);
                        if (hostHwnd_ && IsWindow(hostHwnd_)) {
                            PostMessageW(hostHwnd_, WM_APP_MOUSE_LATENCY_FLUSH, 0, 0);
                        }
                        break;
                    }
                }
            }
            return 0;
        }

        const size_t traceIdx = TraceSlotIndex(btn);
        const bool trackPhysicalDown =
            logEnabled && isDown && traceIdx < activeTraces_.size() &&
            processor_.GetButtonState(btn) == ChordButtonState::Idle;
        const bool trackPhysicalUp =
            logEnabled && !isDown && traceIdx < activeTraces_.size() &&
            activeTraces_[traceIdx].active;

        int64_t qpcRefreshEnd = 0;
        if (isDown &&
            processor_.GetButtonState(btn) == ChordButtonState::Idle &&
            processor_.HasBindingForButton(btn)) {
            RefreshForegroundMode();
            if (logEnabled) {
                qpcRefreshEnd = QueryQpcNow();
            }
        }

        const uint64_t nowMs = GetTickCount64();
        MouseChordInput in{};
        in.type = isDown ? MouseChordEventType::ButtonDown : MouseChordEventType::ButtonUp;
        in.button = btn;
        in.nowMs = nowMs;
        in.extraInfo = ms->dwExtraInfo;
        in.modifiers = processor_.UsesModifiers() ? QueryCurrentModifiers() : MouseMod_None;

        const MouseChordOutput out = processor_.ProcessEvent(in);
        SyncWatchdogTimer();

        int64_t qpcPostReplay = 0;
        if (out.replayTap != MouseButtonTrigger::None && hostHwnd_ && IsWindow(hostHwnd_)) {
            PostMessageW(hostHwnd_, WM_APP_MOUSE_CHORD_REPLAY, static_cast<WPARAM>(out.replayTap), 0);
            if (logEnabled) {
                qpcPostReplay = QueryQpcNow();
            }
        }

        if (logEnabled) {
            const int64_t qpcExit = QueryQpcNow();
            if (trackPhysicalDown) {
                MouseTapLatencyRecord& tr = activeTraces_[traceIdx];
                tr = {};
                tr.active = true;
                tr.button = btn;
                tr.configuredMode = buttonMode_;
                tr.deferredTap = processor_.IsDeferredTapEnabled();
                tr.bypassed = processor_.IsBypassed();
                tr.swallowedDown = out.swallow;
                tr.downFlags = ms->flags;
                tr.downExtraInfo = ms->dwExtraInfo;
                tr.downTick64 = nowMs;
                tr.downQueueLagMs = static_cast<int32_t>(GetTickCount() - ms->time);
                tr.qpcFreq = qpcFreq_;
                tr.qpcDownEnter = qpcEnter;
                tr.qpcDownRefreshEnd = qpcRefreshEnd;
                tr.qpcDownExit = qpcExit;
            } else if (trackPhysicalUp) {
                MouseTapLatencyRecord tr = activeTraces_[traceIdx];
                activeTraces_[traceIdx] = {};
                tr.active = false;
                tr.swallowedUp = out.swallow;
                tr.replayed = (out.replayTap != MouseButtonTrigger::None);
                tr.upFlags = ms->flags;
                tr.upExtraInfo = ms->dwExtraInfo;
                tr.upTick64 = nowMs;
                tr.upQueueLagMs = static_cast<int32_t>(GetTickCount() - ms->time);
                tr.qpcUpEnter = qpcEnter;
                tr.qpcUpPostReplay = qpcPostReplay;
                tr.qpcUpExit = qpcExit;
                if (tr.replayed) {
                    tr.traceId = nextTraceId_++;
                    if (nextTraceId_ == 0) nextTraceId_ = 1;
                    if (pendingReplayTraces_.size() >= 16) {
                        pendingReplayTraces_.erase(pendingReplayTraces_.begin());
                    }
                    pendingReplayTraces_.push_back(tr);
                } else {
                    if (completedLatencyLogs_.size() < 64) {
                        completedLatencyLogs_.push_back(tr);
                    }
                    if (hostHwnd_ && IsWindow(hostHwnd_)) {
                        PostMessageW(hostHwnd_, WM_APP_MOUSE_LATENCY_FLUSH, 0, 0);
                    }
                }
            }
        }

        return out.swallow ? 1 : 0;
    }

    if (wParam == WM_MOUSEWHEEL) {
        const int wheelDelta = static_cast<short>(HIWORD(ms->mouseData));
        MouseChordInput in{};
        in.type = MouseChordEventType::MouseWheel;
        in.wheelDelta = wheelDelta;
        in.nowMs = GetTickCount64();
        in.extraInfo = ms->dwExtraInfo;
        in.modifiers = processor_.UsesModifiers() ? QueryCurrentModifiers() : MouseMod_None;

        const MouseChordOutput out = processor_.ProcessEvent(in);
        if (out.swallow) {
            if (latencyLogEnabled_) {
                for (auto& tr : activeTraces_) {
                    if (tr.active) {
                        tr.hasWheel = true;
                    }
                }
            }
            if (out.wheelTarget != MouseChordTarget::None && hostHwnd_ && IsWindow(hostHwnd_)) {
                const WORD targetAndStep = MAKEWORD(
                    static_cast<uint8_t>(out.wheelTarget),
                    static_cast<uint8_t>(std::clamp(out.stepOverride, 0, 50)));
                PostMessageW(
                    hostHwnd_,
                    WM_APP_MOUSE_CHORD_WHEEL,
                    MAKEWPARAM(targetAndStep, static_cast<WORD>(static_cast<short>(out.wheelDelta))),
                    static_cast<LPARAM>(out.chordGeneration));
            }
            return 1;
        }

        if (trayHoverRequested_ && onTrayMouseEvent_) {
            if (onTrayMouseEvent_(nCode, wParam, ms)) {
                return 1;
            }
        }
        return 0;
    }

    return 0;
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
        s_instance->RefreshForegroundMode();
        s_instance->SyncWatchdogTimer();
    }
}

} // namespace luma
