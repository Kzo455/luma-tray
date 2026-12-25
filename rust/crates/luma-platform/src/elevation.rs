//! Process elevation, integrity level, UIPI helpers, and single-instance mutex.
//! Mirror of `src/core/elevation.h` / `elevation.cpp`.

use std::ffi::c_void;
use std::mem::{align_of, size_of};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, GetLastError, HANDLE,
    HLOCAL, HWND, LocalFree, SetLastError, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
    PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::SECURITY_MANDATORY_HIGH_RID;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
    MSGFLT_ALLOW, SW_SHOWNORMAL,
};
use windows::core::{PCWSTR, w};

use crate::handle::OwnedHandle;
use crate::types::{WM_APP_SHOW_FLYOUT, WM_APP_TRAY};
use crate::wide::to_wide_null;

/// RAII guard for memory allocated by Win32 APIs and freed with `LocalFree`.
struct OwnedLocalMem(*mut c_void);

impl Drop for OwnedLocalMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `OwnedLocalMem` exclusively owns the `LocalFree`-allocated pointer.
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
}

fn open_current_process_token() -> Option<OwnedHandle> {
    let mut raw = HANDLE::default();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle valid for the lifetime of the process.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw) }.ok()?;
    // SAFETY: `OpenProcessToken` transfers ownership of `raw` to us on success.
    unsafe { OwnedHandle::from_raw(raw) }
}

pub(crate) fn get_token_integrity_level_with_buffer(
    h_token: HANDLE,
    stack_buf: Option<&mut [u8]>,
) -> u32 {
    if h_token.is_invalid() {
        return 0;
    }

    let mut size: u32 = 0;
    // SAFETY: Passing `None` with size 0 queries the required buffer size for `TokenIntegrityLevel`.
    unsafe {
        let _ = GetTokenInformation(h_token, TokenIntegrityLevel, None, 0, &mut size);
        if GetLastError() != ERROR_INSUFFICIENT_BUFFER
            || (size as usize) < size_of::<TOKEN_MANDATORY_LABEL>()
        {
            return 0;
        }
    }

    let required = size as usize;
    let mut heap_aligned: Vec<u64> = Vec::new();
    let ptr: *mut u8 = match stack_buf {
        Some(buf)
            if (buf.as_ptr() as usize).is_multiple_of(align_of::<TOKEN_MANDATORY_LABEL>())
                && buf.len() >= required =>
        {
            buf.as_mut_ptr()
        }
        _ => {
            let words = required.div_ceil(size_of::<u64>());
            heap_aligned.resize(words, 0u64);
            heap_aligned.as_mut_ptr() as *mut u8
        }
    };

    let mut ret_size: u32 = 0;
    // SAFETY: `ptr` points to a properly aligned writable buffer of at least `size` bytes.
    // On success, `TOKEN_MANDATORY_LABEL` and its SID reside inside that buffer for this scope.
    unsafe {
        if GetTokenInformation(
            h_token,
            TokenIntegrityLevel,
            Some(ptr as *mut c_void),
            size,
            &mut ret_size,
        )
        .is_err()
            || (ret_size as usize) < size_of::<TOKEN_MANDATORY_LABEL>()
        {
            return 0;
        }

        let til = &*(ptr as *const TOKEN_MANDATORY_LABEL);
        if til.Label.Sid.is_invalid() || !IsValidSid(til.Label.Sid).as_bool() {
            return 0;
        }
        let count_ptr = GetSidSubAuthorityCount(til.Label.Sid);
        if count_ptr.is_null() || *count_ptr == 0 {
            return 0;
        }
        let sub_auth_ptr = GetSidSubAuthority(til.Label.Sid, (*count_ptr - 1) as u32);
        if sub_auth_ptr.is_null() {
            return 0;
        }
        *sub_auth_ptr
    }
}

fn get_token_integrity_level(h_token: HANDLE) -> u32 {
    let mut stack_aligned = [0u64; 32]; // 256 bytes, 8-byte aligned
    // SAFETY: `stack_aligned` is initialized and exclusively borrowed as a byte slice.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            stack_aligned.as_mut_ptr() as *mut u8,
            stack_aligned.len() * size_of::<u64>(),
        )
    };
    get_token_integrity_level_with_buffer(h_token, Some(bytes))
}

