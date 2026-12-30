//! Pure multi-monitor brightness synchronization engine with anti-loop protection.
//!
//! All timing-sensitive behavior accepts either an explicit `now_ms: u64` or a
//! [`Clock`] implementation so tests run deterministically with zero sleeps.

use crate::types::{AppConfig, BackendType, Clock, HidAction, SyncMode, clamp_brightness};

/// Pure monitor projection required by [`SyncEngine`] (decoupled from Win32 handles).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncMonitor {
    pub id: String,
    pub is_internal: bool,
    pub backend: BackendType,
    pub brightness: i32,
    pub supports_brightness: bool,
}

impl Default for SyncMonitor {
    fn default() -> Self {
        Self {
            id: String::new(),
            is_internal: false,
            backend: BackendType::None,
            brightness: 50,
            supports_brightness: false,
        }
    }
}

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

#[derive(Debug)]
pub struct SyncEngine {
    config: AppConfig,
    monitors: Vec<SyncMonitor>,
    last_internal_brightness: i32,
    expected_internal_brightness: i32,
    ignore_internal_until_ms: u64,
    last_power_event_ms: u64,
    last_power_delta: i32,
}

impl SyncEngine {
    pub const ANTI_LOOP_WINDOW_MS: u64 = 600;
    pub const COINCIDENT_POWER_WINDOW_MS: u64 = 100;

    pub fn new(config: AppConfig) -> Self {
        Self {
            config,
            monitors: Vec::new(),
            last_internal_brightness: -1,
            expected_internal_brightness: -1,
            ignore_internal_until_ms: 0,
            last_power_event_ms: 0,
            last_power_delta: 0,
        }
    }

    pub fn update_config(&mut self, config: AppConfig) {
        self.config = config;
    }

    pub fn config(&self) -> &AppConfig {
        &self.config
    }

    pub fn set_monitors(&mut self, monitors: Vec<SyncMonitor>) {
        self.monitors = monitors;
        if let Some(internal) = self.find_internal_monitor() {
            let b = internal.brightness;
            self.last_internal_brightness = b;
            if self.expected_internal_brightness >= 0 && b != self.expected_internal_brightness {
                self.expected_internal_brightness = -1;
                self.ignore_internal_until_ms = 0;
            }
        } else {
            self.last_internal_brightness = -1;
            self.expected_internal_brightness = -1;
            self.ignore_internal_until_ms = 0;
        }
    }

    pub fn monitors(&self) -> &[SyncMonitor] {
        &self.monitors
    }

    fn clamp_for_monitor(_m: &SyncMonitor, value: i32) -> i32 {
        clamp_brightness(value, 0, 100)
    }

    fn find_internal_monitor(&self) -> Option<&SyncMonitor> {
        self.monitors
            .iter()
            .find(|m| m.is_internal && m.supports_brightness)
    }

    fn is_locked(&self, monitor_id: &str) -> bool {
        self.config.is_monitor_locked(monitor_id)
    }

    fn compute_reference_brightness(&self) -> i32 {
        if let Some(internal) = self.find_internal_monitor()
            && !self.is_locked(&internal.id)
        {
            return internal.brightness;
        }
        let mut sum = 0i32;
        let mut count = 0i32;
        for m in &self.monitors {
            if m.supports_brightness && !self.is_locked(&m.id) {
                sum += m.brightness;
                count += 1;
            }
        }
        if count > 0 {
            return sum / count;
        }
        if let Some(internal) = self.find_internal_monitor() {
            return internal.brightness;
        }
        let mut all_sum = 0i32;
        let mut all_count = 0i32;
        for m in &self.monitors {
            if m.supports_brightness {
                all_sum += m.brightness;
                all_count += 1;
            }
        }
        if all_count > 0 {
            all_sum / all_count
        } else {
            50
        }
    }

    pub fn handle_hid_action_with_clock<C: Clock>(
        &mut self,
        action: HidAction,
        step_override: i32,
        clock: &C,
    ) -> SyncResult {
        self.handle_hid_action(action, step_override, clock.now_ms())
    }

