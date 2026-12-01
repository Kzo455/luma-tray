#include "display/monitor_manager.h"

#include "core/com_utils.h"
#include "display/display_topology.h"
#include "display/hdr_backend.h"

#include <unordered_set>

namespace luma {

MonitorManager::~MonitorManager() {
    Stop();
}

void MonitorManager::Start(HWND notifyHwnd) {
    if (running_.exchange(true)) {
        return;
    }
    notifyHwnd_ = notifyHwnd;
    writeFnForTest_ = {};
    {
        std::lock_guard lock(monitorsMutex_);
        pendingWrites_.clear();
        nextWriteSeq_ = 0;
    }
    queue_.Reset();
    queue_.PushRefresh();
    worker_ = std::thread(&MonitorManager::WorkerLoop, this);
}

void MonitorManager::StartWithTestMonitorsForTest(
    HWND notifyHwnd,
    std::vector<MonitorInfo> monitors,
    WriteFnForTest writeFn)
{
    if (running_.exchange(true)) {
        return;
    }
    notifyHwnd_ = notifyHwnd;
    writeFnForTest_ = std::move(writeFn);
    workerMonitors_ = monitors;
    {
        std::lock_guard lock(monitorsMutex_);
        monitorsSnapshot_ = std::move(monitors);
        pendingWrites_.clear();
        nextWriteSeq_ = 0;
    }
    queue_.Reset();
    worker_ = std::thread(&MonitorManager::WorkerLoop, this);
}

void MonitorManager::Stop() {
    if (!running_.exchange(false)) {
        return;
    }
    queue_.PushStop();
    if (worker_.joinable()) {
        worker_.join();
    }
    writeFnForTest_ = {};
}

void MonitorManager::RequestRefresh() {
    if (!running_) return;
    queue_.PushRefresh();
}

void MonitorManager::EnqueueWrites(const std::vector<BrightnessWriteOp>& ops) {
    if (!running_ || ops.empty()) return;
    std::lock_guard lock(monitorsMutex_);
    for (const auto& op : ops) {
        const int target = ClampBrightness(op.targetBrightness, 0, 100);
        uint64_t seq = ++nextWriteSeq_;
        if (seq == 0) {
            seq = ++nextWriteSeq_;
        }
        pendingWrites_[op.monitorId] = PendingWriteState{seq, target};
        queue_.PushBrightness(op.monitorId, target, seq);
    }
}

void MonitorManager::ApplyPendingWritesOverlay(
    std::vector<MonitorInfo>& monitors,
    const std::unordered_map<std::wstring, PendingWriteState>& pending)
{
    if (pending.empty()) {
        return;
    }
    for (auto& m : monitors) {
        if (!m.supportsBrightness) continue;
        if (const auto it = pending.find(m.id); it != pending.end()) {
            m.brightness = ClampBrightness(it->second.targetBrightness, 0, 100);
        }
    }
}

std::vector<MonitorInfo> MonitorManager::GetMonitorsSnapshot() const {
    std::lock_guard lock(monitorsMutex_);
    std::vector<MonitorInfo> snapshot = monitorsSnapshot_;
    ApplyPendingWritesOverlay(snapshot, pendingWrites_);
    return snapshot;
}

void MonitorManager::WorkerLoop() {
    ComInitGuard comInit(COINIT_MULTITHREADED);
    // CoInitializeSecurity can only succeed once per process; RPC_E_TOO_LATE is expected if already set.
    CoInitializeSecurity(
        nullptr,
        -1,
        nullptr,
        nullptr,
        RPC_C_AUTHN_LEVEL_DEFAULT,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        nullptr,
        EOAC_NONE,
        nullptr);

    while (true) {
        bool stop = false;
        bool refresh = false;
        std::vector<BrightnessCommand> writes;

        queue_.WaitAndPopBatch(stop, refresh, writes);
        if (stop) {
            break;
        }

        if (refresh) {
            PerformRefresh();
        }

        bool writeReverted = false;
        for (const auto& cmd : writes) {
            if (PerformWrite(cmd)) {
                writeReverted = true;
            }
        }

        if ((refresh || writeReverted) && notifyHwnd_ && IsWindow(notifyHwnd_)) {
            PostMessageW(notifyHwnd_, WM_APP_MONITORS_UPDATED, 0, 0);
        }
    }

    ddc_.Clear();
    wmi_.Reset();
}

void MonitorManager::PerformRefresh() {
    ddc_.Clear();

    const auto targets = DisplayTopology::EnumerateActiveDisplays();
    const auto wmiList = wmi_.Enumerate();
    const auto wmiNames = wmi_.EnumerateFriendlyNames();

    std::vector<bool> wmiClaimed(wmiList.size(), false);
    std::unordered_set<std::wstring> wmiMonitorIds;
    std::vector<MonitorInfo> discovered;
    discovered.reserve(targets.size());

    // First pass: build monitor list, enrich generic names via WmiMonitorID, and match WMI brightness by devicePath
    for (const auto& t : targets) {
        MonitorInfo info{};
        info.id = t.id;
        info.name = t.friendlyName;
        info.gdiDeviceName = t.gdiDeviceName;
        info.devicePath = t.devicePath;
        info.hMonitor = t.hMonitor;
        info.adapterId = t.adapterId;
        info.targetId = t.targetId;
        info.isInternal = t.isInternal;

        if ((info.name == L"External Display" || info.name == L"Internal Display") && !t.devicePath.empty()) {
            for (const auto& wn : wmiNames) {
                if (WmiBackend::MatchesDevicePath(wn.instanceName, t.devicePath) && !wn.friendlyName.empty()) {
                    info.name = wn.friendlyName;
                    break;
                }
            }
        }

        for (size_t i = 0; i < wmiList.size(); ++i) {
            if (!wmiClaimed[i] && WmiBackend::MatchesDevicePath(wmiList[i].instanceName, t.devicePath)) {
                wmiClaimed[i] = true;
                info.isInternal = true;
                info.backend = BackendType::Wmi;
                info.wmiInstanceName = wmiList[i].instanceName;
                info.brightness = wmiList[i].currentBrightness;
                info.supportsBrightness = true;
                wmiMonitorIds.insert(info.id);
                break;
            }
        }
        discovered.push_back(std::move(info));
    }

    // Second pass: if an internal display wasn't matched by path and an unclaimed WMI entry exists
    for (auto& info : discovered) {
        if (info.isInternal && info.backend == BackendType::None) {
            for (size_t i = 0; i < wmiList.size(); ++i) {
                if (!wmiClaimed[i]) {
                    wmiClaimed[i] = true;
                    info.backend = BackendType::Wmi;
                    info.wmiInstanceName = wmiList[i].instanceName;
                    info.brightness = wmiList[i].currentBrightness;
                    info.supportsBrightness = true;
                    wmiMonitorIds.insert(info.id);
                    break;
                }
            }
        }
    }

    // Third pass: Twinkle-Tray-style 1-to-1 physical monitor matching + DDC/CI probing (High-Level + VCP 0x10/0x13/0x6B)
    const auto ddcProbed = ddc_.EnumerateAndProbe(targets, wmiMonitorIds);
    for (auto& info : discovered) {
        if (info.backend != BackendType::None || info.isInternal) {
            continue;
        }
        if (auto it = ddcProbed.find(info.id); it != ddcProbed.end()) {
            info.backend = BackendType::DdcCi;
            info.brightness = it->second;
            info.supportsBrightness = true;
            continue;
        }

        // Fourth pass (external HDR displays without DDC/CI): native Windows SDR White Level via DisplayConfig
        int sdrPct = 50;
        if (HdrSdrBackend::ProbeHdrActiveAndBrightness(info.adapterId, info.targetId, sdrPct)) {
            info.backend = BackendType::SdrWhiteLevel;
            info.brightness = sdrPct;
            info.supportsBrightness = true;
        }
    }

    workerMonitors_ = discovered;
    {
        std::lock_guard lock(monitorsMutex_);
        monitorsSnapshot_ = std::move(discovered);
    }
}

bool MonitorManager::PerformWrite(const BrightnessCommand& cmd) {
    for (auto& m : workerMonitors_) {
        if (m.id != cmd.monitorId || !m.supportsBrightness) {
            continue;
        }

        bool ok = false;
        const int writtenBrightness = ClampBrightness(cmd.targetBrightness, 0, 100);

        if (writeFnForTest_) {
            ok = writeFnForTest_(m, writtenBrightness);
        } else {
            switch (m.backend) {
                case BackendType::Wmi:
                    ok = wmi_.SetBrightness(m.wmiInstanceName, writtenBrightness);
                    break;
                case BackendType::DdcCi:
                    ok = ddc_.SetBrightness(m.id, writtenBrightness);
                    break;
                case BackendType::SdrWhiteLevel:
                    ok = HdrSdrBackend::SetBrightness(m.adapterId, m.targetId, writtenBrightness);
                    break;
                default:
                    break;
            }
        }

        std::lock_guard lock(monitorsMutex_);
        const auto pendingIt = pendingWrites_.find(m.id);
        const bool isLatestPending = (pendingIt != pendingWrites_.end() && pendingIt->second.seq <= cmd.seq);
        if (ok) {
            m.brightness = writtenBrightness;
            for (auto& snap : monitorsSnapshot_) {
                if (snap.id == m.id) {
                    snap.brightness = writtenBrightness;
                    break;
                }
            }
            if (isLatestPending) {
                pendingWrites_.erase(pendingIt);
            }
            return false;
        }

        if (isLatestPending) {
            pendingWrites_.erase(pendingIt);
            return true; // Notify UI to reconcile back to actual hardware brightness
        }
        return false;
    }

    // Monitor no longer exists or doesn't support brightness: clear stale pending write if not superseded
    std::lock_guard lock(monitorsMutex_);
    if (const auto pendingIt = pendingWrites_.find(cmd.monitorId);
        pendingIt != pendingWrites_.end() && pendingIt->second.seq <= cmd.seq) {
        pendingWrites_.erase(pendingIt);
    }
    return false;
}

} // namespace luma