fn get_current_executable_path_with_capacity(initial_capacity: usize) -> Option<Vec<u16>> {
    if initial_capacity == 0 {
        return None;
    }
    let mut capacity = initial_capacity;
    loop {
        let mut buf = vec![0u16; capacity];
        // SAFETY: `buf` is writable for `buf.len()` UTF-16 code units.
        let len = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        if len == 0 {
            return None;
        }
        if len < capacity {
            buf.truncate(len + 1);
            buf[len] = 0;
            return Some(buf);
        }
        if capacity >= 32768 {
            return None;
        }
        capacity = if capacity > 16384 {
            32768
        } else {
            capacity * 2
        };
    }
}

pub fn is_process_elevated() -> bool {
    let Some(token) = open_current_process_token() else {
        return false;
    };
    let mut elev = TOKEN_ELEVATION::default();
    let mut ret_len: u32 = 0;
    // SAFETY: `elev` is sized exactly to `size_of::<TOKEN_ELEVATION>()`.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw(),
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok()
    };
    if ok {
        elev.TokenIsElevated != 0
    } else {
        get_current_process_integrity_level() >= SECURITY_MANDATORY_HIGH_RID as u32
    }
}

pub fn get_current_process_integrity_level() -> u32 {
    let Some(token) = open_current_process_token() else {
        return 0;
    };
    get_token_integrity_level(token.as_raw())
}

pub fn query_window_integrity_level(hwnd: HWND) -> (bool, u32, bool) {
    // SAFETY: `IsWindow` safely validates any HWND value.
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return (false, 0, false);
    }

    let mut pid: u32 = 0;
    // SAFETY: `pid` is a valid out-pointer.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return (false, 0, false);
    }
    // SAFETY: `GetCurrentProcessId` has no preconditions.
    if pid == unsafe { GetCurrentProcessId() } {
        let rid = get_current_process_integrity_level();
        return (rid != 0, rid, false);
    }

    // SAFETY: Opening another process for limited query info with a PID returned by the OS.
    let h_proc = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => {
            // SAFETY: `OpenProcess` transfers exclusive ownership of `h` on success.
            match unsafe { OwnedHandle::from_raw(h) } {
                Some(owned) => owned,
                None => return (false, 0, false),
            }
        }
        Err(_) => {
            // SAFETY: `GetLastError` reads the calling thread's last-error value.
            let denied = unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
            return (false, 0, denied);
        }
    };

    let mut raw_token = HANDLE::default();
    // SAFETY: `h_proc` is a valid open process handle and `raw_token` is a valid out-pointer.
    if unsafe { OpenProcessToken(h_proc.as_raw(), TOKEN_QUERY, &mut raw_token) }.is_err() {
        // SAFETY: `GetLastError` reads the calling thread's last-error value.
        let denied = unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        return (false, 0, denied);
    }
    // SAFETY: `OpenProcessToken` transfers exclusive ownership of `raw_token` on success.
    let Some(h_token) = (unsafe { OwnedHandle::from_raw(raw_token) }) else {
        return (false, 0, false);
    };

    let rid = get_token_integrity_level(h_token.as_raw());
    (rid != 0, rid, false)
}

pub fn is_higher_integrity_rid(candidate_rid: u32, self_rid: u32) -> bool {
    candidate_rid != 0 && self_rid != 0 && candidate_rid > self_rid
}

pub fn is_foreground_window_higher_integrity() -> bool {
    // SAFETY: `GetForegroundWindow` has no preconditions.
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() {
        return false;
    }

    let self_rid = get_current_process_integrity_level();
    if self_rid == 0 {
        return false;
    }

    let (ok, fg_rid, access_denied) = query_window_integrity_level(fg);
    if !ok {
        return access_denied;
    }
    is_higher_integrity_rid(fg_rid, self_rid)
}

