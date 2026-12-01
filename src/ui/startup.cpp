#include "ui/startup.h"

#include "core/com_utils.h"
#include "core/elevation.h"

#include <sddl.h>
#include <taskschd.h>

#include <cwctype>
#include <string>
#include <vector>

namespace luma {
namespace {

constexpr const wchar_t* kRunSubkey = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";

std::wstring GetExeUnquotedPath() {
    std::wstring path(MAX_PATH, L'\0');
    for (;;) {
        const DWORD len = GetModuleFileNameW(nullptr, path.data(), static_cast<DWORD>(path.size()));
        if (len == 0) {
            return {};
        }
        if (len < path.size()) {
            path.resize(len);
            return path;
        }
        if (path.size() >= 32768) {
            return {};
        }
        path.resize(path.size() * 2);
    }
}

std::wstring GetExeQuotedPath() {
    const std::wstring path = GetExeUnquotedPath();
    if (path.empty()) {
        return {};
    }
    return L"\"" + path + L"\"";
}

std::wstring GetCurrentUserSidString() {
    HANDLE hToken = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &hToken)) {
        return {};
    }
    DWORD size = 0;
    GetTokenInformation(hToken, TokenUser, nullptr, 0, &size);
    if (GetLastError() != ERROR_INSUFFICIENT_BUFFER || size == 0) {
        CloseHandle(hToken);
        return {};
    }
    std::vector<uint8_t> buf(size);
    if (!GetTokenInformation(hToken, TokenUser, buf.data(), size, &size)) {
        CloseHandle(hToken);
        return {};
    }
    CloseHandle(hToken);

    const auto* tu = reinterpret_cast<const TOKEN_USER*>(buf.data());
    LPWSTR sidStr = nullptr;
    if (!tu->User.Sid || !ConvertSidToStringSidW(tu->User.Sid, &sidStr) || !sidStr) {
        return {};
    }
    std::wstring result(sidStr);
    LocalFree(sidStr);
    return result;
}

HRESULT ConnectTaskService(ComPtr<ITaskService>& outService, ComPtr<ITaskFolder>& outRootFolder) {
    HRESULT hr = CoCreateInstance(
        CLSID_TaskScheduler,
        nullptr,
        CLSCTX_INPROC_SERVER,
        IID_ITaskService,
        outService.ReleaseAndVoidAddressOf());
    if (FAILED(hr) || !outService) {
        return FAILED(hr) ? hr : E_FAIL;
    }

    VariantGuard empty;
    hr = outService->Connect(empty.Get(), empty.Get(), empty.Get(), empty.Get());
    if (FAILED(hr)) {
        return hr;
    }

    BstrGuard rootPath(L"\\");
    return outService->GetFolder(rootPath.Get(), outRootFolder.ReleaseAndGetAddressOf());
}

} // namespace

bool StartupManager::MatchesExecutablePath(std::wstring_view commandLine, std::wstring_view exePath) noexcept {
    auto trim = [](std::wstring_view s) noexcept {
        while (!s.empty() && (std::iswspace(s.front()) || s.front() == L'\0')) {
            s.remove_prefix(1);
        }
        while (!s.empty() && (std::iswspace(s.back()) || s.back() == L'\0')) {
            s.remove_suffix(1);
        }
        return s;
    };

    commandLine = trim(commandLine);
    exePath = trim(exePath);
    if (commandLine.empty() || exePath.empty()) {
        return false;
    }

    auto equalsIgnoreCase = [](std::wstring_view a, std::wstring_view b) noexcept {
        if (a.size() != b.size()) {
            return false;
        }
        return CompareStringOrdinal(
                   a.data(), static_cast<int>(a.size()),
                   b.data(), static_cast<int>(b.size()),
                   TRUE) == CSTR_EQUAL;
    };

    if (commandLine.front() == L'"') {
        const size_t closeQuote = commandLine.find(L'"', 1);
        if (closeQuote == std::wstring_view::npos) {
            return false;
        }
        std::wstring_view extracted = commandLine;
        extracted.remove_prefix(1);
        extracted.remove_suffix(commandLine.size() - closeQuote);
        extracted = trim(extracted);
        return equalsIgnoreCase(extracted, exePath);
    }

    if (equalsIgnoreCase(commandLine, exePath)) {
        return true;
    }
    if (commandLine.size() > exePath.size() && std::iswspace(commandLine[exePath.size()])) {
        std::wstring_view prefix = commandLine;
        prefix.remove_suffix(commandLine.size() - exePath.size());
        if (equalsIgnoreCase(prefix, exePath)) {
            return true;
        }
    }
    return false;
}

