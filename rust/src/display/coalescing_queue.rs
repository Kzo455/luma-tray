//! Coalescing command queue for monitor brightness writes and refreshes.
//! Mirror of `src/display/coalescing_queue.h`.

use std::sync::{Condvar, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightnessCommand {
    pub monitor_id: String,
    pub target_brightness: i32,
    pub seq: u64,
}

impl Default for BrightnessCommand {
    fn default() -> Self {
        Self {
            monitor_id: String::new(),
            target_brightness: 50,
            seq: 0,
        }
    }
}

#[derive(Default)]
struct QueueState {
    writes: Vec<BrightnessCommand>,
    refresh_requested: bool,
    stop_requested: bool,
}

pub struct CoalescingQueue {
    state: Mutex<QueueState>,
    cv: Condvar,
}

impl CoalescingQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(QueueState::default()),
            cv: Condvar::new(),
        }
    }

    pub fn push_brightness(&self, _monitor_id: String, _target_brightness: i32, _seq: u64) {
        todo!("port CoalescingQueue::PushBrightness")
    }

    pub fn push_refresh(&self) {
        todo!("port CoalescingQueue::PushRefresh")
    }

    pub fn push_stop(&self) {
        todo!("port CoalescingQueue::PushStop")
    }

    pub fn reset(&self) {
        todo!("port CoalescingQueue::Reset")
    }

    /// Blocks until work or stop is queued. Returns `(continue_running, stop, refresh, writes)`.
    pub fn wait_and_pop_batch(&self) -> (bool, bool, bool, Vec<BrightnessCommand>) {
        todo!("port CoalescingQueue::WaitAndPopBatch")
    }

    pub fn pending_write_count(&self) -> usize {
        todo!("port CoalescingQueue::PendingWriteCount")
    }
}

impl Default for CoalescingQueue {
    fn default() -> Self {
        Self::new()
    }
}
