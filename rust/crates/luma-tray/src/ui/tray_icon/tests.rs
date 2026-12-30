//! Unit tests for tray icon wheel accumulation, explorer class checks, and hover fallback.

use std::cell::RefCell;
use std::rc::Rc;

use luma_platform::msg::WM_APP_TRAY_WHEEL;
use luma_platform::types::AppConfig;
use luma_platform::wide::to_wide_null;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::RAWMOUSE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HC_ACTION, HWND_MESSAGE, MSG, MSLLHOOKSTRUCT,
    PM_REMOVE, PeekMessageW, RI_MOUSE_WHEEL, RegisterClassExW, UnregisterClassW, WHEEL_DELTA,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WNDCLASSEXW,
};
use windows::core::PCWSTR;

use super::{TrayCallbacks, TrayIcon, WheelDeltaAccumulator, make_wparam};

#[test]
fn test_wheel_delta_accumulator() {
    let mut acc = WheelDeltaAccumulator::new();
    assert_eq!(acc.accumulate(0, 5), 0);
    assert_eq!(acc.accumulate(WHEEL_DELTA as i32, 5), 5);
    assert_eq!(acc.remainder(), 0);
    assert_eq!(acc.accumulate(-(WHEEL_DELTA as i32), 5), -5);
    assert_eq!(acc.remainder(), 0);
    assert_eq!(acc.accumulate((WHEEL_DELTA as i32) * 2, 5), 10);
    assert_eq!(acc.remainder(), 0);

    // Precision / high-res wheel accumulation
    assert_eq!(acc.accumulate(40, 5), 0);
    assert_eq!(acc.remainder(), 40);
    assert_eq!(acc.accumulate(40, 5), 0);
    assert_eq!(acc.remainder(), 80);
    assert_eq!(acc.accumulate(40, 5), 5);
    assert_eq!(acc.remainder(), 0);

    // Reversing direction discards stale partial remainder
    assert_eq!(acc.accumulate(80, 5), 0);
    assert_eq!(acc.remainder(), 80);
    assert_eq!(acc.accumulate(-(WHEEL_DELTA as i32), 5), -5);
    assert_eq!(acc.remainder(), 0);

    acc.accumulate(60, 5);
    assert_eq!(acc.remainder(), 60);
    acc.reset();
    assert_eq!(acc.remainder(), 0);
}

#[test]
fn test_is_non_tray_explorer_class() {
    assert!(TrayIcon::is_non_tray_explorer_class("Progman"));
    assert!(TrayIcon::is_non_tray_explorer_class("WorkerW"));
    assert!(TrayIcon::is_non_tray_explorer_class("CabinetWClass"));
    assert!(TrayIcon::is_non_tray_explorer_class("ExploreWClass"));
    assert!(TrayIcon::is_non_tray_explorer_class("#32768"));
    assert!(TrayIcon::is_non_tray_explorer_class("#32770"));
    assert!(TrayIcon::is_non_tray_explorer_class(
        "OperationStatusWindow"
    ));
    assert!(TrayIcon::is_non_tray_explorer_class("TaskListThumbnailWnd"));
    assert!(TrayIcon::is_non_tray_explorer_class(
        "MultitaskingViewFrame"
    ));
    assert!(!TrayIcon::is_non_tray_explorer_class("Shell_TrayWnd"));
    assert!(!TrayIcon::is_non_tray_explorer_class(
        "NotifyIconOverflowWindow"
    ));
    assert!(!TrayIcon::is_non_tray_explorer_class(
        "TopLevelWindowForOverflowXamlIsland"
    ));
    assert!(!TrayIcon::is_non_tray_explorer_class("tooltips_class32"));
}

#[test]
fn test_wheel_message_and_step_clamping() {
    let deltas = Rc::new(RefCell::new(Vec::<i32>::new()));
    let deltas_cb = Rc::clone(&deltas);
    let mut tray = TrayIcon::new();
    tray.callbacks.on_mouse_wheel = Some(Box::new(move |d| {
        deltas_cb.borrow_mut().push(d);
    }));

    assert!(!tray.is_hover_tracking());
    assert!(!tray.should_intercept_wheel_at(POINT { x: 10, y: 10 }));
    assert!(!tray.handle_timer(WPARAM(9999)));
    assert!(tray.handle_timer(WPARAM(TrayIcon::HOVER_CHECK_TIMER_ID)));

    let notch_up = make_wparam(0, WHEEL_DELTA as u16);
    let notch_down = make_wparam(0, (-(WHEEL_DELTA as i32)) as i16 as u16);
    tray.handle_wheel_message(notch_up, 0);
    tray.handle_wheel_message(notch_down, 0);
    tray.handle_wheel_message(make_wparam(0, 40), 0);
    tray.handle_wheel_message(make_wparam(0, 80), 0);
    tray.set_wheel_step(10);
    tray.handle_wheel_message(notch_up, 0);
    tray.handle_wheel_message(notch_up, 3);
    tray.set_wheel_step(5);

    assert_eq!(*deltas.borrow(), vec![5, -5, 5, 10, 3]);
}