    pub fn handle_hid_action(
        &mut self,
        action: HidAction,
        step_override: i32,
        now_ms: u64,
    ) -> SyncResult {
        let mut result = SyncResult::default();
        if action == HidAction::None {
            return result;
        }

        let base_step = if step_override > 0 {
            step_override
        } else {
            self.config.hid_step
        };
        let step = base_step.clamp(1, 50);
        let delta = if action == HidAction::BrightnessUp {
            step
        } else {
            -step
        };

        // Check if Windows ACPI/Power just stepped the internal display right before WM_INPUT
        let coincident_power = self.last_power_event_ms > 0
            && now_ms >= self.last_power_event_ms
            && (now_ms - self.last_power_event_ms) <= Self::COINCIDENT_POWER_WINDOW_MS
            && ((delta > 0 && self.last_power_delta > 0)
                || (delta < 0 && self.last_power_delta < 0));

        if coincident_power {
            self.last_power_event_ms = 0;
            // handle_internal_power_brightness already updated external monitors when the power event arrived;
            // do not step internal or external monitors a second time.
            if self.config.sync_mode == SyncMode::Absolute && self.last_internal_brightness >= 0 {
                let target = clamp_brightness(self.last_internal_brightness, 0, 100);
                let locked_ids = &self.config.locked_monitors;
                for m in &mut self.monitors {
                    if !m.supports_brightness || m.is_internal || locked_ids.contains(&m.id) {
                        continue;
                    }
                    let clamped = Self::clamp_for_monitor(m, target);
                    if m.brightness != clamped {
                        m.brightness = clamped;
                        result.writes.push(BrightnessWriteOp {
                            monitor_id: m.id.clone(),
                            target_brightness: clamped,
                            backend: m.backend,
                        });
                    }
                }
                result.osd_brightness = target;
                result.should_show_osd = self.config.show_osd;
                return result;
            } else {
                let locked_ids = &self.config.locked_monitors;
                let mut sum = 0i32;
                let mut count = 0i32;
                for m in &self.monitors {
                    if !m.supports_brightness || m.is_internal || locked_ids.contains(&m.id) {
                        continue;
                    }
                    sum += m.brightness;
                    count += 1;
                }
                result.osd_brightness = if self.last_internal_brightness >= 0 {
                    self.last_internal_brightness
                } else if count > 0 {
                    sum / count
                } else {
                    -1
                };
                result.should_show_osd = self.config.show_osd && result.osd_brightness >= 0;
                return result;
            }
        }

        if self.config.sync_mode == SyncMode::Absolute {
            let ref_val = self.compute_reference_brightness();
            let target = clamp_brightness(ref_val + delta, 0, 100);
            let locked_ids = &self.config.locked_monitors;
            let mut sum = 0i32;
            let mut count = 0i32;
            let mut has_internal = false;
            let mut internal_clamped = target;
            for m in &mut self.monitors {
                if !m.supports_brightness || locked_ids.contains(&m.id) {
                    continue;
                }
                let clamped = Self::clamp_for_monitor(m, target);
                m.brightness = clamped;
                result.writes.push(BrightnessWriteOp {
                    monitor_id: m.id.clone(),
                    target_brightness: clamped,
                    backend: m.backend,
                });
                if m.is_internal {
                    has_internal = true;
                    internal_clamped = clamped;
                    self.last_internal_brightness = clamped;
                    self.expected_internal_brightness = clamped;
                    self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
                }
                sum += clamped;
                count += 1;
            }
            if !result.writes.is_empty() {
                result.osd_brightness = if has_internal {
                    internal_clamped
                } else {
                    sum / count
                };
                result.should_show_osd = self.config.show_osd;
            }
        } else {
            let locked_ids = &self.config.locked_monitors;
            let mut sum = 0i32;
            let mut count = 0i32;
            let mut has_unlocked_internal = false;
            for m in &mut self.monitors {
                if !m.supports_brightness || locked_ids.contains(&m.id) {
                    continue;
                }
                let clamped = Self::clamp_for_monitor(m, m.brightness + delta);
                m.brightness = clamped;
                result.writes.push(BrightnessWriteOp {
                    monitor_id: m.id.clone(),
                    target_brightness: clamped,
                    backend: m.backend,
                });
                if m.is_internal {
                    has_unlocked_internal = true;
                    self.last_internal_brightness = clamped;
                    self.expected_internal_brightness = clamped;
                    self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
                }
                sum += clamped;
                count += 1;
            }
            if count > 0 {
                result.osd_brightness = if has_unlocked_internal {
                    self.last_internal_brightness
                } else {
                    sum / count
                };
                result.should_show_osd = self.config.show_osd;
            }
        }

        result
    }

