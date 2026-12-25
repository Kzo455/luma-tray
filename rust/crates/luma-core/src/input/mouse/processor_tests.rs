//! Pure unit tests for `MouseChordProcessor` state machine and `Clock` seam.

use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::types::{
    AppConfig, Clock, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MouseButtonTrigger,
    MouseChordTarget, MouseShortcutBinding,
};

const WD: i32 = 120; // Win32 WHEEL_DELTA

struct FakeClock(AtomicU64);

impl FakeClock {
    fn new(ms: u64) -> Self {
        Self(AtomicU64::new(ms))
    }
    fn advance(&self, delta_ms: u64) {
        self.0.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

fn default_mouse_config() -> AppConfig {
    AppConfig {
        mouse_shortcuts: vec![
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
        ],
        ..AppConfig::default()
    }
}

fn ev(
    event_type: MouseChordEventType,
    button: MouseButtonTrigger,
    wheel_delta: i32,
    now_ms: u64,
    extra_info: usize,
    modifiers: u8,
) -> MouseChordInput {
    MouseChordInput {
        event_type,
        button,
        wheel_delta,
        now_ms,
        extra_info,
        modifiers,
    }
}

#[test]
fn test_passthrough_tap_and_injected() {
    let default_bindings = default_mouse_config().mouse_shortcuts;
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(default_bindings);

    let d1 = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        1000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!d1.swallow);
    assert_eq!(d1.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );
    assert!(proc.has_active_hold());

    let u1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        1050,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u1.swallow);
    assert_eq!(u1.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Idle
    );
    assert!(!proc.has_active_hold());

    let inj_down = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        1060,
        MouseChordProcessor::INJECTED_EXTRA_INFO,
        MOUSE_MOD_NONE,
    ));
    let inj_up = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        1061,
        MouseChordProcessor::INJECTED_EXTRA_INFO,
        MOUSE_MOD_NONE,
    ));
    assert!(!inj_down.swallow);
    assert_eq!(inj_down.replay_tap, MouseButtonTrigger::None);
    assert!(!inj_up.swallow);
    assert!(!proc.has_active_hold());

    let d2 = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton2,
        0,
        1100,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!d2.swallow);
    assert_eq!(d2.replay_tap, MouseButtonTrigger::None);
    let u2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        1120,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u2.swallow);
    assert_eq!(u2.replay_tap, MouseButtonTrigger::None);
}

#[test]
fn test_hold_wheel_and_generations() {
    let default_bindings = default_mouse_config().mouse_shortcuts;
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(default_bindings);

    let d1 = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        2000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!d1.swallow);
    let gen1 = proc.get_chord_generation(MouseButtonTrigger::XButton1);
    assert!(gen1 > 0);

    let w1 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        2020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w1.swallow);
    assert_eq!(w1.wheel_target, MouseChordTarget::Brightness);
    assert_eq!(w1.wheel_delta, WD);
    assert_eq!(w1.chord_generation, gen1);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );

    let u1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        2080,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u1.swallow);
    assert_eq!(u1.replay_tap, MouseButtonTrigger::None);
    assert!(!proc.has_active_hold());

    // Second hold gets a new generation
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        2200,
        0,
        MOUSE_MOD_NONE,
    ));
    let gen2 = proc.get_chord_generation(MouseButtonTrigger::XButton1);
    assert!(gen2 > gen1);
    let w2 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        -40,
        2210,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w2.swallow);
    assert_eq!(w2.wheel_target, MouseChordTarget::Brightness);
    assert_eq!(w2.wheel_delta, -40);
    assert_eq!(w2.chord_generation, gen2);
    proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        2250,
        0,
        MOUSE_MOD_NONE,
    ));

    // X2 controls Volume
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton2,
        0,
        2300,
        0,
        MOUSE_MOD_NONE,
    ));
    let w_vol = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        2310,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w_vol.swallow);
    assert_eq!(w_vol.wheel_target, MouseChordTarget::Volume);
    let u2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        2350,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u2.swallow);
    assert_eq!(u2.replay_tap, MouseButtonTrigger::None);

    // Plain wheel when idle passes through
    let w_idle = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        2400,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!w_idle.swallow);
    assert_eq!(w_idle.wheel_target, MouseChordTarget::None);
}

