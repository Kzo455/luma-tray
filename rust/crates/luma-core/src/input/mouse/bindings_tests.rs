//! Pure unit tests for mouse binding helpers, foreground mode evaluation,
//! QPC latency record formatting, and `FixedTraceBuffer`.

use super::*;
use crate::types::{
    AppConfig, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MouseButtonMode,
    MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding,
};

const WD: i32 = 120; // Win32 WHEEL_DELTA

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

#[test]
fn test_ui_binding_manipulation_helpers() {
    let mut cfg = default_mouse_config();

    assign_target_button(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Volume,
        MouseButtonTrigger::XButton1,
    );
    let b_bright =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap();
    let b_vol =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume).unwrap();
    assert_eq!(b_bright.button, MouseButtonTrigger::XButton2);
    assert_eq!(b_vol.button, MouseButtonTrigger::XButton1);

    swap_target_bindings(&mut cfg.mouse_shortcuts);
    assert_eq!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap()
            .button,
        MouseButtonTrigger::XButton1
    );
    assert_eq!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume)
            .unwrap()
            .button,
        MouseButtonTrigger::XButton2
    );

    assign_target_button(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MouseButtonTrigger::None,
    );
    assert!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .is_none()
    );
    assign_target_button(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MouseButtonTrigger::XButton2,
    );
    assert_eq!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap()
            .button,
        MouseButtonTrigger::XButton2
    );
    assert!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume).is_none()
    );

    toggle_target_invert(&mut cfg.mouse_shortcuts, MouseChordTarget::Brightness);
    assert!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap()
            .invert
    );

    cfg.mouse_shortcuts[0].step_override = 12;
    assert_eq!(
        get_effective_target_step(&cfg, MouseChordTarget::Brightness),
        12
    );
    set_target_step(&mut cfg, MouseChordTarget::Brightness, 80);
    assert_eq!(cfg.mouse_brightness_step, 50);
    assert_eq!(
        get_effective_target_step(&cfg, MouseChordTarget::Brightness),
        50
    );
    set_target_step(&mut cfg, MouseChordTarget::Volume, 0);
    assert_eq!(cfg.mouse_volume_step, 1);
    assert_eq!(get_effective_target_step(&cfg, MouseChordTarget::Volume), 1);

    cfg.mouse_shortcuts = vec![
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton1,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 12,
            invert: true,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::None,
            modifiers: MOUSE_MOD_CTRL,
            target: MouseChordTarget::Brightness,
            step_override: 3,
            invert: false,
        },
        MouseShortcutBinding {
            button: MouseButtonTrigger::XButton2,
            modifiers: MOUSE_MOD_CTRL,
            target: MouseChordTarget::Volume,
            step_override: 4,
            invert: false,
        },
    ];
    set_target_step(&mut cfg, MouseChordTarget::Brightness, 10);
    assert_eq!(cfg.mouse_brightness_step, 10);
    assert_eq!(cfg.mouse_shortcuts[0].step_override, 0);
    assert_eq!(cfg.mouse_shortcuts[1].step_override, 3);

    assign_target_button(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Volume,
        MouseButtonTrigger::XButton1,
    );
    assert_eq!(cfg.mouse_shortcuts.len(), 3);
    let b_primary_bright =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap();
    let b_primary_vol =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume).unwrap();
    assert_eq!(b_primary_vol.button, MouseButtonTrigger::XButton1);
    assert_eq!(b_primary_vol.modifiers, MOUSE_MOD_NONE);
    assert_eq!(b_primary_vol.step_override, 4);
    assert_eq!(b_primary_bright.button, MouseButtonTrigger::XButton2);
    assert_eq!(b_primary_bright.modifiers, MOUSE_MOD_CTRL);
    assert!(b_primary_bright.invert);

    cfg.mouse_shortcuts.clear();
    toggle_target_modifier(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MOUSE_MOD_CTRL,
    );
    let b_bright =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap();
    assert_eq!(b_bright.button, MouseButtonTrigger::None);
    assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

    set_target_button_keep_modifiers(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MouseButtonTrigger::XButton1,
    );
    let b_bright =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap();
    assert_eq!(b_bright.button, MouseButtonTrigger::XButton1);
    assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

    set_target_button_keep_modifiers(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MouseButtonTrigger::None,
    );
    let b_bright =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .unwrap();
    assert_eq!(b_bright.button, MouseButtonTrigger::None);
    assert_eq!(b_bright.modifiers, MOUSE_MOD_CTRL);

    toggle_target_modifier(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Brightness,
        MOUSE_MOD_CTRL,
    );
    assert!(
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness)
            .is_none()
    );

    set_target_button_keep_modifiers(
        &mut cfg.mouse_shortcuts,
        MouseChordTarget::Volume,
        MouseButtonTrigger::None,
    );
    let b_vol =
        find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume).unwrap();
    assert_eq!(b_vol.button, MouseButtonTrigger::None);
    assert_eq!(b_vol.modifiers, MOUSE_MOD_CTRL);

    // Bit-packing roundtrip for WM_APP_MOUSE_CHORD_WHEEL
    let packed_target_step = makeword(MouseChordTarget::Volume as u8, 17);
    let wp = makewparam(packed_target_step, ((-WD) as i16) as u16);
    let lp: isize = 42;
    let unpacked_target_step = (wp & 0xFFFF) as u16;
    assert_eq!(
        (unpacked_target_step & 0xFF) as u8,
        MouseChordTarget::Volume as u8
    );
    assert_eq!((unpacked_target_step >> 8) as i32, 17);
    assert_eq!(((wp >> 16) as u16) as i16 as i32, -WD);
    assert_eq!(lp as u32, 42);

    assert_eq!(
        format_mouse_trigger_display(&MouseShortcutBinding {
            button: MouseButtonTrigger::XButton1,
            modifiers: MOUSE_MOD_NONE,
            target: MouseChordTarget::Brightness,
            step_override: 0,
            invert: false,
        }),
        "Mouse 4"
    );
    assert_eq!(
        format_mouse_trigger_display(&MouseShortcutBinding {
            button: MouseButtonTrigger::None,
            modifiers: MOUSE_MOD_CTRL | MOUSE_MOD_SHIFT,
            target: MouseChordTarget::Volume,
            step_override: 0,
            invert: false,
        }),
        "Ctrl + Shift + Wheel"
    );
}