bool StartupManager::IsRegistryStartupEnabled(const wchar_t* valueName) {
    if (!valueName || valueName[0] == L'\0') {
        return false;
    }
    const std::wstring exePath = GetExeUnquotedPath();
    if (exePath.empty()) {
        return false;
    }

    HKEY hKey = nullptr;
    if (RegOpenKeyExW(HKEY_CURRENT_USER, kRunSubkey, 0, KEY_READ, &hKey) != ERROR_SUCCESS) {
        return false;
    }
    DWORD type = 0;
    DWORD size = 0;
    LONG rc = RegQueryValueExW(hKey, valueName, nullptr, &type, nullptr, &size);
    if (rc != ERROR_SUCCESS || (type != REG_SZ && type != REG_EXPAND_SZ) || size <= sizeof(wchar_t)) {
        RegCloseKey(hKey);
        return false;
    }

    std::wstring value(size / sizeof(wchar_t) + 1, L'\0');
    DWORD readBytes = size;
    rc = RegQueryValueExW(hKey, valueName, nullptr, &type, reinterpret_cast<BYTE*>(value.data()), &readBytes);
    RegCloseKey(hKey);
    if (rc != ERROR_SUCCESS || (type != REG_SZ && type != REG_EXPAND_SZ)) {
        return false;
    }
    value.resize(readBytes / sizeof(wchar_t));
    while (!value.empty() && value.back() == L'\0') {
        value.pop_back();
    }

    if (type == REG_EXPAND_SZ && !value.empty()) {
        const DWORD needed = ExpandEnvironmentStringsW(value.c_str(), nullptr, 0);
        if (needed > 0) {
            std::wstring expanded(needed, L'\0');
            const DWORD written = ExpandEnvironmentStringsW(value.c_str(), expanded.data(), needed);
            if (written > 0 && written <= needed) {
                expanded.resize(written);
                while (!expanded.empty() && expanded.back() == L'\0') {
                    expanded.pop_back();
                }
                value = std::move(expanded);
            }
        }
    }

    return MatchesExecutablePath(value, exePath);
}

bool StartupManager::SetRegistryStartupEnabled(bool enabled, const wchar_t* valueName) {
    if (!valueName || valueName[0] == L'\0') {
        return false;
    }
    HKEY hKey = nullptr;
    if (RegOpenKeyExW(HKEY_CURRENT_USER, kRunSubkey, 0, KEY_SET_VALUE, &hKey) != ERROR_SUCCESS) {
        return false;
    }

    bool ok = false;
    if (enabled) {
        const std::wstring cmd = GetExeQuotedPath();
        if (!cmd.empty()) {
            const DWORD bytes = static_cast<DWORD>((cmd.size() + 1) * sizeof(wchar_t));
            ok = RegSetValueExW(hKey, valueName, 0, REG_SZ, reinterpret_cast<const BYTE*>(cmd.c_str()), bytes) == ERROR_SUCCESS;
        }
    } else {
        const LONG rc = RegDeleteValueW(hKey, valueName);
        ok = (rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND);
    }

    RegCloseKey(hKey);
    return ok;
}

