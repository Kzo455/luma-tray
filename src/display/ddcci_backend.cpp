#include "display/ddcci_backend.h"

#include <algorithm>
#include <cmath>
#include <unordered_set>
#include <vector>

namespace luma {
namespace {

constexpr BYTE kVcpLuminance = 0x10;
constexpr BYTE kVcpBrightness = 0x13;
constexpr BYTE kVcpBacklightWhite = 0x6B;

// Win32 DDC/CI / MCA error codes (winerror.h)
constexpr DWORD kErrGraphicsI2cTransmit            = 0xC0262582u;
constexpr DWORD kErrGraphicsI2cReceive             = 0xC0262583u;
constexpr DWORD kErrGraphicsDdcciInvalidTiming     = 0xC0262586u;
constexpr DWORD kErrGraphicsDdcciInvalidCommand    = 0xC0262589u;
constexpr DWORD kErrGraphicsDdcciInvalidLength     = 0xC026258Au;
constexpr DWORD kErrGraphicsDdcciInvalidChecksum   = 0xC026258Bu;
constexpr DWORD kErrGraphicsInvalidPhysicalHandle  = 0xC026258Cu;
constexpr DWORD kErrGraphicsMonitorNoLongerExists  = 0xC026258Du;

int ScaleToPercent(DWORD cur, DWORD minV, DWORD maxV) noexcept {
    if (maxV <= minV) return 50;
    if (cur <= minV) return 0;
    if (cur >= maxV) return 100;
    const double ratio = static_cast<double>(cur - minV) / static_cast<double>(maxV - minV);
    return ClampBrightness(static_cast<int>(std::lround(ratio * 100.0)), 0, 100);
}

DWORD ScaleFromPercent(int pct, DWORD minV, DWORD maxV) noexcept {
    if (maxV <= minV) return minV;
    const int clamped = ClampBrightness(pct, 0, 100);
    const double ratio = static_cast<double>(clamped) / 100.0;
    return minV + static_cast<DWORD>(std::lround(ratio * static_cast<double>(maxV - minV)));
}

template <typename Fn>
bool TryDdcCiOperation(Fn&& op, int maxAttempts, DWORD retryDelayMs, DWORD& outLastError) {
    outLastError = ERROR_SUCCESS;
    for (int attempt = 0; attempt < maxAttempts; ++attempt) {
        if (attempt > 0) {
            Sleep(retryDelayMs);
        }
        SetLastError(ERROR_SUCCESS);
        if (op()) {
            return true;
        }
        outLastError = GetLastError();
        if (!DdcCiBackend::IsTransientDdcError(outLastError)) {
            return false;
        }
    }
    return false;
}

struct EnumHMonEntry {
    HMONITOR hMonitor = nullptr;
    std::wstring gdiName;
};

BOOL CALLBACK EnumMonitorsCallback(HMONITOR hMon, HDC, LPRECT, LPARAM lParam) {
    auto* list = reinterpret_cast<std::vector<EnumHMonEntry>*>(lParam);
    MONITORINFOEXW mi{};
    mi.cbSize = sizeof(mi);
    if (GetMonitorInfoW(hMon, &mi)) {
        list->push_back({hMon, mi.szDevice});
    }
    return TRUE;
}

struct AcquiredPhysicalHandle {
    PhysicalMonitorCandidate candidate;
    HANDLE hPhysical = nullptr;
};

std::vector<AcquiredPhysicalHandle> AcquireAllPhysicalHandles(bool& outSawNullHandle) {
    outSawNullHandle = false;
    std::vector<EnumHMonEntry> hmons;
    EnumDisplayMonitors(nullptr, nullptr, EnumMonitorsCallback, reinterpret_cast<LPARAM>(&hmons));

    std::vector<AcquiredPhysicalHandle> acquired;
    for (const auto& hm : hmons) {
        DWORD numPhysical = 0;
        if (!GetNumberOfPhysicalMonitorsFromHMONITOR(hm.hMonitor, &numPhysical) || numPhysical == 0) {
            continue;
        }
        std::vector<PHYSICAL_MONITOR> phys(numPhysical);
        if (!GetPhysicalMonitorsFromHMONITOR(hm.hMonitor, numPhysical, phys.data())) {
            continue;
        }

        // Count duplicate descriptions on this HMONITOR for unambiguous Tier 1 matching
        std::unordered_map<std::wstring, size_t> descCounts;
        for (DWORD i = 0; i < numPhysical; ++i) {
            if (!phys[i].hPhysicalMonitor) {
                outSawNullHandle = true;
            }
            const std::wstring desc = phys[i].szPhysicalMonitorDescription;
            if (!desc.empty()) {
                descCounts[desc]++;
            }
        }

        for (DWORD i = 0; i < numPhysical; ++i) {
            if (!phys[i].hPhysicalMonitor) {
                continue;
            }
            AcquiredPhysicalHandle item{};
            item.candidate.gdiName = hm.gdiName;
            item.candidate.indexOnHMonitor = i;
            item.candidate.description = phys[i].szPhysicalMonitorDescription;
            item.candidate.duplicateDescriptionOnHMonitor =
                !item.candidate.description.empty() && (descCounts[item.candidate.description] > 1);
            item.hPhysical = phys[i].hPhysicalMonitor;
            acquired.push_back(std::move(item));
        }
    }
    return acquired;
}

void DestroyAcquiredHandles(std::vector<AcquiredPhysicalHandle>& handles) {
    for (auto& h : handles) {
        if (h.hPhysical) {
            DestroyPhysicalMonitor(h.hPhysical);
            h.hPhysical = nullptr;
        }
    }
}

} // namespace

std::vector<std::optional<MatchedMonitorBinding>> MatchPhysicalMonitorsToTargets(
    const std::vector<PhysicalMonitorCandidate>& physicals,
    const std::vector<DisplayTargetInfo>& targets,
    const std::vector<DisplayDeviceEntry>& displayDevices)
{
    std::vector<std::optional<MatchedMonitorBinding>> results(physicals.size());
    std::unordered_set<std::wstring> claimedDeviceKeys;

    for (size_t idx = 0; idx < physicals.size(); ++idx) {
        const auto& phys = physicals[idx];

        // Tier 1: Unambiguous physical description match against QueryDisplayConfig friendlyName
        if (!phys.description.empty() && !phys.duplicateDescriptionOnHMonitor) {
            const DisplayTargetInfo* matchedTarget = nullptr;
            size_t matchCount = 0;
            for (const auto& t : targets) {
                if (t.gdiDeviceName == phys.gdiName && t.friendlyName == phys.description) {
                    matchedTarget = &t;
                    ++matchCount;
                }
            }
            if (matchCount == 1 &&
                !matchedTarget->deviceKey.empty() &&
                !claimedDeviceKeys.count(matchedTarget->deviceKey)) {
                claimedDeviceKeys.insert(matchedTarget->deviceKey);
                results[idx] = MatchedMonitorBinding{matchedTarget->deviceKey, L"description"};
                continue;
            }
        }

        // Tier 2: EnumDisplayDevices enumeration order fallback on the same adapter
        {
            size_t foundCount = 0;
            bool resolved = false;
            for (const auto& dev : displayDevices) {
                if (dev.adapterName == phys.gdiName) {
                    if (foundCount == phys.indexOnHMonitor) {
                        if (!dev.deviceKey.empty() && !claimedDeviceKeys.count(dev.deviceKey)) {
                            claimedDeviceKeys.insert(dev.deviceKey);
                            results[idx] = MatchedMonitorBinding{dev.deviceKey, L"display_device"};
                            resolved = true;
                        }
                        break;
                    }
                    ++foundCount;
                }
            }
            if (resolved) {
                continue;
            }
        }

        // Tier 3: QueryDisplayConfig positional fallback on the same gdiDeviceName
        {
            size_t foundCount = 0;
            for (const auto& t : targets) {
                if (t.gdiDeviceName == phys.gdiName) {
                    if (foundCount == phys.indexOnHMonitor) {
                        if (!t.deviceKey.empty() && !claimedDeviceKeys.count(t.deviceKey)) {
                            claimedDeviceKeys.insert(t.deviceKey);
                            results[idx] = MatchedMonitorBinding{t.deviceKey, L"qdc_index"};
                        }
                        break;
                    }
                    ++foundCount;
                }
            }
        }
    }

    return results;
}

bool DdcCiBackend::IsTransientDdcError(DWORD errorCode) noexcept {
    switch (errorCode) {
        case kErrGraphicsI2cTransmit:
        case kErrGraphicsI2cReceive:
        case kErrGraphicsDdcciInvalidTiming:
        case kErrGraphicsDdcciInvalidCommand:
        case kErrGraphicsDdcciInvalidLength:
        case kErrGraphicsDdcciInvalidChecksum:
            return true;
        default:
            return false;
    }
}

bool DdcCiBackend::IsInvalidHandleDdcError(DWORD errorCode) noexcept {
    return errorCode == kErrGraphicsInvalidPhysicalHandle ||
           errorCode == kErrGraphicsMonitorNoLongerExists;
}

bool DdcCiBackend::ShouldPreferLowLevelVcp(const std::wstring& modelId) noexcept {
    // Twinkle Tray monitor-rules.json ddcBrightnessCodes bypass High-Level SetMonitorBrightness
    return modelId == L"FUS087C" || modelId == L"FUS06AB" || modelId == L"SPT0ACD";
}

std::vector<BYTE> DdcCiBackend::CandidateBrightnessVcpCodes(const std::wstring& modelId) {
    // Known monitor quirks from Twinkle Tray monitor-rules.json
    if (modelId == L"FUS087C") {
        return {kVcpBacklightWhite, kVcpLuminance, kVcpBrightness};
    }
    if (modelId == L"FUS06AB") {
        return {kVcpBrightness, kVcpLuminance, kVcpBacklightWhite};
    }
    return {kVcpLuminance, kVcpBrightness, kVcpBacklightWhite};
}

DdcCiBackend::~DdcCiBackend() {
    Clear();
}

void DdcCiBackend::Clear() {
    for (auto& [id, state] : monitors_) {
        if (state.hPhysical) {
            DestroyPhysicalMonitor(state.hPhysical);
            state.hPhysical = nullptr;
        }
    }
    monitors_.clear();
}

std::unordered_map<std::wstring, int> DdcCiBackend::EnumerateAndProbe(
    const std::vector<DisplayTargetInfo>& targets,
    const std::unordered_set<std::wstring>& skipMonitorIds)
{
    Clear();
    std::unordered_map<std::wstring, int> discoveredBrightness;
    if (targets.empty()) {
        return discoveredBrightness;
    }

    bool sawNullHandle = false;
    std::vector<AcquiredPhysicalHandle> acquired = AcquireAllPhysicalHandles(sawNullHandle);
    if (sawNullHandle) {
        // Twinkle Tray retry pattern for transient NULL physical handles after plug/wake
        DestroyAcquiredHandles(acquired);
        Sleep(200);
        acquired = AcquireAllPhysicalHandles(sawNullHandle);
    }

    if (acquired.empty()) {
        return discoveredBrightness;
    }

    const auto displayDevices = DisplayTopology::EnumerateDisplayDevices();

    std::vector<PhysicalMonitorCandidate> candidates;
    candidates.reserve(acquired.size());
    for (const auto& item : acquired) {
        candidates.push_back(item.candidate);
    }

    const auto bindings = MatchPhysicalMonitorsToTargets(candidates, targets, displayDevices);

    std::unordered_map<std::wstring, const DisplayTargetInfo*> targetByKey;
    for (const auto& t : targets) {
        if (!t.deviceKey.empty()) {
            targetByKey[t.deviceKey] = &t;
        }
    }

    for (size_t i = 0; i < acquired.size(); ++i) {
        HANDLE hPhys = acquired[i].hPhysical;
        acquired[i].hPhysical = nullptr; // Ownership transferred or destroyed below

        if (!hPhys) continue;

        if (!bindings[i].has_value()) {
            DestroyPhysicalMonitor(hPhys);
            continue;
        }

        auto itTarget = targetByKey.find(bindings[i]->deviceKey);
        if (itTarget == targetByKey.end()) {
            // Fallback when QueryDisplayConfig failed and target used gdiDeviceName as deviceKey
            itTarget = targetByKey.find(DisplayTopology::NormalizeDeviceKey(acquired[i].candidate.gdiName));
        }
        if (itTarget == targetByKey.end() || !itTarget->second) {
            DestroyPhysicalMonitor(hPhys);
            continue;
        }

        const DisplayTargetInfo& target = *itTarget->second;
        if (target.isInternal || skipMonitorIds.count(target.id) || monitors_.count(target.id)) {
            DestroyPhysicalMonitor(hPhys);
            continue;
        }

        const std::wstring modelId = DisplayTopology::ExtractModelId(
            !target.devicePath.empty() ? target.devicePath : target.deviceKey);
        const auto vcpCodes = CandidateBrightnessVcpCodes(modelId);
        const bool preferLowLevelFirst = ShouldPreferLowLevelVcp(modelId);

        DdcMonitorState chosenState{};
        chosenState.modelId = modelId;
        bool supported = false;
        int initialBrightness = 50;
        DWORD lastErr = ERROR_SUCCESS;

        // 1. Try High-Level brightness API unless model rule specifies a non-0x10 VCP code first
        if (!preferLowLevelFirst) {
            DWORD minB = 0, curB = 0, maxB = 0;
            const bool hlOk = TryDdcCiOperation(
                [&]() { return GetMonitorBrightness(hPhys, &minB, &curB, &maxB) != FALSE; },
                kMaxRetries,
                kRetryDelayMs,
                lastErr);
            if (hlOk && maxB > minB) {
                chosenState.hPhysical = hPhys;
                chosenState.minVal = minB;
                chosenState.maxVal = maxB;
                chosenState.vcpCode = kVcpLuminance;
                chosenState.useVcpFallback = false;
                initialBrightness = ScaleToPercent(curB, minB, maxB);
                supported = true;
            }
        }

        // 2. Try Low-Level VCP codes (0x10 Luminance, 0x13 Brightness, 0x6B Backlight White)
        if (!supported) {
            for (const BYTE code : vcpCodes) {
                DWORD curB = 0, maxB = 0;
                const bool vcpOk = TryDdcCiOperation(
                    [&]() {
                        return GetVCPFeatureAndVCPFeatureReply(hPhys, code, nullptr, &curB, &maxB) != FALSE;
                    },
                    kMaxRetries,
                    kRetryDelayMs,
                    lastErr);
                if (vcpOk && maxB > 0) {
                    chosenState.hPhysical = hPhys;
                    chosenState.minVal = 0;
                    chosenState.maxVal = maxB;
                    chosenState.vcpCode = code;
                    chosenState.useVcpFallback = true;
                    initialBrightness = ScaleToPercent(curB, 0, maxB);
                    supported = true;
                    break;
                }
            }
        }

        if (supported) {
            monitors_[target.id] = chosenState;
            discoveredBrightness[target.id] = initialBrightness;
        } else {
            DestroyPhysicalMonitor(hPhys);
        }
    }

    return discoveredBrightness;
}

bool DdcCiBackend::GetBrightness(const std::wstring& monitorId, int& outBrightness) {
    auto it = monitors_.find(monitorId);
    if (it == monitors_.end() || !it->second.hPhysical) {
        return false;
    }

    DdcMonitorState& state = it->second;
    DWORD lastErr = ERROR_SUCCESS;

    if (!state.useVcpFallback) {
        DWORD minB = 0, curB = 0, maxB = 0;
        const bool ok = TryDdcCiOperation(
            [&]() { return GetMonitorBrightness(state.hPhysical, &minB, &curB, &maxB) != FALSE; },
            kMaxRetries,
            kRetryDelayMs,
            lastErr);
        if (ok && maxB > minB) {
            state.minVal = minB;
            state.maxVal = maxB;
            outBrightness = ScaleToPercent(curB, minB, maxB);
            return true;
        }
        return false;
    }

    DWORD curB = 0, maxB = 0;
    const bool ok = TryDdcCiOperation(
        [&]() {
            return GetVCPFeatureAndVCPFeatureReply(state.hPhysical, state.vcpCode, nullptr, &curB, &maxB) != FALSE;
        },
        kMaxRetries,
        kRetryDelayMs,
        lastErr);
    if (ok && maxB > 0) {
        state.minVal = 0;
        state.maxVal = maxB;
        outBrightness = ScaleToPercent(curB, 0, maxB);
        return true;
    }
    return false;
}

bool DdcCiBackend::SetBrightness(const std::wstring& monitorId, int brightness) {
    auto it = monitors_.find(monitorId);
    if (it == monitors_.end() || !it->second.hPhysical) {
        return false;
    }

    DdcMonitorState& state = it->second;
    const DWORD raw = ScaleFromPercent(brightness, state.minVal, state.maxVal);
    DWORD lastErr = ERROR_SUCCESS;

    if (!state.useVcpFallback) {
        const bool hlOk = TryDdcCiOperation(
            [&]() { return SetMonitorBrightness(state.hPhysical, raw) != FALSE; },
            kMaxRetries,
            kRetryDelayMs,
            lastErr);
        if (hlOk) {
            return true;
        }

        // If High-Level failed for a non-disconnect reason, fall back to Low-Level VCP candidates (0x10/0x13/0x6B)
        if (!IsInvalidHandleDdcError(lastErr)) {
            for (const BYTE code : CandidateBrightnessVcpCodes(state.modelId)) {
                DWORD curB = 0, maxB = 0;
                DWORD probeErr = ERROR_SUCCESS;
                if (TryDdcCiOperation(
                        [&]() {
                            return GetVCPFeatureAndVCPFeatureReply(
                                       state.hPhysical, code, nullptr, &curB, &maxB) != FALSE;
                        },
                        kMaxRetries,
                        kRetryDelayMs,
                        probeErr) &&
                    maxB > 0) {
                    const DWORD vcpRaw = ScaleFromPercent(brightness, 0, maxB);
                    if (TryDdcCiOperation(
                            [&]() { return SetVCPFeature(state.hPhysical, code, vcpRaw) != FALSE; },
                            kMaxRetries,
                            kRetryDelayMs,
                            probeErr)) {
                        state.vcpCode = code;
                        state.minVal = 0;
                        state.maxVal = maxB;
                        state.useVcpFallback = true;
                        return true;
                    }
                }
            }
        }
        return false;
    }

    return TryDdcCiOperation(
        [&]() { return SetVCPFeature(state.hPhysical, state.vcpCode, raw) != FALSE; },
        kMaxRetries,
        kRetryDelayMs,
        lastErr);
}

} // namespace luma