    pub fn handle_hid_absolute(&mut self, value: i32, now_ms: u64) -> SyncResult {
        let mut res = self.set_all_brightness(value, now_ms);
        res.should_show_osd = self.config.show_osd && !res.writes.is_empty();
        res
    }

    pub fn adjust_brightness_by_delta(&mut self, delta: i32, now_ms: u64) -> SyncResult {
        let mut result = SyncResult::default();
        if delta == 0 {
            return result;
        }

        if self.config.sync_mode == SyncMode::Absolute {
            let ref_val = self.compute_reference_brightness();
            let target = clamp_brightness(ref_val + delta, 0, 100);
            let locked_ids = &self.config.locked_monitors;
            let mut sum = 0i32;
            let mut count = 0i32;
            let mut has_internal = false;
            let mut internal_clamped = target;
            for m in &mut self.monitors {
                if !m.supports_brightness || locked_ids.contains(&m.id) {
                    continue;
                }
                let clamped = Self::clamp_for_monitor(m, target);
                let changed = m.brightness != clamped;
                if changed {
                    m.brightness = clamped;
                    result.writes.push(BrightnessWriteOp {
                        monitor_id: m.id.clone(),
                        target_brightness: clamped,
                        backend: m.backend,
                    });
                }
                if m.is_internal {
                    has_internal = true;
                    internal_clamped = clamped;
                    self.last_internal_brightness = clamped;
                    if changed {
                        self.expected_internal_brightness = clamped;
                        self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
                    }
                }
                sum += clamped;
                count += 1;
            }
            if count > 0 {
                result.osd_brightness = if has_internal {
                    internal_clamped
                } else {
                    sum / count
                };
                result.should_show_osd = self.config.show_osd;
            }
        } else {
            let locked_ids = &self.config.locked_monitors;
            let mut sum = 0i32;
            let mut count = 0i32;
            let mut has_internal = false;
            let mut internal_clamped = 0i32;
            for m in &mut self.monitors {
                if !m.supports_brightness || locked_ids.contains(&m.id) {
                    continue;
                }
                let clamped = Self::clamp_for_monitor(m, m.brightness + delta);
                let changed = m.brightness != clamped;
                if changed {
                    m.brightness = clamped;
                    result.writes.push(BrightnessWriteOp {
                        monitor_id: m.id.clone(),
                        target_brightness: clamped,
                        backend: m.backend,
                    });
                }
                if m.is_internal {
                    has_internal = true;
                    internal_clamped = clamped;
                    self.last_internal_brightness = clamped;
                    if changed {
                        self.expected_internal_brightness = clamped;
                        self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
                    }
                }
                sum += clamped;
                count += 1;
            }
            if count > 0 {
                result.osd_brightness = if has_internal {
                    internal_clamped
                } else {
                    sum / count
                };
                result.should_show_osd = self.config.show_osd;
            }
        }

        result
    }

    pub fn handle_internal_power_brightness_with_clock<C: Clock>(
        &mut self,
        new_internal_brightness: i32,
        clock: &C,
    ) -> SyncResult {
        self.handle_internal_power_brightness(new_internal_brightness, clock.now_ms())
    }

    pub fn handle_internal_power_brightness(
        &mut self,
        new_internal_brightness: i32,
        now_ms: u64,
    ) -> SyncResult {
        let mut result = SyncResult::default();
        if self.find_internal_monitor().is_none() {
            return result;
        }

        let new_pct = clamp_brightness(new_internal_brightness, 0, 100);

        if now_ms < self.ignore_internal_until_ms
            && (self.expected_internal_brightness < 0
                || (new_pct - self.expected_internal_brightness).abs() <= 2)
        {
            return result;
        }

        let delta = if self.last_internal_brightness >= 0 {
            new_pct - self.last_internal_brightness
        } else {
            0
        };
        self.last_internal_brightness = new_pct;
        self.last_power_event_ms = now_ms;
        self.last_power_delta = delta;

        let locked_ids = &self.config.locked_monitors;
        for m in &mut self.monitors {
            if !m.supports_brightness {
                continue;
            }
            if m.is_internal {
                m.brightness = new_pct;
                continue;
            }
            if locked_ids.contains(&m.id) {
                continue;
            }

            if self.config.sync_mode != SyncMode::Absolute && delta == 0 {
                continue;
            }
            let target = if self.config.sync_mode == SyncMode::Absolute {
                Self::clamp_for_monitor(m, new_pct)
            } else {
                Self::clamp_for_monitor(m, m.brightness + delta)
            };

            if target != m.brightness {
                m.brightness = target;
                result.writes.push(BrightnessWriteOp {
                    monitor_id: m.id.clone(),
                    target_brightness: target,
                    backend: m.backend,
                });
            }
        }

        result
    }

