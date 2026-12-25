//! RAII guards for COM initialization, BSTR, and VARIANT.
//! Mirror of `src/core/com_utils.h`.

use std::ffi::c_void;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, CoInitializeEx, CoInitializeSecurity,
    CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HRESULT};

#[derive(Debug)]
pub struct ComInitGuard {
    hr: HRESULT,
    should_uninit: bool,
}

impl ComInitGuard {
    pub fn new(co_init: COINIT) -> Self {
        // SAFETY: `CoInitializeEx` is safe to call per thread with a valid `COINIT` flag.
        let hr = unsafe { CoInitializeEx(None, co_init) };
        let should_uninit = hr.is_ok();
        Self { hr, should_uninit }
    }

    pub fn apartment_threaded() -> Self {
        Self::new(COINIT_APARTMENTTHREADED)
    }

    pub fn multi_threaded() -> Self {
        Self::new(COINIT_MULTITHREADED)
    }

    pub fn result(&self) -> HRESULT {
        self.hr
    }

    pub fn succeeded(&self) -> bool {
        self.hr.is_ok() || self.hr == RPC_E_CHANGED_MODE
    }
}

impl Drop for ComInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Paired with a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Initialize process-wide COM security with default authentication and impersonation.
/// `RPC_E_TOO_LATE` is expected and ignored if COM security was already initialized.
pub fn init_com_security_default() {
    // SAFETY: Standard process-wide COM security call with null security descriptor.
    unsafe {
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None::<*const c_void>,
        );
    }
}

#[derive(Debug)]
pub struct BstrGuard {
    bstr: BSTR,
}

impl BstrGuard {
    pub fn new(s: &str) -> Self {
        Self {
            bstr: BSTR::from(s),
        }
    }

    pub fn as_bstr(&self) -> &BSTR {
        &self.bstr
    }
}

#[derive(Debug)]
pub struct VariantGuard {
    var: VARIANT,
}

impl VariantGuard {
    pub fn new() -> Self {
        Self {
            var: VARIANT::default(),
        }
    }

    pub fn as_variant(&self) -> &VARIANT {
        &self.var
    }

    pub fn as_variant_mut(&mut self) -> &mut VARIANT {
        &mut self.var
    }
}

impl AsRef<VARIANT> for VariantGuard {
    fn as_ref(&self) -> &VARIANT {
        &self.var
    }
}

impl AsMut<VARIANT> for VariantGuard {
    fn as_mut(&mut self) -> &mut VARIANT {
        &mut self.var
    }
}

impl Default for VariantGuard {
    fn default() -> Self {
        Self::new()
    }
}
