//! UTF-16 null-terminated wide string conversion helpers for Win32 APIs.

use windows::Win32::Foundation::LPARAM;
use windows::core::PCWSTR;

/// Encode a UTF-8 `&str` into a null-terminated UTF-16 buffer.
pub fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Decode a null-terminated UTF-16 slice into a `String` (stops at first NUL).
pub fn from_wide_null(slice: &[u16]) -> String {
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..end])
}

/// Read up to `max_len` UTF-16 code units from a raw `PCWSTR` until NUL.
///
/// # Safety
/// If `ptr` is non-null, it must point to a valid null-terminated UTF-16 buffer
/// readable for at least `max_len` code units or up to the terminating NUL.
pub unsafe fn from_pcwstr_bounded(ptr: PCWSTR, max_len: usize) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut p = ptr.0;
    let mut units = Vec::new();
    while units.len() < max_len {
        // SAFETY: Caller guarantees `ptr` is valid up to NUL or `max_len`.
        let ch = unsafe { *p };
        if ch == 0 {
            break;
        }
        units.push(ch);
        // SAFETY: Previous element was non-NUL and within `max_len`, so advancing by 1 stays in bounds.
        p = unsafe { p.add(1) };
    }
    String::from_utf16_lossy(&units)
}

/// Compare a null-terminated wide string carried in `LPARAM` against an ASCII string, ignoring case.
///
/// # Safety
/// If `lparam.0 != 0`, it must point to a valid null-terminated UTF-16 string (e.g., from `WM_SETTINGCHANGE`).
pub unsafe fn equals_wide_ignore_case(lparam: LPARAM, expected: &str) -> bool {
    if lparam.0 == 0 {
        return false;
    }
    // SAFETY: Caller guarantees `lparam` points to a valid null-terminated UTF-16 string.
    let s = unsafe { from_pcwstr_bounded(PCWSTR(lparam.0 as *const u16), 128) };
    s.eq_ignore_ascii_case(expected)
}
