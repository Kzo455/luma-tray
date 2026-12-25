//! Coalescing command queue for monitor brightness writes and refreshes.
//! Mirror of `src/display/coalescing_queue.h`.

use std::sync::{Condvar, Mutex};

/// Pending brightness write request for a single monitor.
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

#[derive(Debug, Default)]
struct QueueState {
    writes: Vec<BrightnessCommand>,
    refresh_requested: bool,
    stop_requested: bool,
}

/// Thread-safe command queue that coalesces repeated brightness writes per monitor
/// and repeated refresh requests into a single batch for the display worker thread.
#[derive(Debug)]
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

    pub fn push_brightness(&self, monitor_id: String, target_brightness: i32, seq: u64) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for cmd in &mut state.writes {
                if cmd.monitor_id == monitor_id {
                    cmd.target_brightness = target_brightness;
                    cmd.seq = seq;
                    drop(state);
                    self.cv.notify_one();
                    return;
                }
            }
            state.writes.push(BrightnessCommand {
                monitor_id,
                target_brightness,
                seq,
            });
        }
        self.cv.notify_one();
    }

    pub fn push_refresh(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.refresh_requested = true;
        }
        self.cv.notify_one();
    }

    pub fn push_stop(&self) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.stop_requested = true;
        }
        self.cv.notify_all();
    }

    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.writes.clear();
        state.refresh_requested = false;
        state.stop_requested = false;
    }

    /// Blocks until work or stop is queued. Returns `(continue_running, stop, refresh, writes)`.
    pub fn wait_and_pop_batch(&self) -> (bool, bool, bool, Vec<BrightnessCommand>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while !(state.stop_requested || state.refresh_requested || !state.writes.is_empty()) {
            state = self.cv.wait(state).unwrap_or_else(|e| e.into_inner());
        }

        let stop = state.stop_requested;
        let refresh = state.refresh_requested;
        state.refresh_requested = false;
        let writes = std::mem::take(&mut state.writes);

        (!stop, stop, refresh, writes)
    }

    pub fn pending_write_count(&self) -> usize {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.writes.len()
    }
}

impl Default for CoalescingQueue {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn test_coalescing_queue() {
        let q = Arc::new(CoalescingQueue::new());
        q.push_brightness("MON_A".into(), 10, 1);
        q.push_brightness("MON_B".into(), 40, 2);
        q.push_brightness("MON_A".into(), 35, 3);
        q.push_brightness("MON_A".into(), 85, 4);
        q.push_brightness("MON_B".into(), 60, 5);
        q.push_refresh();
        q.push_refresh();

        assert_eq!(q.pending_write_count(), 2);

        let (cont, stop, refresh, writes) = q.wait_and_pop_batch();
        assert!(cont);
        assert!(!stop);
        assert!(refresh);
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0].monitor_id, "MON_A");
        assert_eq!(writes[0].target_brightness, 85);
        assert_eq!(writes[0].seq, 4);
        assert_eq!(writes[1].monitor_id, "MON_B");
        assert_eq!(writes[1].target_brightness, 60);
        assert_eq!(writes[1].seq, 5);

        // Stop test with consumer thread
        let q_consumer = Arc::clone(&q);
        let consumer = thread::spawn(move || {
            let (ok, s, _r, _w) = q_consumer.wait_and_pop_batch();
            !ok && s
        });
        q.push_stop();
        assert!(consumer.join().unwrap());

        // Reset allows reuse after stop
        q.reset();
        q.push_refresh();
        let (cont2, stop2, refresh2, _writes2) = q.wait_and_pop_batch();
        assert!(cont2);
        assert!(!stop2);
        assert!(refresh2);
    }
}
