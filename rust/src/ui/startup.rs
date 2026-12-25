//! Windows startup registration (Registry Run key + Task Scheduler).
//! Mirror of `src/ui/startup.h` and `src/ui/startup.cpp`.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;

use windows::core::{BSTR, Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_PATH_NOT_FOUND,
    ERROR_SUCCESS, GetLastError, HLOCAL, LocalFree, MAX_PATH, VARIANT_BOOL, VARIANT_FALSE,
    VARIANT_TRUE,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ,
    REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::TaskScheduler::{
    IAction, IActionCollection, IExecAction, ILogonTrigger, IRegisteredTask, ITaskDefinition,
    ITaskFolder, ITaskService, ITrigger, ITriggerCollection, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON, TaskScheduler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use crate::core::com_utils::{BstrGuard, ComInitGuard, VariantGuard};
use crate::core::elevation::is_process_elevated;

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const DEFAULT_STARTUP_NAME: &str = "LumaTray";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_slice_to_string(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    OsString::from_wide(&slice[..end])
        .to_string_lossy()
        .into_owned()
}

fn get_exe_unquoted_path() -> Option<String> {
    let mut buf: Vec<u16> = vec![0u16; MAX_PATH as usize];
    loop {
        let len = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
        if len == 0 {
            return None;
        }
        if len < buf.len() {
            return Some(String::from_utf16_lossy(&buf[..len]));
        }
        if buf.len() >= 32768 {
            return None;
        }
        buf.resize(buf.len() * 2, 0u16);
    }
}

fn get_exe_quoted_path() -> Option<String> {
    let path = get_exe_unquoted_path()?;
    if path.is_empty() {
        return None;
    }
    Some(format!("\"{path}\""))
}

fn expand_env_vars(input: &str) -> String {
    // Expand %VAR% tokens using std::env::var so we don't need an extra `windows` feature.
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%') {
                if rel_end == 0 {
                    out.push('%');
                    i += 2;
                    continue;
                }
                let name: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                if let Ok(val) = std::env::var(&name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(&name);
                    out.push('%');
                }
                i += rel_end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn get_current_user_sid_string() -> Option<String> {
    unsafe {
        let mut h_token = Default::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h_token).is_err() {
            return None;
        }
        let mut size: u32 = 0;
        let _ = GetTokenInformation(h_token, TokenUser, None, 0, &mut size);
        if GetLastError() != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            let _ = CloseHandle(h_token);
            return None;
        }
        let mut buf: Vec<u8> = vec![0u8; size as usize];
        let ok = GetTokenInformation(
            h_token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(h_token);
        if !ok {
            return None;
        }
        let tu = &*(buf.as_ptr().cast::<TOKEN_USER>());
        if tu.User.Sid.is_invalid() {
            return None;
        }
        let mut sid_str = PWSTR::null();
        if ConvertSidToStringSidW(tu.User.Sid, &mut sid_str).is_err() || sid_str.is_null() {
            return None;
        }
        let result = sid_str.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(sid_str.0.cast())));
        result
    }
}

fn connect_task_service() -> windows::core::Result<(ITaskService, ITaskFolder)> {
    unsafe {
        let service: ITaskService =
            CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VariantGuard::new();
        service.Connect(
            empty.as_ref(),
            empty.as_ref(),
            empty.as_ref(),
            empty.as_ref(),
        )?;
        let root_path = BstrGuard::new("\\");
        let root_folder = service.GetFolder(root_path.as_bstr())?;
        Ok((service, root_folder))
    }
}

fn trim_ws_and_nul(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || c == '\0')
}

fn equals_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

fn hresult_from_win32(code: u32) -> i32 {
    if code == 0 {
        0
    } else {
        ((code & 0x0000_FFFF) | (7 << 16) | 0x8000_0000) as i32
    }
}

pub struct StartupManager;

impl StartupManager {
    pub fn is_enabled() -> bool {
        if Self::is_scheduled_task_enabled(DEFAULT_STARTUP_NAME) {
            return true;
        }
        !is_process_elevated() && Self::is_registry_startup_enabled(DEFAULT_STARTUP_NAME)
    }

