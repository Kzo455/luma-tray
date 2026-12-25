//! Safe Win32 Registry helpers for reading/writing HKCU/HKLM string and DWORD values.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ,
    REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows::core::PCWSTR;

use crate::error::PlatformError;
use crate::wide::{from_wide_null, to_wide_null};

/// RAII wrapper for an open Win32 registry key.
#[derive(Debug)]
pub struct RegKey(HKEY);

impl RegKey {
    pub fn open_hkcu_read(subkey: &str) -> Result<Self, PlatformError> {
        Self::open(HKEY_CURRENT_USER, subkey, KEY_READ.0)
    }

    pub fn open_hkcu_write(subkey: &str) -> Result<Self, PlatformError> {
        Self::open(HKEY_CURRENT_USER, subkey, KEY_WRITE.0)
    }

    pub fn open_hkcu_set_value(subkey: &str) -> Result<Self, PlatformError> {
        Self::open(HKEY_CURRENT_USER, subkey, KEY_SET_VALUE.0)
    }

    pub fn open(root: HKEY, subkey: &str, access: u32) -> Result<Self, PlatformError> {
        let subkey_w = to_wide_null(subkey);
        // SAFETY: `subkey_w` is a valid NUL-terminated UTF-16 buffer.
        unsafe { Self::open_pcwstr(root, PCWSTR(subkey_w.as_ptr()), access, subkey) }
    }

    /// Open a registry key using a pre-encoded NUL-terminated wide string (e.g. `w!(...)`).
    ///
    /// # Safety
    /// `subkey` must be a valid NUL-terminated UTF-16 string pointer.
    pub unsafe fn open_pcwstr(
        root: HKEY,
        subkey: PCWSTR,
        access: u32,
        label: &str,
    ) -> Result<Self, PlatformError> {
        let mut hkey = HKEY::default();
        // SAFETY: Caller guarantees `subkey` is NUL-terminated and `hkey` is a valid out-pointer.
        let status =
            unsafe { RegOpenKeyExW(root, subkey, Some(0), REG_SAM_FLAGS(access), &mut hkey) };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                operation: "RegOpenKeyExW",
                detail: format!("{label} (code {})", status.0),
            });
        }
        Ok(Self(hkey))
    }

    pub fn get_string(&self, value_name: &str) -> Result<String, PlatformError> {
        let (s, _) = self.get_string_with_type(value_name)?;
        Ok(s)
    }

    /// Read a `REG_SZ` or `REG_EXPAND_SZ` value and report whether it was `REG_EXPAND_SZ`.
    pub fn get_string_with_type(&self, value_name: &str) -> Result<(String, bool), PlatformError> {
        let name_w = to_wide_null(value_name);
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut byte_len: u32 = 0;
        // SAFETY: First call queries required buffer size with a null data pointer.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut reg_type),
                None,
                Some(&mut byte_len),
            )
        };
        if status != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            return Err(PlatformError::Registry {
                operation: "RegQueryValueExW",
                detail: format!("{value_name} (code {})", status.0),
            });
        }
        if byte_len <= 2 {
            return Ok((String::new(), reg_type == REG_EXPAND_SZ));
        }
        let u16_len = (byte_len as usize).div_ceil(2) + 1;
        let mut buf = vec![0u16; u16_len];
        // SAFETY: `buf` is allocated for at least `byte_len` bytes.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut reg_type),
                Some(buf.as_mut_ptr().cast()),
                Some(&mut byte_len),
            )
        };
        if status != ERROR_SUCCESS || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            return Err(PlatformError::Registry {
                operation: "RegQueryValueExW",
                detail: format!("{value_name} (code {})", status.0),
            });
        }
        let wchar_len = (byte_len as usize / 2).min(buf.len());
        Ok((from_wide_null(&buf[..wchar_len]), reg_type == REG_EXPAND_SZ))
    }

    pub fn get_dword(&self, value_name: &str) -> Result<u32, PlatformError> {
        let name_w = to_wide_null(value_name);
        // SAFETY: `name_w` is a valid NUL-terminated UTF-16 buffer.
        unsafe { self.get_dword_pcwstr(PCWSTR(name_w.as_ptr()), value_name) }
    }

    /// Read a `REG_DWORD` value using a pre-encoded NUL-terminated wide name (e.g. `w!(...)`).
    ///
    /// # Safety
    /// `value_name` must be a valid NUL-terminated UTF-16 string pointer.
    pub unsafe fn get_dword_pcwstr(
        &self,
        value_name: PCWSTR,
        label: &str,
    ) -> Result<u32, PlatformError> {
        let mut reg_type = REG_VALUE_TYPE::default();
        let mut val: u32 = 0;
        let mut byte_len: u32 = std::mem::size_of::<u32>() as u32;
        // SAFETY: `val` is a 4-byte stack buffer matching `byte_len`; caller guarantees `value_name` is NUL-terminated.
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                value_name,
                None,
                Some(&mut reg_type),
                Some((&mut val as *mut u32).cast()),
                Some(&mut byte_len),
            )
        };
        if status != ERROR_SUCCESS || reg_type != REG_DWORD {
            return Err(PlatformError::Registry {
                operation: "RegQueryValueExW(DWORD)",
                detail: format!("{label} (code {})", status.0),
            });
        }
        Ok(val)
    }

    pub fn set_string(&self, value_name: &str, value: &str) -> Result<(), PlatformError> {
        let name_w = to_wide_null(value_name);
        let val_w = to_wide_null(value);
        // SAFETY: `val_w` is a valid aligned slice of `u16`; viewing its initialized bytes as `&[u8]` is safe.
        let bytes =
            unsafe { std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * 2) };
        // SAFETY: `name_w` and `val_w` are NUL-terminated UTF-16 buffers.
        let status = unsafe {
            RegSetValueExW(
                self.0,
                PCWSTR(name_w.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                operation: "RegSetValueExW",
                detail: format!("{value_name} (code {})", status.0),
            });
        }
        Ok(())
    }

    pub fn delete_value(&self, value_name: &str) -> Result<(), PlatformError> {
        let name_w = to_wide_null(value_name);
        // SAFETY: `name_w` is NUL-terminated.
        let status = unsafe { RegDeleteValueW(self.0, PCWSTR(name_w.as_ptr())) };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Registry {
                operation: "RegDeleteValueW",
                detail: format!("{value_name} (code {})", status.0),
            });
        }
        Ok(())
    }

    /// Delete a value, treating `ERROR_FILE_NOT_FOUND` as success.
    pub fn delete_value_if_exists(&self, value_name: &str) -> Result<(), PlatformError> {
        let name_w = to_wide_null(value_name);
        // SAFETY: `name_w` is NUL-terminated.
        let status = unsafe { RegDeleteValueW(self.0, PCWSTR(name_w.as_ptr())) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(PlatformError::Registry {
                operation: "RegDeleteValueW",
                detail: format!("{value_name} (code {})", status.0),
            })
        }
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `RegKey` exclusively owns `self.0`.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}
