//! Windows startup registration (Registry Run key + Task Scheduler).
//! Mirror of `src/ui/startup.h` and `src/ui/startup.cpp`.

use std::ffi::c_void;

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_PATH_NOT_FOUND, GetLastError, HANDLE,
    HLOCAL, LocalFree, MAX_PATH, VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE};
use windows::Win32::System::TaskScheduler::{
    IAction, IActionCollection, IExecAction, ILogonTrigger, IRegisteredTask, ITaskDefinition,
    ITaskFolder, ITaskService, ITrigger, ITriggerCollection, TASK_ACTION_EXEC,
    TASK_CREATE_OR_UPDATE, TASK_INSTANCES_IGNORE_NEW, TASK_LOGON_INTERACTIVE_TOKEN,
    TASK_RUNLEVEL_HIGHEST, TASK_TRIGGER_LOGON, TaskScheduler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BSTR, Interface, PCWSTR, PWSTR, w};

use crate::com::{BstrGuard, ComInitGuard, VariantGuard};
use crate::elevation::is_process_elevated;
use crate::handle::OwnedHandle;
use crate::registry::RegKey;
use crate::wide::from_wide_null;

const RUN_SUBKEY_W: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_SUBKEY_LABEL: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const DEFAULT_STARTUP_NAME: &str = "LumaTray";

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

