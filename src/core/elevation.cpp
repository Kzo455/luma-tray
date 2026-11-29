#include "core/elevation.h"

#include <sddl.h>
#include <shellapi.h>

namespace luma {
namespace detail {

DWORD GetTokenIntegrityLevelWithBuffer(HANDLE hToken, uint8_t* stackBuf, DWORD stackCapacity) noexcept {
    if (!hToken) {
        return 0;
    }
    DWORD size = 0;
    GetTokenInformation(hToken, TokenIntegrityLevel, nullptr, 0, &size);
    if (GetLastError() != ERROR_INSUFFICIENT_BUFFER || size < sizeof(TOKEN_MANDATORY_LABEL)) {
        return 0;
    }

    std::unique_ptr<uint8_t, FreeDeleter> heapBuf;
    uint8_t* buf = stackBuf;
    const bool stackAligned = stackBuf != nullptr &&
                              (reinterpret_cast<uintptr_t>(stackBuf) % alignof(TOKEN_MANDATORY_LABEL)) == 0;
    if (!stackAligned || size > stackCapacity) {
        buf = static_cast<uint8_t*>(std::malloc(size));
        if (!buf) {
            return 0;
        }
        heapBuf.reset(buf);
    }

    DWORD retSize = 0;
    if (!GetTokenInformation(hToken, TokenIntegrityLevel, buf, size, &retSize) ||
        retSize < sizeof(TOKEN_MANDATORY_LABEL)) {
        return 0;
    }
    const auto* til = reinterpret_cast<const TOKEN_MANDATORY_LABEL*>(buf);
    if (!til->Label.Sid || !IsValidSid(til->Label.Sid)) {
        return 0;
    }
    const PUCHAR countPtr = GetSidSubAuthorityCount(til->Label.Sid);
    if (!countPtr || *countPtr == 0) {
        return 0;
    }
    return *GetSidSubAuthority(til->Label.Sid, static_cast<DWORD>(*countPtr - 1));
}

const wchar_t* GetCurrentExecutablePathWithBuffer(
    wchar_t* stackBuf,
    DWORD stackCapacity,
    std::unique_ptr<wchar_t, FreeDeleter>& outHeapBuf) noexcept {
    outHeapBuf.reset();
    if (!stackBuf || stackCapacity == 0) {
        return nullptr;
    }
    wchar_t* buf = stackBuf;
    DWORD capacity = stackCapacity;

    for (;;) {
        const DWORD len = GetModuleFileNameW(nullptr, buf, capacity);
        if (len == 0) {
            outHeapBuf.reset();
            return nullptr;
        }
        if (len < capacity) {
            buf[len] = L'\0';
            return buf;
        }
        if (capacity >= 32768) {
            outHeapBuf.reset();
            return nullptr;
        }
        const DWORD nextCapacity = (capacity > 16384) ? 32768 : (capacity * 2);
        auto* nextBuf = static_cast<wchar_t*>(std::malloc(static_cast<size_t>(nextCapacity) * sizeof(wchar_t)));
        if (!nextBuf) {
            outHeapBuf.reset();
            return nullptr;
        }
        outHeapBuf.reset(nextBuf);
        buf = nextBuf;
        capacity = nextCapacity;
    }
}

} // namespace detail

namespace {

DWORD GetTokenIntegrityLevel(HANDLE hToken) noexcept {
    alignas(TOKEN_MANDATORY_LABEL) uint8_t stackBuf[256]{};
    return detail::GetTokenIntegrityLevelWithBuffer(hToken, stackBuf, sizeof(stackBuf));
}

} // namespace

bool IsProcessElevated() noexcept {
    HANDLE hToken = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &hToken)) {
        return false;
    }
    TOKEN_ELEVATION elev{};
    DWORD retLen = 0;
    const BOOL ok = GetTokenInformation(hToken, TokenElevation, &elev, sizeof(elev), &retLen);
    CloseHandle(hToken);
    if (ok) {
        return elev.TokenIsElevated != 0;
    }
    return GetCurrentProcessIntegrityLevel() >= SECURITY_MANDATORY_HIGH_RID;
}

DWORD GetCurrentProcessIntegrityLevel() noexcept {
    HANDLE hToken = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &hToken)) {
        return 0;
    }
    const DWORD rid = GetTokenIntegrityLevel(hToken);
    CloseHandle(hToken);
    return rid;
}

