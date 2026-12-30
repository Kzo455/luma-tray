//! Native Windows Shell OSD triggers via `WM_SHELLHOOK`.
//!
//! Empirically verified on Windows 11 24H2 (build 26100.10251):
//! - `IAudioEndpointVolume::SetMasterVolumeLevelScalar` gives exact 1% steps but does not
//!   summon the native Volume OSD pill (`XamlExplorerHostIslandWindow`, `Band=18`).
//! - Posting `WM_SHELLHOOK` with `HSHELL_APPCOMMAND` (`0x0C`) and `APPCOMMAND_VOLUME_UP/DOWN`
//!   (or `MUTE`) in `lParam` to `explorer.exe`'s `WorkerW` windows summons the native Volume OSD
//!   **without modifying system volume**, preserving exact 1% steps with zero jump or flicker.
//! - Posting `WM_SHELLHOOK` with `wParam = 0x37` to the same `WorkerW` windows summons the native
//!   Brightness OSD pill. On desktops without a WMI laptop panel, the pill's bar position is read
//!   from the active power scheme's `GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS` /
//!   `Display brightness` (`aded5e82-b909-4619-9949-f5d71dac0bcb`) AC/DC index, and updates only
//!   after `PowerSetActiveScheme` re-applies the active scheme (verified: does not fire
//!   `PBT_POWERSETTINGCHANGE` and requires no administrator privileges).
//! - Sending these messages to `Shell_TrayWnd` does not work; they must target `explorer.exe`'s
//!   `WorkerW` windows (resolved dynamically from `Shell_TrayWnd`'s PID, never hardcoded).

use std::sync::OnceLock;

use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LocalFree, WPARAM};
use windows::Win32::System::Power::{
    GetSystemPowerStatus, PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex,
    PowerSetActiveScheme, PowerWriteACValueIndex, PowerWriteDCValueIndex, SYSTEM_POWER_STATUS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowThreadProcessId, PostMessageW, RegisterWindowMessageW,
};
use windows::core::{GUID, w};

/// `SUB_VIDEO` (`7516b95f-f776-4464-8c53-06167f40cc99`).
const GUID_SUB_VIDEO: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
/// `Display brightness` (`aded5e82-b909-4619-9949-f5d71dac0bcb`).
const GUID_DISPLAY_BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);

/// `HSHELL_APPCOMMAND` shell hook notification code.
const HSHELL_APPCOMMAND: usize = 0x0C;

/// Undocumented shell hook code that shows Windows' native brightness OSD pill.
const SHELLHOOK_SHOW_BRIGHTNESS_OSD: usize = 0x37;

/// `APPCOMMAND_VOLUME_MUTE` shifted into the `lParam` slot expected by `HSHELL_APPCOMMAND`.
const APPCOMMAND_VOLUME_MUTE_LPARAM: isize = 0x08 << 16;
/// `APPCOMMAND_VOLUME_DOWN` shifted into the `lParam` slot expected by `HSHELL_APPCOMMAND`.
const APPCOMMAND_VOLUME_DOWN_LPARAM: isize = 0x09 << 16;
/// `APPCOMMAND_VOLUME_UP` shifted into the `lParam` slot expected by `HSHELL_APPCOMMAND`.
const APPCOMMAND_VOLUME_UP_LPARAM: isize = 0x0A << 16;

/// Direction/action hint passed to the Windows shell when displaying the native Volume OSD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeVolumeDirection {
    /// Volume increased (`APPCOMMAND_VOLUME_UP`).
    Up,
    /// Volume decreased (`APPCOMMAND_VOLUME_DOWN`).
    Down,
    /// Mute toggled (`APPCOMMAND_VOLUME_MUTE`).
    Mute,
}

impl NativeVolumeDirection {
    const fn appcommand_lparam(self) -> isize {
        match self {
            Self::Up => APPCOMMAND_VOLUME_UP_LPARAM,
            Self::Down => APPCOMMAND_VOLUME_DOWN_LPARAM,
            Self::Mute => APPCOMMAND_VOLUME_MUTE_LPARAM,
        }
    }
}

/// Returns the cached `SHELLHOOK` registered window message identifier, or `0` on failure.
fn shell_hook_message_id() -> u32 {
    static MSG_ID: OnceLock<u32> = OnceLock::new();
    *MSG_ID.get_or_init(|| {
        // SAFETY: Passing a static NUL-terminated UTF-16 literal to `RegisterWindowMessageW`.
        unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) }
    })
}

/// Posts a `WM_SHELLHOOK` notification asynchronously to all top-level `WorkerW` windows
/// owned by the `explorer.exe` process that hosts `Shell_TrayWnd`.
///
/// Returns `true` if at least one `WorkerW` message post succeeded.
fn post_explorer_shell_hook(wparam: WPARAM, lparam: LPARAM) -> bool {
    let msg = shell_hook_message_id();
    if msg == 0 {
        return false;
    }

    // SAFETY: Static NUL-terminated class name literal; returns `Err` if Explorer is absent.
    let Ok(tray_hwnd) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), None) }) else {
        return false;
    };
    if tray_hwnd.is_invalid() {
        return false;
    }

    let mut explorer_pid: u32 = 0;
    // SAFETY: `tray_hwnd` was just validated non-invalid; `explorer_pid` is writable stack memory.
    unsafe {
        let _ = GetWindowThreadProcessId(tray_hwnd, Some(&mut explorer_pid));
    }
    if explorer_pid == 0 {
        return false;
    }

    let mut after: Option<HWND> = None;
    let mut posted = false;

    loop {
        // SAFETY: Enumerating top-level `WorkerW` windows with a static UTF-16 literal.
        let Ok(worker) = (unsafe { FindWindowExW(None, after, w!("WorkerW"), None) }) else {
            break;
        };
        if worker.is_invalid() {
            break;
        }
        after = Some(worker);

        let mut pid: u32 = 0;
        // SAFETY: `worker` is a valid HWND returned by `FindWindowExW`; `pid` is writable.
        unsafe {
            let _ = GetWindowThreadProcessId(worker, Some(&mut pid));
        }
        if pid == explorer_pid {
            // SAFETY: Non-blocking `PostMessageW` to a live top-level window belonging to Explorer.
            if unsafe { PostMessageW(Some(worker), msg, wparam, lparam) }.is_ok() {
                posted = true;
            }
        }
    }

    posted
}

