//! Process elevation, integrity level, UIPI helpers, and single-instance mutex.
//! Mirror of `src/core/elevation.h` / `elevation.cpp`.

use std::ffi::c_void;
use std::mem::{align_of, size_of};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, SetLastError, ERROR_ACCESS_DENIED,
    ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, HWND, WIN32_ERROR,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
    TokenElevation, TokenIntegrityLevel, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::SystemServices::SECURITY_MANDATORY_HIGH_RID;
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{ShellExecuteExW, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, GetForegroundWindow, GetWindowThreadProcessId, IsWindow,
    MSGFLT_ALLOW, SW_SHOWNORMAL,
};

use crate::core::types::{WM_APP_SHOW_FLYOUT, WM_APP_TRAY};

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn get_token_integrity_level_with_buffer(
    h_token: HANDLE,
    mut stack_buf: Option<&mut [u8]>,
) -> u32 {
    if h_token.is_invalid() {
        return 0;
    }

    let mut size: u32 = 0;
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
    let ptr: *mut u8 = match stack_buf.as_deref_mut() {
        Some(buf)
            if (buf.as_ptr() as usize) % align_of::<TOKEN_MANDATORY_LABEL>() == 0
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
    let mut h_token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h_token) }.is_err() {
        return false;
    }
    let mut elev = TOKEN_ELEVATION::default();
    let mut ret_len: u32 = 0;
    let ok = unsafe {
        GetTokenInformation(
            h_token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok()
    };
    unsafe {
        let _ = CloseHandle(h_token);
    }
    if ok {
        elev.TokenIsElevated != 0
    } else {
        get_current_process_integrity_level() >= SECURITY_MANDATORY_HIGH_RID as u32
    }
}

pub fn get_current_process_integrity_level() -> u32 {
    let mut h_token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h_token) }.is_err() {
        return 0;
    }
    let rid = get_token_integrity_level(h_token);
    unsafe {
        let _ = CloseHandle(h_token);
    }
    rid
}

pub fn query_window_integrity_level(hwnd: HWND) -> (bool, u32, bool) {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return (false, 0, false);
    }

    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return (false, 0, false);
    }
    if pid == unsafe { GetCurrentProcessId() } {
        let rid = get_current_process_integrity_level();
        return (rid != 0, rid, false);
    }

    let h_proc = match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        Ok(h) => h,
        Err(_) => {
            let denied = unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
            return (false, 0, denied);
        }
    };

    let mut h_token = HANDLE::default();
    if unsafe { OpenProcessToken(h_proc, TOKEN_QUERY, &mut h_token) }.is_err() {
        let denied = unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
        unsafe {
            let _ = CloseHandle(h_proc);
        }
        return (false, 0, denied);
    }

    let rid = get_token_integrity_level(h_token);
    unsafe {
        let _ = CloseHandle(h_token);
        let _ = CloseHandle(h_proc);
    }
    (rid != 0, rid, false)
}

pub fn is_higher_integrity_rid(candidate_rid: u32, self_rid: u32) -> bool {
    candidate_rid != 0 && self_rid != 0 && candidate_rid > self_rid
}

pub fn is_foreground_window_higher_integrity() -> bool {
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
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
        return false;
    }
    let mut ok = true;
    ok = unsafe { ChangeWindowMessageFilterEx(hwnd, WM_APP_TRAY, MSGFLT_ALLOW, None).is_ok() } && ok;
    ok = unsafe {
        ChangeWindowMessageFilterEx(hwnd, WM_APP_SHOW_FLYOUT, MSGFLT_ALLOW, None).is_ok()
    } && ok;
    if taskbar_created_msg != 0 {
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

    let wide_name = to_wide_null(mutex_name);
    let p_sa = if use_sa { Some(&sa as *const _) } else { None };

    unsafe { SetLastError(WIN32_ERROR(0)) };
    let result = unsafe { CreateMutexW(p_sa, true, PCWSTR(wide_name.as_ptr())) };
    let err = unsafe { GetLastError() };

    if !p_sd.0.is_null() {
        unsafe {
            let _ = LocalFree(Some(HLOCAL(p_sd.0)));
        }
    }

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
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::SystemServices::{
        SECURITY_MANDATORY_LOW_RID, SECURITY_MANDATORY_MEDIUM_RID,
    };
    use windows::Win32::System::Threading::ReleaseMutex;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, RegisterWindowMessageW,
        UnregisterClassW, HWND_MESSAGE, WNDCLASSEXW,
    };

    #[test]
    fn test_elevation_and_uipi_helpers() {
        let self_rid = get_current_process_integrity_level();
        assert!(self_rid >= SECURITY_MANDATORY_LOW_RID as u32);

        // Exercise get_token_integrity_level_with_buffer fallback paths
        assert_eq!(get_token_integrity_level_with_buffer(HANDLE::default(), None), 0);
        let mut h_token = HANDLE::default();
        unsafe {
            assert!(OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h_token).is_ok());
        }
        let mut too_small = [0u8; 16];
        assert_eq!(
            get_token_integrity_level_with_buffer(h_token, Some(&mut too_small)),
            self_rid
        );
        assert_eq!(get_token_integrity_level_with_buffer(h_token, None), self_rid);
        let mut unaligned = [0u8; 257];
        assert_eq!(
            get_token_integrity_level_with_buffer(h_token, Some(&mut unaligned[1..])),
            self_rid
        );
        unsafe {
            let _ = CloseHandle(h_token);
        }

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
        assert!(!is_higher_integrity_rid(0, SECURITY_MANDATORY_MEDIUM_RID as u32));
        assert!(!is_higher_integrity_rid(SECURITY_MANDATORY_HIGH_RID as u32, 0));

        // Window integrity & UIPI message filter
        unsafe {
            let h_inst = GetModuleHandleW(None).expect("module handle");
            let class_name = w!("LumaTray_RsTestUipiHost");
            unsafe extern "system" fn test_wnd_proc(
                hwnd: HWND,
                msg: u32,
                wparam: windows::Win32::Foundation::WPARAM,
                lparam: windows::Win32::Foundation::LPARAM,
            ) -> windows::Win32::Foundation::LRESULT {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }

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

        unsafe {
            let _ = CloseHandle(h2);
            let _ = ReleaseMutex(h1);
            let _ = CloseHandle(h1);
        }

        let (h_empty, _, _) = create_single_instance_mutex("");
        assert!(h_empty.is_invalid());
    }
}
