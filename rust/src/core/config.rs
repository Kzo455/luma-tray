//! Configuration persistence (INI format, parity with `src/core/config.h` / `config.cpp`).

use std::fs;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

use crate::core::types::{
    AppConfig, HidAction, HidBinding, HidValueMode, MouseButtonMode, MouseButtonTrigger,
    MouseChordTarget, MouseShortcutBinding, SyncMode, MOUSE_MOD_ALT, MOUSE_MOD_CTRL,
    MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
};

fn trim(s: &str) -> &str {
    s.trim()
}

fn parse_bool(val: &str, fallback: bool) -> bool {
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

fn parse_int(val: &str) -> Option<i32> {
    let t = val.trim();
    if t.is_empty() {
        return None;
    }

    let (neg, rest) = if let Some(r) = t.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = t.strip_prefix('+') {
        (false, r)
    } else {
        (false, t)
    };

    if rest.is_empty() {
        return None;
    }

    let parsed = if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        if hex.is_empty() {
            return None;
        }
        i64::from_str_radix(hex, 16).ok()?
    } else if rest.starts_with('0') && rest.len() > 1 {
        i64::from_str_radix(&rest[1..], 8).ok()?
    } else {
        rest.parse::<i64>().ok()?
    };

    let signed = if neg { -parsed } else { parsed };
    i32::try_from(signed).ok()
}

fn parse_decimal_int(val: &str) -> Option<i32> {
    let t = val.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<i32>().ok()
}

fn parse_u16(val: &str) -> Option<u16> {
    let v = parse_int(val)?;
    if (0..=0xFFFF).contains(&v) {
        Some(v as u16)
    } else {
        None
    }
}

fn split_comma(s: &str) -> Vec<&str> {
    s.split(',').map(trim).collect()
}

fn parse_excluded_processes(val: &str) -> Vec<String> {
    let mut out = Vec::new();
    for mut part in split_comma(val) {
        if part.len() >= 2 && part.starts_with('"') && part.ends_with('"') {
            part = trim(&part[1..part.len() - 1]);
        }
        if !part.is_empty() {
            out.push(part.to_string());
        }
    }
    out
}

fn parse_binding(val: &str) -> Option<HidBinding> {
    let parts = split_comma(val);
    if parts.len() < 3 {
        return None;
    }

    let mut b = HidBinding::default();
    b.usage_page = parse_u16(parts[0])?;
    b.usage = parse_u16(parts[1])?;

    b.action = match parts[2].to_ascii_lowercase().as_str() {
        "up" | "inc" | "increment" | "brightness_up" => HidAction::BrightnessUp,
        "down" | "dec" | "decrement" | "brightness_down" => HidAction::BrightnessDown,
        _ => return None,
    };

    if parts.len() >= 4 {
        b.mode = match parts[3].to_ascii_lowercase().as_str() {
            "button" | "btn" => HidValueMode::Button,
            "delta" | "relative" | "rel" => HidValueMode::RelativeDelta,
            "abs" | "absolute" => HidValueMode::AbsoluteValue,
            _ => return None,
        };
    }

    if parts.len() >= 5 {
        if let Some(step) = parse_int(parts[4]) {
            b.step_override = step.clamp(0, 50);
        }
    }
    if parts.len() >= 6 {
        if let Some(vid) = parse_u16(parts[5]) {
            b.vendor_id = vid;
        }
    }
    if parts.len() >= 7 {
        if let Some(pid) = parse_u16(parts[6]) {
            b.product_id = pid;
        }
    }

    Some(b)
}