bool QueryWindowIntegrityLevel(HWND hwnd, DWORD& outRid, bool& outAccessDenied) noexcept {
    outRid = 0;
    outAccessDenied = false;
    if (!hwnd || !IsWindow(hwnd)) {
        return false;
    }

    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid == 0) {
        return false;
    }
    if (pid == GetCurrentProcessId()) {
        outRid = GetCurrentProcessIntegrityLevel();
        return outRid != 0;
    }

    HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!hProc) {
        if (GetLastError() == ERROR_ACCESS_DENIED) {
            outAccessDenied = true;
        }
        return false;
    }

    HANDLE hToken = nullptr;
    if (!OpenProcessToken(hProc, TOKEN_QUERY, &hToken)) {
        if (GetLastError() == ERROR_ACCESS_DENIED) {
            outAccessDenied = true;
        }
        CloseHandle(hProc);
        return false;
    }

    outRid = GetTokenIntegrityLevel(hToken);
    CloseHandle(hToken);
    CloseHandle(hProc);
    return outRid != 0;
}

bool IsHigherIntegrityRid(DWORD candidateRid, DWORD selfRid) noexcept {
    return candidateRid != 0 && selfRid != 0 && candidateRid > selfRid;
}

bool IsForegroundWindowHigherIntegrity() noexcept {
    HWND fg = GetForegroundWindow();
    if (!fg) {
        return false;
    }

    const DWORD selfRid = GetCurrentProcessIntegrityLevel();
    if (selfRid == 0) {
        return false;
    }

    DWORD fgRid = 0;
    bool accessDenied = false;
    if (!QueryWindowIntegrityLevel(fg, fgRid, accessDenied)) {
        return accessDenied;
    }
    return IsHigherIntegrityRid(fgRid, selfRid);
}

bool AllowTrayMessagesAcrossUipi(HWND hwnd, UINT taskbarCreatedMsg) noexcept {
    if (!hwnd || !IsWindow(hwnd)) {
        return false;
    }
    bool ok = true;
    ok = (ChangeWindowMessageFilterEx(hwnd, WM_APP_TRAY, MSGFLT_ALLOW, nullptr) != FALSE) && ok;
    ok = (ChangeWindowMessageFilterEx(hwnd, WM_APP_SHOW_FLYOUT, MSGFLT_ALLOW, nullptr) != FALSE) && ok;
    if (taskbarCreatedMsg != 0) {
        ok = (ChangeWindowMessageFilterEx(hwnd, taskbarCreatedMsg, MSGFLT_ALLOW, nullptr) != FALSE) && ok;
    }
    return ok;
}

bool RelaunchElevated(const wchar_t* args) noexcept {
    wchar_t stackPath[MAX_PATH]{};
    std::unique_ptr<wchar_t, detail::FreeDeleter> heapPath;
    const wchar_t* exePath = detail::GetCurrentExecutablePathWithBuffer(stackPath, MAX_PATH, heapPath);
    if (!exePath || exePath[0] == L'\0') {
        return false;
    }
    SHELLEXECUTEINFOW sei{};
    sei.cbSize = sizeof(sei);
    sei.lpVerb = L"runas";
    sei.lpFile = exePath;
    sei.lpParameters = (args && args[0] != L'\0') ? args : nullptr;
    sei.nShow = SW_SHOWNORMAL;
    return ShellExecuteExW(&sei) != FALSE;
}

HANDLE CreateSingleInstanceMutex(const wchar_t* mutexName, bool& outAlreadyExists, bool& outAccessDenied) noexcept {
    outAlreadyExists = false;
    outAccessDenied = false;
    if (!mutexName || mutexName[0] == L'\0') {
        return nullptr;
    }

    PSECURITY_DESCRIPTOR pSd = nullptr;
    SECURITY_ATTRIBUTES sa{};
    LPSECURITY_ATTRIBUTES pSa = nullptr;

    // Grant Authenticated Users & Administrators access and set Medium integrity label (no-write-up)
    // so non-elevated second launches cleanly detect an elevated first instance.
    if (ConvertStringSecurityDescriptorToSecurityDescriptorW(
            L"D:(A;;GA;;;AU)(A;;GA;;;BA)S:(ML;;NW;;;ME)",
            SDDL_REVISION_1,
            &pSd,
            nullptr)) {
        sa.nLength = sizeof(sa);
        sa.lpSecurityDescriptor = pSd;
        sa.bInheritHandle = FALSE;
        pSa = &sa;
    }

    SetLastError(ERROR_SUCCESS);
    HANDLE hMutex = CreateMutexW(pSa, TRUE, mutexName);
    const DWORD err = GetLastError();

    if (pSd) {
        LocalFree(pSd);
    }

    if (!hMutex) {
        outAccessDenied = (err == ERROR_ACCESS_DENIED);
        return nullptr;
    }
    outAlreadyExists = (err == ERROR_ALREADY_EXISTS);
    return hMutex;
}

} // namespace luma