    pub fn set_monitor_brightness(
        &mut self,
        monitor_id: &str,
        brightness: i32,
        now_ms: u64,
    ) -> SyncResult {
        let mut result = SyncResult::default();
        if self.is_locked(monitor_id) {
            return result;
        }
        for m in &mut self.monitors {
            if !m.supports_brightness || m.id != monitor_id {
                continue;
            }
            let clamped = Self::clamp_for_monitor(m, brightness);
            m.brightness = clamped;
            result.writes.push(BrightnessWriteOp {
                monitor_id: m.id.clone(),
                target_brightness: clamped,
                backend: m.backend,
            });
            if m.is_internal {
                self.last_internal_brightness = clamped;
                self.expected_internal_brightness = clamped;
                self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
            }
            result.osd_brightness = clamped;
            break;
        }
        result
    }

    pub fn set_all_brightness(&mut self, brightness: i32, now_ms: u64) -> SyncResult {
        let mut result = SyncResult::default();
        let target = clamp_brightness(brightness, 0, 100);
        let locked_ids = &self.config.locked_monitors;
        for m in &mut self.monitors {
            if !m.supports_brightness || locked_ids.contains(&m.id) {
                continue;
            }
            let clamped = Self::clamp_for_monitor(m, target);
            m.brightness = clamped;
            result.writes.push(BrightnessWriteOp {
                monitor_id: m.id.clone(),
                target_brightness: clamped,
                backend: m.backend,
            });
            if m.is_internal {
                self.last_internal_brightness = clamped;
                self.expected_internal_brightness = clamped;
                self.ignore_internal_until_ms = now_ms + Self::ANTI_LOOP_WINDOW_MS;
            }
        }
        if !result.writes.is_empty() {
            result.osd_brightness = target;
        }
        result
    }

    pub fn sync_externals_to_internal(&mut self, _now_ms: u64) -> SyncResult {
        let mut result = SyncResult::default();
        let Some(target) = self.find_internal_monitor().map(|m| m.brightness) else {
            return result;
        };
        let locked_ids = &self.config.locked_monitors;
        for m in &mut self.monitors {
            if !m.supports_brightness || m.is_internal || locked_ids.contains(&m.id) {
                continue;
            }
            let clamped = Self::clamp_for_monitor(m, target);
            m.brightness = clamped;
            result.writes.push(BrightnessWriteOp {
                monitor_id: m.id.clone(),
                target_brightness: clamped,
                backend: m.backend,
            });
        }
        if !result.writes.is_empty() {
            result.osd_brightness = target;
        }
        result
    }

    pub fn is_ignoring_internal_with_clock<C: Clock>(&self, clock: &C) -> bool {
        self.is_ignoring_internal(clock.now_ms())
    }