bool StartupManager::IsScheduledTaskEnabled(const wchar_t* taskName) {
    if (!taskName || taskName[0] == L'\0') {
        return false;
    }
    ComInitGuard com(COINIT_APARTMENTTHREADED);
    if (!com.Succeeded() && com.Result() != RPC_E_CHANGED_MODE) {
        return false;
    }

    ComPtr<ITaskService> service;
    ComPtr<ITaskFolder> rootFolder;
    if (FAILED(ConnectTaskService(service, rootFolder)) || !rootFolder) {
        return false;
    }

    BstrGuard nameBstr(taskName);
    ComPtr<IRegisteredTask> task;
    if (FAILED(rootFolder->GetTask(nameBstr.Get(), task.ReleaseAndGetAddressOf())) || !task) {
        return false;
    }

    VARIANT_BOOL enabled = VARIANT_FALSE;
    if (FAILED(task->get_Enabled(&enabled)) || enabled != VARIANT_TRUE) {
        return false;
    }

    const std::wstring exePath = GetExeUnquotedPath();
    if (exePath.empty()) {
        return false;
    }

    ComPtr<ITaskDefinition> def;
    if (FAILED(task->get_Definition(def.ReleaseAndGetAddressOf())) || !def) {
        return false;
    }
    ComPtr<IActionCollection> actions;
    if (FAILED(def->get_Actions(actions.ReleaseAndGetAddressOf())) || !actions) {
        return false;
    }
    LONG count = 0;
    if (FAILED(actions->get_Count(&count)) || count <= 0) {
        return false;
    }

    for (LONG i = 1; i <= count; ++i) {
        ComPtr<IAction> action;
        if (FAILED(actions->get_Item(i, action.ReleaseAndGetAddressOf())) || !action) {
            continue;
        }
        ComPtr<IExecAction> execAction;
        if (FAILED(action->QueryInterface(IID_IExecAction, execAction.ReleaseAndVoidAddressOf())) || !execAction) {
            continue;
        }
        BSTR rawPath = nullptr;
        if (SUCCEEDED(execAction->get_Path(&rawPath)) && rawPath != nullptr) {
            const bool matched = MatchesExecutablePath(rawPath, exePath);
            SysFreeString(rawPath);
            if (matched) {
                return true;
            }
        }
    }
    return false;
}

