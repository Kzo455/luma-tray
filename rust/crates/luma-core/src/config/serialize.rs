//! Pure INI configuration serialization helpers.

use std::fmt::Write;

use crate::config::parse::trim;
use crate::types::{AppConfig, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding};

fn serialize_mouse_trigger(b: &MouseShortcutBinding) -> String {
    let mods = b.modifier_flags();
    if b.button == MouseButtonTrigger::None && mods.is_empty() {
        return "none".to_string();
    }
    let mut parts = Vec::with_capacity(5);
    mods.push_names(&mut parts);
    match b.button {
        MouseButtonTrigger::None => parts.push("wheel"),
        btn => parts.push(match btn {
            MouseButtonTrigger::XButton1 => "mouse4",
            MouseButtonTrigger::XButton2 => "mouse5",
            MouseButtonTrigger::Middle => "middle",
            MouseButtonTrigger::Right => "right",
            MouseButtonTrigger::None => unreachable!(),
        }),
    }
    parts.join("+")
}

/// Serialize an [`AppConfig`] to INI text. Legacy `gamma_*` keys are never emitted.
pub fn serialize_ini(config: &AppConfig) -> String {
    let mut out = String::new();
    out.push_str("# LumaTray Configuration\n");
    out.push_str("[General]\n");
    let _ = writeln!(out, "sync_mode={}", config.sync_mode);
    let _ = writeln!(out, "hid_step={}", config.hid_step.clamp(1, 50));
    let _ = writeln!(out, "show_osd={}", u8::from(config.show_osd));
    let _ = writeln!(out, "hid_inspector={}", u8::from(config.hid_inspector));
    let locked: Vec<&str> = config
        .locked_monitors
        .iter()
        .map(|id| trim(id))
        .filter(|id| !id.is_empty())
        .collect();
    if !locked.is_empty() {
        let _ = writeln!(out, "locked_monitors={}", locked.join(","));
    }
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
            || (b.button == MouseButtonTrigger::None && b.modifier_flags().is_empty())
        {
            continue;
        }
        let _ = writeln!(
            out,
            "binding{}={},{},{},{}",
            emitted_count,
            serialize_mouse_trigger(b),
            b.target,
            b.step_override.clamp(0, 50),
            u8::from(b.invert)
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
    let _ = writeln!(out, "volume_step={}", config.mouse_volume_step.clamp(1, 50));
    let excluded: Vec<&str> = config
        .mouse_excluded_processes
        .iter()
        .map(|p| trim(p))
        .filter(|p| !p.is_empty())
        .collect();
    let _ = writeln!(out, "excluded_processes={}", excluded.join(","));
    let _ = writeln!(out, "button_mode={}", config.mouse_button_mode);
    let _ = writeln!(out, "latency_log={}", u8::from(config.mouse_latency_log));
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
        let _ = writeln!(
            out,
            "binding{}=0x{:02X},0x{:02X},{},{},{},0x{:04X},0x{:04X}",
            i, b.usage_page, b.usage, b.action, b.mode, b.step_override, b.vendor_id, b.product_id
        );
    }
    out
}
