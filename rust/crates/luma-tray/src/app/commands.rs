#![allow(unsafe_code)]
//! Action and command handlers invoked by `AppController`.
//!
//! Covers brightness/volume adjustments, monitor refresh, config reload,
//! native Win32 tray menu dispatch, startup toggling, elevation, and Windows Settings URIs.

use std::fs;
use std::path::Path;

use luma_platform::config::ConfigManager;
use luma_platform::elevation::is_process_elevated;
use luma_platform::input::mouse_hook::{
    assign_target_button, get_effective_target_step, set_target_button_keep_modifiers,
    set_target_step, swap_target_bindings, toggle_target_invert, toggle_target_modifier,
};
use luma_platform::shell_osd::{
    NativeVolumeDirection, show_native_brightness_osd, show_native_volume_osd,
};
use luma_platform::startup::StartupManager;
use luma_platform::timer::set_timer;
use luma_platform::types::{HidAction, MouseChordTarget, SyncMode};
use luma_platform::wide::to_wide_null;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MB_YESNO, MessageBoxW, PostQuitMessage,
    SW_SHOWNORMAL,
};
use windows::core::PCWSTR;

use crate::ui::tray_icon::TrayMonitorSummary;

use super::controller::{AppController, REFRESH_DEBOUNCE_TIMER_ID};
use super::menu::{MenuAction, classify_menu_command};