fn get_exe_unquoted_path() -> Option<String> {
    let mut buf: Vec<u16> = vec![0u16; MAX_PATH as usize];
    loop {
        // SAFETY: `buf` is writable for `buf.len()` UTF-16 code units.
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
        if chars[i] == '%'
            && let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%')
        {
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
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn get_current_user_sid_string() -> Option<String> {
    let mut raw_token = HANDLE::default();
    // SAFETY: `GetCurrentProcess()` returns a valid pseudo-handle.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }.ok()?;
    // SAFETY: `OpenProcessToken` transfers ownership of `raw_token` on success.
    let token = unsafe { OwnedHandle::from_raw(raw_token) }?;

    let mut size: u32 = 0;
    // SAFETY: Query required buffer size for `TokenUser`.
    unsafe {
        let _ = GetTokenInformation(token.as_raw(), TokenUser, None, 0, &mut size);
        if GetLastError() != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }
    }

    let words = (size as usize).div_ceil(std::mem::size_of::<u64>());
    let mut aligned: Vec<u64> = vec![0u64; words];
    // SAFETY: `aligned` is 8-byte aligned and sized for at least `size` bytes.
    let ok = unsafe {
        GetTokenInformation(
            token.as_raw(),
            TokenUser,
            Some(aligned.as_mut_ptr().cast()),
            size,
            &mut size,
        )
        .is_ok()
    };
    if !ok {
        return None;
    }

    // SAFETY: `GetTokenInformation(TokenUser)` populated a valid `TOKEN_USER` at the start of `aligned`.
    let tu = unsafe { &*(aligned.as_ptr().cast::<TOKEN_USER>()) };
    if tu.User.Sid.is_invalid() {
        return None;
    }
    let mut sid_str = PWSTR::null();
    // SAFETY: `tu.User.Sid` is valid for the lifetime of `aligned`; on success `sid_str` is freed by `_guard`.
    if unsafe { ConvertSidToStringSidW(tu.User.Sid, &mut sid_str) }.is_err() || sid_str.is_null() {
        return None;
    }
    let _guard = OwnedLocalMem(sid_str.0.cast());
    // SAFETY: `ConvertSidToStringSidW` returns a NUL-terminated UTF-16 string.
    unsafe { sid_str.to_string().ok() }
}

fn connect_task_service() -> windows::core::Result<(ITaskService, ITaskFolder)> {
    // SAFETY: Caller initializes COM via `ComInitGuard` before connecting to Task Scheduler.
    let service: ITaskService =
        unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)? };
    let empty = VariantGuard::new();
    // SAFETY: Empty `VARIANT` parameters connect to the local Task Scheduler with default credentials.
    unsafe {
        service.Connect(
            empty.as_ref(),
            empty.as_ref(),
            empty.as_ref(),
            empty.as_ref(),
        )?;
    }
    let root_path = BstrGuard::new("\\");
    // SAFETY: `root_path` is a valid BSTR naming the root Task Scheduler folder.
    let root_folder = unsafe { service.GetFolder(root_path.as_bstr())? };
    Ok((service, root_folder))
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

#[derive(Debug)]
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
            return reg_removed
                && (task_removed || !Self::is_scheduled_task_enabled(DEFAULT_STARTUP_NAME));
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

        // SAFETY: `RUN_SUBKEY_W` is a static `w!(...)` NUL-terminated UTF-16 literal.
        let Ok(key) = (unsafe {
            RegKey::open_pcwstr(
                HKEY_CURRENT_USER,
                RUN_SUBKEY_W,
                KEY_READ.0,
                RUN_SUBKEY_LABEL,
            )
        }) else {
            return false;
        };
        let Ok((mut value, is_expand)) = key.get_string_with_type(value_name) else {
            return false;
        };
        if value.is_empty() {
            return false;
        }
        if is_expand {
            value = expand_env_vars(&value);
        }
        Self::matches_executable_path(&value, &exe_path)
    }

    pub fn set_registry_startup_enabled(enabled: bool, value_name: &str) -> bool {
        if value_name.is_empty() {
            return false;
        }
        // SAFETY: `RUN_SUBKEY_W` is a static `w!(...)` NUL-terminated UTF-16 literal.
        let Ok(key) = (unsafe {
            RegKey::open_pcwstr(
                HKEY_CURRENT_USER,
                RUN_SUBKEY_W,
                KEY_SET_VALUE.0,
                RUN_SUBKEY_LABEL,
            )
        }) else {
            return false;
        };

        if enabled {
            let Some(cmd) = get_exe_quoted_path() else {
                return false;
            };
            key.set_string(value_name, &cmd).is_ok()
        } else {
            key.delete_value_if_exists(value_name).is_ok()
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
        // SAFETY: COM is initialized and `name_bstr` is a valid BSTR.
        let task: IRegisteredTask = match unsafe { root_folder.GetTask(name_bstr.as_bstr()) } {
            Ok(t) => t,
            Err(_) => return false,
        };

        // SAFETY: `task` is a valid `IRegisteredTask` interface pointer.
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

        // SAFETY: `task` is valid while `com` is alive.
        let def: ITaskDefinition = match unsafe { task.Definition() } {
            Ok(d) => d,
            Err(_) => return false,
        };
        // SAFETY: `def` is valid while `com` is alive.
        let actions: IActionCollection = match unsafe { def.Actions() } {
            Ok(a) => a,
            Err(_) => return false,
        };
        let mut count: i32 = 0;
        // SAFETY: `count` is a valid out-pointer.
        if unsafe { actions.Count(&mut count) }.is_err() || count <= 0 {
            return false;
        }

        for i in 1..=count {
            // SAFETY: Task Scheduler collections are 1-indexed (`1..=count`).
            let action: IAction = match unsafe { actions.get_Item(i) } {
                Ok(a) => a,
                Err(_) => continue,
            };
            let exec_action: IExecAction = match action.cast() {
                Ok(e) => e,
                Err(_) => continue,
            };
            let mut raw_path = BSTR::new();
            // SAFETY: `raw_path` is a valid out-BSTR parameter.
            if unsafe { exec_action.Path(&mut raw_path) }.is_err() {
                continue;
            }
            let path_str = from_wide_null(&raw_path);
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
            // SAFETY: COM is initialized and `name_bstr` is a valid BSTR.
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

        // SAFETY: COM is initialized and `service` is a valid `ITaskService`.
        let task_def: ITaskDefinition = match unsafe { service.NewTask(0) } {
            Ok(d) => d,
            Err(_) => return false,
        };

        // SAFETY: `task_def` is valid while `com` is alive; `BstrGuard` owns each BSTR passed.
        if let Ok(reg_info) = unsafe { task_def.RegistrationInfo() } {
            let author = BstrGuard::new(DEFAULT_STARTUP_NAME);
            // SAFETY: `author` is a valid BSTR.
            let _ = unsafe { reg_info.SetAuthor(author.as_bstr()) };
        }

        let user_sid = get_current_user_sid_string();

        // SAFETY: `task_def` is valid while `com` is alive.
        if let Ok(principal) = unsafe { task_def.Principal() } {
            if let Some(ref sid) = user_sid {
                let sid_bstr = BstrGuard::new(sid);
                // SAFETY: `sid_bstr` is a valid BSTR.
                let _ = unsafe { principal.SetUserId(sid_bstr.as_bstr()) };
            }
            // SAFETY: Setting enum properties on a valid `IPrincipal`.
            unsafe {
                let _ = principal.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN);
                let _ = principal.SetRunLevel(TASK_RUNLEVEL_HIGHEST);
            }
        }

        // SAFETY: `task_def` is valid while `com` is alive.
        if let Ok(settings) = unsafe { task_def.Settings() } {
            let no_limit = BstrGuard::new("PT0S");
            // SAFETY: Setting standard task properties on a valid `ITaskSettings`.
            unsafe {
                let _ = settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE);
                let _ = settings.SetStopIfGoingOnBatteries(VARIANT_FALSE);
                let _ = settings.SetMultipleInstances(TASK_INSTANCES_IGNORE_NEW);
                let _ = settings.SetAllowDemandStart(VARIANT_TRUE);
                let _ = settings.SetEnabled(VARIANT_TRUE);
                let _ = settings.SetPriority(5);
                let _ = settings.SetExecutionTimeLimit(no_limit.as_bstr());
            }
        }

        // SAFETY: Creating a logon trigger on a valid `ITaskDefinition`.
        let triggers: ITriggerCollection = match unsafe { task_def.Triggers() } {
            Ok(t) => t,
            Err(_) => return false,
        };
        // SAFETY: `triggers` is a valid `ITriggerCollection`.
        let trigger: ITrigger = match unsafe { triggers.Create(TASK_TRIGGER_LOGON) } {
            Ok(t) => t,
            Err(_) => return false,
        };
        let logon_trigger: ILogonTrigger = match trigger.cast() {
            Ok(t) => t,
            Err(_) => return false,
        };
        let trig_id = BstrGuard::new("LumaTrayLogon");
        // SAFETY: Configuring fields on a valid `ILogonTrigger`.
        unsafe {
            let _ = logon_trigger.SetId(trig_id.as_bstr());
            let _ = logon_trigger.SetEnabled(VARIANT_TRUE);
        }
        if let Some(ref sid) = user_sid {
            let sid_bstr = BstrGuard::new(sid);
            // SAFETY: `sid_bstr` is a valid BSTR.
            let _ = unsafe { logon_trigger.SetUserId(sid_bstr.as_bstr()) };
        }

        // SAFETY: Creating an exec action on a valid `ITaskDefinition`.
        let actions: IActionCollection = match unsafe { task_def.Actions() } {
            Ok(a) => a,
            Err(_) => return false,
        };
        // SAFETY: `actions` is a valid `IActionCollection`.
        let action: IAction = match unsafe { actions.Create(TASK_ACTION_EXEC) } {
            Ok(a) => a,
            Err(_) => return false,
        };
        let exec_action: IExecAction = match action.cast() {
            Ok(e) => e,
            Err(_) => return false,
        };
        let exe_bstr = BstrGuard::new(&exe_path);
        // SAFETY: `exe_bstr` is a valid BSTR.
        if unsafe { exec_action.SetPath(exe_bstr.as_bstr()) }.is_err() {
            return false;
        }

        let empty = VariantGuard::new();
        // SAFETY: All COM interfaces, BSTRs, and VARIANTs are valid for the duration of the call.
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
        assert!(StartupManager::set_registry_startup_enabled(
            false,
            test_run_val
        ));
        assert!(!StartupManager::is_registry_startup_enabled(test_run_val));
        assert!(StartupManager::set_registry_startup_enabled(
            true,
            test_run_val
        ));
        assert!(StartupManager::is_registry_startup_enabled(test_run_val));
        assert!(StartupManager::set_registry_startup_enabled(
            false,
            test_run_val
        ));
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
        assert!(!StartupManager::matches_executable_path(
            "",
            r"C:\luma-tray.exe"
        ));
    }
}