    pub fn set_enabled(enabled: bool) -> bool {
        if !enabled {
            let task_removed = Self::set_scheduled_task_enabled(false, DEFAULT_STARTUP_NAME);
            let reg_removed = Self::set_registry_startup_enabled(false, DEFAULT_STARTUP_NAME);
            return reg_removed && (task_removed || !Self::is_scheduled_task_enabled(DEFAULT_STARTUP_NAME));
        }

        if is_process_elevated() {
            if Self::set_scheduled_task_enabled(true, DEFAULT_STARTUP_NAME) {
                Self::set_registry_startup_enabled(false, DEFAULT_STARTUP_NAME);
                return true;
            }
            return false;
        }

        Self::set_registry_startup_enabled(true, DEFAULT_STARTUP_NAME)
    }

    pub fn migrate_legacy_startup_if_needed() {
        if !is_process_elevated() || !Self::is_registry_startup_enabled(DEFAULT_STARTUP_NAME) {
            return;
        }
        if Self::is_scheduled_task_enabled(DEFAULT_STARTUP_NAME)
            || Self::set_scheduled_task_enabled(true, DEFAULT_STARTUP_NAME)
        {
            Self::set_registry_startup_enabled(false, DEFAULT_STARTUP_NAME);
        }
    }

    pub fn is_registry_startup_enabled(value_name: &str) -> bool {
        if value_name.is_empty() {
            return false;
        }
        let Some(exe_path) = get_exe_unquoted_path() else {
            return false;
        };
        if exe_path.is_empty() {
            return false;
        }

        let subkey_w = to_wide_null(RUN_SUBKEY);
        let value_w = to_wide_null(value_name);

        unsafe {
            let mut h_key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey_w.as_ptr()),
                Some(0),
                KEY_READ,
                &mut h_key,
            ) != ERROR_SUCCESS
            {
                return false;
            }

            let mut reg_type = REG_VALUE_TYPE(0);
            let mut size: u32 = 0;
            let rc = RegQueryValueExW(
                h_key,
                PCWSTR(value_w.as_ptr()),
                None,
                Some(&mut reg_type),
                None,
                Some(&mut size),
            );
            if rc != ERROR_SUCCESS
                || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
                || size <= 2
            {
                let _ = RegCloseKey(h_key);
                return false;
            }

