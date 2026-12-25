//! Pure mouse chord binding queries, mutations, foreground mode evaluation,
//! and display formatting.

use crate::types::{
    AppConfig, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
    MouseButtonMode, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ForegroundModeDecision {
    pub bypassed: bool,
    pub deferred_tap: bool,
}

#[inline]
pub(crate) fn equals_ignore_case(a: &str, b: &str) -> bool {
    let mut ia = a.chars().flat_map(|c| c.to_lowercase());
    let mut ib = b.chars().flat_map(|c| c.to_lowercase());
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return true,
            (Some(ca), Some(cb)) if ca == cb => continue,
            _ => return false,
        }
    }
}

#[inline]
pub(crate) fn extract_base_name(path: &str) -> &str {
    match path.rfind(['\\', '/']) {
        Some(pos) => &path[pos + 1..],
        None => path,
    }
}

#[inline]
pub fn hiword(v: u32) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

#[inline]
pub fn makeword(lo: u8, hi: u8) -> u16 {
    (lo as u16) | ((hi as u16) << 8)
}

#[inline]
pub fn makewparam(lo: u16, hi: u16) -> usize {
    (lo as usize) | ((hi as usize) << 16)
}

#[inline]
pub(crate) fn modifier_specificity(mask: u8) -> i32 {
    let mut count = 0;
    if (mask & MOUSE_MOD_CTRL) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_ALT) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_SHIFT) != 0 {
        count += 1;
    }
    if (mask & MOUSE_MOD_WIN) != 0 {
        count += 1;
    }
    count
}

#[inline]
pub(crate) fn is_valid_binding(b: &MouseShortcutBinding) -> bool {
    b.target != MouseChordTarget::None
        && (b.button != MouseButtonTrigger::None || b.modifiers != MOUSE_MOD_NONE)
}

#[inline]
pub fn button_trigger_name(btn: MouseButtonTrigger) -> &'static str {
    match btn {
        MouseButtonTrigger::XButton1 => "XButton1",
        MouseButtonTrigger::XButton2 => "XButton2",
        MouseButtonTrigger::Middle => "Middle",
        MouseButtonTrigger::Right => "Right",
        MouseButtonTrigger::None => "None",
    }
}

#[inline]
pub fn button_mode_name(mode: MouseButtonMode) -> &'static str {
    match mode {
        MouseButtonMode::AlwaysDefer => "defer",
        MouseButtonMode::AlwaysPassThrough => "passthrough",
        MouseButtonMode::Auto => "auto",
    }
}

#[inline]
pub fn trace_slot_index(btn: MouseButtonTrigger) -> usize {
    match btn {
        MouseButtonTrigger::XButton1 => 0,
        MouseButtonTrigger::XButton2 => 1,
        MouseButtonTrigger::Middle => 2,
        MouseButtonTrigger::Right => 3,
        MouseButtonTrigger::None => 4,
    }
}

#[inline]
pub fn button_from_slot_index(idx: usize) -> MouseButtonTrigger {
    match idx {
        0 => MouseButtonTrigger::XButton1,
        1 => MouseButtonTrigger::XButton2,
        2 => MouseButtonTrigger::Middle,
        3 => MouseButtonTrigger::Right,
        _ => MouseButtonTrigger::None,
    }
}

pub fn is_process_path_excluded(process_path: &str, excluded_list: &[String]) -> bool {
    let full_path = process_path.trim();
    if full_path.is_empty() || excluded_list.is_empty() {
        return false;
    }
    let base_name = extract_base_name(full_path);

    for raw_entry in excluded_list {
        let entry = raw_entry.trim();
        if entry.is_empty() {
            continue;
        }
        if entry.contains(['\\', '/']) {
            if equals_ignore_case(full_path, entry) {
                return true;
            }
        } else if equals_ignore_case(base_name, entry) {
            return true;
        }
    }
    false
}

