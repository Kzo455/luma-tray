//! Pure INI configuration parsing, serialization, and validation.

mod parse;
mod serialize;

use std::fs;
use std::path::Path;
use std::str::FromStr;

use crate::config::parse::{
    parse_binding, parse_bool, parse_decimal_int, parse_excluded_processes, parse_mouse_binding,
    trim,
};
pub use crate::config::serialize::serialize_ini;
use crate::types::{
    AppConfig, HidAction, HidBinding, HidValueMode, MOUSE_MOD_NONE, MouseButtonMode,
    MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding, SyncMode,
};

/// Default HID brightness bindings (`Consumer 0x6F` up, `0x70` down).
pub fn default_hid_bindings() -> Vec<HidBinding> {
    vec![
        HidBinding {
            usage_page: 0x0C,
            usage: 0x6F,
            action: HidAction::BrightnessUp,
            mode: HidValueMode::Button,
            step_override: 0,
            vendor_id: 0,
            product_id: 0,
        },
        HidBinding {
            usage_page: 0x0C,
            usage: 0x70,
            action: HidAction::BrightnessDown,
            mode: HidValueMode::Button,
            step_override: 0,
            vendor_id: 0,
            product_id: 0,
        },
    ]
}

/// Default mouse chord shortcuts (`XButton1` brightness, `XButton2` volume).
pub fn default_mouse_shortcuts() -> Vec<MouseShortcutBinding> {
    vec![
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton1,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 0,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton2,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Volume,
            step_override: 0,
            invert: false,
        },
    ]
}

/// Create the default [`AppConfig`] matching C++ `ConfigManager::CreateDefault()`.
pub fn create_default() -> AppConfig {
    AppConfig {
        sync_mode: SyncMode::Absolute,
        hid_step: 10,
        show_osd: true,
        hid_inspector: false,
        locked_monitors: Vec::new(),
        mouse_brightness_step: 5,
        mouse_volume_step: 2,
        mouse_shortcuts: default_mouse_shortcuts(),
        mouse_button_mode: MouseButtonMode::Auto,
        mouse_latency_log: true,
        mouse_excluded_processes: Vec::new(),
        mouse_passthrough_processes: Vec::new(),
        hid_bindings: default_hid_bindings(),
    }
}

