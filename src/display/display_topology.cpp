#include "display/display_topology.h"

#include <cwctype>
#include <unordered_map>

namespace luma {
namespace {

struct EnumMonEntry {
    HMONITOR hMonitor = nullptr;
    std::wstring gdiName;
};

BOOL CALLBACK EnumMonitorsProc(HMONITOR hMon, HDC, LPRECT, LPARAM lParam) {
    auto* list = reinterpret_cast<std::vector<EnumMonEntry>*>(lParam);
    MONITORINFOEXW mi{};
    mi.cbSize = sizeof(mi);
    if (GetMonitorInfoW(hMon, &mi)) {
        list->push_back({hMon, mi.szDevice});
    }
    return TRUE;
}

} // namespace

bool DisplayTopology::IsInternalOutputTechnology(DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY tech) noexcept {
    switch (tech) {
        case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL:
        case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS:
        case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED:
        case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED:
            return true;
        default:
            return false;
    }
}

std::wstring DisplayTopology::NormalizeDeviceKey(const std::wstring& devicePathOrId) {
    if (devicePathOrId.empty()) {
        return {};
    }
    std::wstring key = devicePathOrId;
    for (wchar_t& ch : key) {
        ch = static_cast<wchar_t>(std::towlower(ch));
    }
    const auto guidSep = key.find(L"#{");
    if (guidSep != std::wstring::npos) {
        key.resize(guidSep);
    }
    return key;
}

std::wstring DisplayTopology::ExtractModelId(const std::wstring& devicePathOrKey) {
    const auto firstHash = devicePathOrKey.find(L'#');
    if (firstHash == std::wstring::npos) {
        return {};
    }
    const auto secondHash = devicePathOrKey.find(L'#', firstHash + 1);
    if (secondHash == std::wstring::npos || secondHash <= firstHash + 1) {
        return {};
    }
    std::wstring model = devicePathOrKey.substr(firstHash + 1, secondHash - firstHash - 1);
    for (wchar_t& ch : model) {
        ch = static_cast<wchar_t>(std::towupper(ch));
    }
    return model;
}

std::vector<DisplayDeviceEntry> DisplayTopology::EnumerateDisplayDevices() {
    std::vector<DisplayDeviceEntry> entries;

    DISPLAY_DEVICEW adapterDev{};
    adapterDev.cb = sizeof(adapterDev);

    for (DWORD adapterIdx = 0; EnumDisplayDevicesW(nullptr, adapterIdx, &adapterDev, 0); ++adapterIdx) {
        DISPLAY_DEVICEW displayDev{};
        displayDev.cb = sizeof(displayDev);

        for (DWORD dispIdx = 0; ; ++dispIdx) {
            ZeroMemory(&displayDev, sizeof(displayDev));
            displayDev.cb = sizeof(displayDev);
            if (!EnumDisplayDevicesW(adapterDev.DeviceName, dispIdx, &displayDev, EDD_GET_DEVICE_INTERFACE_NAME)) {
                break;
            }
            if (!(displayDev.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)) {
                continue;
            }
            if (displayDev.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER) {
                continue;
            }

            DisplayDeviceEntry entry{};
            entry.adapterName = adapterDev.DeviceName;
            entry.deviceName = displayDev.DeviceName;
            entry.deviceId = displayDev.DeviceID;
            entry.deviceKey = NormalizeDeviceKey(entry.deviceId);
            if (entry.deviceKey.empty()) {
                entry.deviceKey = NormalizeDeviceKey(entry.deviceName);
            }
            entries.push_back(std::move(entry));
        }

        ZeroMemory(&adapterDev, sizeof(adapterDev));
        adapterDev.cb = sizeof(adapterDev);
    }

    return entries;
}

std::vector<DisplayTargetInfo> DisplayTopology::EnumerateActiveDisplays() {
    std::vector<EnumMonEntry> hmons;
    EnumDisplayMonitors(nullptr, nullptr, EnumMonitorsProc, reinterpret_cast<LPARAM>(&hmons));

    std::unordered_map<std::wstring, HMONITOR> gdiToHmon;
    for (const auto& entry : hmons) {
        gdiToHmon[entry.gdiName] = entry.hMonitor;
    }

    std::vector<DISPLAYCONFIG_PATH_INFO> paths;
    std::vector<DISPLAYCONFIG_MODE_INFO> modes;

    LONG rc = ERROR_SUCCESS;
    for (int attempt = 0; attempt < 4; ++attempt) {
        UINT32 numPaths = 0;
        UINT32 numModes = 0;
        rc = GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &numPaths, &numModes);
        if (rc != ERROR_SUCCESS) {
            break;
        }
        paths.resize(numPaths);
        modes.resize(numModes);
        rc = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &numPaths, paths.data(), &numModes, modes.data(), nullptr);
        if (rc == ERROR_SUCCESS) {
            paths.resize(numPaths);
            break;
        }
        if (rc != ERROR_INSUFFICIENT_BUFFER) {
            break;
        }
    }

    std::vector<DisplayTargetInfo> results;
    std::unordered_map<std::wstring, bool> seenIds;

    if (rc == ERROR_SUCCESS) {
        for (const auto& path : paths) {
            DISPLAYCONFIG_SOURCE_DEVICE_NAME sourceName;
            ZeroMemory(&sourceName, sizeof(sourceName));
            sourceName.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            sourceName.header.size = sizeof(sourceName);
            sourceName.header.adapterId = path.sourceInfo.adapterId;
            sourceName.header.id = path.sourceInfo.id;

            std::wstring gdiName;
            if (DisplayConfigGetDeviceInfo(&sourceName.header) == ERROR_SUCCESS) {
                gdiName = sourceName.viewGdiDeviceName;
            }
            if (gdiName.empty()) {
                continue;
            }

            DISPLAYCONFIG_TARGET_DEVICE_NAME targetName;
            ZeroMemory(&targetName, sizeof(targetName));
            targetName.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            targetName.header.size = sizeof(targetName);
            targetName.header.adapterId = path.targetInfo.adapterId;
            targetName.header.id = path.targetInfo.id;

            std::wstring friendly;
            std::wstring devicePath;
            bool isInternal = IsInternalOutputTechnology(path.targetInfo.outputTechnology);

            if (DisplayConfigGetDeviceInfo(&targetName.header) == ERROR_SUCCESS) {
                if (targetName.monitorFriendlyDeviceName[0] != L'\0') {
                    friendly = targetName.monitorFriendlyDeviceName;
                }
                devicePath = targetName.monitorDevicePath;
                isInternal = isInternal || IsInternalOutputTechnology(targetName.outputTechnology);
            }

            if (friendly.empty()) {
                friendly = isInternal ? L"Internal Display" : L"External Display";
            }

            HMONITOR hMon = nullptr;
            auto itMon = gdiToHmon.find(gdiName);
            if (itMon != gdiToHmon.end()) {
                hMon = itMon->second;
            }

            std::wstring deviceKey = NormalizeDeviceKey(devicePath);
            std::wstring id = !devicePath.empty()
                ? devicePath
                : (gdiName + L"#" + std::to_wstring(path.targetInfo.id));
            if (deviceKey.empty()) {
                deviceKey = NormalizeDeviceKey(id);
            }

            if (seenIds.count(id)) {
                continue;
            }
            seenIds[id] = true;

            DisplayTargetInfo info{};
            info.id = std::move(id);
            info.friendlyName = std::move(friendly);
            info.gdiDeviceName = std::move(gdiName);
            info.devicePath = std::move(devicePath);
            info.deviceKey = std::move(deviceKey);
            info.hMonitor = hMon;
            info.adapterId = path.targetInfo.adapterId;
            info.targetId = path.targetInfo.id;
            info.isInternal = isInternal;
            results.push_back(std::move(info));
        }
    }

    // Fallback if QueryDisplayConfig failed or missed all monitors
    if (results.empty()) {
        for (const auto& entry : hmons) {
            DisplayTargetInfo info{};
            info.id = entry.gdiName;
            info.friendlyName = entry.gdiName;
            info.gdiDeviceName = entry.gdiName;
            info.deviceKey = NormalizeDeviceKey(entry.gdiName);
            info.hMonitor = entry.hMonitor;
            results.push_back(std::move(info));
        }
    }

    return results;
}

} // namespace luma
