//! RAII wrappers for owned Win32 kernel handles, mutexes, and window handles.

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Threading::ReleaseMutex;
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

/// Owned Win32 `HANDLE` closed via `CloseHandle` on drop.
#[derive(Debug)]
pub struct OwnedHandle(HANDLE);

impl OwnedHandle {
    /// Wrap a raw handle. Returns `None` if `handle` is invalid or null.
    ///
    /// # Safety
    /// Caller must transfer exclusive ownership of `handle` to this wrapper.
    pub unsafe fn from_raw(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0
    }

    pub fn into_raw(self) -> HANDLE {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: `OwnedHandle` exclusively owns `self.0`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Owned Win32 mutex `HANDLE` that calls `ReleaseMutex` and `CloseHandle` on drop.
#[derive(Debug)]
pub struct OwnedMutex(HANDLE);

impl OwnedMutex {
    /// Wrap an owned mutex handle.
    ///
    /// # Safety
    /// Caller must transfer exclusive ownership of the acquired mutex `handle`.
    pub unsafe fn from_raw(handle: HANDLE) -> Option<Self> {
        if handle.is_invalid() || handle.0.is_null() {
            None
        } else {
            Some(Self(handle))
        }
    }

    pub fn as_raw(&self) -> HANDLE {
        self.0
    }

    pub fn release_and_close(mut self) {
        self.cleanup();
    }

    fn cleanup(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            let h = self.0;
            self.0 = HANDLE::default();
            // SAFETY: `OwnedMutex` exclusively owns `h`.
            unsafe {
                let _ = ReleaseMutex(h);
                let _ = CloseHandle(h);
            }
        }
    }
}

impl Drop for OwnedMutex {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Owned Win32 `HWND` destroyed via `DestroyWindow` on drop.
#[derive(Debug)]
pub struct OwnedHwnd(HWND);

impl OwnedHwnd {
    /// Wrap an owned window handle.
    ///
    /// # Safety
    /// Caller must transfer exclusive ownership of `hwnd` on the owning UI thread.
    pub unsafe fn from_raw(hwnd: HWND) -> Option<Self> {
        if hwnd.is_invalid() {
            None
        } else {
            Some(Self(hwnd))
        }
    }

    pub fn as_raw(&self) -> HWND {
        self.0
    }

    pub fn into_raw(self) -> HWND {
        let h = self.0;
        std::mem::forget(self);
        h
    }
}

impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `OwnedHwnd` exclusively owns `self.0`.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}