            let mut buf_u16: Vec<u16> = vec![0u16; (size as usize / 2) + 1];
            let mut read_bytes = size;
            let rc = RegQueryValueExW(
                h_key,
                PCWSTR(value_w.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf_u16.as_mut_ptr().cast::<u8>()),
                Some(&mut read_bytes),
            );
            let _ = RegCloseKey(h_key);
            if rc != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
                return false;
            }

            let wchar_len = read_bytes as usize / 2;
            let mut value = wide_slice_to_string(&buf_u16[..wchar_len.min(buf_u16.len())]);
            if reg_type == REG_EXPAND_SZ && !value.is_empty() {
                value = expand_env_vars(&value);
            }

            Self::matches_executable_path(&value, &exe_path)
        }
    }

    pub fn set_registry_startup_enabled(enabled: bool, value_name: &str) -> bool {
        if value_name.is_empty() {
            return false;
        }
        let subkey_w = to_wide_null(RUN_SUBKEY);
        let value_w = to_wide_null(value_name);

        unsafe {
            let mut h_key = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey_w.as_ptr()),
                Some(0),
                KEY_SET_VALUE,
                &mut h_key,
            ) != ERROR_SUCCESS
            {
                return false;
            }

            let ok = if enabled {
                if let Some(cmd) = get_exe_quoted_path() {
                    let cmd_w = to_wide_null(&cmd);
                    let bytes = std::slice::from_raw_parts(
                        cmd_w.as_ptr().cast::<u8>(),
                        cmd_w.len() * std::mem::size_of::<u16>(),
                    );
                    RegSetValueExW(
                        h_key,
                        PCWSTR(value_w.as_ptr()),
                        Some(0),
                        REG_SZ,
                        Some(bytes),
                    ) == ERROR_SUCCESS
                } else {
                    false
                }
            } else {
                let rc = RegDeleteValueW(h_key, PCWSTR(value_w.as_ptr()));
                rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND
            };

            let _ = RegCloseKey(h_key);
            ok
        }
    }

    pub fn is_scheduled_task_enabled(task_name: &str) -> bool {
        if task_name.is_empty() {
            return false;
        }
        let com = ComInitGuard::apartment_threaded();
        if !com.succeeded() {
            return false;
        }

        let Ok((_service, root_folder)) = connect_task_service() else {
            return false;
        };

        let name_bstr = BstrGuard::new(task_name);
        let task: IRegisteredTask = match unsafe { root_folder.GetTask(name_bstr.as_bstr()) } {
            Ok(t) => t,
            Err(_) => return false,
        };

        let enabled: VARIANT_BOOL = match unsafe { task.Enabled() } {
            Ok(v) => v,
            Err(_) => return false,
        };
        if enabled != VARIANT_TRUE {
            return false;
        }

        let Some(exe_path) = get_exe_unquoted_path() else {
            return false;
        };
        if exe_path.is_empty() {
            return false;
        }

        let def: ITaskDefinition = match unsafe { task.Definition() } {
            Ok(d) => d,
            Err(_) => return false,
        };
        let actions: IActionCollection = match unsafe { def.Actions() } {
            Ok(a) => a,
            Err(_) => return false,
        };
        let mut count: i32 = 0;
        if unsafe { actions.Count(&mut count) }.is_err() || count <= 0 {
            return false;
        }

        for i in 1..=count {
            let action: IAction = match unsafe { actions.get_Item(i) } {
                Ok(a) => a,
                Err(_) => continue,
            };
            let exec_action: IExecAction = match action.cast() {
                Ok(e) => e,
                Err(_) => continue,
            };
            let mut raw_path = BSTR::new();
            if unsafe { exec_action.Path(&mut raw_path) }.is_err() {
                continue;
            }
            let path_str = wide_slice_to_string(&raw_path);
            if Self::matches_executable_path(&path_str, &exe_path) {
                return true;
            }
        }
        false
    }

    pub fn set_scheduled_task_enabled(enabled: bool, task_name: &str) -> bool {
        if task_name.is_empty() {
            return false;
        }
        let com = ComInitGuard::apartment_threaded();
        if !com.succeeded() {
            return false;
        }

        let Ok((service, root_folder)) = connect_task_service() else {
            return false;
        };

        let name_bstr = BstrGuard::new(task_name);
        if !enabled {
            match unsafe { root_folder.DeleteTask(name_bstr.as_bstr(), 0) } {
                Ok(()) => return true,
                Err(e) => {
                    let code = e.code().0;
                    return code == hresult_from_win32(ERROR_FILE_NOT_FOUND.0)
                        || code == hresult_from_win32(ERROR_PATH_NOT_FOUND.0);
                }
            }
        }

        let Some(exe_path) = get_exe_unquoted_path() else {
            return false;
        };
        if exe_path.is_empty() {
            return false;
        }

        let task_def: ITaskDefinition = match unsafe { service.NewTask(0) } {
            Ok(d) => d,
            Err(_) => return false,
        };

        if let Ok(reg_info) = unsafe { task_def.RegistrationInfo() } {
            let author = BstrGuard::new(DEFAULT_STARTUP_NAME);
            let _ = unsafe { reg_info.SetAuthor(author.as_bstr()) };
        }

        let user_sid = get_current_user_sid_string();

        if let Ok(principal) = unsafe { task_def.Principal() } {
            if let Some(ref sid) = user_sid {
                let sid_bstr = BstrGuard::new(sid);
                let _ = unsafe { principal.SetUserId(sid_bstr.as_bstr()) };
            }
            let _ = unsafe { principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN) };
            let _ = unsafe { principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST) };
        }

        if let Ok(settings) = unsafe { task_def.Settings() } {
            let _ = unsafe { settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE) };
            let _ = unsafe { settings.SetStopIfGoingOnBatteries(VARIANT_FALSE) };
            let _ = unsafe { settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW) };
            let _ = unsafe { settings.SetAllowDemandStart(VARIANT_TRUE) };
            let _ = unsafe { settings.SetEnabled(VARIANT_TRUE) };
            let _ = unsafe { settings.SetPriority(5) };
            let no_limit = BstrGuard::new("PT0S");
            let _ = unsafe { settings.SetExecutionTimeLimit(no_limit.as_bstr()) };
        }

        let triggers: ITriggerCollection = match unsafe { task_def.Triggers() } {
            Ok(t) => t,
            Err(_) => return false,
        };
        let trigger: ITrigger = match unsafe { triggers.Create(TASK_TRIGGER_LOGON) } {
            Ok(t) => t,
            Err(_) => return false,
        };
        let logon_trigger: ILogonTrigger = match trigger.cast() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let trig_id = BstrGuard::new("LumaTrayLogon");
        let _ = unsafe { logon_trigger.SetId(trig_id.as_bstr()) };
        let _ = unsafe { logon_trigger.SetEnabled(VARIANT_TRUE) };
        if let Some(ref sid) = user_sid {
            let sid_bstr = BstrGuard::new(sid);
            let _ = unsafe { logon_trigger.SetUserId(sid_bstr.as_bstr()) };
        }

        let actions: IActionCollection = match unsafe { task_def.Actions() } {
            Ok(a) => a,
            Err(_) => return false,
        };
        let action: IAction = match unsafe { actions.Create(TASK_ACTION_EXEC) } {
            Ok(a) => a,
            Err(_) => return false,
        };
        let exec_action: IExecAction = match action.cast() {
            Ok(e) => e,
            Err(_) => return false,
        };
        let exe_bstr = BstrGuard::new(&exe_path);
        if unsafe { exec_action.SetPath(exe_bstr.as_bstr()) }.is_err() {
            return false;
        }

        let empty = VariantGuard::new();
        let res = unsafe {
            root_folder.RegisterTaskDefinition(
                name_bstr.as_bstr(),
                &task_def,
                TASK_CREATE_OR_UPDATE.0,
                empty.as_ref(),
                empty.as_ref(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                empty.as_ref(),
            )
        };
        res.is_ok()
    }

    pub fn matches_executable_path(command_line: &str, exe_path: &str) -> bool {
        let command_line = trim_ws_and_nul(command_line);
        let exe_path = trim_ws_and_nul(exe_path);
        if command_line.is_empty() || exe_path.is_empty() {
            return false;
        }

        if let Some(rest) = command_line.strip_prefix('"') {
            let Some(close_quote) = rest.find('"') else {
                return false;
            };
            let extracted = trim_ws_and_nul(&rest[..close_quote]);
            return equals_ignore_case(extracted, exe_path);
        }

        if equals_ignore_case(command_line, exe_path) {
            return true;
        }

        if command_line.len() > exe_path.len() && command_line.is_char_boundary(exe_path.len()) {
            let (prefix, suffix) = command_line.split_at(exe_path.len());
            if suffix.starts_with(char::is_whitespace) && equals_ignore_case(prefix, exe_path) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_startup_helpers_and_path_matching() {
        // Registry startup helper roundtrip on an isolated test value name
        let test_run_val = "LumaTray_UnitTest_Startup_Temp_Rs";
        assert!(StartupManager::set_registry_startup_enabled(false, test_run_val));
        assert!(!StartupManager::is_registry_startup_enabled(test_run_val));
        assert!(StartupManager::set_registry_startup_enabled(true, test_run_val));
        assert!(StartupManager::is_registry_startup_enabled(test_run_val));
        assert!(StartupManager::set_registry_startup_enabled(false, test_run_val));
        assert!(!StartupManager::is_registry_startup_enabled(test_run_val));

        assert!(!StartupManager::is_registry_startup_enabled(""));
        assert!(!StartupManager::set_registry_startup_enabled(true, ""));
        assert!(!StartupManager::is_scheduled_task_enabled(""));
        assert!(!StartupManager::is_scheduled_task_enabled(
            "LumaTray_UnitTest_NonExistent_9F2A"
        ));
        assert!(!StartupManager::set_scheduled_task_enabled(true, ""));

        // StartupManager path validation
        assert!(StartupManager::matches_executable_path(
            r#""C:\Program Files\LumaTray\luma-tray.exe""#,
            r"c:\program files\lumatray\luma-tray.exe"
        ));
        assert!(StartupManager::matches_executable_path(
            r#""C:\Program Files\LumaTray\luma-tray.exe" --minimized"#,
            r"C:\Program Files\LumaTray\luma-tray.exe"
        ));
        assert!(StartupManager::matches_executable_path(
            r"C:\Program Files\LumaTray\luma-tray.exe",
            r"C:\Program Files\LumaTray\luma-tray.exe"
        ));
        assert!(StartupManager::matches_executable_path(
            r"C:\LumaTray\luma-tray.exe --arg",
            r"C:\LumaTray\luma-tray.exe"
        ));
        assert!(!StartupManager::matches_executable_path(
            r#""C:\OtherFolder\luma-tray.exe""#,
            r"C:\Program Files\LumaTray\luma-tray.exe"
        ));
        assert!(!StartupManager::matches_executable_path(
            r#""C:\Program Files\LumaTray\luma-tray.exe"#,
            r"C:\Program Files\LumaTray\luma-tray.exe"
        ));
        assert!(!StartupManager::matches_executable_path("", r"C:\luma-tray.exe"));
    }
}
