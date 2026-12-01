#pragma once

#include <condition_variable>
#include <cstdint>
#include <mutex>
#include <string>
#include <vector>

namespace luma {

struct BrightnessCommand {
    std::wstring monitorId;
    int targetBrightness = 50;
    uint64_t seq = 0;
};

class CoalescingQueue {
public:
    void PushBrightness(std::wstring monitorId, int targetBrightness, uint64_t seq = 0) {
        {
            std::lock_guard lock(mutex_);
            for (auto& cmd : writes_) {
                if (cmd.monitorId == monitorId) {
                    cmd.targetBrightness = targetBrightness;
                    cmd.seq = seq;
                    cv_.notify_one();
                    return;
                }
            }
            writes_.push_back({std::move(monitorId), targetBrightness, seq});
        }
        cv_.notify_one();
    }

    void PushRefresh() {
        {
            std::lock_guard lock(mutex_);
            refreshRequested_ = true;
        }
        cv_.notify_one();
    }

    void PushStop() {
        {
            std::lock_guard lock(mutex_);
            stopRequested_ = true;
        }
        cv_.notify_all();
    }

    void Reset() {
        std::lock_guard lock(mutex_);
        writes_.clear();
        refreshRequested_ = false;
        stopRequested_ = false;
    }

    // Blocks until work or stop is queued. Returns false if stop requested and no pending work.
    bool WaitAndPopBatch(
        bool& outStop,
        bool& outRefresh,
        std::vector<BrightnessCommand>& outWrites)
    {
        std::unique_lock lock(mutex_);
        cv_.wait(lock, [this] {
            return stopRequested_ || refreshRequested_ || !writes_.empty();
        });

        outStop = stopRequested_;
        outRefresh = refreshRequested_;
        refreshRequested_ = false;
        outWrites.clear();
        outWrites.swap(writes_);

        return !outStop;
    }

    size_t PendingWriteCount() const {
        std::lock_guard lock(mutex_);
        return writes_.size();
    }

private:
    mutable std::mutex mutex_;
    std::condition_variable cv_;
    std::vector<BrightnessCommand> writes_;
    bool refreshRequested_ = false;
    bool stopRequested_ = false;
};

} // namespace luma