/// Open a file, directory, or URI (such as `ms-settings:display`) with the Windows shell.
pub(crate) fn open_target_with_shell(target_str: &str) {
    let op = to_wide_null("open");
    let target = to_wide_null(target_str);
    // SAFETY: `op` and `target` are null-terminated UTF-16 buffers that remain
    // alive for the duration of `ShellExecuteW`.
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// Open a file or directory using the default Windows shell handler.
pub(crate) fn open_path_with_shell(path: &Path) {
    open_target_with_shell(&path.to_string_lossy());
}

impl AppController {
    pub(crate) fn toggle_flyout(&mut self) {
        if self.flyout.is_visible() {
            self.flyout.hide();
            return;
        }
        // SAFETY: `GetTickCount64` has no preconditions.
        let now = unsafe { GetTickCount64() };
        if self.flyout.was_recently_dismissed(now, 250) {
            return;
        }
        if let Some(engine) = self.sync_engine.as_ref() {
            self.flyout.update_data(engine.monitors(), &self.config);
        }
        let anchor = self.tray.get_icon_rect();
        self.flyout.show_near_anchor(anchor.as_ref());
    }

    pub(crate) fn sync_tray_monitors(&mut self) {
        let Some(engine) = self.sync_engine.as_ref() else {
            return;
        };
        let summaries: Vec<TrayMonitorSummary> = engine
            .monitors()
            .iter()
            .filter(|m| m.supports_brightness)
            .map(|m| TrayMonitorSummary {
                id: m.id.clone(),
                name: m.name.clone(),
                brightness: m.brightness,
                is_internal: m.is_internal,
                locked: self.config.is_monitor_locked(&m.id),
            })
            .collect();
        self.tray.set_monitors(summaries);
        self.flyout.update_data(engine.monitors(), &self.config);
    }

    pub(crate) fn set_sync_mode(&mut self, mode: SyncMode) {
        self.config.sync_mode = mode;
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.update_config(self.config.clone());
        }
        ConfigManager::save_to_file(&ConfigManager::get_default_config_path(), &self.config);
        if mode == SyncMode::Absolute
            && let Some(engine) = self.sync_engine.as_mut()
        {
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = engine.sync_externals_to_internal(now);
            self.monitor_manager.enqueue_writes(&res.writes);
        }
        self.sync_tray_monitors();
    }

    pub(crate) fn toggle_sync_mode(&mut self) {
        let next = if self.config.sync_mode == SyncMode::Absolute {
            SyncMode::Relative
        } else {
            SyncMode::Absolute
        };
        self.set_sync_mode(next);
    }

    pub(crate) fn set_monitor_brightness(&mut self, monitor_id: &str, value: i32) {
        if let Some(engine) = self.sync_engine.as_mut() {
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = engine.set_monitor_brightness(monitor_id, value, now);
            self.monitor_manager.enqueue_writes(&res.writes);
        }
        self.sync_tray_monitors();
    }

    pub(crate) fn toggle_monitor_lock(&mut self, monitor_id: &str) {
        self.config.toggle_monitor_lock(monitor_id);
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.update_config(self.config.clone());
        }
        ConfigManager::save_to_file(&ConfigManager::get_default_config_path(), &self.config);
        self.sync_tray_monitors();
    }

    pub(crate) fn sync_all_monitors(&mut self) {
        if let Some(engine) = self.sync_engine.as_mut() {
            let mut target = 50;
            let mut found_internal = false;
            let mut sum = 0;
            let mut cnt = 0;
            for m in engine.monitors() {
                if !m.supports_brightness {
                    continue;
                }
                if m.is_internal {
                    target = m.brightness;
                    found_internal = true;
                    break;
                }
                sum += m.brightness;
                cnt += 1;
            }
            if !found_internal && cnt > 0 {
                target = sum / cnt;
            }
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = engine.set_all_brightness(target, now);
            self.monitor_manager.enqueue_writes(&res.writes);
        }
        self.sync_tray_monitors();
    }

    pub(crate) fn adjust_brightness_by_delta(&mut self, brightness_delta: i32) {
        let mut changed = false;
        let mut show_osd = None;
        if let Some(engine) = self.sync_engine.as_mut() {
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = engine.adjust_brightness_by_delta(brightness_delta, now);
            if !res.writes.is_empty() {
                self.monitor_manager.enqueue_writes(&res.writes);
                changed = true;
            }
            if res.should_show_osd && !self.flyout.is_visible() && res.osd_brightness >= 0 {
                show_osd = Some(res.osd_brightness);
            }
        }
        if changed {
            self.sync_tray_monitors();
        }
        if let Some(pct) = show_osd {
            let has_internal = self
                .sync_engine
                .as_ref()
                .is_some_and(|e| e.monitors().iter().any(|m| m.is_internal));
            let sync_pct = (!has_internal).then_some(pct);
            let _ = show_native_brightness_osd(sync_pct);
        }
    }

    pub(crate) fn handle_mouse_chord_wheel(
        &mut self,
        target: MouseChordTarget,
        step_override: i32,
        raw_wheel_delta: i32,
        generation: u32,
    ) {
        match target {
            MouseChordTarget::Brightness => {
                if generation != self.last_brightness_chord_gen {
                    self.brightness_chord_accum.reset();
                    self.last_brightness_chord_gen = generation;
                }
                let step = if step_override > 0 {
                    step_override
                } else {
                    self.config.mouse_brightness_step
                }
                .clamp(1, 50);
                let delta = self
                    .brightness_chord_accum
                    .accumulate(raw_wheel_delta, step);
                if delta != 0 {
                    self.adjust_brightness_by_delta(delta);
                }
            }
            MouseChordTarget::Volume => {
                if generation != self.last_volume_chord_gen {
                    self.volume_chord_accum.reset();
                    self.last_volume_chord_gen = generation;
                }
                let step = if step_override > 0 {
                    step_override
                } else {
                    self.config.mouse_volume_step
                }
                .clamp(1, 50);
                let delta = self.volume_chord_accum.accumulate(raw_wheel_delta, step);
                if delta != 0 {
                    let vol_res = self.audio.adjust_volume_by_delta(delta, true);
                    if vol_res.ok && self.config.show_osd && !self.flyout.is_visible() {
                        let dir = if delta >= 0 {
                            NativeVolumeDirection::Up
                        } else {
                            NativeVolumeDirection::Down
                        };
                        let _ = show_native_volume_osd(dir);
                    }
                }
            }
            MouseChordTarget::None => {}
        }
    }

    pub(crate) fn handle_hid_action(
        &mut self,
        action: HidAction,
        step_override: i32,
        is_absolute: bool,
        value: i32,
    ) {
        let mut changed = false;
        let mut show_osd = None;
        if let Some(engine) = self.sync_engine.as_mut() {
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = if is_absolute {
                engine.handle_hid_absolute(value, now)
            } else {
                engine.handle_hid_action(action, step_override, now)
            };
            if !res.writes.is_empty() {
                self.monitor_manager.enqueue_writes(&res.writes);
                changed = true;
            }
            if res.should_show_osd && !self.flyout.is_visible() && res.osd_brightness >= 0 {
                show_osd = Some(res.osd_brightness);
            }
        }
        if changed {
            self.sync_tray_monitors();
        }
        if let Some(pct) = show_osd {
            let has_internal = self
                .sync_engine
                .as_ref()
                .is_some_and(|e| e.monitors().iter().any(|m| m.is_internal));
            let sync_pct = (!has_internal).then_some(pct);
            let _ = show_native_brightness_osd(sync_pct);
        }
    }

    pub(crate) fn handle_internal_power_brightness(&mut self, internal_pct: i32) {
        if let Some(engine) = self.sync_engine.as_mut() {
            // SAFETY: `GetTickCount64` has no preconditions.
            let now = unsafe { GetTickCount64() };
            let res = engine.handle_internal_power_brightness(internal_pct, now);
            if !res.writes.is_empty() {
                self.monitor_manager.enqueue_writes(&res.writes);
            }
        }
        self.sync_tray_monitors();
    }

    pub(crate) fn handle_monitors_updated(&mut self) {
        let mons = self.monitor_manager.get_monitors_snapshot();
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.set_monitors(mons);
        }
        self.sync_tray_monitors();
    }

    pub(crate) fn reload_config_and_refresh(&mut self) {
        if let Some(loaded) =
            ConfigManager::load_from_file(&ConfigManager::get_default_config_path())
        {
            self.config = loaded;
            if let Some(engine) = self.sync_engine.as_mut() {
                engine.update_config(self.config.clone());
            }
            self.hid.update_config(&self.config);
            self.mouse_hook.update_config(&self.config);
            self.tray.set_wheel_step(self.config.mouse_brightness_step);
            self.sync_tray_monitors();
        }
        self.monitor_manager.request_refresh();
    }

    pub(crate) fn apply_mouse_shortcut_change(&mut self) {
        if let Some(engine) = self.sync_engine.as_mut() {
            engine.update_config(self.config.clone());
        }
        self.mouse_hook.update_config(&self.config);
        self.tray.set_wheel_step(self.config.mouse_brightness_step);
        self.sync_tray_monitors();
        ConfigManager::save_to_file(&ConfigManager::get_default_config_path(), &self.config);
    }

    pub(crate) fn schedule_refresh_debounce(&self, delay_ms: u32) {
        set_timer(self.host_hwnd, REFRESH_DEBOUNCE_TIMER_ID, delay_ms);
    }

    pub(crate) fn handle_menu_command(&mut self, id: u32) {
        let Some(action) = classify_menu_command(id) else {
            return;
        };
        match action {
            MenuAction::SetSyncMode(mode) => self.set_sync_mode(mode),
            MenuAction::ClearTargetButton(target) => {
                assign_target_button(
                    &mut self.config.mouse_shortcuts,
                    target,
                    luma_platform::types::MouseButtonTrigger::None,
                );
                self.apply_mouse_shortcut_change();
            }
            MenuAction::SetTargetButton { target, button } => {
                set_target_button_keep_modifiers(&mut self.config.mouse_shortcuts, target, button);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::ToggleTargetModifier { target, modifier } => {
                toggle_target_modifier(&mut self.config.mouse_shortcuts, target, modifier);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::SetTargetStep { target, step } => {
                set_target_step(&mut self.config, target, step);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::AdjustTargetStep { target, delta } => {
                let s = get_effective_target_step(&self.config, target) + delta;
                set_target_step(&mut self.config, target, s);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::SwapTargets => {
                swap_target_bindings(&mut self.config.mouse_shortcuts);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::ToggleInvert(target) => {
                toggle_target_invert(&mut self.config.mouse_shortcuts, target);
                self.apply_mouse_shortcut_change();
            }
            MenuAction::SetButtonMode(mode) => {
                self.config.mouse_button_mode = mode;
                self.apply_mouse_shortcut_change();
            }
            MenuAction::ToggleLatencyLog => {
                self.config.mouse_latency_log = !self.config.mouse_latency_log;
                self.apply_mouse_shortcut_change();
            }
            MenuAction::OpenLatencyLog => {
                self.mouse_hook.flush_latency_logs();
                let log_path = ConfigManager::get_mouse_latency_log_path();
                if let Some(parent) = log_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !log_path.exists() {
                    let _ = fs::write(
                        &log_path,
                        "# LumaTray Mouse Chord QPC Latency Log (us = microseconds, ms = milliseconds)\n",
                    );
                }
                open_path_with_shell(&log_path);
            }
            MenuAction::ToggleOsd => {
                self.config.show_osd = !self.config.show_osd;
                if let Some(engine) = self.sync_engine.as_mut() {
                    engine.update_config(self.config.clone());
                }
                ConfigManager::save_to_file(
                    &ConfigManager::get_default_config_path(),
                    &self.config,
                );
            }
            MenuAction::ToggleInspector => {
                self.config.hid_inspector = !self.config.hid_inspector;
                if let Some(engine) = self.sync_engine.as_mut() {
                    engine.update_config(self.config.clone());
                }
                ConfigManager::save_to_file(
                    &ConfigManager::get_default_config_path(),
                    &self.config,
                );
                self.hid.update_config(&self.config);
            }
            MenuAction::OpenInspectorLog => {
                let log_path = ConfigManager::get_inspector_log_path();
                if let Some(parent) = log_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if !log_path.exists() {
                    let _ = fs::write(&log_path, "# LumaTray HID Inspector Log\n");
                }
                open_path_with_shell(&log_path);
            }
            MenuAction::OpenConfig => {
                let cfg_path = ConfigManager::get_default_config_path();
                if !cfg_path.exists() {
                    ConfigManager::save_to_file(&cfg_path, &self.config);
                }
                open_path_with_shell(&cfg_path);
            }
            MenuAction::ReloadAndRefresh => self.reload_config_and_refresh(),
            MenuAction::OpenDisplaySettings => open_target_with_shell("ms-settings:display"),
            MenuAction::OpenSoundSettings => open_target_with_shell("ms-settings:sound"),
            MenuAction::OpenVolumeMixer => open_target_with_shell("ms-settings:apps-volume"),
            MenuAction::SyncAllMonitors => self.sync_all_monitors(),
            MenuAction::AdjustMonitorBrightness { index, delta } => {
                let target = self.tray.monitor_id_at(index).map(|s| s.to_string());
                if let Some(id) = target {
                    let current = self
                        .sync_engine
                        .as_ref()
                        .and_then(|e| e.monitors().iter().find(|m| m.id == id))
                        .map(|m| m.brightness)
                        .unwrap_or(50);
                    self.set_monitor_brightness(&id, current + delta);
                }
            }
            MenuAction::SetMonitorBrightness { index, percent } => {
                let target = self.tray.monitor_id_at(index).map(|s| s.to_string());
                if let Some(id) = target {
                    self.set_monitor_brightness(&id, percent);
                }
            }
            MenuAction::ToggleMonitorLock { index } => {
                let target = self.tray.monitor_id_at(index).map(|s| s.to_string());
                if let Some(id) = target {
                    self.toggle_monitor_lock(&id);
                }
            }
            MenuAction::ToggleStartup => self.handle_toggle_startup(),
            MenuAction::RunAsAdmin => self.handle_request_elevate(),
            // SAFETY: Posting WM_QUIT on the UI thread cleanly terminates the message loop.
            MenuAction::Exit => unsafe { PostQuitMessage(0) },
        }
    }

    pub(crate) fn handle_toggle_startup(&mut self) {
        let want_enabled = !StartupManager::is_enabled();
        if !StartupManager::set_enabled(want_enabled) {
            if !want_enabled
                && !is_process_elevated()
                && StartupManager::is_scheduled_task_enabled("LumaTray")
            {
                if let Some(cb) = self.on_request_elevate.as_mut() {
                    let text = to_wide_null(
                        "An elevated startup task already exists and cannot be modified without Administrator privileges.\n\nRelaunch LumaTray as Administrator?",
                    );
                    let title = to_wide_null("LumaTray");
                    // SAFETY: `text` and `title` are null-terminated UTF-16 buffers
                    // valid for the duration of `MessageBoxW`.
                    let choice = unsafe {
                        MessageBoxW(
                            Some(self.host_hwnd),
                            PCWSTR(text.as_ptr()),
                            PCWSTR(title.as_ptr()),
                            MB_YESNO | MB_ICONINFORMATION,
                        )
                    };
                    if choice == IDYES && cb() {
                        // SAFETY: Terminates the current UI message loop after launching elevated instance.
                        unsafe { PostQuitMessage(0) };
                    }
                }
            } else {
                let text = to_wide_null("Failed to update Windows startup configuration.");
                let title = to_wide_null("LumaTray");
                // SAFETY: `text` and `title` are null-terminated UTF-16 buffers
                // valid for the duration of `MessageBoxW`.
                unsafe {
                    let _ = MessageBoxW(
                        Some(self.host_hwnd),
                        PCWSTR(text.as_ptr()),
                        PCWSTR(title.as_ptr()),
                        MB_OK | MB_ICONWARNING,
                    );
                }
            }
        }
    }

    pub(crate) fn handle_request_elevate(&mut self) {
        if !is_process_elevated()
            && let Some(cb) = self.on_request_elevate.as_mut()
            && cb()
        {
            // SAFETY: Terminates the current UI message loop after launching elevated instance.
            unsafe { PostQuitMessage(0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use luma_platform::sync_engine::SyncEngine;
    use luma_platform::types::{BackendType, MonitorInfo};

    #[test]
    fn hid_action_uses_configured_hid_step_not_hardcoded_one() {
        let mut app = AppController::new();
        app.config.hid_step = 10;
        let mut engine = SyncEngine::new(app.config.clone());
        engine.set_monitors(vec![MonitorInfo {
            id: "EXT_1".into(),
            name: "24B36XE".into(),
            backend: BackendType::DdcCi,
            brightness: 50,
            supports_brightness: true,
            ..Default::default()
        }]);
        app.sync_engine = Some(engine);

        // step_override = 0 must step by config.hid_step (10), not 1
        app.handle_hid_action(HidAction::BrightnessUp, 0, false, 0);
        let mon = &app.sync_engine.as_ref().unwrap().monitors()[0];
        assert_eq!(mon.brightness, 60);

        // Explicit step_override must take precedence
        app.handle_hid_action(HidAction::BrightnessDown, 25, false, 0);
        let mon = &app.sync_engine.as_ref().unwrap().monitors()[0];
        assert_eq!(mon.brightness, 35);
    }
}
