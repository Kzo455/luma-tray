#pragma once

#include "core/types.h"

#include <cstdint>
#include <string>
#include <vector>

namespace luma {

struct BrightnessWriteOp {
    std::wstring monitorId;
    int targetBrightness = 50;
    BackendType backend = BackendType::None;
};

struct SyncResult {
    std::vector<BrightnessWriteOp> writes;
    int osdBrightness = -1;
    bool shouldShowOsd = false;
};

class SyncEngine {
public:
    static constexpr uint64_t kAntiLoopWindowMs = 600;
    static constexpr uint64_t kCoincidentPowerWindowMs = 100;

    explicit SyncEngine(AppConfig config = {});

    void UpdateConfig(const AppConfig& config);
    const AppConfig& Config() const noexcept { return config_; }

    void SetMonitors(std::vector<MonitorInfo> monitors);
    const std::vector<MonitorInfo>& Monitors() const noexcept { return monitors_; }

    SyncResult HandleHidAction(HidAction action, int stepOverride, uint64_t nowMs);
    SyncResult HandleHidAbsolute(int value, uint64_t nowMs);
    SyncResult AdjustBrightnessByDelta(int delta, uint64_t nowMs);
    SyncResult HandleInternalPowerBrightness(int newInternalBrightness, uint64_t nowMs);
    SyncResult SetMonitorBrightness(const std::wstring& monitorId, int brightness, uint64_t nowMs);
    SyncResult SetAllBrightness(int brightness, uint64_t nowMs);
    SyncResult SyncExternalsToInternal(uint64_t nowMs);

    bool IsIgnoringInternal(uint64_t nowMs) const noexcept {
        return nowMs < ignoreInternalUntilMs_;
    }

private:
    int ClampForMonitor(const MonitorInfo& m, int value) const noexcept;
    const MonitorInfo* FindInternalMonitor() const noexcept;
    int ComputeReferenceBrightness() const noexcept;

    AppConfig config_;
    std::vector<MonitorInfo> monitors_;
    int lastInternalBrightness_ = -1;
    int expectedInternalBrightness_ = -1;
    uint64_t ignoreInternalUntilMs_ = 0;
    uint64_t lastPowerEventMs_ = 0;
    int lastPowerDelta_ = 0;
};

} // namespace luma