pub fn allow_tray_messages_across_uipi(hwnd: HWND, taskbar_created_msg: u32) -> bool {
    // SAFETY: `IsWindow` safely validates any HWND value.
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let mut ok = true;
    // SAFETY: `hwnd` is verified valid by `IsWindow`.
    ok = unsafe { ChangeWindowMessageFilterEx(hwnd, WM_APP_TRAY, MSGFLT_ALLOW, None).is_ok() } && ok;
    // SAFETY: `hwnd` is verified valid by `IsWindow`.
    ok = unsafe {
        ChangeWindowMessageFilterEx(hwnd, WM_APP_SHOW_FLYOUT, MSGFLT_ALLOW, None).is_ok()
    } && ok;
    if taskbar_created_msg != 0 {
        // SAFETY: `hwnd` is verified valid by `IsWindow`.
        ok = unsafe {
            ChangeWindowMessageFilterEx(hwnd, taskbar_created_msg, MSGFLT_ALLOW, None).is_ok()
        } && ok;
    }
    ok
}

pub fn relaunch_elevated(args: &str) -> bool {
    let Some(exe_path) = get_current_executable_path_with_capacity(260) else {
        return false;
    };
    if exe_path.len() <= 1 {
        return false;
    }
    let args_wide = if args.is_empty() {
        None
    } else {
        Some(to_wide_null(args))
    };

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_path.as_ptr()),
        lpParameters: args_wide
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    // SAFETY: All `PCWSTR` fields in `sei` remain valid for the duration of `ShellExecuteExW`.
    unsafe { ShellExecuteExW(&mut sei).is_ok() }
}

