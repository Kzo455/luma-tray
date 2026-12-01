#pragma once

#include "core/sync_engine.h"
#include "core/types.h"
#include "display/coalescing_queue.h"
#include "display/ddcci_backend.h"
#include "display/wmi_backend.h"

#include <atomic>
#include <cstdint>
#include <functional>
#include <mutex>
#include <thread>
#include <unordered_map>
#include <vector>

namespace luma {

class MonitorManager {
public:
    struct PendingWriteState {
        uint64_t seq = 0;
        int targetBrightness = 50;
    };
    using WriteFnForTest = std::function<bool(const MonitorInfo&, int)>;

    MonitorManager() = default;
    ~MonitorManager();

    MonitorManager(const MonitorManager&) = delete;
    MonitorManager& operator=(const MonitorManager&) = delete;

    void Start(HWND notifyHwnd);
    void StartWithTestMonitorsForTest(HWND notifyHwnd, std::vector<MonitorInfo> monitors, WriteFnForTest writeFn);
    void Stop();

    void RequestRefresh();
    void EnqueueWrites(const std::vector<BrightnessWriteOp>& ops);

    std::vector<MonitorInfo> GetMonitorsSnapshot() const;

    static void ApplyPendingWritesOverlay(
        std::vector<MonitorInfo>& monitors,
        const std::unordered_map<std::wstring, PendingWriteState>& pending);

private:
    void WorkerLoop();
    void PerformRefresh();
    bool PerformWrite(const BrightnessCommand& cmd);

    HWND notifyHwnd_ = nullptr;
    CoalescingQueue queue_;
    std::thread worker_;
    std::atomic<bool> running_{false};

    mutable std::mutex monitorsMutex_;
    std::vector<MonitorInfo> monitorsSnapshot_;
    std::unordered_map<std::wstring, PendingWriteState> pendingWrites_;
    uint64_t nextWriteSeq_ = 0;

    // Owned exclusively by worker thread
    WmiBackend wmi_;
    DdcCiBackend ddc_;
    std::vector<MonitorInfo> workerMonitors_;
    WriteFnForTest writeFnForTest_;
};

} // namespace luma