fn default_bindings() -> Vec<HidBinding> {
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

fn default_mouse_shortcuts() -> Vec<MouseShortcutBinding> {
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

fn parse_mouse_trigger(raw: &str) -> Option<(MouseButtonTrigger, u8)> {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return None;
    }
    if matches!(low.as_str(), "none" | "disabled" | "off") {
        return Some((MouseButtonTrigger::None, MOUSE_MOD_NONE));
    }

    let mut btn = MouseButtonTrigger::None;
    let mut mods = MOUSE_MOD_NONE;

    for token in low.split('+') {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        match token {
            "wheel" | "scroll" => continue,
            "ctrl" | "control" => mods |= MOUSE_MOD_CTRL,
            "alt" | "menu" => mods |= MOUSE_MOD_ALT,
            "shift" => mods |= MOUSE_MOD_SHIFT,
            "win" | "super" | "lwin" | "rwin" => mods |= MOUSE_MOD_WIN,
            "x1" | "xbutton1" | "mouse4" | "mb4" | "back" => {
                if btn != MouseButtonTrigger::None {
                    return None;
                }
                btn = MouseButtonTrigger::XButton1;
            }
            "x2" | "xbutton2" | "mouse5" | "mb5" | "forward" => {
                if btn != MouseButtonTrigger::None {
                    return None;
                }
                btn = MouseButtonTrigger::XButton2;
            }
            "middle" | "mbutton" | "mouse3" | "mb3" => {
                if btn != MouseButtonTrigger::None {
                    return None;
                }
                btn = MouseButtonTrigger::Middle;
            }
            "right" | "rbutton" | "mouse2" | "mb2" => {
                if btn != MouseButtonTrigger::None {
                    return None;
                }
                btn = MouseButtonTrigger::Right;
            }
            _ => return None,
        }
    }

    if btn == MouseButtonTrigger::None && mods == MOUSE_MOD_NONE {
        return None;
    }

    Some((btn, mods))
}

fn parse_mouse_target(raw: &str) -> Option<MouseChordTarget> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "brightness" | "bright" | "luma" | "display" => Some(MouseChordTarget::Brightness),
        "volume" | "vol" | "audio" | "sound" => Some(MouseChordTarget::Volume),
        "none" | "disabled" | "off" => Some(MouseChordTarget::None),
        _ => None,
    }
}

fn parse_mouse_binding(val: &str) -> Option<(MouseShortcutBinding, bool)> {
    let parts = split_comma(val);
    if parts.len() < 2 {
        return None;
    }

    let (btn, mods) = parse_mouse_trigger(parts[0])?;
    let target = parse_mouse_target(parts[1])?;

    if (btn == MouseButtonTrigger::None && mods == MOUSE_MOD_NONE)
        || target == MouseChordTarget::None
    {
        return Some((MouseShortcutBinding::default(), true));
    }

    let mut b = MouseShortcutBinding {
        button: btn,
        modifiers: mods,
        target,
        step_override: 0,
        invert: false,
    };

    if parts.len() >= 3 && !parts[2].is_empty() {
        let step = parse_decimal_int(parts[2])?;
        b.step_override = step.clamp(0, 50);
    }

    if parts.len() >= 4 && !parts[3].is_empty() {
        let inv = parts[3].to_ascii_lowercase();
        b.invert = match inv.as_str() {
            "invert" | "reverse" | "inverted" | "rev" => true,
            "normal" => false,
            _ => parse_bool(&inv, false),
        };
    }

    Some((b, false))
}

fn serialize_mouse_trigger(b: &MouseShortcutBinding) -> String {
    if b.button == MouseButtonTrigger::None && b.modifiers == MOUSE_MOD_NONE {
        return "none".to_string();
    }
    let mut parts = Vec::new();
    if (b.modifiers & MOUSE_MOD_CTRL) != 0 {
        parts.push("ctrl");
    }
    if (b.modifiers & MOUSE_MOD_ALT) != 0 {
        parts.push("alt");
    }
    if (b.modifiers & MOUSE_MOD_SHIFT) != 0 {
        parts.push("shift");
    }
    if (b.modifiers & MOUSE_MOD_WIN) != 0 {
        parts.push("win");
    }
    match b.button {
        MouseButtonTrigger::XButton1 => parts.push("mouse4"),
        MouseButtonTrigger::XButton2 => parts.push("mouse5"),
        MouseButtonTrigger::Middle => parts.push("middle"),
        MouseButtonTrigger::Right => parts.push("right"),
        MouseButtonTrigger::None => parts.push("wheel"),
    }
    parts.join("+")
}