pub fn create_single_instance_mutex(mutex_name: &str) -> (HANDLE, bool, bool) {
    if mutex_name.is_empty() {
        return (HANDLE::default(), false, false);
    }

    let mut p_sd = PSECURITY_DESCRIPTOR::default();
    let mut sa = SECURITY_ATTRIBUTES::default();
    let mut use_sa = false;

    // Grant Authenticated Users & Administrators access and set Medium integrity label (no-write-up)
    // so non-elevated second launches cleanly detect an elevated first instance.
    let sddl = w!("D:(A;;GA;;;AU)(A;;GA;;;BA)S:(ML;;NW;;;ME)");
    // SAFETY: `sddl` is a static NUL-terminated UTF-16 literal; on success `p_sd` is owned and freed by `_sd_guard`.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl,
            SDDL_REVISION_1,
            &mut p_sd,
            None,
        )
        .is_ok()
    } {
        sa.nLength = size_of::<SECURITY_ATTRIBUTES>() as u32;
        sa.lpSecurityDescriptor = p_sd.0;
        sa.bInheritHandle = false.into();
        use_sa = true;
    }
    let _sd_guard = OwnedLocalMem(p_sd.0);

    let wide_name = to_wide_null(mutex_name);
    let p_sa = if use_sa { Some(&sa as *const _) } else { None };

    // SAFETY: Clear last-error before `CreateMutexW` so `ERROR_ALREADY_EXISTS` is unambiguous.
    unsafe { SetLastError(WIN32_ERROR(0)) };
    // SAFETY: `wide_name` is NUL-terminated and `p_sa` (if `Some`) points to a valid `SECURITY_ATTRIBUTES`.
    let result = unsafe { CreateMutexW(p_sa, true, PCWSTR(wide_name.as_ptr())) };
    // SAFETY: Read last-error immediately after `CreateMutexW`.
    let err = unsafe { GetLastError() };

    match result {
        Ok(h) if !h.is_invalid() => {
            let already_exists = err == ERROR_ALREADY_EXISTS;
            (h, already_exists, false)
        }
        _ => {
            let access_denied = err == ERROR_ACCESS_DENIED;
            (HANDLE::default(), false, access_denied)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{CloseHandle, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::SystemServices::{
        SECURITY_MANDATORY_LOW_RID, SECURITY_MANDATORY_MEDIUM_RID,
    };
    use windows::Win32::System::Threading::ReleaseMutex;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassExW,
        RegisterWindowMessageW, UnregisterClassW, WNDCLASSEXW,
    };

    #[test]
    fn test_elevation_and_uipi_helpers() {
        let self_rid = get_current_process_integrity_level();
        assert!(self_rid >= SECURITY_MANDATORY_LOW_RID as u32);

        // Exercise get_token_integrity_level_with_buffer fallback paths
        assert_eq!(
            get_token_integrity_level_with_buffer(HANDLE::default(), None),
            0
        );
        let token = open_current_process_token().expect("open current token");
        let mut too_small = [0u8; 16];
        assert_eq!(
            get_token_integrity_level_with_buffer(token.as_raw(), Some(&mut too_small)),
            self_rid
        );
        assert_eq!(
            get_token_integrity_level_with_buffer(token.as_raw(), None),
            self_rid
        );
        let mut unaligned = [0u8; 257];
        assert_eq!(
            get_token_integrity_level_with_buffer(token.as_raw(), Some(&mut unaligned[1..])),
            self_rid
        );

        // Exercise get_current_executable_path_with_capacity doubling path
        let full = get_current_executable_path_with_capacity(260).expect("full exe path");
        let grown = get_current_executable_path_with_capacity(4).expect("grown exe path");
        assert_eq!(grown, full);
        assert!(get_current_executable_path_with_capacity(0).is_none());

        let _ = is_process_elevated();
        let _ = is_foreground_window_higher_integrity();

        assert!(is_higher_integrity_rid(
            SECURITY_MANDATORY_HIGH_RID as u32,
            SECURITY_MANDATORY_MEDIUM_RID as u32
        ));
        assert!(!is_higher_integrity_rid(
            SECURITY_MANDATORY_MEDIUM_RID as u32,
            SECURITY_MANDATORY_HIGH_RID as u32
        ));
        assert!(!is_higher_integrity_rid(
            SECURITY_MANDATORY_MEDIUM_RID as u32,
            SECURITY_MANDATORY_MEDIUM_RID as u32
        ));
        assert!(!is_higher_integrity_rid(
            0,
            SECURITY_MANDATORY_MEDIUM_RID as u32
        ));
        assert!(!is_higher_integrity_rid(
            SECURITY_MANDATORY_HIGH_RID as u32,
            0
        ));

        // Window integrity & UIPI message filter
        unsafe extern "system" fn test_wnd_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            // SAFETY: Forwards window message unchanged to default window proc.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        // SAFETY: Standard test message-only window lifecycle on the current thread.
        unsafe {
            let h_inst = GetModuleHandleW(None).expect("module handle");
            let class_name = w!("LumaTray_RsTestUipiHost");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: h_inst.into(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);

            let hwnd = CreateWindowExW(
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
            .expect("create message window");

            let (ok, win_rid, denied) = query_window_integrity_level(hwnd);
            assert!(ok);
            assert_eq!(win_rid, self_rid);
            assert!(!denied);

            let (ok_null, _, denied_null) = query_window_integrity_level(HWND::default());
            assert!(!ok_null);
            assert!(!denied_null);

            let dummy_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            assert!(allow_tray_messages_across_uipi(hwnd, dummy_msg));
            assert!(allow_tray_messages_across_uipi(hwnd, 0));
            assert!(!allow_tray_messages_across_uipi(HWND::default(), dummy_msg));

            let _ = DestroyWindow(hwnd);
            let _ = UnregisterClassW(class_name, Some(h_inst.into()));

            // Destroyed HWND must fail cleanly without reporting access denied
            let (ok_dead, rid_dead, denied_dead) = query_window_integrity_level(hwnd);
            assert!(!ok_dead);
            assert_eq!(rid_dead, 0);
            assert!(!denied_dead);
            assert!(!allow_tray_messages_across_uipi(hwnd, dummy_msg));
        }

        // Single-instance mutex creation & duplicate detection
        let test_mutex = "Local\\LumaTray_RsUnitTest_Mutex_9F2A";
        let (h1, exists1, denied1) = create_single_instance_mutex(test_mutex);
        assert!(!h1.is_invalid());
        assert!(!exists1);
        assert!(!denied1);

        let (h2, exists2, denied2) = create_single_instance_mutex(test_mutex);
        assert!(!h2.is_invalid());
        assert!(exists2);
        assert!(!denied2);

        // SAFETY: We exclusively own both mutex handles created above.
        unsafe {
            let _ = CloseHandle(h2);
            let _ = ReleaseMutex(h1);
            let _ = CloseHandle(h1);
        }

        let (h_empty, _, _) = create_single_instance_mutex("");
        assert!(h_empty.is_invalid());
    }
}
