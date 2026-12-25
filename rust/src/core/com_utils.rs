//! RAII guards for COM initialization, BSTR, and VARIANT.
//! Mirror of `src/core/com_utils.h`.

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HRESULT};

pub struct ComInitGuard {
    hr: HRESULT,
    should_uninit: bool,
}

impl ComInitGuard {
    pub fn new(co_init: COINIT) -> Self {
        let hr = unsafe { CoInitializeEx(None, co_init) };
        let should_uninit = hr.is_ok();
        Self { hr, should_uninit }
    }

    pub fn apartment_threaded() -> Self {
        Self::new(COINIT_APARTMENTTHREADED)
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
            unsafe { CoUninitialize() };
        }
    }
}

pub struct BstrGuard {
    bstr: BSTR,
}

impl BstrGuard {
    pub fn new(s: &str) -> Self {
        Self { bstr: BSTR::from(s) }
    }

    pub fn as_bstr(&self) -> &BSTR {
        &self.bstr
    }
}

pub struct VariantGuard {
    var: VARIANT,
}

impl VariantGuard {
    pub fn new() -> Self {
        Self {
            var: VARIANT::default(),
        }
    }

    pub fn as_ref(&self) -> &VARIANT {
        &self.var
    }

    pub fn as_mut(&mut self) -> &mut VARIANT {
        &mut self.var
    }
}

impl Default for VariantGuard {
    fn default() -> Self {
        Self::new()
    }
}
