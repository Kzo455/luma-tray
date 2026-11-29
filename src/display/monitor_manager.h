#pragma once

#include "core/sync_engine.h"
#include "core/types.h"
#include "display/coalescing_queue.h"
#include "display/ddcci_backend.h"
#include "display/wmi_backend.h"

#include <atomic>
#include <mutex>
#include <thread>
#include <vector>

namespace luma {

class MonitorManager {
public:
    MonitorManager() = default;
    ~MonitorManager();

    MonitorManager(const MonitorManager&) = delete;
    MonitorManager& operator=(const MonitorManager&) = delete;

    void Start(HWND notifyHwnd);
    void Stop();

    void RequestRefresh();
    void EnqueueWrites(const std::vector<BrightnessWriteOp>& ops);

    std::vector<MonitorInfo> GetMonitorsSnapshot() const;

private:
    void WorkerLoop();
    void PerformRefresh();
    void PerformWrite(const BrightnessCommand& cmd);

    HWND notifyHwnd_ = nullptr;
    CoalescingQueue queue_;
    std::thread worker_;
    std::atomic<bool> running_{false};

    mutable std::mutex monitorsMutex_;
    std::vector<MonitorInfo> monitorsSnapshot_;

    // Owned exclusively by worker thread
    WmiBackend wmi_;
    DdcCiBackend ddc_;
    std::vector<MonitorInfo> workerMonitors_;
};

} // namespace luma
