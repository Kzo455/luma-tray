#pragma once

#include "core/types.h"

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
};

} // namespace luma
