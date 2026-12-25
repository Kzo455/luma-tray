use super::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
};

fn pump_paint() {
    // SAFETY: Standard Win32 message pump for test window messages on the current thread.
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// OSD smoke portion of `TestAudioControllerAndOsdSmoke` from `tests/test_main.cpp`.
#[test]
fn test_osd_window_smoke() {
    // SAFETY: Balanced COM apartment init/uninit for this test thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    // SAFETY: Current module handle is always valid.
    let h_inst: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap().into() };

    let mut osd = OsdWindow::new();
    assert!(osd.initialize(h_inst, None, None));
    assert!(!osd.hwnd().is_invalid());
    assert!(osd.dpi() >= 96);

    osd.show_brightness(60);
    pump_paint();
    osd.show_volume(40, false);
    pump_paint();
    osd.show_volume(80, false);
    pump_paint();
    osd.show_volume(0, true);
    pump_paint();
    osd.on_theme_changed();
    pump_paint();
    osd.hide();
    osd.shutdown();
    assert!(osd.hwnd().is_invalid());

    // SAFETY: Balances `CoInitializeEx` above.
    unsafe {
        CoUninitialize();
    }
}