#[test]
fn test_simultaneous_holds_and_mid_hold_bypass() {
    let default_bindings = default_mouse_config().mouse_shortcuts;
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(default_bindings);

    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        3000,
        0,
        MOUSE_MOD_NONE,
    ));
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton2,
        0,
        3010,
        0,
        MOUSE_MOD_NONE,
    ));
    let w_both = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        3020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w_both.swallow);
    assert_eq!(w_both.wheel_target, MouseChordTarget::Volume);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton2),
        ChordButtonState::ChordActive
    );

    let u2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        3040,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u2.swallow);
    assert_eq!(u2.replay_tap, MouseButtonTrigger::None);

    let w_x1 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        -WD,
        3060,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w_x1.swallow);
    assert_eq!(w_x1.wheel_target, MouseChordTarget::Brightness);

    let u1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        3080,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u1.swallow);
    assert_eq!(u1.replay_tap, MouseButtonTrigger::None);

    // X1 ChordActive, X2 pressed & released without scrolling -> X1 stays ChordActive
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        3100,
        0,
        MOUSE_MOD_NONE,
    ));
    proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        3110,
        0,
        MOUSE_MOD_NONE,
    ));
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton2,
        0,
        3120,
        0,
        MOUSE_MOD_NONE,
    ));
    let u2_tap = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        3130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u2_tap.swallow);
    assert_eq!(u2_tap.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );
    proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        3140,
        0,
        MOUSE_MOD_NONE,
    ));

    // Mid-hold bypass resets cleanly
    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        4000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(proc.has_active_hold());
    proc.set_bypassed(true);
    assert!(!proc.has_active_hold());
    assert!(proc.is_bypassed());
    let up_bypassed = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        4020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!up_bypassed.swallow);
    assert_eq!(up_bypassed.replay_tap, MouseButtonTrigger::None);
    assert!(
        !proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton2,
                0,
                4030,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    assert!(
        !proc
            .process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                WD,
                4040,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    proc.set_bypassed(false);
    assert!(!proc.is_bypassed());
}

#[test]
fn test_max_hold_timeout_with_fake_clock() {
    let default_bindings = default_mouse_config().mouse_shortcuts;
    let clock = FakeClock::new(1000);
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(default_bindings);

    proc.process_event_with_clock(
        &clock,
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        0,
        MOUSE_MOD_NONE,
    );
    clock.advance(4000); // t=5000
    proc.process_event_with_clock(
        &clock,
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton2,
        0,
        0,
        MOUSE_MOD_NONE,
    );

    clock.advance(5999); // t=10999
    assert!(!proc.check_timeout_with_clock(&clock));
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton2),
        ChordButtonState::Pending
    );

    clock.advance(1); // t=11000 (exact 10_000ms boundary for X1)
    assert!(proc.check_timeout_with_clock(&clock));
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Idle
    );
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton2),
        ChordButtonState::Pending
    );

    clock.advance(50); // t=11050
    let late_up = proc.process_event_with_clock(
        &clock,
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        0,
        MOUSE_MOD_NONE,
    );
    assert!(!late_up.swallow);
    assert_eq!(late_up.replay_tap, MouseButtonTrigger::None);

    clock.advance(3949); // t=14999
    assert!(!proc.check_timeout_with_clock(&clock));
    clock.advance(1); // t=15000
    assert!(proc.check_timeout_with_clock(&clock));
    assert!(!proc.has_active_hold());

    // Active wheel scrolling refreshes the 10s inactivity watchdog
    clock.advance(5000); // t=20000
    proc.process_event_with_clock(
        &clock,
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        0,
        MOUSE_MOD_NONE,
    );
    clock.advance(6000); // t=26000
    proc.process_event_with_clock(
        &clock,
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        0,
        MOUSE_MOD_NONE,
    );
    clock.advance(4000); // t=30000
    assert!(!proc.check_timeout_with_clock(&clock));
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );
    clock.advance(5999); // t=35999
    assert!(!proc.check_timeout_with_clock(&clock));
    clock.advance(1); // t=36000
    assert!(proc.check_timeout_with_clock(&clock));
    assert!(!proc.has_active_hold());
}