#[test]
fn test_excluded_processes_and_foreground_mode() {
    let excluded = vec!["discord.exe".to_string(), r"C:\Games\cs2.exe".to_string()];
    assert!(is_process_path_excluded(
        r"C:\Users\Test\AppData\Local\Discord\app-1.0\Discord.exe",
        &excluded
    ));
    assert!(is_process_path_excluded(r"c:\games\cs2.exe", &excluded));
    assert!(!is_process_path_excluded(r"C:\Other\cs2.exe", &excluded));
    assert!(!is_process_path_excluded(
        r"C:\Windows\System32\cs.exe",
        &excluded
    ));
    assert!(!is_process_path_excluded(
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        &excluded
    ));
    assert!(!is_process_path_excluded("", &excluded));
    assert!(!is_process_path_excluded(r"C:\Discord.exe", &[]));

    let excl = vec!["discord.exe".to_string()];
    let pass = vec!["valorant.exe".to_string(), r"C:\Games\cs2.exe".to_string()];

    let d_desktop = evaluate_foreground_mouse_mode(
        MouseButtonMode::Auto,
        true,
        r"C:\Program Files\Google\Chrome\chrome.exe",
        &excl,
        &pass,
        false,
    );
    assert!(!d_desktop.bypassed && d_desktop.deferred_tap);

    let d_fullscreen = evaluate_foreground_mouse_mode(
        MouseButtonMode::Auto,
        true,
        r"C:\Games\Cyberpunk2077.exe",
        &excl,
        &pass,
        true,
    );
    assert!(!d_fullscreen.bypassed && !d_fullscreen.deferred_tap);

    let d_borderless = evaluate_foreground_mouse_mode(
        MouseButtonMode::Auto,
        true,
        r"C:\Riot Games\VALORANT\live\valorant.exe",
        &excl,
        &pass,
        false,
    );
    assert!(!d_borderless.bypassed && !d_borderless.deferred_tap);

    let d_excluded = evaluate_foreground_mouse_mode(
        MouseButtonMode::Auto,
        true,
        r"C:\Users\Test\Discord.exe",
        &excl,
        &pass,
        false,
    );
    assert!(d_excluded.bypassed && !d_excluded.deferred_tap);

    let d_always_defer_game = evaluate_foreground_mouse_mode(
        MouseButtonMode::AlwaysDefer,
        true,
        r"C:\Riot Games\VALORANT\live\valorant.exe",
        &excl,
        &pass,
        true,
    );
    assert!(!d_always_defer_game.bypassed && d_always_defer_game.deferred_tap);

    let d_always_defer_excl = evaluate_foreground_mouse_mode(
        MouseButtonMode::AlwaysDefer,
        true,
        r"C:\Users\Test\Discord.exe",
        &excl,
        &pass,
        false,
    );
    assert!(d_always_defer_excl.bypassed && !d_always_defer_excl.deferred_tap);

    let d_always_pt = evaluate_foreground_mouse_mode(
        MouseButtonMode::AlwaysPassThrough,
        true,
        r"C:\Program Files\Google\Chrome\chrome.exe",
        &excl,
        &pass,
        false,
    );
    assert!(!d_always_pt.bypassed && !d_always_pt.deferred_tap);

    let d_no_bind = evaluate_foreground_mouse_mode(
        MouseButtonMode::AlwaysDefer,
        false,
        r"C:\Users\Test\Discord.exe",
        &excl,
        &pass,
        false,
    );
    assert!(!d_no_bind.bypassed && !d_no_bind.deferred_tap);
}

