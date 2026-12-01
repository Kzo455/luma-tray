#pragma once

#include "core/types.h"

#include <cstdint>
#include <functional>
#include <string>
#include <unordered_map>
#include <vector>

namespace luma {

struct HidUsageEvent {
    uint16_t usagePage = 0;
    uint16_t usage = 0;
    int32_t value = 0;
    int32_t logicalMin = 0;
    int32_t logicalMax = 0;
    bool isButton = true;
    bool isPressed = false;
};

struct HidDeviceReport {
    uintptr_t deviceKey = 0;
    uint8_t reportId = 0;
    uint16_t vendorId = 0;
    uint16_t productId = 0;
    std::wstring deviceName;
    std::vector<HidUsageEvent> events;
    bool includesButtonState = true;
};

struct HidTriggeredAction {
    HidAction action = HidAction::None;
    int32_t stepOverride = 0;
    bool isAbsolute = false;
    int absoluteValue = 0;
};

// Pure logic processor for HID events, custom bindings, per-device held state, repeat & 10s safety timeout
class HidInputProcessor {
public:
    static constexpr uint64_t kInitialRepeatDelayMs = 400;
    static constexpr uint64_t kRepeatIntervalMs = 120;
    static constexpr uint64_t kMaxHoldDurationMs = 10000;

    void SetBindings(std::vector<HidBinding> bindings);
    const std::vector<HidBinding>& Bindings() const noexcept { return bindings_; }

    void SetInspectorEnabled(bool enabled) noexcept { inspectorEnabled_ = enabled; }
    bool InspectorEnabled() const noexcept { return inspectorEnabled_; }

    std::vector<HidTriggeredAction> ProcessReport(
        const HidDeviceReport& report,
        uint64_t nowMs,
        std::vector<HidInspectorLogEntry>* outInspectorLogs = nullptr);

    std::vector<HidTriggeredAction> TickRepeat(uint64_t nowMs);

    void RemoveDevice(uintptr_t deviceKey);
    void ClearHeld();
    bool HasHeldDevices() const noexcept { return !heldDevices_.empty(); }
    size_t HeldDeviceCount() const noexcept { return heldDevices_.size(); }

private:
    static constexpr uint64_t MakeHoldKey(uintptr_t deviceKey, uint8_t reportId) noexcept {
        return (static_cast<uint64_t>(deviceKey) << 8u) ^ static_cast<uint64_t>(reportId);
    }

    struct HeldState {
        uintptr_t deviceKey = 0;
        uint8_t reportId = 0;
        uint16_t usagePage = 0;
        uint16_t usage = 0;
        HidAction action = HidAction::None;
        int32_t stepOverride = 0;
        uint64_t pressStartMs = 0;
        uint64_t nextRepeatMs = 0;
    };

    const HidBinding* MatchBinding(uint16_t usagePage, uint16_t usage, uint16_t vid, uint16_t pid) const noexcept;

    std::vector<HidBinding> bindings_;
    std::unordered_map<uint64_t, HeldState> heldDevices_;
    bool inspectorEnabled_ = false;
};

class HidListener {
public:
    using ActionCallback = std::function<void(const HidTriggeredAction&)>;
    using InspectorCallback = std::function<void(const HidInspectorLogEntry&)>;

    HidListener() = default;
    ~HidListener();

    HidListener(const HidListener&) = delete;
    HidListener& operator=(const HidListener&) = delete;

    bool Initialize(HWND hwnd, const AppConfig& config, ActionCallback onAction, InspectorCallback onInspector = nullptr);
    void Shutdown() noexcept;

    void UpdateConfig(const AppConfig& config);

    bool HandleRawInput(LPARAM lParam, uint64_t nowMs);
    void HandleDeviceChange(WPARAM wParam, LPARAM lParam);
    void HandleTimer(WPARAM timerId, uint64_t nowMs);

    static constexpr UINT_PTR kRepeatTimerId = 1001;

    static int32_t DecodeRawUsageValue(uint32_t rawVal, int32_t logicalMin, uint16_t bitSize) noexcept;

private:
    struct RegisteredDevice {
        uint16_t usagePage = 0;
        uint16_t usage = 0;
        bool pageOnly = false;
    };

    struct CachedDeviceInfo {
        uint16_t vendorId = 0;
        uint16_t productId = 0;
        std::wstring deviceName;
        std::vector<uint8_t> preparsedData;
        std::vector<uint8_t> buttonCapsRaw;
        std::vector<uint8_t> valueCapsRaw;
        uint16_t numButtonCaps = 0;
        uint16_t numValueCaps = 0;
        uint16_t inputReportByteLength = 0;
        bool usesReportIds = false;
        bool valid = false;
    };

    bool RegisterDevices();
    void UnregisterDevices() noexcept;
    const CachedDeviceInfo* GetOrCacheDevice(HANDLE hDevice);
    void SyncRepeatTimer();
    void AppendInspectorLogs(const std::vector<HidInspectorLogEntry>& entries, uint64_t nowMs);

    HWND hwnd_ = nullptr;
    HidInputProcessor processor_;
    ActionCallback onAction_;
    InspectorCallback onInspector_;
    std::unordered_map<HANDLE, CachedDeviceInfo> deviceCache_;
    std::vector<RegisteredDevice> registeredDevices_;
    std::wstring inspectorLogPath_;
    bool inspectorDirCreated_ = false;
    uint64_t inspectorThrottleWindowMs_ = 0;
    uint32_t inspectorThrottleCount_ = 0;
    bool initialized_ = false;
    bool timerActive_ = false;
};

} // namespace luma
