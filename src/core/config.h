#pragma once

#include "core/types.h"

#include <string>

namespace luma {

class ConfigManager {
public:
    static std::wstring GetDefaultConfigDir();
    static std::wstring GetDefaultConfigPath();
    static std::wstring GetInspectorLogPath();
    static std::wstring GetMouseLatencyLogPath();

    static AppConfig CreateDefault();

    static bool LoadFromFile(const std::wstring& path, AppConfig& outConfig);
    static bool SaveToFile(const std::wstring& path, const AppConfig& config);
    static AppConfig LoadOrCreateDefault(const std::wstring& path = GetDefaultConfigPath());

    // Pure string parse/serialize helpers (useful for unit testing)
    static AppConfig ParseIni(const std::string& content);
    static std::string SerializeIni(const AppConfig& config);
};

} // namespace luma