bool StartupManager::SetScheduledTaskEnabled(bool enabled, const wchar_t* taskName) {
    if (!taskName || taskName[0] == L'\0') {
        return false;
    }
    ComInitGuard com(COINIT_APARTMENTTHREADED);
    if (!com.Succeeded() && com.Result() != RPC_E_CHANGED_MODE) {
        return false;
    }

    ComPtr<ITaskService> service;
    ComPtr<ITaskFolder> rootFolder;
    if (FAILED(ConnectTaskService(service, rootFolder)) || !service || !rootFolder) {
        return false;
    }

    BstrGuard nameBstr(taskName);
    if (!enabled) {
        const HRESULT hr = rootFolder->DeleteTask(nameBstr.Get(), 0);
        return SUCCEEDED(hr) ||
               hr == HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) ||
               hr == HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND);
    }

    const std::wstring exePath = GetExeUnquotedPath();
    if (exePath.empty()) {
        return false;
    }

    ComPtr<ITaskDefinition> taskDef;
    if (FAILED(service->NewTask(0, taskDef.ReleaseAndGetAddressOf())) || !taskDef) {
        return false;
    }

    ComPtr<IRegistrationInfo> regInfo;
    if (SUCCEEDED(taskDef->get_RegistrationInfo(regInfo.ReleaseAndGetAddressOf())) && regInfo) {
        BstrGuard author(L"LumaTray");
        regInfo->put_Author(author.Get());
    }

    const std::wstring userSid = GetCurrentUserSidString();

    ComPtr<IPrincipal> principal;
    if (SUCCEEDED(taskDef->get_Principal(principal.ReleaseAndGetAddressOf())) && principal) {
        if (!userSid.empty()) {
            BstrGuard sidBstr(userSid.c_str());
            principal->put_UserId(sidBstr.Get());
        }
        principal->put_LogonType(TASK_LOGON_INTERACTIVE_TOKEN);
        principal->put_RunLevel(TASK_RUNLEVEL_HIGHEST);
    }

    ComPtr<ITaskSettings> settings;
    if (SUCCEEDED(taskDef->get_Settings(settings.ReleaseAndGetAddressOf())) && settings) {
        settings->put_DisallowStartIfOnBatteries(VARIANT_FALSE);
        settings->put_StopIfGoingOnBatteries(VARIANT_FALSE);
        settings->put_MultipleInstances(TASK_INSTANCES_IGNORE_NEW);
        settings->put_AllowDemandStart(VARIANT_TRUE);
        settings->put_Enabled(VARIANT_TRUE);
        settings->put_Priority(5);
        BstrGuard noLimit(L"PT0S");
        settings->put_ExecutionTimeLimit(noLimit.Get());
    }

    ComPtr<ITriggerCollection> triggers;
    if (FAILED(taskDef->get_Triggers(triggers.ReleaseAndGetAddressOf())) || !triggers) {
        return false;
    }
    ComPtr<ITrigger> trigger;
    if (FAILED(triggers->Create(TASK_TRIGGER_LOGON, trigger.ReleaseAndGetAddressOf())) || !trigger) {
        return false;
    }
    ComPtr<ILogonTrigger> logonTrigger;
    if (FAILED(trigger->QueryInterface(IID_ILogonTrigger, logonTrigger.ReleaseAndVoidAddressOf())) || !logonTrigger) {
        return false;
    }
    BstrGuard trigId(L"LumaTrayLogon");
    logonTrigger->put_Id(trigId.Get());
    logonTrigger->put_Enabled(VARIANT_TRUE);
    if (!userSid.empty()) {
        BstrGuard sidBstr(userSid.c_str());
        logonTrigger->put_UserId(sidBstr.Get());
    }

    ComPtr<IActionCollection> actions;
    if (FAILED(taskDef->get_Actions(actions.ReleaseAndGetAddressOf())) || !actions) {
        return false;
    }
    ComPtr<IAction> action;
    if (FAILED(actions->Create(TASK_ACTION_EXEC, action.ReleaseAndGetAddressOf())) || !action) {
        return false;
    }
    ComPtr<IExecAction> execAction;
    if (FAILED(action->QueryInterface(IID_IExecAction, execAction.ReleaseAndVoidAddressOf())) || !execAction) {
        return false;
    }
    BstrGuard exeBstr(exePath.c_str());
    if (FAILED(execAction->put_Path(exeBstr.Get()))) {
        return false;
    }

    VariantGuard empty;
    ComPtr<IRegisteredTask> registeredTask;
    const HRESULT hr = rootFolder->RegisterTaskDefinition(
        nameBstr.Get(),
        taskDef.Get(),
        TASK_CREATE_OR_UPDATE,
        empty.Get(),
        empty.Get(),
        TASK_LOGON_INTERACTIVE_TOKEN,
        empty.Get(),
        registeredTask.ReleaseAndGetAddressOf());
    return SUCCEEDED(hr);
}

bool StartupManager::IsEnabled() {
    if (IsScheduledTaskEnabled(L"LumaTray")) {
        return true;
    }
    return !IsProcessElevated() && IsRegistryStartupEnabled(L"LumaTray");
}

void StartupManager::MigrateLegacyStartupIfNeeded() {
    if (!IsProcessElevated() || !IsRegistryStartupEnabled(L"LumaTray")) {
        return;
    }
    if (IsScheduledTaskEnabled(L"LumaTray") || SetScheduledTaskEnabled(true, L"LumaTray")) {
        SetRegistryStartupEnabled(false, L"LumaTray");
    }
}

bool StartupManager::SetEnabled(bool enabled) {
    if (!enabled) {
        const bool taskRemoved = SetScheduledTaskEnabled(false, L"LumaTray");
        const bool regRemoved = SetRegistryStartupEnabled(false, L"LumaTray");
        return regRemoved && (taskRemoved || !IsScheduledTaskEnabled(L"LumaTray"));
    }

    if (IsProcessElevated()) {
        if (SetScheduledTaskEnabled(true, L"LumaTray")) {
            SetRegistryStartupEnabled(false, L"LumaTray");
            return true;
        }
        return false;
    }

    return SetRegistryStartupEnabled(true, L"LumaTray");
}

} // namespace luma