#[test]
fn test_format_mouse_tap_latency_record_math() {
    let rec = MouseTapLatencyRecord {
        button: MouseButtonTrigger::XButton1,
        configured_mode: MouseButtonMode::Auto,
        deferred_tap: true,
        swallowed_down: true,
        swallowed_up: true,
        replayed: true,
        down_tick64: 1000,
        up_tick64: 1125,
        down_queue_lag_ms: 1,
        up_queue_lag_ms: 2,
        qpc_freq: 10_000_000,
        qpc_down_enter: 10_000,
        qpc_down_refresh_end: 15_000,
        qpc_down_exit: 16_000,
        qpc_up_enter: 20_000,
        qpc_up_post_replay: 21_000,
        qpc_up_exit: 21_500,
        qpc_replay_enter: 23_000,
        qpc_send_input_start: 23_100,
        qpc_inj_down_enter: 24_000,
        qpc_inj_down_exit: 24_500,
        qpc_inj_up_enter: 25_000,
        qpc_inj_up_exit: 26_000,
        qpc_send_input_end: 26_100,
        send_input_sent: 2,
        inj_fallback_matched: true,
        ..MouseTapLatencyRecord::default()
    };
    let line = format_mouse_tap_latency_record(&rec);
    assert!(line.contains("btn=XButton1"));
    assert!(line.contains("hold_ms=125"));
    assert!(line.contains("refresh_fg_us=500"));
    assert!(line.contains("post_to_replay_us=200"));
    assert!(line.contains("sendinput_us=300"));
    assert!(line.contains("send_to_inj_down_us=140"));
    assert!(line.contains("send_to_inj_up_us=290"));
    assert!(line.contains("release_to_inj_up_us=600"));
    assert!(line.contains("sent=2"));
    assert!(line.contains("inj_fallback=1"));
    assert!(line.contains("raw_up_to_inj_up_ms=2.600"));
}

#[test]
fn test_fixed_trace_buffer_drop_oldest_and_remove() {
    let mut buf: FixedTraceBuffer<3> = FixedTraceBuffer::new();
    for id in 1..=4u64 {
        buf.push_drop_oldest(MouseTapLatencyRecord {
            trace_id: id,
            ..Default::default()
        });
    }
    assert_eq!(buf.len(), 3);
    assert_eq!(
        buf.as_slice()
            .iter()
            .map(|r| r.trace_id)
            .collect::<Vec<_>>(),
        vec![2, 3, 4]
    );
    let mid = buf.remove(1);
    assert_eq!(mid.trace_id, 3);
    assert_eq!(
        buf.as_slice()
            .iter()
            .map(|r| r.trace_id)
            .collect::<Vec<_>>(),
        vec![2, 4]
    );
    let mut drained = Vec::new();
    buf.drain_into(&mut drained);
    assert!(buf.is_empty());
    assert_eq!(
        drained.iter().map(|r| r.trace_id).collect::<Vec<_>>(),
        vec![2, 4]
    );
}
