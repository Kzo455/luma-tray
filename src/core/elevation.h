#pragma once

#include "core/types.h"

#include <cstdint>
#include <cstdlib>
#include <memory>

namespace luma {
namespace detail {

struct FreeDeleter {
    void operator()(void* ptr) const noexcept {
        std::free(ptr);
    }
};

DWORD GetTokenIntegrityLevelWithBuffer(HANDLE hToken, uint8_t* stackBuf, DWORD stackCapacity) noexcept;

const wchar_t* GetCurrentExecutablePathWithBuffer(
    wchar_t* stackBuf,
    DWORD stackCapacity,
    std::unique_ptr<wchar_t, FreeDeleter>& outHeapBuf) noexcept;

} // namespace detail

bool IsProcessElevated() noexcept;
DWORD GetCurrentProcessIntegrityLevel() noexcept;
bool QueryWindowIntegrityLevel(HWND hwnd, DWORD& outRid, bool& outAccessDenied) noexcept;
bool IsHigherIntegrityRid(DWORD candidateRid, DWORD selfRid) noexcept;
bool IsForegroundWindowHigherIntegrity() noexcept;
bool AllowTrayMessagesAcrossUipi(HWND hwnd, UINT taskbarCreatedMsg) noexcept;
bool RelaunchElevated(const wchar_t* args = L"--elevated-relaunch") noexcept;
HANDLE CreateSingleInstanceMutex(const wchar_t* mutexName, bool& outAlreadyExists, bool& outAccessDenied) noexcept;

} // namespace luma
