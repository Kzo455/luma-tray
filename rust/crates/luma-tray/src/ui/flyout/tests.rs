use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use luma_platform::types::BackendType;
use windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTOPRIMARY;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemServices::MK_LBUTTON;
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW, WHEEL_DELTA};

fn make_wparam(lo: u16, hi: u16) -> WPARAM {
    WPARAM(((hi as usize) << 16) | (lo as usize))
}

fn make_lparam(lo: i32, hi: i32) -> LPARAM {
    LPARAM((((hi as u16) as isize) << 16) | ((lo as u16) as isize))
}

fn make_test_monitors(b_int: i32, b_ddc: i32, b_hdr: i32) -> Vec<MonitorInfo> {
    vec![
        MonitorInfo {
            id: "INTERNAL".to_string(),
            name: "Built-in Display".to_string(),
            backend: BackendType::Wmi,
            brightness: b_int,
            supports_brightness: true,
            is_internal: true,
            ..Default::default()
        },
        MonitorInfo {
            id: "EXT_DDC".to_string(),
            name: "External DDC".to_string(),
            backend: BackendType::DdcCi,
            brightness: b_ddc,
            supports_brightness: true,
            ..Default::default()
        },
        MonitorInfo {
            id: "EXT_HDR".to_string(),
            name: "External HDR".to_string(),
            backend: BackendType::SdrWhiteLevel,
            brightness: b_hdr,
            supports_brightness: true,
            ..Default::default()
        },
    ]
}

