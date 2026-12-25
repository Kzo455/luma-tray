//! Pure INI configuration parsing helpers.

use std::str::FromStr;

use crate::types::{
    HidAction, HidBinding, HidValueMode, MouseButtonTrigger, MouseChordTarget, MouseModifiers,
    MouseShortcutBinding,
};

pub(crate) fn trim(s: &str) -> &str {
    s.trim()
}

pub(crate) fn parse_bool(val: &str, fallback: bool) -> bool {
    match val.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => true,
        "0" | "false" | "no" | "off" => false,
        _ => fallback,
    }
}

pub(crate) fn parse_int(val: &str) -> Option<i32> {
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

pub(crate) fn parse_decimal_int(val: &str) -> Option<i32> {
    let t = val.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<i32>().ok()
}

fn parse_u16(val: &str) -> Option<u16> {
    let v = parse_int(val)?;
    u16::try_from(v).ok()
}

fn split_comma(s: &str) -> Vec<&str> {
    s.split(',').map(trim).collect()
}

pub(crate) fn parse_excluded_processes(val: &str) -> Vec<String> {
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

pub(crate) fn parse_binding(val: &str) -> Option<HidBinding> {
    let parts = split_comma(val);
    if parts.len() < 3 {
        return None;
    }

    let usage_page = parse_u16(parts[0])?;
    let usage = parse_u16(parts[1])?;
    let action = HidAction::from_str(parts[2]).ok()?;
    if action == HidAction::None {
        return None;
    }

    let mode = if parts.len() >= 4 {
        HidValueMode::from_str(parts[3]).ok()?
    } else {
        HidValueMode::Button
    };

    let step_override = parts
        .get(4)
        .and_then(|p| parse_int(p))
        .map(|step| step.clamp(0, 50))
        .unwrap_or(0);
    let vendor_id = parts.get(5).and_then(|p| parse_u16(p)).unwrap_or(0);
    let product_id = parts.get(6).and_then(|p| parse_u16(p)).unwrap_or(0);

    Some(HidBinding {
        usage_page,
        usage,
        action,
        mode,
        step_override,
        vendor_id,
        product_id,
    })
}

pub(crate) fn parse_mouse_trigger(raw: &str) -> Option<(MouseButtonTrigger, MouseModifiers)> {
    let low = raw.trim().to_ascii_lowercase();
    if low.is_empty() {
        return None;
    }
    if matches!(low.as_str(), "none" | "disabled" | "off") {
        return Some((MouseButtonTrigger::None, MouseModifiers::NONE));
    }

    let mut btn = MouseButtonTrigger::None;
    let mut mods = MouseModifiers::NONE;

    for token in low.split('+') {
        let token = token.trim();
        if token.is_empty() {
            return None;
        }
        if matches!(token, "wheel" | "scroll") {
            continue;
        }
        if let Some(m) = MouseModifiers::from_token(token) {
            mods |= m;
            continue;
        }
        match MouseButtonTrigger::from_str(token) {
            Ok(parsed_btn) if parsed_btn != MouseButtonTrigger::None => {
                if btn != MouseButtonTrigger::None {
                    return None;
                }
                btn = parsed_btn;
            }
            _ => return None,
        }
    }

    if btn == MouseButtonTrigger::None && mods.is_empty() {
        return None;
    }

    Some((btn, mods))
}

pub(crate) fn parse_mouse_binding(val: &str) -> Option<(MouseShortcutBinding, bool)> {
    let parts = split_comma(val);
    if parts.len() < 2 {
        return None;
    }

    let (btn, mods) = parse_mouse_trigger(parts[0])?;
    let target = MouseChordTarget::from_str(parts[1]).ok()?;

    if (btn == MouseButtonTrigger::None && mods.is_empty()) || target == MouseChordTarget::None {
        return Some((MouseShortcutBinding::default(), true));
    }

    let mut b = MouseShortcutBinding {
        button: btn,
        modifiers: mods.bits(),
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