pub fn evaluate_foreground_mouse_mode(
    mode: MouseButtonMode,
    has_any_binding: bool,
    foreground_process_path: &str,
    excluded_processes: &[String],
    passthrough_processes: &[String],
    is_fullscreen_game: bool,
) -> ForegroundModeDecision {
    if !has_any_binding {
        return ForegroundModeDecision::default();
    }
    if is_process_path_excluded(foreground_process_path, excluded_processes) {
        return ForegroundModeDecision {
            bypassed: true,
            deferred_tap: false,
        };
    }
    match mode {
        MouseButtonMode::AlwaysPassThrough => ForegroundModeDecision {
            bypassed: false,
            deferred_tap: false,
        },
        MouseButtonMode::AlwaysDefer => ForegroundModeDecision {
            bypassed: false,
            deferred_tap: true,
        },
        MouseButtonMode::Auto => {
            let passthrough = is_fullscreen_game
                || is_process_path_excluded(foreground_process_path, passthrough_processes);
            ForegroundModeDecision {
                bypassed: false,
                deferred_tap: !passthrough,
            }
        }
    }
}

fn find_primary_binding_index_for_target(
    bindings: &[MouseShortcutBinding],
    target: MouseChordTarget,
) -> Option<usize> {
    if target == MouseChordTarget::None {
        return None;
    }
    let mut fallback = None;
    for (i, b) in bindings.iter().enumerate() {
        if b.target != target || !is_valid_binding(b) {
            continue;
        }
        if b.modifiers == MOUSE_MOD_NONE {
            return Some(i);
        }
        if fallback.is_none() {
            fallback = Some(i);
        }
    }
    fallback
}

pub fn find_primary_binding_for_target(
    bindings: &[MouseShortcutBinding],
    target: MouseChordTarget,
) -> Option<&MouseShortcutBinding> {
    find_primary_binding_index_for_target(bindings, target).map(|idx| &bindings[idx])
}

pub fn assign_target_trigger(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
    new_modifiers: u8,
) {
    if target == MouseChordTarget::None {
        return;
    }

    if new_button == MouseButtonTrigger::None && new_modifiers == MOUSE_MOD_NONE {
        bindings.retain(|b| b.target != target);
        return;
    }

    let self_idx = find_primary_binding_index_for_target(bindings, target);
    let old_self = self_idx.map(|i| (bindings[i].button, bindings[i].modifiers));

    if let Some((old_btn, old_mods)) = old_self
        && old_btn == new_button
        && old_mods == new_modifiers
    {
        return;
    }

    // Handle conflict with another binding that already uses (new_button, new_modifiers)
    for (i, other) in bindings.iter_mut().enumerate() {
        if Some(i) == self_idx || !is_valid_binding(other) {
            continue;
        }
        if other.button == new_button && other.modifiers == new_modifiers {
            if let Some((old_btn, old_mods)) = old_self
                && other.target != target
            {
                other.button = old_btn;
                other.modifiers = old_mods;
                continue;
            }
            // Target already has a secondary binding on the exact new trigger, or self had none
            other.target = MouseChordTarget::None;
        }
    }

    if let Some(idx) = self_idx {
        bindings[idx].button = new_button;
        bindings[idx].modifiers = new_modifiers;
    } else {
        bindings.push(MouseShortcutBinding {
            button: new_button,
            modifiers: new_modifiers,
            target,
            step_override: 0,
            invert: false,
        });
    }

    bindings.retain(is_valid_binding);
}

pub fn assign_target_button(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
) {
    assign_target_trigger(bindings, target, new_button, MOUSE_MOD_NONE);
}

pub fn set_target_button_keep_modifiers(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    new_button: MouseButtonTrigger,
) {
    if target == MouseChordTarget::None {
        return;
    }
    let mut mods = find_primary_binding_for_target(bindings, target)
        .map(|b| b.modifiers)
        .unwrap_or(MOUSE_MOD_NONE);
    if new_button == MouseButtonTrigger::None && mods == MOUSE_MOD_NONE {
        mods = MOUSE_MOD_CTRL;
    }
    assign_target_trigger(bindings, target, new_button, mods);
}

