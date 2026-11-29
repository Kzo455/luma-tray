#include "display/hdr_backend.h"

#include <algorithm>
#include <cmath>

namespace luma {
namespace {

constexpr UINT32 kDeviceInfoGetAdvancedColorInfo2 = 15;
constexpr UINT32 kDeviceInfoSetSdrWhiteLevel = 0xFFFFFFEEu;
constexpr UINT32 kAdvancedColorModeHdr = 2;

struct AdvancedColorInfo2 {
    DISPLAYCONFIG_DEVICE_INFO_HEADER header{
        static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(kDeviceInfoGetAdvancedColorInfo2),
        sizeof(AdvancedColorInfo2),
        {},
        0,
    };
    UINT32 flags = 0;
    DISPLAYCONFIG_COLOR_ENCODING colorEncoding = DISPLAYCONFIG_COLOR_ENCODING_RGB;
    UINT32 bitsPerColorChannel = 0;
    UINT32 activeColorMode = 0;
};

struct SetSdrWhiteLevelPacket {
    DISPLAYCONFIG_DEVICE_INFO_HEADER header{
        static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(kDeviceInfoSetSdrWhiteLevel),
        sizeof(SetSdrWhiteLevelPacket),
        {},
        0,
    };
    ULONG sdrWhiteLevel = 0;
    BYTE finalValue = 1;
};

LONG ApplySdrWhiteNits(const LUID& adapterId, uint32_t targetId, int nits) {
    SetSdrWhiteLevelPacket pkt{};
    pkt.header.type = static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(kDeviceInfoSetSdrWhiteLevel);
    pkt.header.size = sizeof(pkt);
    pkt.header.adapterId = adapterId;
    pkt.header.id = targetId;
    pkt.sdrWhiteLevel = static_cast<ULONG>(nits) * 1000u / 80u;
    pkt.finalValue = 1;
    return DisplayConfigSetDeviceInfo(&pkt.header);
}

} // namespace

int HdrSdrBackend::NitsToPercent(int nits) noexcept {
    const int clamped = std::clamp(nits, 80, 480);
    return ClampBrightness(static_cast<int>(std::lround(static_cast<double>(clamped - 80) / 4.0)), 0, 100);
}

int HdrSdrBackend::PercentToNits(int brightnessPct) noexcept {
    const int pct = ClampBrightness(brightnessPct, 0, 100);
    int nits = 80 + pct * 4;
    nits = std::clamp(nits, 80, 480);
    if (nits % 4 != 0) {
        nits += 4 - (nits % 4);
    }
    return std::clamp(nits, 80, 480);
}

bool HdrSdrBackend::ProbeHdrActiveAndBrightness(const LUID& adapterId, uint32_t targetId, int& outBrightnessPct) {
    if (adapterId.LowPart == 0 && adapterId.HighPart == 0 && targetId == 0) {
        return false;
    }

    DISPLAYCONFIG_SDR_WHITE_LEVEL sdrInfo;
    ZeroMemory(&sdrInfo, sizeof(sdrInfo));
    sdrInfo.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
    sdrInfo.header.size = sizeof(sdrInfo);
    sdrInfo.header.adapterId = adapterId;
    sdrInfo.header.id = targetId;
    if (DisplayConfigGetDeviceInfo(&sdrInfo.header) != ERROR_SUCCESS) {
        return false;
    }
    const int currentNits = static_cast<int>(sdrInfo.SDRWhiteLevel * 80u / 1000u);

    bool hdrActive = false;

    // Prefer Win11 24H2+ GET_ADVANCED_COLOR_INFO_2 (distinguishes real HDR from WCG/ACM)
    AdvancedColorInfo2 info2{};
    info2.header.type = static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(kDeviceInfoGetAdvancedColorInfo2);
    info2.header.size = sizeof(info2);
    info2.header.adapterId = adapterId;
    info2.header.id = targetId;
    if (DisplayConfigGetDeviceInfo(&info2.header) == ERROR_SUCCESS) {
        hdrActive = (info2.activeColorMode == kAdvancedColorModeHdr);
    } else {
        // Fallback for older Windows 10/11 builds
        DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO info1;
        ZeroMemory(&info1, sizeof(info1));
        info1.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
        info1.header.size = sizeof(info1);
        info1.header.adapterId = adapterId;
        info1.header.id = targetId;
        if (DisplayConfigGetDeviceInfo(&info1.header) == ERROR_SUCCESS && info1.advancedColorEnabled) {
            hdrActive = (ApplySdrWhiteNits(adapterId, targetId, std::clamp(currentNits, 80, 480)) == ERROR_SUCCESS);
        }
    }

    if (!hdrActive) {
        return false;
    }

    outBrightnessPct = NitsToPercent(currentNits);
    return true;
}

bool HdrSdrBackend::SetBrightness(const LUID& adapterId, uint32_t targetId, int brightnessPct) {
    const int nits = PercentToNits(brightnessPct);
    return ApplySdrWhiteNits(adapterId, targetId, nits) == ERROR_SUCCESS;
}

} // namespace luma
