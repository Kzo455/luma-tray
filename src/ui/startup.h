#pragma once

#include "core/types.h"

#include <string_view>

namespace luma {

class StartupManager {
public:
    static bool IsEnabled();
    static bool SetEnabled(bool enabled);
    static void MigrateLegacyStartupIfNeeded();

    static bool IsRegistryStartupEnabled(const wchar_t* valueName = L"LumaTray");
    static bool SetRegistryStartupEnabled(bool enabled, const wchar_t* valueName = L"LumaTray");
    static bool IsScheduledTaskEnabled(const wchar_t* taskName = L"LumaTray");
    static bool SetScheduledTaskEnabled(bool enabled, const wchar_t* taskName = L"LumaTray");

    static bool MatchesExecutablePath(std::wstring_view commandLine, std::wstring_view exePath) noexcept;
};

} // namespace luma