#[test]
fn test_custom_swapped_bindings_and_modifiers() {
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(vec![
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton1,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Volume,
            step_override: 8,
            invert: true,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton2,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 15,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::Middle,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Volume,
            step_override: 3,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::Right,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 1,
            invert: true,
        },
    ]);

    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        1000,
        0,
        MOUSE_MOD_NONE,
    ));
    let w_swap1 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        1010,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(w_swap1.swallow);
    assert_eq!(w_swap1.wheel_target, MouseChordTarget::Volume);
    assert_eq!(w_swap1.step_override, 8);
    assert_eq!(w_swap1.wheel_delta, -WD);
    proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        1020,
        0,
        MOUSE_MOD_NONE,
    ));

    let md = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::Middle,
        0,
        2000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!md.swallow);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::Middle),
        ChordButtonState::Pending
    );
    let mu = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::Middle,
        0,
        2020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!mu.swallow);
    assert_eq!(mu.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::Middle),
        ChordButtonState::Idle
    );

    proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::Middle,
        0,
        2100,
        0,
        MOUSE_MOD_NONE,
    ));
    let mw = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        2110,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(mw.swallow);
    assert_eq!(mw.wheel_target, MouseChordTarget::Volume);
    assert_eq!(mw.step_override, 3);
    let mu_chord = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::Middle,
        0,
        2120,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!mu_chord.swallow);
    assert_eq!(mu_chord.replay_tap, MouseButtonTrigger::None);

    let rd = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::Right,
        0,
        3000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!rd.swallow);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::Right),
        ChordButtonState::Pending
    );
    let rw = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        3010,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(rw.swallow);
    assert_eq!(rw.wheel_target, MouseChordTarget::Brightness);
    assert_eq!(rw.step_override, 1);
    assert_eq!(rw.wheel_delta, -WD);
    assert!(proc.check_timeout(13010));
    assert!(!proc.has_active_hold());

    // Modifier-only chord & modifier+button specificity
    let mut mod_proc = MouseChordProcessor::new();
    mod_proc.set_bindings(vec![
        MouseShortcutBinding {
            button: MouseButtonTrigger::None,
            modifiers: MOUSE_MOD_CTRL,
            target: MouseChordTarget::Volume,
            step_override: 4,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton1,
            modifiers: MOUSE_MOD_CTRL,
            target: MouseChordTarget::Brightness,
            step_override: 10,
            invert: false,
        },
    ]);
    assert!(mod_proc.uses_modifiers());

    let bare_x1 = mod_proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        4000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!bare_x1.swallow);
    assert!(!mod_proc.has_active_hold());

    let ctrl_wheel = mod_proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        4010,
        0,
        MOUSE_MOD_CTRL,
    ));
    assert!(ctrl_wheel.swallow);
    assert_eq!(ctrl_wheel.wheel_target, MouseChordTarget::Volume);
    assert_eq!(ctrl_wheel.step_override, 4);

    let ctrl_alt_wheel = mod_proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        4020,
        0,
        MOUSE_MOD_CTRL | MOUSE_MOD_ALT,
    ));
    assert!(!ctrl_alt_wheel.swallow);

    let ctrl_x1_down = mod_proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        4030,
        0,
        MOUSE_MOD_CTRL,
    ));
    assert!(!ctrl_x1_down.swallow);
    assert_eq!(
        mod_proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );
    let ctrl_x1_wheel = mod_proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        4040,
        0,
        MOUSE_MOD_CTRL,
    ));
    assert!(ctrl_x1_wheel.swallow);
    assert_eq!(ctrl_x1_wheel.wheel_target, MouseChordTarget::Brightness);
    assert_eq!(ctrl_x1_wheel.step_override, 10);
    mod_proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        4050,
        0,
        MOUSE_MOD_CTRL,
    ));

    mod_proc.set_bindings(Vec::new());
    assert!(!mod_proc.has_any_binding());
    assert!(
        !mod_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                5000,
                0,
                MOUSE_MOD_CTRL
            ))
            .swallow
    );
    assert!(
        !mod_proc
            .process_event(&ev(
                MouseChordEventType::MouseWheel,
                MouseButtonTrigger::None,
                WD,
                5010,
                0,
                MOUSE_MOD_CTRL
            ))
            .swallow
    );
}

