//! Platform adapter around pure [`luma_core::sync::SyncEngine`].
//!
//! Keeps [`MonitorInfo`] (which temporarily carries Win32 `HMONITOR`/`LUID` until
//! `domain-display` finishes decoupling it) synchronized with the pure engine state.

pub use luma_core::sync::{BrightnessWriteOp, SyncMonitor, SyncResult};

use crate::types::{AppConfig, HidAction, MonitorInfo};

/// Wrapper around [`luma_core::sync::SyncEngine`] accepting platform [`MonitorInfo`] values.
#[derive(Debug)]
pub struct SyncEngine {
    inner: luma_core::sync::SyncEngine,
    monitors: Vec<MonitorInfo>,
}

impl SyncEngine {
    pub const ANTI_LOOP_WINDOW_MS: u64 = luma_core::sync::SyncEngine::ANTI_LOOP_WINDOW_MS;
    pub const COINCIDENT_POWER_WINDOW_MS: u64 =
        luma_core::sync::SyncEngine::COINCIDENT_POWER_WINDOW_MS;

    pub fn new(config: AppConfig) -> Self {
        Self {
            inner: luma_core::sync::SyncEngine::new(config),
            monitors: Vec::new(),
        }
    }

    pub fn update_config(&mut self, config: AppConfig) {
        self.inner.update_config(config);
    }

    pub fn config(&self) -> &AppConfig {
        self.inner.config()
    }

    pub fn set_monitors(&mut self, monitors: Vec<MonitorInfo>) {
        let projections: Vec<SyncMonitor> = monitors
            .iter()
            .map(|m| SyncMonitor {
                id: m.id.clone(),
                is_internal: m.is_internal,
                backend: m.backend,
                brightness: m.brightness,
                supports_brightness: m.supports_brightness,
            })
            .collect();
        self.monitors = monitors;
        self.inner.set_monitors(projections);
    }

    pub fn monitors(&self) -> &[MonitorInfo] {
        &self.monitors
    }

    fn sync_brightness_back(&mut self) {
        for (mon, proj) in self.monitors.iter_mut().zip(self.inner.monitors().iter()) {
            mon.brightness = proj.brightness;
        }
    }

    pub fn handle_hid_action(
        &mut self,
        action: HidAction,
        step_override: i32,
        now_ms: u64,
    ) -> SyncResult {
        let res = self.inner.handle_hid_action(action, step_override, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn handle_hid_absolute(&mut self, value: i32, now_ms: u64) -> SyncResult {
        let res = self.inner.handle_hid_absolute(value, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn adjust_brightness_by_delta(&mut self, delta: i32, now_ms: u64) -> SyncResult {
        let res = self.inner.adjust_brightness_by_delta(delta, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn handle_internal_power_brightness(
        &mut self,
        new_internal_brightness: i32,
        now_ms: u64,
    ) -> SyncResult {
        let res = self
            .inner
            .handle_internal_power_brightness(new_internal_brightness, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn set_monitor_brightness(
        &mut self,
        monitor_id: &str,
        brightness: i32,
        now_ms: u64,
    ) -> SyncResult {
        let res = self
            .inner
            .set_monitor_brightness(monitor_id, brightness, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn set_all_brightness(&mut self, brightness: i32, now_ms: u64) -> SyncResult {
        let res = self.inner.set_all_brightness(brightness, now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn sync_externals_to_internal(&mut self, now_ms: u64) -> SyncResult {
        let res = self.inner.sync_externals_to_internal(now_ms);
        self.sync_brightness_back();
        res
    }

    pub fn is_ignoring_internal(&self, now_ms: u64) -> bool {
        self.inner.is_ignoring_internal(now_ms)
    }
}
