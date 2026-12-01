#include "core/sync_engine.h"

#include <algorithm>
#include <cmath>

namespace luma {

SyncEngine::SyncEngine(AppConfig config) : config_(std::move(config)) {}

void SyncEngine::UpdateConfig(const AppConfig& config) {
    config_ = config;
}

void SyncEngine::SetMonitors(std::vector<MonitorInfo> monitors) {
    monitors_ = std::move(monitors);
    if (const auto* internal = FindInternalMonitor()) {
        lastInternalBrightness_ = internal->brightness;
        if (expectedInternalBrightness_ >= 0 && internal->brightness != expectedInternalBrightness_) {
            expectedInternalBrightness_ = -1;
            ignoreInternalUntilMs_ = 0;
        }
    } else {
        lastInternalBrightness_ = -1;
        expectedInternalBrightness_ = -1;
        ignoreInternalUntilMs_ = 0;
    }
}

int SyncEngine::ClampForMonitor(const MonitorInfo& m, int value) const noexcept {
    (void)m;
    return ClampBrightness(value, 0, 100);
}

const MonitorInfo* SyncEngine::FindInternalMonitor() const noexcept {
    for (const auto& m : monitors_) {
        if (m.isInternal && m.supportsBrightness) {
            return &m;
        }
    }
    return nullptr;
}

int SyncEngine::ComputeReferenceBrightness() const noexcept {
    if (const auto* internal = FindInternalMonitor()) {
        return internal->brightness;
    }
    int sum = 0;
    int count = 0;
    for (const auto& m : monitors_) {
        if (m.supportsBrightness) {
            sum += m.brightness;
            ++count;
        }
    }
    return (count > 0) ? (sum / count) : 50;
}

SyncResult SyncEngine::HandleHidAction(HidAction action, int stepOverride, uint64_t nowMs) {
    SyncResult result{};
    if (action == HidAction::None) {
        return result;
    }

    const int step = std::clamp(stepOverride > 0 ? stepOverride : config_.hidStep, 1, 50);
    const int delta = (action == HidAction::BrightnessUp) ? step : -step;

    // Check if Windows ACPI/Power just stepped the internal display right before WM_INPUT
    const bool coincidentPower =
        (lastPowerEventMs_ > 0) &&
        (nowMs >= lastPowerEventMs_) &&
        ((nowMs - lastPowerEventMs_) <= kCoincidentPowerWindowMs) &&
        ((delta > 0 && lastPowerDelta_ > 0) || (delta < 0 && lastPowerDelta_ < 0));

    if (coincidentPower) {
        lastPowerEventMs_ = 0;
        // HandleInternalPowerBrightness already updated external monitors when the power event arrived;
        // do not step internal or external monitors a second time.
        if (config_.syncMode == SyncMode::Absolute && lastInternalBrightness_ >= 0) {
            const int target = ClampBrightness(lastInternalBrightness_, 0, 100);
            for (auto& m : monitors_) {
                if (!m.supportsBrightness || m.isInternal) continue;
                const int clamped = ClampForMonitor(m, target);
                if (m.brightness != clamped) {
                    m.brightness = clamped;
                    result.writes.push_back({m.id, clamped, m.backend});
                }
            }
            result.osdBrightness = target;
            result.shouldShowOsd = config_.showOsd;
            return result;
        } else {
            int sum = 0;
            int count = 0;
            for (const auto& m : monitors_) {
                if (!m.supportsBrightness || m.isInternal) continue;
                sum += m.brightness;
                ++count;
            }
            result.osdBrightness = (lastInternalBrightness_ >= 0) ? lastInternalBrightness_ : (count > 0 ? (sum / count) : -1);
            result.shouldShowOsd = config_.showOsd && (result.osdBrightness >= 0);
            return result;
        }
    }

    if (config_.syncMode == SyncMode::Absolute) {
        const int ref = ComputeReferenceBrightness();
        const int target = ClampBrightness(ref + delta, 0, 100);
        int sum = 0;
        int count = 0;
        bool hasInternal = false;
        int internalClamped = target;
        for (auto& m : monitors_) {
            if (!m.supportsBrightness) continue;
            const int clamped = ClampForMonitor(m, target);
            m.brightness = clamped;
            result.writes.push_back({m.id, clamped, m.backend});
            if (m.isInternal) {
                hasInternal = true;
                internalClamped = clamped;
                lastInternalBrightness_ = clamped;
                expectedInternalBrightness_ = clamped;
                ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
            }
            sum += clamped;
            ++count;
        }
        if (!result.writes.empty()) {
            result.osdBrightness = hasInternal ? internalClamped : (sum / count);
            result.shouldShowOsd = config_.showOsd;
        }
    } else {
        int sum = 0;
        int count = 0;
        for (auto& m : monitors_) {
            if (!m.supportsBrightness) continue;
            const int clamped = ClampForMonitor(m, m.brightness + delta);
            m.brightness = clamped;
            result.writes.push_back({m.id, clamped, m.backend});
            if (m.isInternal) {
                lastInternalBrightness_ = clamped;
                expectedInternalBrightness_ = clamped;
                ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
            }
            sum += clamped;
            ++count;
        }
        if (count > 0) {
            result.osdBrightness = (lastInternalBrightness_ >= 0) ? lastInternalBrightness_ : (sum / count);
            result.shouldShowOsd = config_.showOsd;
        }
    }

    return result;
}

SyncResult SyncEngine::HandleHidAbsolute(int value, uint64_t nowMs) {
    auto res = SetAllBrightness(value, nowMs);
    res.shouldShowOsd = config_.showOsd && !res.writes.empty();
    return res;
}

SyncResult SyncEngine::AdjustBrightnessByDelta(int delta, uint64_t nowMs) {
    SyncResult result{};
    if (delta == 0) {
        return result;
    }

    if (config_.syncMode == SyncMode::Absolute) {
        const int ref = ComputeReferenceBrightness();
        const int target = ClampBrightness(ref + delta, 0, 100);
        int sum = 0;
        int count = 0;
        bool hasInternal = false;
        int internalClamped = target;
        for (auto& m : monitors_) {
            if (!m.supportsBrightness) continue;
            const int clamped = ClampForMonitor(m, target);
            const bool changed = (m.brightness != clamped);
            if (changed) {
                m.brightness = clamped;
                result.writes.push_back({m.id, clamped, m.backend});
            }
            if (m.isInternal) {
                hasInternal = true;
                internalClamped = clamped;
                lastInternalBrightness_ = clamped;
                if (changed) {
                    expectedInternalBrightness_ = clamped;
                    ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
                }
            }
            sum += clamped;
            ++count;
        }
        if (count > 0) {
            result.osdBrightness = hasInternal ? internalClamped : (sum / count);
            result.shouldShowOsd = config_.showOsd;
        }
    } else {
        int sum = 0;
        int count = 0;
        bool hasInternal = false;
        int internalClamped = 0;
        for (auto& m : monitors_) {
            if (!m.supportsBrightness) continue;
            const int clamped = ClampForMonitor(m, m.brightness + delta);
            const bool changed = (m.brightness != clamped);
            if (changed) {
                m.brightness = clamped;
                result.writes.push_back({m.id, clamped, m.backend});
            }
            if (m.isInternal) {
                hasInternal = true;
                internalClamped = clamped;
                lastInternalBrightness_ = clamped;
                if (changed) {
                    expectedInternalBrightness_ = clamped;
                    ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
                }
            }
            sum += clamped;
            ++count;
        }
        if (count > 0) {
            result.osdBrightness = hasInternal ? internalClamped : (sum / count);
            result.shouldShowOsd = config_.showOsd;
        }
    }

    return result;
}

SyncResult SyncEngine::HandleInternalPowerBrightness(int newInternalBrightness, uint64_t nowMs) {
    SyncResult result{};
    if (!FindInternalMonitor()) {
        return result;
    }

    const int newPct = ClampBrightness(newInternalBrightness, 0, 100);

    if (nowMs < ignoreInternalUntilMs_ &&
        (expectedInternalBrightness_ < 0 || std::abs(newPct - expectedInternalBrightness_) <= 2)) {
        return result;
    }

    const int delta = (lastInternalBrightness_ >= 0) ? (newPct - lastInternalBrightness_) : 0;
    lastInternalBrightness_ = newPct;
    lastPowerEventMs_ = nowMs;
    lastPowerDelta_ = delta;

    for (auto& m : monitors_) {
        if (!m.supportsBrightness) continue;
        if (m.isInternal) {
            m.brightness = newPct;
            continue;
        }

        if (config_.syncMode != SyncMode::Absolute && delta == 0) continue;
        const int target = (config_.syncMode == SyncMode::Absolute)
            ? ClampForMonitor(m, newPct)
            : ClampForMonitor(m, m.brightness + delta);

        if (target != m.brightness) {
            m.brightness = target;
            result.writes.push_back({m.id, target, m.backend});
        }
    }

    return result;
}

SyncResult SyncEngine::SetMonitorBrightness(const std::wstring& monitorId, int brightness, uint64_t nowMs) {
    SyncResult result{};
    for (auto& m : monitors_) {
        if (!m.supportsBrightness || m.id != monitorId) continue;
        const int clamped = ClampForMonitor(m, brightness);
        m.brightness = clamped;
        result.writes.push_back({m.id, clamped, m.backend});
        if (m.isInternal) {
            lastInternalBrightness_ = clamped;
            expectedInternalBrightness_ = clamped;
            ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
        }
        result.osdBrightness = clamped;
        break;
    }
    return result;
}

SyncResult SyncEngine::SetAllBrightness(int brightness, uint64_t nowMs) {
    SyncResult result{};
    const int target = ClampBrightness(brightness, 0, 100);
    for (auto& m : monitors_) {
        if (!m.supportsBrightness) continue;
        const int clamped = ClampForMonitor(m, target);
        m.brightness = clamped;
        result.writes.push_back({m.id, clamped, m.backend});
        if (m.isInternal) {
            lastInternalBrightness_ = clamped;
            expectedInternalBrightness_ = clamped;
            ignoreInternalUntilMs_ = nowMs + kAntiLoopWindowMs;
        }
    }
    if (!result.writes.empty()) {
        result.osdBrightness = target;
    }
    return result;
}

SyncResult SyncEngine::SyncExternalsToInternal(uint64_t nowMs) {
    (void)nowMs;
    SyncResult result{};
    const auto* internal = FindInternalMonitor();
    if (!internal) {
        return result;
    }
    const int target = internal->brightness;
    for (auto& m : monitors_) {
        if (!m.supportsBrightness || m.isInternal) continue;
        const int clamped = ClampForMonitor(m, target);
        m.brightness = clamped;
        result.writes.push_back({m.id, clamped, m.backend});
    }
    if (!result.writes.empty()) {
        result.osdBrightness = target;
    }
    return result;
}

} // namespace luma
