#pragma once

#include "core/types.h"
#include "display/display_topology.h"

#include <lowlevelmonitorconfigurationapi.h>
#include <highlevelmonitorconfigurationapi.h>
#include <physicalmonitorenumerationapi.h>

#include <optional>
#include <string>
#include <unordered_map>
#include <unordered_set>
#include <vector>

namespace luma {

struct DdcMonitorState {
    HANDLE hPhysical = nullptr;
    DWORD minVal = 0;
    DWORD maxVal = 100;
    BYTE vcpCode = 0x10;
    bool useVcpFallback = false;
    std::wstring modelId;
};

struct PhysicalMonitorCandidate {
    std::wstring gdiName;
    size_t indexOnHMonitor = 0;
    std::wstring description;
    bool duplicateDescriptionOnHMonitor = false;
};

struct MatchedMonitorBinding {
    std::wstring deviceKey;
    std::wstring matchMethod;
};

// Pure 3-tier physical monitor matching algorithm (adapted from Twinkle Tray's node-ddcci).
std::vector<std::optional<MatchedMonitorBinding>> MatchPhysicalMonitorsToTargets(
    const std::vector<PhysicalMonitorCandidate>& physicals,
    const std::vector<DisplayTargetInfo>& targets,
    const std::vector<DisplayDeviceEntry>& displayDevices);

class DdcCiBackend {
public:
    DdcCiBackend() = default;
    ~DdcCiBackend();

    DdcCiBackend(const DdcCiBackend&) = delete;
    DdcCiBackend& operator=(const DdcCiBackend&) = delete;

    void Clear();

    // Enumerates all physical monitors across active HMONITORs, matches them 1-to-1 to targets,
    // skips internal/already-claimed targets, and probes brightness (High-Level + VCP 0x10/0x13/0x6B).
    // Returns map of target.id -> initial brightness (0..100).
    std::unordered_map<std::wstring, int> EnumerateAndProbe(
        const std::vector<DisplayTargetInfo>& targets,
        const std::unordered_set<std::wstring>& skipMonitorIds = {});

    bool GetBrightness(const std::wstring& monitorId, int& outBrightness);
    bool SetBrightness(const std::wstring& monitorId, int brightness);

    // Pure classification / rule helpers (also unit tested)
    static bool IsTransientDdcError(DWORD errorCode) noexcept;
    static bool IsInvalidHandleDdcError(DWORD errorCode) noexcept;
    static bool ShouldPreferLowLevelVcp(const std::wstring& modelId) noexcept;
    static std::vector<BYTE> CandidateBrightnessVcpCodes(const std::wstring& modelId);

private:
    static constexpr int kMaxRetries = 3;
    static constexpr DWORD kRetryDelayMs = 50;
    std::unordered_map<std::wstring, DdcMonitorState> monitors_;
};

} // namespace luma
