//! Multi-monitor brightness synchronization engine with anti-loop protection.
//! Mirror of `src/core/sync_engine.h`.

use crate::core::types::{AppConfig, BackendType, HidAction, MonitorInfo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrightnessWriteOp {
    pub monitor_id: String,
    pub target_brightness: i32,
    pub backend: BackendType,
}

impl Default for BrightnessWriteOp {
    fn default() -> Self {
        Self {
            monitor_id: String::new(),
            target_brightness: 50,
            backend: BackendType::None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncResult {
    pub writes: Vec<BrightnessWriteOp>,
    pub osd_brightness: i32,
    pub should_show_osd: bool,
}

impl Default for SyncResult {
    fn default() -> Self {
        Self {
            writes: Vec::new(),
            osd_brightness: -1,
            should_show_osd: false,
        }
    }
}

pub struct SyncEngine {
    config: AppConfig,
    monitors: Vec<MonitorInfo>,
    ignore_internal_until_ms: u64,
}

impl SyncEngine {
    pub const ANTI_LOOP_WINDOW_MS: u64 = 600;
    pub const COINCIDENT_POWER_WINDOW_MS: u64 = 100;

    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            monitors: Vec::new(),
            ignore_internal_until_ms: 0,
        }
    }

    pub fn update_config(&mut self, _config: AppConfig) {
        todo!("port SyncEngine::UpdateConfig")
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn set_monitors(&mut self, _monitors: Vec<MonitorInfo>) {
        todo!("port SyncEngine::SetMonitors")
    }

    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    pub fn handle_hid_action(&mut self, _action: HidAction, _step_override: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::HandleHidAction")
    }

    pub fn handle_hid_absolute(&mut self, _value: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::HandleHidAbsolute")
    }

    pub fn adjust_brightness_by_delta(&mut self, _delta: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::AdjustBrightnessByDelta")
    }

    pub fn handle_internal_power_brightness(&mut self, _new_internal_brightness: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::HandleInternalPowerBrightness")
    }

    pub fn set_monitor_brightness(&mut self, _monitor_id: &str, _brightness: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::SetMonitorBrightness")
    }

    pub fn set_all_brightness(&mut self, _brightness: i32, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::SetAllBrightness")
    }

    pub fn sync_externals_to_internal(&mut self, _now_ms: u64) -> SyncResult {
        todo!("port SyncEngine::SyncExternalsToInternal")
    }

    pub fn is_ignoring_internal(&self, now_ms: u64) -> bool {
        now_ms < self.ignore_internal_until_ms
    }
}
