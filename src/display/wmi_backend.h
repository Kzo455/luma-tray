#pragma once

#include "core/com_utils.h"

#include <wbemidl.h>

#include <string>
#include <vector>

namespace luma {

struct WmiMonitorEntry {
    std::wstring instanceName;
    int currentBrightness = 50;
};

struct WmiMonitorNameEntry {
    std::wstring instanceName;
    std::wstring friendlyName;
};

class WmiBackend {
public:
    WmiBackend() = default;
    ~WmiBackend() = default;

    bool EnsureConnected();
    void Reset();

    std::vector<WmiMonitorEntry> Enumerate();
    std::vector<WmiMonitorNameEntry> EnumerateFriendlyNames();
    bool GetBrightness(const std::wstring& instanceName, int& outBrightness);
    bool SetBrightness(const std::wstring& instanceName, int brightness);

    // Helper to check if a WMI InstanceName matches a DisplayConfig monitorDevicePath
    static bool MatchesDevicePath(const std::wstring& wmiInstanceName, const std::wstring& devicePath);
    // Decodes WMI uint16[] SAFEARRAY properties (returned by COM as VT_ARRAY|VT_I4 or VT_UI2)
    static std::wstring DecodeUint16SafeArray(const VARIANT& v);

private:
    ComPtr<IWbemServices> services_;
};

} // namespace luma