pub fn toggle_target_modifier(
    bindings: &mut Vec<MouseShortcutBinding>,
    target: MouseChordTarget,
    mod_flag: u8,
) {
    if target == MouseChordTarget::None || mod_flag == MOUSE_MOD_NONE {
        return;
    }
    let Some(primary) = find_primary_binding_for_target(bindings, target) else {
        assign_target_trigger(bindings, target, MouseButtonTrigger::None, mod_flag);
        return;
    };
    let button = primary.button;
    let next_mods = primary.modifiers ^ mod_flag;
    assign_target_trigger(bindings, target, button, next_mods);
}

pub fn swap_target_bindings(bindings: &mut [MouseShortcutBinding]) {
    for b in bindings.iter_mut() {
        if b.target == MouseChordTarget::Brightness {
            b.target = MouseChordTarget::Volume;
        } else if b.target == MouseChordTarget::Volume {
            b.target = MouseChordTarget::Brightness;
        }
    }
}

pub fn toggle_target_invert(bindings: &mut [MouseShortcutBinding], target: MouseChordTarget) {
    if let Some(idx) = find_primary_binding_index_for_target(bindings, target) {
        bindings[idx].invert = !bindings[idx].invert;
    }
}

pub fn set_target_step(config: &mut AppConfig, target: MouseChordTarget, step: i32) {
    let clamped = step.clamp(1, 50);
    if target == MouseChordTarget::Brightness {
        config.mouse_brightness_step = clamped;
    } else if target == MouseChordTarget::Volume {
        config.mouse_volume_step = clamped;
    } else {
        return;
    }

    if let Some(primary_idx) =
        find_primary_binding_index_for_target(&config.mouse_shortcuts, target)
    {
        config.mouse_shortcuts[primary_idx].step_override = 0;
    }
}

pub fn get_effective_target_step(config: &AppConfig, target: MouseChordTarget) -> i32 {
    if let Some(b) = find_primary_binding_for_target(&config.mouse_shortcuts, target)
        && b.step_override > 0
    {
        return b.step_override.clamp(1, 50);
    }
    if target == MouseChordTarget::Brightness {
        return config.mouse_brightness_step.clamp(1, 50);
    }
    if target == MouseChordTarget::Volume {
        return config.mouse_volume_step.clamp(1, 50);
    }
    1
}

pub fn format_mouse_button_name(btn: MouseButtonTrigger) -> String {
    match btn {
        MouseButtonTrigger::XButton1 => "Mouse 4".to_string(),
        MouseButtonTrigger::XButton2 => "Mouse 5".to_string(),
        MouseButtonTrigger::Middle => "Middle".to_string(),
        MouseButtonTrigger::Right => "Right".to_string(),
        MouseButtonTrigger::None => "Disabled".to_string(),
    }
}

pub fn format_mouse_trigger_display(binding: &MouseShortcutBinding) -> String {
    if !is_valid_binding(binding) {
        return "Disabled".to_string();
    }
    let mut out = String::new();
    let mut append_part = |part: &str| {
        if !out.is_empty() {
            out.push_str(" + ");
        }
        out.push_str(part);
    };
    if (binding.modifiers & MOUSE_MOD_CTRL) != 0 {
        append_part("Ctrl");
    }
    if (binding.modifiers & MOUSE_MOD_ALT) != 0 {
        append_part("Alt");
    }
    if (binding.modifiers & MOUSE_MOD_SHIFT) != 0 {
        append_part("Shift");
    }
    if (binding.modifiers & MOUSE_MOD_WIN) != 0 {
        append_part("Win");
    }
    if binding.button != MouseButtonTrigger::None {
        let btn_name = format_mouse_button_name(binding.button);
        append_part(&btn_name);
    } else {
        append_part("Wheel");
    }
    out
}
