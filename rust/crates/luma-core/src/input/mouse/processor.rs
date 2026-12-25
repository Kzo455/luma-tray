//! Pure mouse chord state machine (`MouseChordProcessor`).

use super::bindings::{button_from_slot_index, is_valid_binding, modifier_specificity};
use crate::types::{
    Clock, MOUSE_MOD_NONE, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding,
};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChordButtonState {
    #[default]
    Idle = 0,
    Pending = 1,
    ChordActive = 2,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MouseChordEventType {
    ButtonDown = 0,
    ButtonUp = 1,
    #[default]
    MouseWheel = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseChordInput {
    pub event_type: MouseChordEventType,
    pub button: MouseButtonTrigger,
    pub wheel_delta: i32,
    pub now_ms: u64,
    pub extra_info: usize,
    pub modifiers: u8,
}

impl Default for MouseChordInput {
    fn default() -> Self {
        Self {
            event_type: MouseChordEventType::MouseWheel,
            button: MouseButtonTrigger::None,
            wheel_delta: 0,
            now_ms: 0,
            extra_info: 0,
            modifiers: MOUSE_MOD_NONE,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MouseChordOutput {
    pub swallow: bool,
    pub replay_tap: MouseButtonTrigger,
    pub wheel_target: MouseChordTarget,
    pub wheel_delta: i32,
    pub step_override: i32,
    pub chord_generation: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct ButtonSlot {
    state: ChordButtonState,
    press_start_ms: u64,
    press_order: u64,
    generation: u32,
    swallowed_down: bool,
}

const BUTTON_SLOT_COUNT: usize = 4; // XButton1, XButton2, Middle, Right

#[derive(Debug, Default)]
pub struct MouseChordProcessor {
    bindings: Vec<MouseShortcutBinding>,
    slots: [ButtonSlot; BUTTON_SLOT_COUNT],
    press_order_counter: u64,
    generation_counter: u32,
    last_mod_wheel_modifiers: u8,
    last_mod_wheel_generation: u32,
    uses_modifiers: bool,
    bypassed: bool,
    deferred_tap_enabled: bool,
}

impl MouseChordProcessor {
    pub const INJECTED_EXTRA_INFO: usize = 0x4D43_4844;
    pub const MAX_HOLD_DURATION_MS: u64 = 10_000;

    pub fn new() -> Self {
        Self::default()
    }

    pub const fn is_deferrable_button(btn: MouseButtonTrigger) -> bool {
        matches!(
            btn,
            MouseButtonTrigger::XButton1 | MouseButtonTrigger::XButton2
        )
    }

    #[inline]
    fn slot_index(btn: MouseButtonTrigger) -> Option<usize> {
        match btn {
            MouseButtonTrigger::XButton1 => Some(0),
            MouseButtonTrigger::XButton2 => Some(1),
            MouseButtonTrigger::Middle => Some(2),
            MouseButtonTrigger::Right => Some(3),
            MouseButtonTrigger::None => None,
        }
    }

    pub fn set_bindings(&mut self, bindings: Vec<MouseShortcutBinding>) {
        self.bindings.clear();
        self.uses_modifiers = false;
        for mut b in bindings {
            if !is_valid_binding(&b) {
                continue;
            }
            b.step_override = b.step_override.clamp(0, 50);
            if b.modifiers != MOUSE_MOD_NONE {
                self.uses_modifiers = true;
            }
            self.bindings.push(b);
        }

        for i in 0..BUTTON_SLOT_COUNT {
            if !self.has_binding_for_button(button_from_slot_index(i)) {
                let keep_swallowed_down = self.slots[i].swallowed_down;
                self.slots[i] = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
        }
    }

    pub fn bindings(&self) -> &[MouseShortcutBinding] {
        &self.bindings
    }

    pub fn has_any_binding(&self) -> bool {
        !self.bindings.is_empty()
    }

    pub fn uses_modifiers(&self) -> bool {
        self.uses_modifiers
    }

    pub fn has_binding_for_button(&self, btn: MouseButtonTrigger) -> bool {
        if btn == MouseButtonTrigger::None {
            return false;
        }
        self.bindings
            .iter()
            .any(|b| b.button == btn && b.target != MouseChordTarget::None)
    }

    pub fn set_bypassed(&mut self, bypassed: bool) {
        self.bypassed = bypassed;
        if self.bypassed {
            for slot in &mut self.slots {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
            self.last_mod_wheel_modifiers = 0;
            self.last_mod_wheel_generation = 0;
        }
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypassed
    }

    pub fn set_deferred_tap_enabled(&mut self, enabled: bool) {
        self.deferred_tap_enabled = enabled;
    }

    pub fn is_deferred_tap_enabled(&self) -> bool {
        self.deferred_tap_enabled
    }

    pub fn reset(&mut self, preserve_swallowed_down: bool) {
        if preserve_swallowed_down {
            for slot in &mut self.slots {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
            }
        } else {
            self.slots = [ButtonSlot::default(); BUTTON_SLOT_COUNT];
        }
        self.last_mod_wheel_modifiers = 0;
        self.last_mod_wheel_generation = 0;
    }

    fn has_matching_binding_for_button_down(&self, btn: MouseButtonTrigger, modifiers: u8) -> bool {
        if btn == MouseButtonTrigger::None {
            return false;
        }
        self.bindings.iter().any(|b| {
            b.button == btn
                && b.target != MouseChordTarget::None
                && (b.modifiers == MOUSE_MOD_NONE || (modifiers & b.modifiers) == b.modifiers)
        })
    }

    fn find_best_binding_for_button_wheel(
        &self,
        btn: MouseButtonTrigger,
        modifiers: u8,
    ) -> Option<&MouseShortcutBinding> {
        if btn == MouseButtonTrigger::None {
            return None;
        }
        let mut best: Option<&MouseShortcutBinding> = None;
        let mut best_spec = -1;
        for b in &self.bindings {
            if b.button != btn || b.target == MouseChordTarget::None {
                continue;
            }
            if b.modifiers != MOUSE_MOD_NONE && (modifiers & b.modifiers) != b.modifiers {
                continue;
            }
            let spec = modifier_specificity(b.modifiers);
            if spec > best_spec {
                best = Some(b);
                best_spec = spec;
            }
        }
        best
    }

    fn find_modifier_only_binding_for_wheel(&self, modifiers: u8) -> Option<&MouseShortcutBinding> {
        if modifiers == MOUSE_MOD_NONE {
            return None;
        }
        self.bindings.iter().find(|b| {
            b.button == MouseButtonTrigger::None
                && b.target != MouseChordTarget::None
                && b.modifiers == modifiers
        })
    }

    pub fn process_event_with_clock(
        &mut self,
        clock: &dyn Clock,
        event_type: MouseChordEventType,
        button: MouseButtonTrigger,
        wheel_delta: i32,
        extra_info: usize,
        modifiers: u8,
    ) -> MouseChordOutput {
        self.process_event(&MouseChordInput {
            event_type,
            button,
            wheel_delta,
            now_ms: clock.now_ms(),
            extra_info,
            modifiers,
        })
    }

    pub fn process_event(&mut self, input: &MouseChordInput) -> MouseChordOutput {
        let mut out = MouseChordOutput::default();

        if input.extra_info == Self::INJECTED_EXTRA_INFO {
            return out;
        }

        if input.event_type == MouseChordEventType::ButtonDown {
            let Some(slot_idx) = Self::slot_index(input.button) else {
                return out;
            };
            if self.bypassed {
                self.slots[slot_idx] = ButtonSlot::default();
                return out;
            }
            if self.slots[slot_idx].state == ChordButtonState::Idle {
                if !self.has_matching_binding_for_button_down(input.button, input.modifiers) {
                    self.slots[slot_idx].swallowed_down = false;
                    return out;
                }
                self.press_order_counter = self.press_order_counter.wrapping_add(1);
                self.generation_counter = self.generation_counter.wrapping_add(1);
                let swallow = self.deferred_tap_enabled && Self::is_deferrable_button(input.button);
                self.slots[slot_idx] = ButtonSlot {
                    state: ChordButtonState::Pending,
                    press_start_ms: input.now_ms,
                    press_order: self.press_order_counter,
                    generation: self.generation_counter,
                    swallowed_down: swallow,
                };
            }
            out.swallow = self.slots[slot_idx].swallowed_down;
            return out;
        }

        if input.event_type == MouseChordEventType::ButtonUp {
            let Some(slot_idx) = Self::slot_index(input.button) else {
                return out;
            };
            if self.slots[slot_idx].state == ChordButtonState::Idle {
                if self.slots[slot_idx].swallowed_down {
                    self.slots[slot_idx].swallowed_down = false;
                    out.swallow = true;
                }
                return out;
            }
            let prev_state = self.slots[slot_idx].state;
            let was_swallowed_down = self.slots[slot_idx].swallowed_down;
            self.slots[slot_idx] = ButtonSlot::default();
            if was_swallowed_down {
                out.swallow = true;
                if prev_state == ChordButtonState::Pending {
                    out.replay_tap = input.button;
                }
            }
            return out;
        }

        // MouseChordEventType::MouseWheel
        if self.bypassed || input.wheel_delta == 0 {
            return out;
        }

        // Check held buttons ordered from most recently pressed to oldest
        let mut held_order = [0usize; BUTTON_SLOT_COUNT];
        let mut held_count = 0usize;
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.state != ChordButtonState::Idle {
                held_order[held_count] = i;
                held_count += 1;
            }
        }
        held_order[..held_count]
            .sort_by(|&a, &b| self.slots[b].press_order.cmp(&self.slots[a].press_order));

        let mut matched: Option<&MouseShortcutBinding> = None;
        let mut matched_slot_idx = 0usize;
        for &slot_idx in &held_order[..held_count] {
            let btn = button_from_slot_index(slot_idx);
            if let Some(candidate) = self.find_best_binding_for_button_wheel(btn, input.modifiers) {
                matched = Some(candidate);
                matched_slot_idx = slot_idx;
                break;
            }
        }

        if let Some(b) = matched {
            let target = b.target;
            let wheel_delta = if b.invert {
                -input.wheel_delta
            } else {
                input.wheel_delta
            };
            let step_override = b.step_override;
            let chord_generation = self.slots[matched_slot_idx].generation;
            for &slot_idx in &held_order[..held_count] {
                let held_slot = &mut self.slots[slot_idx];
                held_slot.press_start_ms = input.now_ms;
                if held_slot.state == ChordButtonState::Pending {
                    held_slot.state = ChordButtonState::ChordActive;
                }
            }
            out.swallow = true;
            out.wheel_target = target;
            out.wheel_delta = wheel_delta;
            out.step_override = step_override;
            out.chord_generation = chord_generation;
            return out;
        }

        // Fallback: modifier-only wheel binding (e.g., Ctrl + Wheel)
        if let Some(mod_matched) = self.find_modifier_only_binding_for_wheel(input.modifiers) {
            let target = mod_matched.target;
            let wheel_delta = if mod_matched.invert {
                -input.wheel_delta
            } else {
                input.wheel_delta
            };
            let step_override = mod_matched.step_override;
            if self.last_mod_wheel_generation == 0
                || self.last_mod_wheel_modifiers != input.modifiers
            {
                self.last_mod_wheel_modifiers = input.modifiers;
                self.generation_counter = self.generation_counter.wrapping_add(1);
                self.last_mod_wheel_generation = self.generation_counter;
            }
            out.swallow = true;
            out.wheel_target = target;
            out.wheel_delta = wheel_delta;
            out.step_override = step_override;
            out.chord_generation = self.last_mod_wheel_generation;
            return out;
        }

        out
    }

    pub fn check_timeout_with_clock(&mut self, clock: &dyn Clock) -> bool {
        self.check_timeout(clock.now_ms())
    }

    pub fn check_timeout(&mut self, now_ms: u64) -> bool {
        let mut timed_out = false;
        for slot in &mut self.slots {
            if slot.state != ChordButtonState::Idle
                && now_ms >= slot.press_start_ms
                && (now_ms - slot.press_start_ms) >= Self::MAX_HOLD_DURATION_MS
            {
                let keep_swallowed_down = slot.swallowed_down;
                *slot = ButtonSlot {
                    swallowed_down: keep_swallowed_down,
                    ..ButtonSlot::default()
                };
                timed_out = true;
            }
        }
        timed_out
    }

    pub fn has_active_hold(&self) -> bool {
        self.slots.iter().any(|s| s.state != ChordButtonState::Idle)
    }

    pub fn get_button_state(&self, btn: MouseButtonTrigger) -> ChordButtonState {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].state)
            .unwrap_or(ChordButtonState::Idle)
    }

    pub fn has_swallowed_down(&self, btn: MouseButtonTrigger) -> bool {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].swallowed_down)
            .unwrap_or(false)
    }

    pub fn get_chord_generation(&self, btn: MouseButtonTrigger) -> u32 {
        Self::slot_index(btn)
            .map(|idx| self.slots[idx].generation)
            .unwrap_or(0)
    }
}
