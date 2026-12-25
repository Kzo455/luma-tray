//! Background worker thread managing display enumeration and brightness writes.
//! Mirror of `src/display/monitor_manager.h`.

use std::collections::HashMap;

use windows::Win32::Foundation::HWND;

use crate::core::sync_engine::BrightnessWriteOp;
use crate::core::types::MonitorInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingWriteState {
    pub seq: u64,
    pub target_brightness: i32,
}

impl Default for PendingWriteState {
    fn default() -> Self {
        Self {
            seq: 0,
            target_brightness: 50,
        }
    }
}

pub type WriteFnForTest = Box<dyn FnMut(&MonitorInfo, i32) -> bool + Send>;

#[derive(Default)]
pub struct MonitorManager {
    _private: (),
}

impl MonitorManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn start(&mut self, _notify_hwnd: HWND) {
        todo!("port MonitorManager::Start")
    }

    pub fn start_with_test_monitors(
        &mut self,
        _notify_hwnd: HWND,
        _monitors: Vec<MonitorInfo>,
        _write_fn: WriteFnForTest,
    ) {
        todo!("port MonitorManager::StartWithTestMonitorsForTest")
    }

    pub fn stop(&mut self) {
        todo!("port MonitorManager::Stop")
    }

    pub fn request_refresh(&self) {
        todo!("port MonitorManager::RequestRefresh")
    }

    pub fn enqueue_writes(&self, _ops: &[BrightnessWriteOp]) {
        todo!("port MonitorManager::EnqueueWrites")
    }

    pub fn get_monitors_snapshot(&self) -> Vec<MonitorInfo> {
        todo!("port MonitorManager::GetMonitorsSnapshot")
    }

    pub fn apply_pending_writes_overlay(
        _monitors: &mut [MonitorInfo],
        _pending: &HashMap<String, PendingWriteState>,
    ) {
        todo!("port MonitorManager::ApplyPendingWritesOverlay")
    }
}
