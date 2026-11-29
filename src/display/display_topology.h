#pragma once

#include "core/types.h"

#include <string>
#include <vector>

namespace luma {

struct DisplayTargetInfo {
    std::wstring id;
    std::wstring friendlyName;
    std::wstring gdiDeviceName;
    std::wstring devicePath;
    std::wstring deviceKey; // Normalized lowercase devicePath up to "#{"
    HMONITOR hMonitor = nullptr;
    LUID adapterId{};
    uint32_t targetId = 0;
    bool isInternal = false;
};

struct DisplayDeviceEntry {
    std::wstring adapterName; // e.g. "\\.\DISPLAY1"
    std::wstring deviceName;  // e.g. "\\.\DISPLAY1\Monitor0"
    std::wstring deviceId;    // e.g. "\\?\DISPLAY#DELA1B2#...#{GUID}"
    std::wstring deviceKey;   // Normalized lowercase deviceId up to "#{"
};

class DisplayTopology {
public:
    static std::vector<DisplayTargetInfo> EnumerateActiveDisplays();
    static std::vector<DisplayDeviceEntry> EnumerateDisplayDevices();
    static bool IsInternalOutputTechnology(DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY tech) noexcept;

    // Normalizes a device path/ID (strips "#{guid}" suffix and lowercases)
    static std::wstring NormalizeDeviceKey(const std::wstring& devicePathOrId);
    // Extracts uppercase hardware model ID from "\\?\DISPLAY#<MODEL>#..." (e.g. "DELA1B2")
    static std::wstring ExtractModelId(const std::wstring& devicePathOrKey);
};

} // namespace luma