/// Parse INI configuration text into an [`AppConfig`].
///
/// Strips a leading UTF-8 BOM, ignores legacy `gamma_*` keys, clamps numeric
/// steps, supports backward-compatible `xbutton1_brightness` / `xbutton2_volume`,
/// and accepts all `button_mode` aliases.
pub fn parse_ini(content: &str) -> AppConfig {
    let mut cfg = create_default();
    let mut saw_hid_bindings_section = false;
    let mut parsed_bindings = Vec::new();

    let mut saw_mouse_binding_key = false;
    let mut parsed_mouse_bindings = Vec::new();
    let mut has_legacy_x1 = false;
    let mut legacy_x1_val = true;
    let mut has_legacy_x2 = false;
    let mut legacy_x2_val = true;

    let clean = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut current_section = String::new();

    for raw_line in clean.lines() {
        let line = trim(raw_line);
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = trim(&line[1..line.len() - 1]).to_ascii_lowercase();
            if current_section == "hidbindings" {
                saw_hid_bindings_section = true;
            }
            continue;
        }

        let Some(eq_pos) = line.find('=') else {
            continue;
        };
        let key = trim(&line[..eq_pos]).to_ascii_lowercase();
        let val = trim(&line[eq_pos + 1..]);

        if current_section == "general" || current_section.is_empty() {
            match key.as_str() {
                "sync_mode" => {
                    if let Ok(mode) = SyncMode::from_str(val) {
                        cfg.sync_mode = mode;
                    }
                }
                "hid_step" => {
                    if let Some(step) = parse_decimal_int(val) {
                        cfg.hid_step = step.clamp(1, 50);
                    }
                }
                "show_osd" => cfg.show_osd = parse_bool(val, cfg.show_osd),
                "hid_inspector" => cfg.hid_inspector = parse_bool(val, cfg.hid_inspector),
                "locked_monitors" => {
                    cfg.locked_monitors = val
                        .split(',')
                        .map(trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                _ => {} // legacy gamma_* keys are safely ignored
            }
        } else if current_section == "mouseshortcuts" {
            if key.starts_with("binding") {
                if let Some((b, explicit_none)) = parse_mouse_binding(val) {
                    saw_mouse_binding_key = true;
                    if !explicit_none {
                        parsed_mouse_bindings.push(b);
                    }
                }
            } else {
                match key.as_str() {
                    "xbutton1_brightness" => {
                        has_legacy_x1 = true;
                        legacy_x1_val = parse_bool(val, true);
                    }
                    "xbutton2_volume" => {
                        has_legacy_x2 = true;
                        legacy_x2_val = parse_bool(val, true);
                    }
                    "brightness_step" => {
                        if let Some(step) = parse_decimal_int(val) {
                            cfg.mouse_brightness_step = step.clamp(1, 50);
                        }
                    }
                    "volume_step" => {
                        if let Some(step) = parse_decimal_int(val) {
                            cfg.mouse_volume_step = step.clamp(1, 50);
                        }
                    }
                    "excluded_processes" => {
                        cfg.mouse_excluded_processes = parse_excluded_processes(val);
                    }
                    "passthrough_processes" => {
                        cfg.mouse_passthrough_processes = parse_excluded_processes(val);
                    }
                    "button_mode" => {
                        if let Ok(mode) = MouseButtonMode::from_str(val) {
                            cfg.mouse_button_mode = mode;
                        }
                    }
                    "latency_log" => {
                        cfg.mouse_latency_log = parse_bool(val, cfg.mouse_latency_log);
                    }
                    _ => {}
                }
            }
        } else if current_section == "hidbindings"
            && let Some(b) = parse_binding(val)
        {
            parsed_bindings.push(b);
        }
    }

    if saw_hid_bindings_section {
        cfg.hid_bindings = parsed_bindings;
    }

    if saw_mouse_binding_key {
        cfg.mouse_shortcuts = parsed_mouse_bindings;
    } else if has_legacy_x1 || has_legacy_x2 {
        cfg.mouse_shortcuts.clear();
        if !has_legacy_x1 || legacy_x1_val {
            cfg.mouse_shortcuts.push(MouseShortcutBinding {
                button: MouseButtonTrigger::XButton1,
                modifiers: MOUSE_MOD_NONE,
                target: MouseChordTarget::Brightness,
                step_override: 0,
                invert: false,
            });
        }
        if !has_legacy_x2 || legacy_x2_val {
            cfg.mouse_shortcuts.push(MouseShortcutBinding {
                button: MouseButtonTrigger::XButton2,
                modifiers: MOUSE_MOD_NONE,
                target: MouseChordTarget::Volume,
                step_override: 0,
                invert: false,
            });
        }
    }

    cfg
}

/// Load and parse an [`AppConfig`] from a file path.
pub fn load_from_file(path: &Path) -> Option<AppConfig> {
    let bytes = fs::read(path).ok()?;
    let content = String::from_utf8_lossy(&bytes);
    Some(parse_ini(&content))
}

/// Serialize and write an [`AppConfig`] to a file path, creating parent directories if needed.
pub fn save_to_file(path: &Path, config: &AppConfig) -> bool {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return false;
    }
    let data = serialize_ini(config);
    fs::write(path, data.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MouseModifiers};

    #[test]
    fn test_config() {
        let def = create_default();
        assert_eq!(def.sync_mode, SyncMode::Absolute);
        assert_eq!(def.hid_step, 10);
        assert!(def.show_osd);
        assert!(!def.hid_inspector);
        assert_eq!(def.mouse_brightness_step, 5);
        assert_eq!(def.mouse_volume_step, 2);
        assert_eq!(def.mouse_shortcuts.len(), 2);
        assert_eq!(def.mouse_shortcuts[0].button, MouseButtonTrigger::XButton1);
        assert_eq!(def.mouse_shortcuts[0].modifiers, MOUSE_MOD_NONE);
        assert_eq!(def.mouse_shortcuts[0].target, MouseChordTarget::Brightness);
        assert_eq!(def.mouse_shortcuts[0].step_override, 0);
        assert!(!def.mouse_shortcuts[0].invert);
        assert_eq!(def.mouse_shortcuts[1].button, MouseButtonTrigger::XButton2);
        assert_eq!(def.mouse_shortcuts[1].modifiers, MOUSE_MOD_NONE);
        assert_eq!(def.mouse_shortcuts[1].target, MouseChordTarget::Volume);
        assert_eq!(def.mouse_shortcuts[1].step_override, 0);
        assert!(!def.mouse_shortcuts[1].invert);
        assert_eq!(def.mouse_button_mode, MouseButtonMode::Auto);
        assert!(def.mouse_latency_log);
        assert!(def.mouse_excluded_processes.is_empty());
        assert!(def.mouse_passthrough_processes.is_empty());
        assert_eq!(def.hid_bindings.len(), 2);
        assert_eq!(def.hid_bindings[0].usage_page, 0x0C);
        assert_eq!(def.hid_bindings[0].usage, 0x6F);
        assert_eq!(def.hid_bindings[0].action, HidAction::BrightnessUp);
        assert_eq!(def.hid_bindings[1].usage_page, 0x0C);
        assert_eq!(def.hid_bindings[1].usage, 0x70);
        assert_eq!(def.hid_bindings[1].action, HidAction::BrightnessDown);

        // Custom INI parsing + clamping (legacy gamma_* keys are safely ignored)
        let ini = "# comment\n\
            [General]\n\
            sync_mode = relative\n\
            hid_step = 999\n\
            show_osd = false\n\
            gamma_fallback = 1\n\
            gamma_min_brightness = 5\n\
            hid_inspector = true\n\
            \n\
            [HidBindings]\n\
            binding0 = 0xFF00, 0x0001, up, delta, 5, 0x1234, 0xABCD\n\
            binding1 = 0x0C, 0x6F, up, button, 0, 0, 0\n";

        let parsed = parse_ini(ini);
        assert_eq!(parsed.sync_mode, SyncMode::Relative);
        assert_eq!(parsed.hid_step, 50);
        assert!(!parsed.show_osd);
        assert!(parsed.hid_inspector);
        assert_eq!(parsed.hid_bindings.len(), 2);
        assert_eq!(parsed.hid_bindings[0].usage_page, 0xFF00);
        assert_eq!(parsed.hid_bindings[0].usage, 0x0001);
        assert_eq!(parsed.hid_bindings[0].mode, HidValueMode::RelativeDelta);
        assert_eq!(parsed.hid_bindings[0].step_override, 5);
        assert_eq!(parsed.hid_bindings[0].vendor_id, 0x1234);
        assert_eq!(parsed.hid_bindings[0].product_id, 0xABCD);

        // Roundtrip via serialize_ini (ensure gamma_* is never emitted)
        let serialized = serialize_ini(&parsed);
        assert!(!serialized.contains("gamma_fallback"));
        assert!(!serialized.contains("gamma_min_brightness"));
        let reparsed = parse_ini(&serialized);
        assert_eq!(reparsed.sync_mode, parsed.sync_mode);
        assert_eq!(reparsed.hid_step, parsed.hid_step);
        assert_eq!(reparsed.show_osd, parsed.show_osd);
        assert_eq!(reparsed.hid_inspector, parsed.hid_inspector);
        assert_eq!(reparsed.hid_bindings.len(), parsed.hid_bindings.len());

        // File I/O roundtrip in temp folder
        let temp_path = std::env::temp_dir().join("luma_tray_rs_test_config.ini");
        let _ = fs::remove_file(&temp_path);
        assert!(save_to_file(&temp_path, &reparsed));
        let loaded = load_from_file(&temp_path).expect("load saved config");
        assert_eq!(loaded.sync_mode, SyncMode::Relative);
        assert_eq!(loaded.hid_bindings.len(), 2);
        let _ = fs::remove_file(&temp_path);

        // Explicit empty [HidBindings] clears bindings; missing section keeps defaults
        let empty_bind_cfg = parse_ini("[General]\nhid_step=7\n[HidBindings]\n");
        assert_eq!(empty_bind_cfg.hid_step, 7);
        assert!(empty_bind_cfg.hid_bindings.is_empty());

        let missing_bind_cfg = parse_ini("[General]\nhid_step=7\n");
        assert_eq!(missing_bind_cfg.hid_step, 7);
        assert_eq!(missing_bind_cfg.hid_bindings.len(), 2);

        // UTF-8 BOM stripped cleanly
        let bom_cfg = parse_ini("\u{FEFF}[General]\nsync_mode=relative\nhid_step=15\n");
        assert_eq!(bom_cfg.sync_mode, SyncMode::Relative);
        assert_eq!(bom_cfg.hid_step, 15);

        // [MouseShortcuts] arbitrary mappings, clamping, short syntax & roundtrip
        let mouse_ini = "[MouseShortcuts]\n\
            binding0 = mouse4, volume\n\
            binding1 = xbutton2, brightness, 12, invert\n\
            binding2 = middle, volume, 99, 1\n\
            binding3 = ctrl+alt+wheel, brightness, 3, 0\n\
            binding4 = right+wheel, volume, -5, false\n\
            binding5 = invalid_btn, brightness\n\
            binding6 = mouse4+mouse5, volume\n\
            binding7 = wheel, brightness\n\
            brightness_step = 0\n\
            volume_step = 99\n\
            button_mode = defer\n\
            latency_log = false\n\
            excluded_processes = Discord.exe, \"C:\\Program Files\\Game\\cs2.exe\" , , game.exe\n\
            passthrough_processes = valorant.exe, \"C:\\Games\\Overwatch\\Overwatch.exe\" , \n";
        let mouse_parsed = parse_ini(mouse_ini);
        assert_eq!(mouse_parsed.mouse_shortcuts.len(), 5);
        assert_eq!(
            mouse_parsed.mouse_shortcuts[0].button,
            MouseButtonTrigger::XButton1
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[0].modifiers, MOUSE_MOD_NONE);
        assert_eq!(
            mouse_parsed.mouse_shortcuts[0].target,
            MouseChordTarget::Volume
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[0].step_override, 0);
        assert!(!mouse_parsed.mouse_shortcuts[0].invert);

        assert_eq!(
            mouse_parsed.mouse_shortcuts[1].button,
            MouseButtonTrigger::XButton2
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[1].target,
            MouseChordTarget::Brightness
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[1].step_override, 12);
        assert!(mouse_parsed.mouse_shortcuts[1].invert);

        assert_eq!(
            mouse_parsed.mouse_shortcuts[2].button,
            MouseButtonTrigger::Middle
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[2].target,
            MouseChordTarget::Volume
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[2].step_override, 50);
        assert!(mouse_parsed.mouse_shortcuts[2].invert);

        assert_eq!(
            mouse_parsed.mouse_shortcuts[3].button,
            MouseButtonTrigger::None
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[3].modifiers,
            MOUSE_MOD_CTRL | MOUSE_MOD_ALT
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[3].modifier_flags(),
            MouseModifiers::CTRL | MouseModifiers::ALT
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[3].target,
            MouseChordTarget::Brightness
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[3].step_override, 3);

        assert_eq!(
            mouse_parsed.mouse_shortcuts[4].button,
            MouseButtonTrigger::Right
        );
        assert_eq!(
            mouse_parsed.mouse_shortcuts[4].target,
            MouseChordTarget::Volume
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[4].step_override, 0);

        assert_eq!(mouse_parsed.mouse_brightness_step, 1);
        assert_eq!(mouse_parsed.mouse_volume_step, 50);
        assert_eq!(mouse_parsed.mouse_button_mode, MouseButtonMode::AlwaysDefer);
        assert!(!mouse_parsed.mouse_latency_log);
        assert_eq!(
            mouse_parsed.mouse_excluded_processes,
            vec!["Discord.exe", r"C:\Program Files\Game\cs2.exe", "game.exe"]
        );
        assert_eq!(
            mouse_parsed.mouse_passthrough_processes,
            vec!["valorant.exe", r"C:\Games\Overwatch\Overwatch.exe"]
        );

        let mouse_ser = serialize_ini(&mouse_parsed);
        let mouse_reparsed = parse_ini(&mouse_ser);
        assert_eq!(mouse_reparsed.mouse_shortcuts, mouse_parsed.mouse_shortcuts);
        assert_eq!(mouse_reparsed.mouse_brightness_step, 1);
        assert_eq!(mouse_reparsed.mouse_volume_step, 50);
        assert_eq!(
            mouse_reparsed.mouse_button_mode,
            MouseButtonMode::AlwaysDefer
        );
        assert!(!mouse_reparsed.mouse_latency_log);
        assert_eq!(
            mouse_reparsed.mouse_excluded_processes,
            mouse_parsed.mouse_excluded_processes
        );
        assert_eq!(
            mouse_reparsed.mouse_passthrough_processes,
            mouse_parsed.mouse_passthrough_processes
        );

        // button_mode roundtrip + aliases + invalid fallback
        let pt_mode = parse_ini("[MouseShortcuts]\nbutton_mode=passthrough\n");
        assert_eq!(
            pt_mode.mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );
        let pt_reparsed = parse_ini(&serialize_ini(&pt_mode));
        assert_eq!(
            pt_reparsed.mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );

        assert_eq!(
            parse_ini("[MouseShortcuts]\nbutton_mode=always-defer\n").mouse_button_mode,
            MouseButtonMode::AlwaysDefer
        );
        assert_eq!(
            parse_ini("[MouseShortcuts]\nbutton_mode=always_pass_through\n").mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );
        assert_eq!(
            parse_ini("[MouseShortcuts]\nbutton_mode=always-pass-through\n").mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );
        assert_eq!(
            parse_ini("[MouseShortcuts]\nbutton_mode=unknown_value\n").mouse_button_mode,
            MouseButtonMode::Auto
        );

        // Explicit disabled mouse binding roundtrips cleanly as empty
        let disabled = parse_ini("[MouseShortcuts]\nbinding0=none,none\n");
        assert!(disabled.mouse_shortcuts.is_empty());
        let disabled_rt = parse_ini(&serialize_ini(&disabled));
        assert!(disabled_rt.mouse_shortcuts.is_empty());

        // Step-only [MouseShortcuts] keeps default bindings; leading zeros parse as base-10
        let step_only = parse_ini("[MouseShortcuts]\nbrightness_step=08\nvolume_step=09\n");
        assert_eq!(step_only.mouse_brightness_step, 8);
        assert_eq!(step_only.mouse_volume_step, 9);
        assert_eq!(step_only.mouse_shortcuts.len(), 2);

        let leading_zero = parse_ini("[MouseShortcuts]\nbinding0=mouse4,volume,08,0\n");
        assert_eq!(leading_zero.mouse_shortcuts.len(), 1);
        assert_eq!(leading_zero.mouse_shortcuts[0].step_override, 8);

        // locked_monitors roundtrip & toggle helper
        let mut lock_cfg = parse_ini(
            "[General]\nlocked_monitors = \\\\?\\DISPLAY#AOC2403#1 , , \\\\?\\DISPLAY#RTK2555#2\n",
        );
        assert_eq!(
            lock_cfg.locked_monitors,
            vec![r"\\?\DISPLAY#AOC2403#1", r"\\?\DISPLAY#RTK2555#2"]
        );
        assert!(lock_cfg.is_monitor_locked(r"\\?\DISPLAY#AOC2403#1"));
        assert!(!lock_cfg.is_monitor_locked("OTHER"));
        assert!(!lock_cfg.toggle_monitor_lock(r"\\?\DISPLAY#AOC2403#1"));
        assert!(!lock_cfg.is_monitor_locked(r"\\?\DISPLAY#AOC2403#1"));
        assert!(lock_cfg.toggle_monitor_lock("EXT_3"));
        let lock_rt = parse_ini(&serialize_ini(&lock_cfg));
        assert_eq!(lock_rt.locked_monitors, lock_cfg.locked_monitors);

        // Legacy xbutton1_brightness / xbutton2_volume keys remain backward-compatible
        let legacy = parse_ini("[MouseShortcuts]\nxbutton1_brightness=false\nxbutton2_volume=1\n");
        assert_eq!(legacy.mouse_shortcuts.len(), 1);
        assert_eq!(
            legacy.mouse_shortcuts[0].button,
            MouseButtonTrigger::XButton2
        );
        assert_eq!(legacy.mouse_shortcuts[0].target, MouseChordTarget::Volume);
    }

    #[test]
    fn enum_display_and_from_str_roundtrip() {
        assert_eq!(
            SyncMode::from_str(&SyncMode::Absolute.to_string()).unwrap(),
            SyncMode::Absolute
        );
        assert_eq!(
            SyncMode::from_str(&SyncMode::Relative.to_string()).unwrap(),
            SyncMode::Relative
        );
        assert!(SyncMode::from_str("bogus").is_err());

        assert_eq!(
            HidAction::from_str(&HidAction::BrightnessUp.to_string()).unwrap(),
            HidAction::BrightnessUp
        );
        assert_eq!(
            HidAction::from_str(&HidAction::BrightnessDown.to_string()).unwrap(),
            HidAction::BrightnessDown
        );
        assert!(HidAction::from_str("bogus").is_err());

        assert_eq!(
            HidValueMode::from_str(&HidValueMode::Button.to_string()).unwrap(),
            HidValueMode::Button
        );
        assert_eq!(
            HidValueMode::from_str(&HidValueMode::RelativeDelta.to_string()).unwrap(),
            HidValueMode::RelativeDelta
        );
        assert_eq!(
            HidValueMode::from_str(&HidValueMode::AbsoluteValue.to_string()).unwrap(),
            HidValueMode::AbsoluteValue
        );
        assert!(HidValueMode::from_str("bogus").is_err());

        assert_eq!(
            MouseButtonMode::from_str(&MouseButtonMode::Auto.to_string()).unwrap(),
            MouseButtonMode::Auto
        );
        assert_eq!(
            MouseButtonMode::from_str(&MouseButtonMode::AlwaysDefer.to_string()).unwrap(),
            MouseButtonMode::AlwaysDefer
        );
        assert_eq!(
            MouseButtonMode::from_str(&MouseButtonMode::AlwaysPassThrough.to_string()).unwrap(),
            MouseButtonMode::AlwaysPassThrough
        );
        assert!(MouseButtonMode::from_str("bogus").is_err());
    }
}