#[test]
fn test_deferred_tap_mode_and_swallowed_down_preservation() {
    let default_bindings = default_mouse_config().mouse_shortcuts;
    let mut proc = MouseChordProcessor::new();
    proc.set_bindings(default_bindings);
    proc.set_deferred_tap_enabled(true);
    assert!(proc.is_deferred_tap_enabled());
    assert!(MouseChordProcessor::is_deferrable_button(
        MouseButtonTrigger::XButton1
    ));
    assert!(MouseChordProcessor::is_deferrable_button(
        MouseButtonTrigger::XButton2
    ));
    assert!(!MouseChordProcessor::is_deferrable_button(
        MouseButtonTrigger::Middle
    ));
    assert!(!MouseChordProcessor::is_deferrable_button(
        MouseButtonTrigger::Right
    ));

    // 9a. Tap X1 without scrolling -> swallow DOWN/UP, replay X1
    let d1 = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        1000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(d1.swallow);
    assert_eq!(d1.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );

    let inj_down = proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        1010,
        MouseChordProcessor::INJECTED_EXTRA_INFO,
        MOUSE_MOD_NONE,
    ));
    let inj_up = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        1011,
        MouseChordProcessor::INJECTED_EXTRA_INFO,
        MOUSE_MOD_NONE,
    ));
    assert!(!inj_down.swallow);
    assert_eq!(inj_down.replay_tap, MouseButtonTrigger::None);
    assert!(!inj_up.swallow);
    assert_eq!(inj_up.replay_tap, MouseButtonTrigger::None);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );

    let u1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        1050,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u1.swallow);
    assert_eq!(u1.replay_tap, MouseButtonTrigger::XButton1);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Idle
    );
    assert!(!proc.has_active_hold());

    // 9b. Tap X2 without scrolling
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            1100,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    let u2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        1130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u2.swallow);
    assert_eq!(u2.replay_tap, MouseButtonTrigger::XButton2);
    assert!(!proc.has_active_hold());

    // 9c. Hold X1/X2 + Wheel -> NO replayTap
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            2000,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    let wc1 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        2020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(wc1.swallow);
    assert_eq!(wc1.wheel_target, MouseChordTarget::Brightness);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );
    let uc1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        2080,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(uc1.swallow);
    assert_eq!(uc1.replay_tap, MouseButtonTrigger::None);

    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            2100,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    let wc2 = proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        -WD,
        2120,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(wc2.swallow);
    assert_eq!(wc2.wheel_target, MouseChordTarget::Volume);
    let uc2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        2160,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(uc2.swallow);
    assert_eq!(uc2.replay_tap, MouseButtonTrigger::None);

    // 9d. Middle & Right stay 0ms Pass-Through
    let mut mr_proc = MouseChordProcessor::new();
    mr_proc.set_bindings(vec![
        MouseShortcutBinding {
            button: MouseButtonTrigger::Middle,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 0,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::Right,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Volume,
            step_override: 0,
            invert: false,
        },
    ]);
    mr_proc.set_deferred_tap_enabled(true);
    assert!(
        !mr_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::Middle,
                0,
                3000,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    let mu = mr_proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::Middle,
        0,
        3020,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!mu.swallow);
    assert_eq!(mu.replay_tap, MouseButtonTrigger::None);

    assert!(
        !mr_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::Right,
                0,
                3100,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    let rw = mr_proc.process_event(&ev(
        MouseChordEventType::MouseWheel,
        MouseButtonTrigger::None,
        WD,
        3110,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(rw.swallow);
    assert_eq!(rw.wheel_target, MouseChordTarget::Volume);
    let ru = mr_proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::Right,
        0,
        3130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!ru.swallow);
    assert_eq!(ru.replay_tap, MouseButtonTrigger::None);

    // 9e. 10s timeout preserves swallowedDown
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            4000,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(proc.check_timeout(14000));
    assert!(!proc.has_active_hold());
    assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    let ut = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        14050,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(ut.swallow);
    assert_eq!(ut.replay_tap, MouseButtonTrigger::None);
    assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    let ut2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        14080,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!ut2.swallow);
    assert_eq!(ut2.replay_tap, MouseButtonTrigger::None);

    // Reset(true) preserves swallowedDown
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            4200,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    proc.reset(true);
    assert!(!proc.has_active_hold());
    assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton2));
    let u_reset = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        4250,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_reset.swallow);
    assert_eq!(u_reset.replay_tap, MouseButtonTrigger::None);
    assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton2));

    // Missed ButtonUp after timeout + non-matching ButtonDown clears stale swallowedDown
    let mut mod_timeout_proc = MouseChordProcessor::new();
    mod_timeout_proc.set_bindings(vec![MouseShortcutBinding {
        button: MouseButtonTrigger::XButton1,
        modifiers: MOUSE_MOD_CTRL,
        target: MouseChordTarget::Brightness,
        step_override: 5,
        invert: false,
    }]);
    mod_timeout_proc.set_deferred_tap_enabled(true);
    assert!(
        mod_timeout_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                1000,
                0,
                MOUSE_MOD_CTRL
            ))
            .swallow
    );
    assert!(mod_timeout_proc.check_timeout(11000));
    assert!(mod_timeout_proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    let bare_next_down = mod_timeout_proc.process_event(&ev(
        MouseChordEventType::ButtonDown,
        MouseButtonTrigger::XButton1,
        0,
        12000,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!bare_next_down.swallow);
    assert!(!mod_timeout_proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    assert!(
        !mod_timeout_proc
            .process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                12050,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );

    // 9f. Mid-hold mode switch
    proc.set_deferred_tap_enabled(true);
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            5000,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    proc.set_deferred_tap_enabled(false);
    let u_switch1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        5030,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_switch1.swallow);
    assert_eq!(u_switch1.replay_tap, MouseButtonTrigger::XButton1);

    assert!(
        !proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                5100,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    proc.set_deferred_tap_enabled(true);
    let u_switch2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        5130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(!u_switch2.swallow);
    assert_eq!(u_switch2.replay_tap, MouseButtonTrigger::None);

    // 9g. Simultaneous X1 + X2 in Deferred-Tap mode
    proc.set_deferred_tap_enabled(true);
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            6000,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::MouseWheel,
            MouseButtonTrigger::None,
            WD,
            6010,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            6020,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    let u_x2_tap = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        6030,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_x2_tap.swallow);
    assert_eq!(u_x2_tap.replay_tap, MouseButtonTrigger::XButton2);
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::ChordActive
    );
    let u_x1_done = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        6040,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_x1_done.swallow);
    assert_eq!(u_x1_done.replay_tap, MouseButtonTrigger::None);

    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            6100,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            6110,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::MouseWheel,
            MouseButtonTrigger::None,
            WD,
            6120,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    let ub2 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        6130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(ub2.swallow);
    assert_eq!(ub2.replay_tap, MouseButtonTrigger::None);
    let ub1 = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        6140,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(ub1.swallow);
    assert_eq!(ub1.replay_tap, MouseButtonTrigger::None);

    // 9h. Modifier + Mouse4 (Ctrl + X1)
    let mut mod_defer_proc = MouseChordProcessor::new();
    mod_defer_proc.set_bindings(vec![MouseShortcutBinding {
        button: MouseButtonTrigger::XButton1,
        modifiers: MOUSE_MOD_CTRL,
        target: MouseChordTarget::Brightness,
        step_override: 5,
        invert: false,
    }]);
    mod_defer_proc.set_deferred_tap_enabled(true);
    assert!(
        !mod_defer_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                7000,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    assert!(!mod_defer_proc.has_active_hold());
    assert!(
        mod_defer_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                7100,
                0,
                MOUSE_MOD_CTRL
            ))
            .swallow
    );
    assert!(
        mod_defer_proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                7110,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    assert_eq!(
        mod_defer_proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Pending
    );
    let mod_up = mod_defer_proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        7120,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(mod_up.swallow);
    assert_eq!(mod_up.replay_tap, MouseButtonTrigger::XButton1);

    // 9i. Bypass or clearing bindings mid-hold swallows orphaned ButtonUp cleanly
    proc.set_deferred_tap_enabled(true);
    proc.set_bypassed(false);
    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton1,
            0,
            8000,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    proc.set_bypassed(true);
    assert!(!proc.has_active_hold());
    assert_eq!(
        proc.get_button_state(MouseButtonTrigger::XButton1),
        ChordButtonState::Idle
    );
    assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    let u_orphan_bypass = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton1,
        0,
        8030,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_orphan_bypass.swallow);
    assert_eq!(u_orphan_bypass.replay_tap, MouseButtonTrigger::None);
    assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton1));
    assert!(
        !proc
            .process_event(&ev(
                MouseChordEventType::ButtonDown,
                MouseButtonTrigger::XButton1,
                0,
                8040,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    assert!(
        !proc
            .process_event(&ev(
                MouseChordEventType::ButtonUp,
                MouseButtonTrigger::XButton1,
                0,
                8050,
                0,
                MOUSE_MOD_NONE
            ))
            .swallow
    );
    proc.set_bypassed(false);

    assert!(
        proc.process_event(&ev(
            MouseChordEventType::ButtonDown,
            MouseButtonTrigger::XButton2,
            0,
            8100,
            0,
            MOUSE_MOD_NONE
        ))
        .swallow
    );
    proc.set_bindings(Vec::new());
    assert!(!proc.has_active_hold());
    assert!(proc.has_swallowed_down(MouseButtonTrigger::XButton2));
    let u_orphan_clear = proc.process_event(&ev(
        MouseChordEventType::ButtonUp,
        MouseButtonTrigger::XButton2,
        0,
        8130,
        0,
        MOUSE_MOD_NONE,
    ));
    assert!(u_orphan_clear.swallow);
    assert_eq!(u_orphan_clear.replay_tap, MouseButtonTrigger::None);
    assert!(!proc.has_swallowed_down(MouseButtonTrigger::XButton2));
}
