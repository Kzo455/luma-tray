//! Process elevation, integrity level, UIPI helpers, and single-instance mutex.
//! Mirror of `src/core/elevation.h`.

use windows::Win32::Foundation::{HANDLE, HWND};

pub fn is_process_elevated() -> bool {
    todo!("port IsProcessElevated")
}

pub fn get_current_process_integrity_level() -> u32 {
    todo!("port GetCurrentProcessIntegrityLevel")
}

pub fn query_window_integrity_level(_hwnd: HWND) -> (bool, u32, bool) {
    todo!("port QueryWindowIntegrityLevel -> (ok, rid, access_denied)")
}

pub fn is_higher_integrity_rid(candidate_rid: u32, self_rid: u32) -> bool {
    candidate_rid > self_rid
}

pub fn is_foreground_window_higher_integrity() -> bool {
    todo!("port IsForegroundWindowHigherIntegrity")
}

pub fn allow_tray_messages_across_uipi(_hwnd: HWND, _taskbar_created_msg: u32) -> bool {
    todo!("port AllowTrayMessagesAcrossUipi")
}

pub fn relaunch_elevated(_args: &str) -> bool {
    todo!("port RelaunchElevated")
}

pub fn create_single_instance_mutex(_mutex_name: &str) -> (HANDLE, bool, bool) {
    todo!("port CreateSingleInstanceMutex -> (handle, already_exists, access_denied)")
}
