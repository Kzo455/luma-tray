#pragma once

#include "core/types.h"

namespace luma {

// Controls Windows native "SDR content brightness" on HDR-active external displays
// using DisplayConfigGetDeviceInfo / DisplayConfigSetDeviceInfo (adapted from Twinkle Tray).
class HdrSdrBackend {
public:
    static bool ProbeHdrActiveAndBrightness(const LUID& adapterId, uint32_t targetId, int& outBrightnessPct);
    static bool SetBrightness(const LUID& adapterId, uint32_t targetId, int brightnessPct);

    // Pure conversion helpers (80..480 nits, step 4 <-> 0..100%)
    static int NitsToPercent(int nits) noexcept;
    static int PercentToNits(int brightnessPct) noexcept;
};

} // namespace luma