/// Port of `TestFlyoutWindowDpiAndLayout` from `tests/test_main.cpp`.
#[test]
fn test_flyout_window_dpi_and_layout() {
    // SAFETY: Balanced COM apartment init/uninit for this test thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    // SAFETY: Current module handle is always valid.
    let h_inst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };

    let last_mon_id = Rc::new(RefCell::new(String::new()));
    let last_brightness = Rc::new(RefCell::new(-1i32));

    let cb_id = Rc::clone(&last_mon_id);
    let cb_val = Rc::clone(&last_brightness);
    let callbacks = FlyoutCallbacks {
        on_set_monitor_brightness: Some(Box::new(move |id: &str, val: i32| {
            *cb_id.borrow_mut() = id.to_string();
            *cb_val.borrow_mut() = val;
        })),
        ..Default::default()
    };

    let mut flyout = FlyoutWindow::new();
    assert!(flyout.initialize(h_inst, callbacks, None, None));
    assert!(!flyout.hwnd().is_invalid());

    let cfg = AppConfig {
        mouse_brightness_step: 12,
        ..Default::default()
    };
    flyout.update_data(&make_test_monitors(50, 60, 70), &cfg);

    let mut rc_before = RECT::default();
    // SAFETY: Valid window handle and writable `RECT`.
    unsafe {
        assert!(GetWindowRect(flyout.hwnd(), &mut rc_before).is_ok());
    }
    let base_dpi = flyout.dpi();
    assert!(base_dpi >= 96);
    let expected_base_w = (360.0f32 * (base_dpi as f32 / 96.0)).round() as i32;
    assert_eq!(rc_before.right - rc_before.left, expected_base_w);

    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Monitor lookup with initialized `MONITORINFO.cbSize`.
    unsafe {
        let h_mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        assert!(GetMonitorInfoW(h_mon, &mut mi).as_bool());
    }
    let anchor = RECT {
        left: mi.rcWork.right - 40,
        top: mi.rcWork.bottom - 20,
        right: mi.rcWork.right - 10,
        bottom: mi.rcWork.bottom,
    };
    flyout.show_near_anchor(Some(&anchor));
    assert!(flyout.is_visible());

    let test_dpi: u16 = 144;
    // SAFETY: Sending synchronous test message to our live flyout HWND.
    unsafe {
        SendMessageW(
            flyout.hwnd(),
            WM_DPICHANGED,
            Some(make_wparam(test_dpi, test_dpi)),
            Some(LPARAM(0)),
        );
    }
    assert_eq!(flyout.dpi(), test_dpi as u32);

    let mut rc_scaled = RECT::default();
    // SAFETY: Valid window handle and writable `RECT`.
    unsafe {
        assert!(GetWindowRect(flyout.hwnd(), &mut rc_scaled).is_ok());
    }
    assert_eq!(rc_scaled.right - rc_scaled.left, 540);
    assert!(rc_scaled.right <= mi.rcWork.right);
    assert!(rc_scaled.bottom <= mi.rcWork.bottom);

    // Wheel over first monitor row respects configured mouse_brightness_step (12)
    let wheel_x = (rc_scaled.left + rc_scaled.right) / 2;
    let wheel_y = rc_scaled.top + (75.0f32 * (test_dpi as f32 / 96.0)).round() as i32;
    // SAFETY: Sending synchronous test message to our live flyout HWND.
    unsafe {
        SendMessageW(
            flyout.hwnd(),
            WM_MOUSEWHEEL,
            Some(make_wparam(0, WHEEL_DELTA as u16)),
            Some(make_lparam(wheel_x, wheel_y)),
        );
    }
    assert_eq!(*last_mon_id.borrow(), "INTERNAL");
    assert_eq!(*last_brightness.borrow(), 62);

    // Empty monitors list updates layout without crashing
    flyout.update_data(&[], &cfg);
    assert!(flyout.is_visible());

    // Regression: mid-drag monitor reordering/removal preserves dragged monitor ID and never leaks SetCapture
    {
        let three_mons = make_test_monitors(50, 60, 70);
        flyout.update_data(&three_mons, &cfg);
        let drag_scale = flyout.dpi() as f32 / 96.0;
        let row1_center_y = (52.0f32 + 72.0 + 46.0) * drag_scale;
        let mid_slider_x = 190.0f32 * drag_scale;
        // SAFETY: Sending synchronous test message to our live flyout HWND.
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_LBUTTONDOWN,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(make_lparam(
                    mid_slider_x.round() as i32,
                    row1_center_y.round() as i32,
                )),
            );
        }
        assert_eq!(flyout.dragging_slider_index_for_test(), 1);
        assert_eq!(flyout.dragging_monitor_id_for_test(), "EXT_DDC");
        // SAFETY: Validating capture owner on current thread.
        assert_eq!(unsafe { GetCapture() }, flyout.hwnd());

        // Remove earlier monitor (INTERNAL) while dragging EXT_DDC -> index shifts 1 -> 0, target stays EXT_DDC
        flyout.update_data(&[three_mons[1].clone(), three_mons[2].clone()], &cfg);
        assert_eq!(flyout.dragging_slider_index_for_test(), 0);
        assert_eq!(flyout.dragging_monitor_id_for_test(), "EXT_DDC");
        last_mon_id.borrow_mut().clear();
        // SAFETY: Sending synchronous test message to our live flyout HWND.
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_MOUSEMOVE,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(make_lparam(
                    (mid_slider_x + 10.0 * drag_scale).round() as i32,
                    row1_center_y.round() as i32,
                )),
            );
        }
        assert_eq!(*last_mon_id.borrow(), "EXT_DDC");

        // Remove dragged monitor (EXT_DDC) mid-drag -> clears drag state & releases SetCapture
        flyout.update_data(&[three_mons[2].clone()], &cfg);
        assert_eq!(flyout.dragging_slider_index_for_test(), -1);
        assert!(flyout.dragging_monitor_id_for_test().is_empty());
        // SAFETY: Validating capture owner on current thread.
        assert_ne!(unsafe { GetCapture() }, flyout.hwnd());

        // WM_CAPTURECHANGED clears drag state cleanly
        flyout.update_data(&three_mons, &cfg);
        // SAFETY: Sending synchronous test messages to our live flyout HWND.
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_LBUTTONDOWN,
                Some(WPARAM(MK_LBUTTON.0 as usize)),
                Some(make_lparam(
                    mid_slider_x.round() as i32,
                    row1_center_y.round() as i32,
                )),
            );
        }
        assert_eq!(flyout.dragging_slider_index_for_test(), 1);
        // SAFETY: Sending synchronous test message to our live flyout HWND.
        unsafe {
            SendMessageW(
                flyout.hwnd(),
                WM_CAPTURECHANGED,
                Some(WPARAM(0)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(flyout.dragging_slider_index_for_test(), -1);
        assert!(flyout.dragging_monitor_id_for_test().is_empty());
        // SAFETY: Releasing capture if still held by our test HWND.
        unsafe {
            if GetCapture() == flyout.hwnd() {
                let _ = ReleaseCapture();
            }
        }
    }

    flyout.hide();
    assert!(!flyout.is_visible());

    // Regression: WM_CLOSE (e.g. Alt+F4) hides flyout instead of destroying its HWND
    flyout.show_near_anchor(Some(&anchor));
    assert!(flyout.is_visible());
    // SAFETY: Sending synchronous test message to our live flyout HWND.
    unsafe {
        SendMessageW(flyout.hwnd(), WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
    }
    assert!(!flyout.is_visible());
    // SAFETY: Validating our test HWND is still alive.
    assert!(unsafe { IsWindow(Some(flyout.hwnd())).as_bool() });
    flyout.show_near_anchor(Some(&anchor));
    assert!(flyout.is_visible());
    flyout.hide();

    flyout.shutdown();
    assert!(flyout.hwnd().is_invalid());

    // SAFETY: Balances `CoInitializeEx` above.
    unsafe {
        CoUninitialize();
    }
}