/// Summons Windows' native bottom-center Volume OSD pill without altering system volume.
///
/// Call this **after** `IAudioEndpointVolume::SetMasterVolumeLevelScalar` so the pill reads
/// the updated exact 1% value immediately with zero jump or flicker.
pub fn show_native_volume_osd(direction: NativeVolumeDirection) -> bool {
    post_explorer_shell_hook(
        WPARAM(HSHELL_APPCOMMAND),
        LPARAM(direction.appcommand_lparam()),
    )
}

/// Updates the active Windows power scheme's display brightness AC/DC index so the native
/// brightness OSD pill reflects `percent` on desktops without an internal WMI laptop panel.
///
/// No-ops if the index already matches `percent`. Returns `true` if the value is now synced.
fn sync_power_scheme_brightness_index(percent: i32) -> bool {
    let target = percent.clamp(0, 100) as u32;
    let mut scheme_ptr: *mut GUID = std::ptr::null_mut();
    // SAFETY: `scheme_ptr` is valid writable stack storage; freed with `LocalFree` below.
    let hr = unsafe { PowerGetActiveScheme(None, &mut scheme_ptr) };
    if hr != ERROR_SUCCESS || scheme_ptr.is_null() {
        return false;
    }
    // SAFETY: `PowerGetActiveScheme` returned `ERROR_SUCCESS` with a non-null `LocalAlloc` GUID.
    let scheme = unsafe { *scheme_ptr };
    // SAFETY: Freeing the buffer allocated by `PowerGetActiveScheme` per Win32 contract.
    unsafe {
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(scheme_ptr.cast())));
    }

    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is valid writable stack memory.
    let on_battery =
        unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0;

    let mut current: u32 = u32::MAX;
    // SAFETY: `scheme`, `GUID_SUB_VIDEO`, `GUID_DISPLAY_BRIGHTNESS`, and `current` are valid.
    let read_res: u32 = unsafe {
        if on_battery {
            PowerReadDCValueIndex(
                None,
                Some(&scheme),
                Some(&GUID_SUB_VIDEO),
                Some(&GUID_DISPLAY_BRIGHTNESS),
                &mut current,
            )
        } else {
            PowerReadACValueIndex(
                None,
                Some(&scheme),
                Some(&GUID_SUB_VIDEO),
                Some(&GUID_DISPLAY_BRIGHTNESS),
                &mut current,
            )
            .0
        }
    };
    if read_res == ERROR_SUCCESS.0 && current == target {
        return true;
    }

    // SAFETY: `scheme`, `GUID_SUB_VIDEO`, and `GUID_DISPLAY_BRIGHTNESS` are valid.
    let write_res: u32 = unsafe {
        if on_battery {
            PowerWriteDCValueIndex(
                None,
                &scheme,
                Some(&GUID_SUB_VIDEO),
                Some(&GUID_DISPLAY_BRIGHTNESS),
                target,
            )
        } else {
            PowerWriteACValueIndex(
                None,
                &scheme,
                Some(&GUID_SUB_VIDEO),
                Some(&GUID_DISPLAY_BRIGHTNESS),
                target,
            )
            .0
        }
    };
    if write_res != ERROR_SUCCESS.0 {
        return false;
    }

    // Re-applying the active scheme is required for Windows 11's OSD pill to read the new index.
    // SAFETY: `scheme` is the currently active power scheme GUID returned by `PowerGetActiveScheme`.
    unsafe { PowerSetActiveScheme(None, Some(&scheme)) == ERROR_SUCCESS }
}

/// Summons Windows' native bottom-center Brightness OSD pill.
///
/// When `sync_power_index_percent` is `Some(pct)` (used on desktops without an internal WMI
/// laptop panel), updates the active power scheme's display brightness AC/DC index first so the
/// native OSD bar accurately reflects `pct` instead of staying stuck at 100%.
pub fn show_native_brightness_osd(sync_power_index_percent: Option<i32>) -> bool {
    if let Some(pct) = sync_power_index_percent {
        let _ = sync_power_scheme_brightness_index(pct);
    }
    post_explorer_shell_hook(WPARAM(SHELLHOOK_SHOW_BRIGHTNESS_OSD), LPARAM(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appcommand_lparam_encoding_matches_win32() {
        assert_eq!(NativeVolumeDirection::Mute.appcommand_lparam(), 0x08_0000);
        assert_eq!(NativeVolumeDirection::Down.appcommand_lparam(), 0x09_0000);
        assert_eq!(NativeVolumeDirection::Up.appcommand_lparam(), 0x0A_0000);
    }

    #[test]
    fn shell_hook_message_id_is_registered() {
        let id = shell_hook_message_id();
        // Registered window messages live in 0xC000..=0xFFFF.
        assert!((0xC000..=0xFFFF).contains(&id), "unexpected id: {id:#x}");
    }
}