pub struct ConfigManager;

impl ConfigManager {
    pub fn get_default_config_dir() -> PathBuf {
        let base = unsafe {
            SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None)
                .ok()
                .and_then(|pwstr| {
                    let s = pwstr.to_string().ok();
                    CoTaskMemFree(Some(pwstr.0 as *const core::ffi::c_void));
                    s
                })
        }
        .or_else(|| std::env::var("APPDATA").ok())
        .unwrap_or_else(|| ".".to_string());

        PathBuf::from(base).join("LumaTray")
    }

    pub fn get_default_config_path() -> PathBuf {
        Self::get_default_config_dir().join("config.ini")
    }

    pub fn get_inspector_log_path() -> PathBuf {
        Self::get_default_config_dir().join("hid_inspector.log")
    }

    pub fn get_mouse_latency_log_path() -> PathBuf {
        Self::get_default_config_dir().join("mouse_latency.log")
    }

    pub fn create_default() -> AppConfig {
        AppConfig {
            sync_mode: SyncMode::Absolute,
            hid_step: 10,
            show_osd: true,
            hid_inspector: false,
            mouse_brightness_step: 5,
            mouse_volume_step: 2,
            mouse_shortcuts: default_mouse_shortcuts(),
            mouse_button_mode: MouseButtonMode::Auto,
            mouse_latency_log: true,
            mouse_excluded_processes: Vec::new(),
            mouse_passthrough_processes: Vec::new(),
            hid_bindings: default_bindings(),
        }
    }

    pub fn load_from_file(path: &Path) -> Option<AppConfig> {
        let bytes = fs::read(path).ok()?;
        let content = String::from_utf8_lossy(&bytes);
        Some(Self::parse_ini(&content))
    }

    pub fn save_to_file(path: &Path, config: &AppConfig) -> bool {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        let data = Self::serialize_ini(config);
        fs::write(path, data.as_bytes()).is_ok()
    }

    pub fn load_or_create_default(path: Option<&Path>) -> AppConfig {
        let target = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::get_default_config_path);
        if let Some(cfg) = Self::load_from_file(&target) {
            return cfg;
        }
        let cfg = Self::create_default();
        let _ = Self::save_to_file(&target, &cfg);
        cfg
    }

    pub fn parse_ini(content: &str) -> AppConfig {
        let mut cfg = Self::create_default();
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
                    "sync_mode" => match val.to_ascii_lowercase().as_str() {
                        "relative" | "rel" => cfg.sync_mode = SyncMode::Relative,
                        "absolute" | "abs" => cfg.sync_mode = SyncMode::Absolute,
                        _ => {}
                    },
                    "hid_step" => {
                        if let Some(step) = parse_decimal_int(val) {
                            cfg.hid_step = step.clamp(1, 50);
                        }
                    }
                    "show_osd" => cfg.show_osd = parse_bool(val, cfg.show_osd),
                    "hid_inspector" => cfg.hid_inspector = parse_bool(val, cfg.hid_inspector),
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
                        "button_mode" => match val.trim().to_ascii_lowercase().as_str() {
                            "auto" => cfg.mouse_button_mode = MouseButtonMode::Auto,
                            "defer" | "deferred" | "always_defer" | "always-defer" => {
                                cfg.mouse_button_mode = MouseButtonMode::AlwaysDefer
                            }
                            "passthrough"
                            | "pass_through"
                            | "pass-through"
                            | "always_passthrough"
                            | "always_pass_through"
                            | "always-passthrough"
                            | "always-pass-through"
                            | "0ms" => cfg.mouse_button_mode = MouseButtonMode::AlwaysPassThrough,
                            _ => {}
                        },
                        "latency_log" => {
                            cfg.mouse_latency_log = parse_bool(val, cfg.mouse_latency_log);
                        }
                        _ => {}
                    }
                }
            } else if current_section == "hidbindings" {
                if let Some(b) = parse_binding(val) {
                    parsed_bindings.push(b);
                }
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

    pub fn serialize_ini(config: &AppConfig) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        out.push_str("# LumaTray Configuration\n");
        out.push_str("[General]\n");
        let _ = writeln!(
            out,
            "sync_mode={}",
            if config.sync_mode == SyncMode::Absolute {
                "absolute"
            } else {
                "relative"
            }
        );
        let _ = writeln!(out, "hid_step={}", config.hid_step.clamp(1, 50));
        let _ = writeln!(out, "show_osd={}", if config.show_osd { 1 } else { 0 });
        let _ = writeln!(
            out,
            "hid_inspector={}",
            if config.hid_inspector { 1 } else { 0 }
        );
        out.push('\n');

        out.push_str("[MouseShortcuts]\n");
        out.push_str(
            "# Format: bindingN=trigger,target(brightness|volume|none),step_override(0=default),invert(0|1)\n",
        );
        out.push_str(
            "# Triggers: mouse4 (xbutton1), mouse5 (xbutton2), middle, right, ctrl, alt, shift, win, or combinations like ctrl+mouse4, ctrl+wheel\n",
        );
        let mut emitted_count = 0usize;
        for b in &config.mouse_shortcuts {
            if b.target == MouseChordTarget::None
                || (b.button == MouseButtonTrigger::None && b.modifiers == MOUSE_MOD_NONE)
            {
                continue;
            }
            let target_str = if b.target == MouseChordTarget::Brightness {
                "brightness"
            } else {
                "volume"
            };
            let _ = writeln!(
                out,
                "binding{}={},{},{},{}",
                emitted_count,
                serialize_mouse_trigger(b),
                target_str,
                b.step_override.clamp(0, 50),
                if b.invert { 1 } else { 0 }
            );
            emitted_count += 1;
        }
        if emitted_count == 0 {
            out.push_str("binding0=none,none,0,0\n");
        }
        let _ = writeln!(
            out,
            "brightness_step={}",
            config.mouse_brightness_step.clamp(1, 50)
        );
        let _ = writeln!(
            out,
            "volume_step={}",
            config.mouse_volume_step.clamp(1, 50)
        );
        let excluded: Vec<&str> = config
            .mouse_excluded_processes
            .iter()
            .map(|p| trim(p))
            .filter(|p| !p.is_empty())
            .collect();
        let _ = writeln!(out, "excluded_processes={}", excluded.join(","));

        let button_mode_str = match config.mouse_button_mode {
            MouseButtonMode::Auto => "auto",
            MouseButtonMode::AlwaysDefer => "defer",
            MouseButtonMode::AlwaysPassThrough => "passthrough",
        };
        let _ = writeln!(out, "button_mode={}", button_mode_str);
        let _ = writeln!(
            out,
            "latency_log={}",
            if config.mouse_latency_log { 1 } else { 0 }
        );
        let passthrough: Vec<&str> = config
            .mouse_passthrough_processes
            .iter()
            .map(|p| trim(p))
            .filter(|p| !p.is_empty())
            .collect();
        let _ = writeln!(out, "passthrough_processes={}", passthrough.join(","));
        out.push('\n');

        out.push_str("[HidBindings]\n");
        out.push_str(
            "# Format: usage_page,usage,action(up|down),mode(button|delta|abs),step_override(0=default),vid(0=any),pid(0=any)\n",
        );
        for (i, b) in config.hid_bindings.iter().enumerate() {
            let act_str = if b.action == HidAction::BrightnessUp {
                "up"
            } else {
                "down"
            };
            let mode_str = match b.mode {
                HidValueMode::Button => "button",
                HidValueMode::RelativeDelta => "delta",
                HidValueMode::AbsoluteValue => "abs",
            };
            let _ = writeln!(
                out,
                "binding{}=0x{:02X},0x{:02X},{},{},{},0x{:04X},0x{:04X}",
                i, b.usage_page, b.usage, act_str, mode_str, b.step_override, b.vendor_id, b.product_id
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config() {
        let def = ConfigManager::create_default();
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

        let parsed = ConfigManager::parse_ini(ini);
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
        let serialized = ConfigManager::serialize_ini(&parsed);
        assert!(!serialized.contains("gamma_fallback"));
        assert!(!serialized.contains("gamma_min_brightness"));
        let reparsed = ConfigManager::parse_ini(&serialized);
        assert_eq!(reparsed.sync_mode, parsed.sync_mode);
        assert_eq!(reparsed.hid_step, parsed.hid_step);
        assert_eq!(reparsed.show_osd, parsed.show_osd);
        assert_eq!(reparsed.hid_inspector, parsed.hid_inspector);
        assert_eq!(reparsed.hid_bindings.len(), parsed.hid_bindings.len());

        // File I/O roundtrip in temp folder
        let temp_path = std::env::temp_dir().join("luma_tray_rs_test_config.ini");
        let _ = fs::remove_file(&temp_path);
        assert!(ConfigManager::save_to_file(&temp_path, &reparsed));
        let loaded = ConfigManager::load_from_file(&temp_path).expect("load saved config");
        assert_eq!(loaded.sync_mode, SyncMode::Relative);
        assert_eq!(loaded.hid_bindings.len(), 2);
        let _ = fs::remove_file(&temp_path);

        // Explicit empty [HidBindings] clears bindings; missing section keeps defaults
        let empty_bind_cfg = ConfigManager::parse_ini("[General]\nhid_step=7\n[HidBindings]\n");
        assert_eq!(empty_bind_cfg.hid_step, 7);
        assert!(empty_bind_cfg.hid_bindings.is_empty());

        let missing_bind_cfg = ConfigManager::parse_ini("[General]\nhid_step=7\n");
        assert_eq!(missing_bind_cfg.hid_step, 7);
        assert_eq!(missing_bind_cfg.hid_bindings.len(), 2);

        // UTF-8 BOM stripped cleanly
        let bom_cfg = ConfigManager::parse_ini("\u{FEFF}[General]\nsync_mode=relative\nhid_step=15\n");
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
        let mouse_parsed = ConfigManager::parse_ini(mouse_ini);
        assert_eq!(mouse_parsed.mouse_shortcuts.len(), 5);
        assert_eq!(mouse_parsed.mouse_shortcuts[0].button, MouseButtonTrigger::XButton1);
        assert_eq!(mouse_parsed.mouse_shortcuts[0].modifiers, MOUSE_MOD_NONE);
        assert_eq!(mouse_parsed.mouse_shortcuts[0].target, MouseChordTarget::Volume);
        assert_eq!(mouse_parsed.mouse_shortcuts[0].step_override, 0);
        assert!(!mouse_parsed.mouse_shortcuts[0].invert);

        assert_eq!(mouse_parsed.mouse_shortcuts[1].button, MouseButtonTrigger::XButton2);
        assert_eq!(mouse_parsed.mouse_shortcuts[1].target, MouseChordTarget::Brightness);
        assert_eq!(mouse_parsed.mouse_shortcuts[1].step_override, 12);
        assert!(mouse_parsed.mouse_shortcuts[1].invert);

        assert_eq!(mouse_parsed.mouse_shortcuts[2].button, MouseButtonTrigger::Middle);
        assert_eq!(mouse_parsed.mouse_shortcuts[2].target, MouseChordTarget::Volume);
        assert_eq!(mouse_parsed.mouse_shortcuts[2].step_override, 50);
        assert!(mouse_parsed.mouse_shortcuts[2].invert);

        assert_eq!(mouse_parsed.mouse_shortcuts[3].button, MouseButtonTrigger::None);
        assert_eq!(
            mouse_parsed.mouse_shortcuts[3].modifiers,
            MOUSE_MOD_CTRL | MOUSE_MOD_ALT
        );
        assert_eq!(mouse_parsed.mouse_shortcuts[3].target, MouseChordTarget::Brightness);
        assert_eq!(mouse_parsed.mouse_shortcuts[3].step_override, 3);

        assert_eq!(mouse_parsed.mouse_shortcuts[4].button, MouseButtonTrigger::Right);
        assert_eq!(mouse_parsed.mouse_shortcuts[4].target, MouseChordTarget::Volume);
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

        let mouse_ser = ConfigManager::serialize_ini(&mouse_parsed);
        let mouse_reparsed = ConfigManager::parse_ini(&mouse_ser);
        assert_eq!(mouse_reparsed.mouse_shortcuts, mouse_parsed.mouse_shortcuts);
        assert_eq!(mouse_reparsed.mouse_brightness_step, 1);
        assert_eq!(mouse_reparsed.mouse_volume_step, 50);
        assert_eq!(mouse_reparsed.mouse_button_mode, MouseButtonMode::AlwaysDefer);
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
        let pt_mode = ConfigManager::parse_ini("[MouseShortcuts]\nbutton_mode=passthrough\n");
        assert_eq!(pt_mode.mouse_button_mode, MouseButtonMode::AlwaysPassThrough);
        let pt_reparsed = ConfigManager::parse_ini(&ConfigManager::serialize_ini(&pt_mode));
        assert_eq!(pt_reparsed.mouse_button_mode, MouseButtonMode::AlwaysPassThrough);

        assert_eq!(
            ConfigManager::parse_ini("[MouseShortcuts]\nbutton_mode=always-defer\n")
                .mouse_button_mode,
            MouseButtonMode::AlwaysDefer
        );
        assert_eq!(
            ConfigManager::parse_ini("[MouseShortcuts]\nbutton_mode=always_pass_through\n")
                .mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );
        assert_eq!(
            ConfigManager::parse_ini("[MouseShortcuts]\nbutton_mode=always-pass-through\n")
                .mouse_button_mode,
            MouseButtonMode::AlwaysPassThrough
        );
        assert_eq!(
            ConfigManager::parse_ini("[MouseShortcuts]\nbutton_mode=unknown_value\n")
                .mouse_button_mode,
            MouseButtonMode::Auto
        );

        // Explicit disabled mouse binding roundtrips cleanly as empty
        let disabled = ConfigManager::parse_ini("[MouseShortcuts]\nbinding0=none,none\n");
        assert!(disabled.mouse_shortcuts.is_empty());
        let disabled_rt = ConfigManager::parse_ini(&ConfigManager::serialize_ini(&disabled));
        assert!(disabled_rt.mouse_shortcuts.is_empty());

        // Step-only [MouseShortcuts] keeps default bindings; leading zeros parse as base-10
        let step_only = ConfigManager::parse_ini(
            "[MouseShortcuts]\nbrightness_step=08\nvolume_step=09\n",
        );
        assert_eq!(step_only.mouse_brightness_step, 8);
        assert_eq!(step_only.mouse_volume_step, 9);
        assert_eq!(step_only.mouse_shortcuts.len(), 2);

        let leading_zero =
            ConfigManager::parse_ini("[MouseShortcuts]\nbinding0=mouse4,volume,08,0\n");
        assert_eq!(leading_zero.mouse_shortcuts.len(), 1);
        assert_eq!(leading_zero.mouse_shortcuts[0].step_override, 8);

        // Legacy xbutton1_brightness / xbutton2_volume keys remain backward-compatible
        let legacy = ConfigManager::parse_ini(
            "[MouseShortcuts]\nxbutton1_brightness=false\nxbutton2_volume=1\n",
        );
        assert_eq!(legacy.mouse_shortcuts.len(), 1);
        assert_eq!(legacy.mouse_shortcuts[0].button, MouseButtonTrigger::XButton2);
        assert_eq!(legacy.mouse_shortcuts[0].target, MouseChordTarget::Volume);
    }
}
