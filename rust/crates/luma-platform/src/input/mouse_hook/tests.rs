//! Win32 integration tests for `GlobalMouseHook`.

use super::*;
use crate::types::MouseShortcutBinding;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
    RegisterClassExW, UnregisterClassW, WNDCLASSEXW,
};
use windows::core::w;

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

static TEST_HOOK_PTR: AtomicPtr<GlobalMouseHook> = AtomicPtr::new(ptr::null_mut());

#[test]
fn test_unified_global_mouse_hook_part() {
    // SAFETY: `GetModuleHandleW(None)` returns the current test binary module handle.
    let h_inst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = w!("LumaTray_TestUnifiedHookHost_Rust");
    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: Forwarding to `DefWindowProcW` is standard default message handling.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(test_wnd_proc),
        hInstance: h_inst.into(),
        lpszClassName: class_name,
        ..WNDCLASSEXW::default()
    };
    // SAFETY: `wc` is a valid initialized `WNDCLASSEXW` pointing to a static class name.
    unsafe {
        RegisterClassExW(&wc);
    }
    // SAFETY: Creating a message-only window for the registered test class.
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            class_name,
            w!(""),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(h_inst.into()),
            None,
        )
        .unwrap()
    };
    assert!(!hwnd.is_invalid());

    let mut mouse_hook = GlobalMouseHook::new();
    let mut cfg = default_mouse_config();
    assert!(mouse_hook.initialize(hwnd, &cfg, Box::new(|_, _, _| false)));
    assert!(mouse_hook.is_hook_active());
    assert!(!mouse_hook.has_active_hold());
    assert!(!mouse_hook.handle_timer(WPARAM(9999), 1000));
    assert!(mouse_hook.handle_timer(WPARAM(GlobalMouseHook::WATCHDOG_TIMER_ID), 1000));

    // Exercise MouseButtonMode config updates & safe HandleReplayMessage(None)
    cfg.mouse_button_mode = MouseButtonMode::AlwaysDefer;
    cfg.mouse_excluded_processes = vec!["discord.exe".to_string()];
    cfg.mouse_passthrough_processes = vec!["valorant.exe".to_string()];
    mouse_hook.update_config(&cfg);
    assert!(mouse_hook.is_hook_active());
    cfg.mouse_button_mode = MouseButtonMode::AlwaysPassThrough;
    mouse_hook.update_config(&cfg);
    assert!(mouse_hook.is_hook_active());
    cfg.mouse_button_mode = MouseButtonMode::Auto;
    mouse_hook.update_config(&cfg);
    assert!(mouse_hook.is_hook_active());
    mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::None as usize));
    mouse_hook.flush_latency_logs();

    // Verify INJECTED_EXTRA_INFO fits in 32 bits
    const { assert!(MouseChordProcessor::INJECTED_EXTRA_INFO <= 0xFFFF_FFFF) };

    // Regression: HandleReplayMessage synchronous LowLevelMouseProc dispatch & partial/failed SendInput
    {
        TEST_HOOK_PTR.store(&mut mouse_hook, Ordering::SeqCst);

        cfg.mouse_button_mode = MouseButtonMode::AlwaysDefer;
        cfg.mouse_latency_log = true;
        mouse_hook.update_config(&cfg);

        let trigger_tap = |hook: &mut GlobalMouseHook, btn: MouseButtonTrigger| {
            let x_btn = if btn == MouseButtonTrigger::XButton1 {
                XBUTTON1
            } else {
                XBUTTON2
            };
            // SAFETY: `GetTickCount` has no preconditions.
            let now = unsafe { GetTickCount() };
            let ms_down = MSLLHOOKSTRUCT {
                mouseData: (x_btn as u32) << 16,
                time: now,
                ..MSLLHOOKSTRUCT::default()
            };
            assert!(
                hook.dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &ms_down)
            );
            let ms_up = MSLLHOOKSTRUCT {
                mouseData: (x_btn as u32) << 16,
                time: now,
                ..MSLLHOOKSTRUCT::default()
            };
            assert!(hook.dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONUP as usize), &ms_up));
        };

        // Case A: sent == 2 with synchronous LowLevelMouseProc removing from pending_replay_traces
        fn replay_case_a(btn: MouseButtonTrigger) -> u32 {
            let ptr = TEST_HOOK_PTR.load(Ordering::SeqCst);
            let x_btn = if btn == MouseButtonTrigger::XButton1 {
                XBUTTON1
            } else {
                XBUTTON2
            };
            let inj_down = MSLLHOOKSTRUCT {
                flags: LLMHF_INJECTED,
                mouseData: (x_btn as u32) << 16,
                dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                ..MSLLHOOKSTRUCT::default()
            };
            let inj_up = MSLLHOOKSTRUCT {
                flags: LLMHF_INJECTED,
                mouseData: (x_btn as u32) << 16,
                dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                ..MSLLHOOKSTRUCT::default()
            };
            // SAFETY: `TEST_HOOK_PTR` points to the live `mouse_hook` local on this thread.
            unsafe {
                (*ptr)
                    .dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &inj_down);
                (*ptr).dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONUP as usize), &inj_up);
            }
            2
        }
        mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_a));
        trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
        mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
        assert_eq!(
            mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert_eq!(
            mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert!(!mouse_hook.completed_latency_logs_for_test().is_empty());
        let rec = mouse_hook.completed_latency_logs_for_test().last().unwrap();
        assert_eq!(rec.send_input_sent, 2);
        assert!(rec.qpc_send_input_end >= rec.qpc_inj_up_exit);
        assert!(rec.qpc_inj_down_exit > 0);
        assert!(rec.qpc_inj_up_exit > 0);

        // Case B: sent == 0
        fn replay_case_b(_: MouseButtonTrigger) -> u32 {
            0
        }
        mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_b));
        let before_zero = mouse_hook.completed_latency_logs_for_test().len();
        trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
        mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
        assert_eq!(
            mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert_eq!(
            mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert_eq!(
            mouse_hook.completed_latency_logs_for_test().len(),
            before_zero + 1
        );
        assert_eq!(
            mouse_hook
                .completed_latency_logs_for_test()
                .last()
                .unwrap()
                .send_input_sent,
            0
        );

        // Case C: sent == 1
        fn replay_case_c(btn: MouseButtonTrigger) -> u32 {
            let ptr = TEST_HOOK_PTR.load(Ordering::SeqCst);
            let x_btn = if btn == MouseButtonTrigger::XButton1 {
                XBUTTON1
            } else {
                XBUTTON2
            };
            let inj_down = MSLLHOOKSTRUCT {
                flags: LLMHF_INJECTED,
                mouseData: (x_btn as u32) << 16,
                dwExtraInfo: MouseChordProcessor::INJECTED_EXTRA_INFO,
                ..MSLLHOOKSTRUCT::default()
            };
            // SAFETY: `TEST_HOOK_PTR` points to the live `mouse_hook` local on this thread.
            unsafe {
                (*ptr)
                    .dispatch_low_level_mouse_for_test(WPARAM(WM_XBUTTONDOWN as usize), &inj_down);
            }
            1
        }
        mouse_hook.set_replay_tap_fn_for_test(Some(replay_case_c));
        let before_one = mouse_hook.completed_latency_logs_for_test().len();
        trigger_tap(&mut mouse_hook, MouseButtonTrigger::XButton1);
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 1);
        mouse_hook.handle_replay_message(WPARAM(MouseButtonTrigger::XButton1 as usize));
        assert_eq!(mouse_hook.pending_replay_trace_count_for_test(), 0);
        assert_eq!(
            mouse_hook.pending_guard_down_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert_eq!(
            mouse_hook.pending_guard_up_for_test(MouseButtonTrigger::XButton1),
            0
        );
        assert_eq!(
            mouse_hook.completed_latency_logs_for_test().len(),
            before_one + 1
        );
        assert_eq!(
            mouse_hook
                .completed_latency_logs_for_test()
                .last()
                .unwrap()
                .send_input_sent,
            1
        );

        mouse_hook.set_replay_tap_fn_for_test(None);
        let mut msg = MSG::default();
        // SAFETY: Draining queued test messages for our own message-only window.
        unsafe { while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {} }
        TEST_HOOK_PTR.store(ptr::null_mut(), Ordering::SeqCst);
    }

    // Disable latency log before shutdown so tests do not write to %APPDATA%
    cfg.mouse_latency_log = false;
    mouse_hook.update_config(&cfg);

    // Disabling all mouse shortcuts unhooks when tray hover is not requested
    assert!(mouse_hook.set_tray_hover_hook_needed(true));
    cfg.mouse_shortcuts.clear();
    mouse_hook.update_config(&cfg);
    assert!(mouse_hook.is_hook_active()); // still hovering
    assert!(!mouse_hook.set_tray_hover_hook_needed(false));
    assert!(!mouse_hook.is_hook_active()); // hover stopped -> unhooked

    mouse_hook.shutdown();
    assert!(!mouse_hook.is_hook_active());

    // SAFETY: `hwnd` and `class_name` were created above and are destroyed once.
    unsafe {
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(class_name, Some(h_inst.into()));
    }
}