#[test]
fn test_tray_hover_hook_and_raw_mouse_fallback() {
    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: Forwarding all messages to `DefWindowProcW`.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    // SAFETY: Retrieves the current test executable's module handle.
    let h_inst = HINSTANCE(unsafe { GetModuleHandleW(None) }.unwrap().0);
    let cls = to_wide_null("LumaTray_TestTrayHost_Rs");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(test_wnd_proc),
        hInstance: h_inst,
        lpszClassName: PCWSTR(cls.as_ptr()),
        ..Default::default()
    };
    // SAFETY: `cls` is a null-terminated UTF-16 string alive for the call.
    unsafe { RegisterClassExW(&wc) };
    // SAFETY: Creates a message-only test window destroyed before function exit.
    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(cls.as_ptr()),
            PCWSTR::null(),
            Default::default(),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(h_inst),
            None,
        )
    }
    .unwrap();

    let wheel_deltas = Rc::new(RefCell::new(Vec::<i32>::new()));
    let block_zone = Rc::new(RefCell::new(false));
    let startup_queries = Rc::new(RefCell::new(0i32));

    let wd = Rc::clone(&wheel_deltas);
    let bz = Rc::clone(&block_zone);
    let sq = Rc::clone(&startup_queries);

    let mut tray = TrayIcon::new();
    let cb = TrayCallbacks {
        on_mouse_wheel: Some(Box::new(move |d| wd.borrow_mut().push(d))),
        can_intercept_wheel_at: Some(Box::new(move |pt| {
            !(*bz.borrow() && pt.x == 115 && pt.y == 115)
        })),
        is_startup_enabled: Some(Box::new(move || {
            *sq.borrow_mut() += 1;
            false
        })),
        ..Default::default()
    };
    tray.initialize(h_inst, hwnd, cb);

    let cfg = AppConfig::default();
    assert!(tray.handle_tray_message(WPARAM(0), LPARAM(WM_MOUSEMOVE as isize), &cfg, false));
    assert_eq!(*startup_queries.borrow(), 0);
    assert!(!tray.handle_raw_input(LPARAM(0)));

    let icon_rect = RECT {
        left: 100,
        top: 100,
        right: 132,
        bottom: 132,
    };
    assert!(tray.activate_hover_for_test(icon_rect, false));
    assert!(tray.is_hover_tracking());
    assert!(tray.should_intercept_wheel_at(POINT { x: 110, y: 110 }));
    assert!(!tray.should_intercept_wheel_at(POINT { x: 132, y: 110 }));
    assert!(!tray.should_intercept_wheel_at(POINT { x: 99, y: 110 }));

    *block_zone.borrow_mut() = true;
    assert!(!tray.should_intercept_wheel_at(POINT { x: 115, y: 115 }));
    *block_zone.borrow_mut() = false;

    let ms_in = MSLLHOOKSTRUCT {
        pt: POINT { x: 110, y: 110 },
        mouseData: WHEEL_DELTA << 16,
        ..Default::default()
    };
    assert!(tray.handle_low_level_mouse_event(
        HC_ACTION as i32,
        WPARAM(WM_MOUSEWHEEL as usize),
        &ms_in
    ));

    let ms_out = MSLLHOOKSTRUCT {
        pt: POINT { x: 200, y: 200 },
        mouseData: WHEEL_DELTA << 16,
        ..Default::default()
    };
    assert!(!tray.handle_low_level_mouse_event(
        HC_ACTION as i32,
        WPARAM(WM_MOUSEWHEEL as usize),
        &ms_out
    ));

    let mut msg = MSG::default();
    // SAFETY: `msg` is valid writable memory; drains messages posted to the test window.
    while unsafe { PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE) }.as_bool() {
        if msg.message == WM_APP_TRAY_WHEEL {
            tray.handle_wheel_message(msg.wParam, 0);
        }
    }
    assert_eq!(*wheel_deltas.borrow(), vec![5]);

    // Raw mouse fallback no-double-step checks
    wheel_deltas.borrow_mut().clear();
    let mut rm_up = RAWMOUSE::default();
    rm_up.Anonymous.Anonymous.usButtonFlags = RI_MOUSE_WHEEL as u16;
    rm_up.Anonymous.Anonymous.usButtonData = WHEEL_DELTA as u16;
    assert!(!tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, false, false));
    assert!(wheel_deltas.borrow().is_empty());
    assert!(tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, true, false));
    assert_eq!(*wheel_deltas.borrow(), vec![5]);

    tray.disable_hover_hook_for_test();
    assert!(!tray.has_hover_hook());
    assert!(tray.handle_raw_mouse_data(&rm_up, POINT { x: 110, y: 110 }, false, false));
    assert_eq!(*wheel_deltas.borrow(), vec![5, 5]);

    tray.shutdown();
    assert!(!tray.is_hover_tracking());
    assert!(!tray.has_hover_hook());
    assert!(!tray.is_raw_mouse_sink_active());

    // SAFETY: Destroying the test window and unregistering its class before returning.
    unsafe {
        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(PCWSTR(cls.as_ptr()), Some(h_inst));
    }
}

#[test]
fn test_format_monitors_tooltip() {
    assert_eq!(super::format_monitors_tooltip(&[]), "LumaTray (0 displays)");
    let mons = vec![
        super::TrayMonitorSummary {
            id: "A".into(),
            name: "24B36XE".into(),
            brightness: 70,
            is_internal: false,
            locked: false,
        },
        super::TrayMonitorSummary {
            id: "B".into(),
            name: "RTK2555".into(),
            brightness: 120,
            is_internal: false,
            locked: true,
        },
    ];
    assert_eq!(
        super::format_monitors_tooltip(&mons),
        "LumaTray\n24B36XE: 70%\nRTK2555: 100% (Locked)"
    );
}