    pub fn is_ignoring_internal(&self, now_ms: u64) -> bool {
        now_ms < self.ignore_internal_until_ms
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::config;

    struct FakeClock(AtomicU64);

    impl FakeClock {
        fn new(start_ms: u64) -> Self {
            Self(AtomicU64::new(start_ms))
        }

        fn advance(&self, delta_ms: u64) {
            self.0.fetch_add(delta_ms, Ordering::Relaxed);
        }
    }

    impl Clock for FakeClock {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::Relaxed)
        }
    }

    fn make_test_monitors(internal_pct: i32, ddc_pct: i32, hdr_pct: i32) -> Vec<SyncMonitor> {
        vec![
            SyncMonitor {
                id: "INTERNAL".into(),
                is_internal: true,
                backend: BackendType::Wmi,
                brightness: internal_pct,
                supports_brightness: true,
            },
            SyncMonitor {
                id: "EXT_DDC".into(),
                is_internal: false,
                backend: BackendType::DdcCi,
                brightness: ddc_pct,
                supports_brightness: true,
            },
            SyncMonitor {
                id: "EXT_HDR".into(),
                is_internal: false,
                backend: BackendType::SdrWhiteLevel,
                brightness: hdr_pct,
                supports_brightness: true,
            },
        ]
    }

    #[test]
    fn test_sync_engine_absolute_and_anti_loop() {
        let cfg = config::create_default();
        let mut engine = SyncEngine::new(cfg);
        engine.set_monitors(make_test_monitors(50, 30, 80));

        // 1. Windows Quick Settings changes internal to 75 -> externals sync to 75
        let res1 = engine.handle_internal_power_brightness(75, 1000);
        assert_eq!(res1.writes.len(), 2);
        assert_eq!(res1.writes[0].monitor_id, "EXT_DDC");
        assert_eq!(res1.writes[0].target_brightness, 75);
        assert_eq!(res1.writes[1].monitor_id, "EXT_HDR");
        assert_eq!(res1.writes[1].target_brightness, 75);
        assert!(!res1.should_show_osd);

        // 2. Full 0..100 range without any gamma floor clamping
        let res_low = engine.handle_internal_power_brightness(5, 2000);
        assert_eq!(res_low.writes.len(), 2);
        assert_eq!(res_low.writes[0].target_brightness, 5);
        assert_eq!(res_low.writes[1].target_brightness, 5);

        // 3. HID Brightness Up (+10 from 5 -> 15) writes to ALL monitors and activates anti-loop
        let res_hid = engine.handle_hid_action(HidAction::BrightnessUp, 0, 3000);
        assert_eq!(res_hid.writes.len(), 3);
        assert_eq!(res_hid.writes[0].monitor_id, "INTERNAL");
        assert_eq!(res_hid.writes[0].target_brightness, 15);
        assert_eq!(res_hid.writes[1].monitor_id, "EXT_DDC");
        assert_eq!(res_hid.writes[1].target_brightness, 15);
        assert_eq!(res_hid.writes[2].monitor_id, "EXT_HDR");
        assert_eq!(res_hid.writes[2].target_brightness, 15);
        assert!(res_hid.should_show_osd);
        assert_eq!(res_hid.osd_brightness, 15);
        assert!(engine.is_ignoring_internal(3100));

        // 4. Anti-feedback loop suppresses matching WMI echo within 600ms
        let echo_res = engine.handle_internal_power_brightness(15, 3200);
        assert!(echo_res.writes.is_empty());

        // 5. Genuine user Quick Settings jump inside window (e.g. 15 -> 90) is NOT dropped
        let jump_res = engine.handle_internal_power_brightness(90, 3300);
        assert_eq!(jump_res.writes.len(), 2);
        assert_eq!(jump_res.writes[0].target_brightness, 90);
        assert_eq!(jump_res.writes[1].target_brightness, 90);

        // 6. Coincident Windows power event right before HID (no double-step!)
        let pwr_first = engine.handle_internal_power_brightness(80, 5000);
        assert_eq!(pwr_first.writes.len(), 2);
        let hid_second = engine.handle_hid_action(HidAction::BrightnessDown, 0, 5030);
        for w in &hid_second.writes {
            assert_ne!(w.monitor_id, "INTERNAL");
            assert_eq!(w.target_brightness, 80);
        }
    }

    #[test]
    fn test_sync_engine_clock_windows() {
        let cfg = config::create_default();
        let mut engine = SyncEngine::new(cfg);
        engine.set_monitors(make_test_monitors(50, 50, 50));

        let clock = FakeClock::new(10_000);
        let res = engine.handle_hid_action_with_clock(HidAction::BrightnessUp, 0, &clock);
        assert_eq!(res.writes.len(), 3);
        assert_eq!(res.osd_brightness, 60);

        // Inside 600ms anti-loop window (599ms elapsed): matching echo is suppressed
        clock.advance(SyncEngine::ANTI_LOOP_WINDOW_MS - 1);
        assert!(engine.is_ignoring_internal_with_clock(&clock));
        assert!(
            engine
                .handle_internal_power_brightness_with_clock(60, &clock)
                .writes
                .is_empty()
        );

        // At exact 600ms boundary: anti-loop window expires
        clock.advance(1);
        assert!(!engine.is_ignoring_internal_with_clock(&clock));

        // Coincident power event followed by HID within 100ms does not double-step
        let pwr = engine.handle_internal_power_brightness_with_clock(70, &clock);
        assert_eq!(pwr.writes.len(), 2);
        clock.advance(SyncEngine::COINCIDENT_POWER_WINDOW_MS);
        let hid_coincident =
            engine.handle_hid_action_with_clock(HidAction::BrightnessUp, 0, &clock);
        assert!(hid_coincident.writes.is_empty());
        assert!(hid_coincident.should_show_osd);
        assert_eq!(hid_coincident.osd_brightness, 70);

        // Beyond 100ms window: HID steps normally
        let pwr2 = engine.handle_internal_power_brightness_with_clock(80, &clock);
        assert_eq!(pwr2.writes.len(), 2);
        clock.advance(SyncEngine::COINCIDENT_POWER_WINDOW_MS + 1);
        let hid_normal = engine.handle_hid_action_with_clock(HidAction::BrightnessUp, 0, &clock);
        assert_eq!(hid_normal.writes.len(), 3);
        assert_eq!(hid_normal.osd_brightness, 90);
    }

    #[test]
    fn test_sync_engine_relative_and_per_monitor() {
        let mut cfg = config::create_default();
        cfg.sync_mode = SyncMode::Relative;
        cfg.hid_step = 10;

        let mut engine = SyncEngine::new(cfg.clone());
        engine.set_monitors(make_test_monitors(80, 40, 60));

        // HID Down (-10) preserves per-monitor offsets: 70, 30, 50
        let res = engine.handle_hid_action(HidAction::BrightnessDown, 0, 1000);
        assert_eq!(res.writes.len(), 3);
        assert_eq!(res.writes[0].target_brightness, 70);
        assert_eq!(res.writes[1].target_brightness, 30);
        assert_eq!(res.writes[2].target_brightness, 50);

        // After anti-loop expires (t=2000), internal power change 70 -> 85 (+15) adds +15 to externals (45, 65)
        let pwr = engine.handle_internal_power_brightness(85, 2000);
        assert_eq!(pwr.writes.len(), 2);
        assert_eq!(pwr.writes[0].target_brightness, 45);
        assert_eq!(pwr.writes[1].target_brightness, 65);

        // Single monitor slider
        let single = engine.set_monitor_brightness("EXT_DDC", 25, 3000);
        assert_eq!(single.writes.len(), 1);
        assert_eq!(single.writes[0].monitor_id, "EXT_DDC");
        assert_eq!(single.writes[0].target_brightness, 25);

        // set_all_brightness
        let all = engine.set_all_brightness(10, 4000);
        assert_eq!(all.writes.len(), 3);
        assert_eq!(all.writes[0].target_brightness, 10);
        assert_eq!(all.writes[1].target_brightness, 10);
        assert_eq!(all.writes[2].target_brightness, 10);

        // Relative mode + coincident power + HID must NOT double-step externals!
        let mut rel_engine = SyncEngine::new(cfg);
        rel_engine.set_monitors(make_test_monitors(90, 50, 70));
        let rel_pwr = rel_engine.handle_internal_power_brightness(80, 5000);
        assert_eq!(rel_pwr.writes.len(), 2);
        assert_eq!(rel_pwr.writes[0].target_brightness, 40);
        assert_eq!(rel_pwr.writes[1].target_brightness, 60);
        let rel_hid = rel_engine.handle_hid_action(HidAction::BrightnessDown, 0, 5030);
        assert!(rel_hid.writes.is_empty());
        assert!(rel_hid.should_show_osd);
        assert_eq!(rel_hid.osd_brightness, 80);
    }

    #[test]
    fn test_edge_cases_core() {
        let cfg = config::create_default();
        let mut empty_engine = SyncEngine::new(cfg.clone());
        assert!(
            empty_engine
                .handle_hid_action(HidAction::BrightnessUp, 0, 1000)
                .writes
                .is_empty()
        );
        assert!(
            empty_engine
                .handle_internal_power_brightness(50, 1000)
                .writes
                .is_empty()
        );
        assert!(empty_engine.set_all_brightness(50, 1000).writes.is_empty());
        assert!(
            empty_engine
                .set_monitor_brightness("NONEXISTENT", 50, 1000)
                .writes
                .is_empty()
        );

        // Boundary clamping 0% and 100%
        empty_engine.set_monitors(make_test_monitors(0, 0, 0));
        let down_at_zero = empty_engine.handle_hid_action(HidAction::BrightnessDown, 0, 2000);
        assert_eq!(down_at_zero.writes.len(), 3);
        assert_eq!(down_at_zero.writes[0].target_brightness, 0);
        assert_eq!(down_at_zero.writes[1].target_brightness, 0);
        assert_eq!(down_at_zero.writes[2].target_brightness, 0);

        empty_engine.set_monitors(make_test_monitors(100, 100, 100));
        let up_at_hundred = empty_engine.handle_hid_action(HidAction::BrightnessUp, 0, 3000);
        assert_eq!(up_at_hundred.writes.len(), 3);
        assert_eq!(up_at_hundred.writes[0].target_brightness, 100);
        assert_eq!(up_at_hundred.writes[1].target_brightness, 100);
        assert_eq!(up_at_hundred.writes[2].target_brightness, 100);

        // Desktop PC without internal monitor ignores handle_internal_power_brightness
        let ext_only = SyncMonitor {
            id: "EXT_ONLY".into(),
            is_internal: false,
            backend: BackendType::DdcCi,
            brightness: 65,
            supports_brightness: true,
        };
        let mut desktop_engine = SyncEngine::new(cfg);
        desktop_engine.set_monitors(vec![ext_only.clone()]);
        assert!(
            desktop_engine
                .handle_internal_power_brightness(25, 1000)
                .writes
                .is_empty()
        );
        assert_eq!(desktop_engine.monitors()[0].brightness, 65);

        // Unsupported external monitor (BackendType::None) is NEVER given writes
        let unsupported = SyncMonitor {
            id: "EXT_UNSUPPORTED".into(),
            is_internal: false,
            backend: BackendType::None,
            brightness: 50,
            supports_brightness: false,
        };
        desktop_engine.set_monitors(vec![ext_only, unsupported]);
        let hid_res = desktop_engine.handle_hid_action(HidAction::BrightnessDown, 10, 2000);
        assert_eq!(hid_res.writes.len(), 1);
        assert_eq!(hid_res.writes[0].monitor_id, "EXT_ONLY");
        assert_eq!(hid_res.writes[0].target_brightness, 55);
    }

    #[test]
    fn test_locked_monitor_is_skipped_in_all_operations() {
        let cfg = AppConfig {
            sync_mode: SyncMode::Relative,
            hid_step: 10,
            show_osd: true,
            locked_monitors: vec!["MON_LOCKED".into()],
            ..Default::default()
        };
        let mut engine = SyncEngine::new(cfg);
        engine.set_monitors(vec![
            SyncMonitor {
                id: "MON_LOCKED".into(),
                is_internal: false,
                backend: BackendType::DdcCi,
                brightness: 30,
                supports_brightness: true,
            },
            SyncMonitor {
                id: "MON_FREE".into(),
                is_internal: false,
                backend: BackendType::DdcCi,
                brightness: 50,
                supports_brightness: true,
            },
        ]);

        // adjust_brightness_by_delta skips locked monitor and reports unlocked OSD level
        let adj = engine.adjust_brightness_by_delta(10, 1000);
        assert_eq!(adj.writes.len(), 1);
        assert_eq!(adj.writes[0].monitor_id, "MON_FREE");
        assert_eq!(adj.writes[0].target_brightness, 60);
        assert_eq!(adj.osd_brightness, 60);
        assert!(adj.should_show_osd);
        assert_eq!(engine.monitors()[0].brightness, 30);

        // handle_hid_action skips locked monitor
        let hid = engine.handle_hid_action(HidAction::BrightnessDown, 0, 2000);
        assert_eq!(hid.writes.len(), 1);
        assert_eq!(hid.writes[0].monitor_id, "MON_FREE");
        assert_eq!(hid.writes[0].target_brightness, 50);
        assert_eq!(hid.osd_brightness, 50);
        assert_eq!(engine.monitors()[0].brightness, 30);

        // set_monitor_brightness rejects locked monitor directly
        let direct = engine.set_monitor_brightness("MON_LOCKED", 90, 3000);
        assert!(direct.writes.is_empty());
        assert_eq!(engine.monitors()[0].brightness, 30);

        // set_all_brightness skips locked monitor
        let all = engine.set_all_brightness(80, 4000);
        assert_eq!(all.writes.len(), 1);
        assert_eq!(all.writes[0].monitor_id, "MON_FREE");
        assert_eq!(all.writes[0].target_brightness, 80);
        assert_eq!(engine.monitors()[0].brightness, 30);

        // When ALL monitors are locked, no writes and no OSD
        let mut locked_all = engine.config().clone();
        locked_all.locked_monitors.push("MON_FREE".into());
        engine.update_config(locked_all);
        let none = engine.adjust_brightness_by_delta(10, 5000);
        assert!(none.writes.is_empty());
        assert!(!none.should_show_osd);
    }
}
