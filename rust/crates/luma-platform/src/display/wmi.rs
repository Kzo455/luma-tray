//! WMI internal monitor brightness backend.
//! Mirror of `src/display/wmi_backend.h` and `src/display/wmi_backend.cpp`.

use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::core::{BSTR, w};

use crate::com::BstrGuard;
use crate::types::{BackendType, Percent, clamp_brightness};
use luma_core::CoreError;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
use windows::Win32::System::Ole::{
    SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayGetVartype,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VT_ARRAY, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I1, VT_I2, VT_I4, VT_INT,
    VT_TYPEMASK, VT_UI1, VT_UI2, VT_UI4, VT_UINT,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WmiMonitorEntry {
    pub instance_name: String,
    pub current_brightness: i32,
}

impl Default for WmiMonitorEntry {
    fn default() -> Self {
        Self {
            instance_name: String::new(),
            current_brightness: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WmiMonitorNameEntry {
    pub instance_name: String,
    pub friendly_name: String,
}

fn variant_to_brightness(v: &VARIANT) -> i32 {
    // SAFETY: Reading `vt` and the union member matching `vt` from an initialized `VARIANT`.
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        match inner.vt {
            VT_UI1 => inner.Anonymous.bVal as i32,
            VT_I1 => inner.Anonymous.cVal as i32,
            VT_I2 => inner.Anonymous.iVal as i32,
            VT_UI2 => inner.Anonymous.uiVal as i32,
            VT_I4 => inner.Anonymous.lVal,
            VT_UI4 => inner.Anonymous.ulVal as i32,
            _ => -1,
        }
    }
}

fn variant_to_string(v: &VARIANT) -> Option<String> {
    // SAFETY: Reading `bstrVal` only when `vt == VT_BSTR` and non-empty.
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt == VT_BSTR && !inner.Anonymous.bstrVal.is_empty() {
            Some(String::from_utf16_lossy(&inner.Anonymous.bstrVal))
        } else {
            None
        }
    }
}

fn variant_is_false_bool(v: &VARIANT) -> bool {
    // SAFETY: Reading `boolVal` only when `vt == VT_BOOL`.
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        inner.vt == VT_BOOL && !inner.Anonymous.boolVal.as_bool()
    }
}

#[derive(Debug, Default)]
pub struct WmiBackend {
    services: Option<IWbemServices>,
}

impl WmiBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_connected(&mut self) -> bool {
        if self.services.is_some() {
            return true;
        }

        // SAFETY: Standard COM activation of in-proc `WbemLocator` on a COM-initialized thread.
        let locator: IWbemLocator =
            match unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) } {
                Ok(loc) => loc,
                Err(_) => return false,
            };

        let ns = BstrGuard::new(r"ROOT\WMI");
        // SAFETY: `locator` is a valid `IWbemLocator` and `ns` is a valid `BSTR`.
        let services = match unsafe {
            locator.ConnectServer(
                ns.as_bstr(),
                &BSTR::new(),
                &BSTR::new(),
                &BSTR::new(),
                0,
                &BSTR::new(),
                None,
            )
        } {
            Ok(svc) => svc,
            Err(_) => return false,
        };

        // SAFETY: `services` is a valid `IWbemServices` proxy interface.
        let hr = unsafe {
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        };
        if hr.is_err() {
            return false;
        }

        self.services = Some(services);
        true
    }

    pub fn reset(&mut self) {
        self.services = None;
    }

    pub fn enumerate(&mut self) -> Vec<WmiMonitorEntry> {
        let mut entries = Vec::new();
        if !self.ensure_connected() {
            return entries;
        }
        let Some(services) = self.services.clone() else {
            return entries;
        };

        let wql = BstrGuard::new("WQL");
        let query = BstrGuard::new(
            "SELECT InstanceName, CurrentBrightness, Active FROM WmiMonitorBrightness",
        );
        // SAFETY: `services` is connected and both `BSTR` arguments are valid for the call.
        let enumerator: IEnumWbemClassObject = match unsafe {
            services.ExecQuery(
                wql.as_bstr(),
                query.as_bstr(),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        } {
            Ok(en) => en,
            Err(_) => {
                self.reset();
                return entries;
            }
        };

        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned: u32 = 0;
            // SAFETY: Valid output buffer for one `IWbemClassObject` and count pointer.
            let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else {
                break;
            };

            let mut v_active = VARIANT::default();
            // SAFETY: `obj` is a valid WMI class object and `v_active` is an initialized `VARIANT`.
            if unsafe { obj.Get(w!("Active"), 0, &mut v_active, None, None) }.is_ok()
                && variant_is_false_bool(&v_active)
            {
                continue;
            }

            let mut v_name = VARIANT::default();
            // SAFETY: `obj` is a valid WMI class object and `v_name` is an initialized `VARIANT`.
            if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_name, None, None) }.is_err() {
                continue;
            }
            let Some(instance_name) = variant_to_string(&v_name) else {
                continue;
            };

            let mut v_bright = VARIANT::default();
            let mut pct = 50;
            // SAFETY: `obj` is a valid WMI class object and `v_bright` is an initialized `VARIANT`.
            if unsafe { obj.Get(w!("CurrentBrightness"), 0, &mut v_bright, None, None) }.is_ok() {
                let parsed = variant_to_brightness(&v_bright);
                if parsed >= 0 {
                    pct = clamp_brightness(parsed, 0, 100);
                }
            }

            entries.push(WmiMonitorEntry {
                instance_name,
                current_brightness: pct,
            });
        }

        entries
    }

    pub fn enumerate_friendly_names(&mut self) -> Vec<WmiMonitorNameEntry> {
        let mut entries = Vec::new();
        if !self.ensure_connected() {
            return entries;
        }
        let Some(services) = self.services.clone() else {
            return entries;
        };

        let wql = BstrGuard::new("WQL");
        let query = BstrGuard::new("SELECT InstanceName, UserFriendlyName FROM WmiMonitorID");
        // SAFETY: `services` is connected and both `BSTR` arguments are valid for the call.
        let enumerator: IEnumWbemClassObject = match unsafe {
            services.ExecQuery(
                wql.as_bstr(),
                query.as_bstr(),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        } {
            Ok(en) => en,
            Err(_) => return entries,
        };

        loop {
            let mut objs: [Option<IWbemClassObject>; 1] = [None];
            let mut returned: u32 = 0;
            // SAFETY: Valid output buffer for one `IWbemClassObject` and count pointer.
            let hr = unsafe { enumerator.Next(2000, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else {
                break;
            };

            let mut v_inst = VARIANT::default();
            // SAFETY: `obj` is a valid WMI class object and `v_inst` is an initialized `VARIANT`.
            if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_inst, None, None) }.is_err() {
                continue;
            }
            let Some(instance_name) = variant_to_string(&v_inst) else {
                continue;
            };

            let mut v_friendly = VARIANT::default();
            // SAFETY: `obj` is a valid WMI class object and `v_friendly` is an initialized `VARIANT`.
            if unsafe { obj.Get(w!("UserFriendlyName"), 0, &mut v_friendly, None, None) }.is_ok() {
                let name = Self::decode_uint16_safearray(&v_friendly);
                if !name.is_empty() {
                    entries.push(WmiMonitorNameEntry {
                        instance_name,
                        friendly_name: name,
                    });
                }
            }
        }

        entries
    }

    pub fn get_brightness(&mut self, instance_name: &str) -> Option<i32> {
        let list = self.enumerate();
        list.into_iter()
            .find(|e| e.instance_name == instance_name)
            .map(|e| e.current_brightness)
    }

    pub fn set_brightness(&mut self, instance_name: &str, brightness: i32) -> bool {
        if instance_name.is_empty() {
            return false;
        }
        let clamped = clamp_brightness(brightness, 0, 100);

        for _attempt in 0..2 {
            if !self.ensure_connected() {
                return false;
            }
            let Some(services) = self.services.clone() else {
                return false;
            };

            let wql = BstrGuard::new("WQL");
            let query =
                BstrGuard::new("SELECT InstanceName, __PATH FROM WmiMonitorBrightnessMethods");
            // SAFETY: `services` is connected and both `BSTR` arguments are valid for the call.
            let enumerator: IEnumWbemClassObject = match unsafe {
                services.ExecQuery(
                    wql.as_bstr(),
                    query.as_bstr(),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
            } {
                Ok(en) => en,
                Err(_) => {
                    self.reset();
                    continue;
                }
            };

            let mut target_path = String::new();
            loop {
                let mut objs: [Option<IWbemClassObject>; 1] = [None];
                let mut returned: u32 = 0;
                // SAFETY: Valid output buffer for one `IWbemClassObject` and count pointer.
                let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
                if hr.is_err() || returned == 0 {
                    break;
                }
                let Some(obj) = objs[0].take() else {
                    break;
                };

                let mut v_name = VARIANT::default();
                // SAFETY: `obj` is a valid WMI class object and `v_name` is an initialized `VARIANT`.
                if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_name, None, None) }.is_err() {
                    continue;
                }
                let Some(name) = variant_to_string(&v_name) else {
                    continue;
                };
                if name == instance_name {
                    let mut v_path = VARIANT::default();
                    // SAFETY: `obj` is a valid WMI class object and `v_path` is an initialized `VARIANT`.
                    if unsafe { obj.Get(w!("__PATH"), 0, &mut v_path, None, None) }.is_ok()
                        && let Some(p) = variant_to_string(&v_path)
                    {
                        target_path = p;
                    }
                    break;
                }
            }

            if target_path.is_empty() {
                return false;
            }

            let cls_name = BstrGuard::new("WmiMonitorBrightnessMethods");
            let mut cls: Option<IWbemClassObject> = None;
            // SAFETY: `services` is connected and `cls_name` is a valid `BSTR`.
            if unsafe {
                services.GetObject(
                    cls_name.as_bstr(),
                    Default::default(),
                    None,
                    Some(&mut cls),
                    None,
                )
            }
            .is_err()
            {
                self.reset();
                continue;
            }
            let Some(cls) = cls else {
                self.reset();
                continue;
            };

            let mut in_params_def: Option<IWbemClassObject> = None;
            // SAFETY: `cls` is a valid WMI class definition object.
            if unsafe {
                cls.GetMethod(
                    w!("WmiSetBrightness"),
                    0,
                    &mut in_params_def,
                    std::ptr::null_mut(),
                )
            }
            .is_err()
            {
                return false;
            }
            let Some(in_params_def) = in_params_def else {
                return false;
            };

            // SAFETY: `in_params_def` is a valid WMI parameter class object.
            let in_inst = match unsafe { in_params_def.SpawnInstance(0) } {
                Ok(inst) => inst,
                Err(_) => return false,
            };

            let mut v_timeout = VARIANT::default();
            // SAFETY: Setting `vt = VT_I4` and matching union field `lVal` on a freshly initialized `VARIANT`.
            unsafe {
                (*v_timeout.Anonymous.Anonymous).vt = VT_I4;
                (*v_timeout.Anonymous.Anonymous).Anonymous.lVal = 0;
                let _ = in_inst.Put(w!("Timeout"), 0, &v_timeout, 0);
            }

            let mut v_bright = VARIANT::default();
            // SAFETY: Setting `vt = VT_UI1` and matching union field `bVal` on a freshly initialized `VARIANT`.
            unsafe {
                (*v_bright.Anonymous.Anonymous).vt = VT_UI1;
                (*v_bright.Anonymous.Anonymous).Anonymous.bVal = clamped as u8;
                let _ = in_inst.Put(w!("Brightness"), 0, &v_bright, 0);
            }

            let obj_path = BstrGuard::new(target_path.as_str());
            let method_name = BstrGuard::new("WmiSetBrightness");
            // SAFETY: `services`, `obj_path`, `method_name`, and `in_inst` are all valid for the synchronous WMI call.
            let hr = unsafe {
                services.ExecMethod(
                    obj_path.as_bstr(),
                    method_name.as_bstr(),
                    Default::default(),
                    None,
                    &in_inst,
                    None,
                    None,
                )
            };
            if hr.is_ok() {
                return true;
            }
            self.reset();
        }

        false
    }

    pub fn matches_device_path(wmi_instance_name: &str, device_path: &str) -> bool {
        luma_core::display::rules::matches_device_path(wmi_instance_name, device_path)
    }

    pub fn decode_uint16_safearray(v: &VARIANT) -> String {
        // SAFETY: Checks `VT_ARRAY` and non-null `parray` before invoking `SafeArray*` APIs
        // with element buffers matching the queried element vartype/size.
        unsafe {
            let inner = &v.Anonymous.Anonymous;
            if (inner.vt.0 & VT_ARRAY.0) == 0 {
                return String::new();
            }
            let parray = inner.Anonymous.parray;
            if parray.is_null() {
                return String::new();
            }

            let Ok(lower) = SafeArrayGetLBound(parray, 1) else {
                return String::new();
            };
            let Ok(upper) = SafeArrayGetUBound(parray, 1) else {
                return String::new();
            };
            if lower > upper {
                return String::new();
            }

            let mut elem_vt = match SafeArrayGetVartype(parray) {
                Ok(vt) if vt != VT_EMPTY => vt,
                _ => VARENUM(inner.vt.0 & VT_TYPEMASK.0),
            };
            if elem_vt == VT_EMPTY {
                elem_vt = VARENUM(inner.vt.0 & VT_TYPEMASK.0);
            }
            let elem_size = SafeArrayGetElemsize(parray) as usize;

            let mut units: Vec<u16> = Vec::new();
            for i in lower..=upper {
                let mut code: u32 = 0;
                let hr = if elem_vt == VT_I4
                    || elem_vt == VT_INT
                    || (elem_vt == VT_EMPTY && elem_size == size_of::<i32>())
                {
                    let mut val: i32 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut i32 as *mut c_void);
                    if r.is_ok() && val > 0 && val <= 0xFFFF {
                        code = val as u32;
                    }
                    r
                } else if elem_vt == VT_UI4 || elem_vt == VT_UINT {
                    let mut val: u32 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut u32 as *mut c_void);
                    if r.is_ok() && val > 0 && val <= 0xFFFF {
                        code = val;
                    }
                    r
                } else if elem_vt == VT_I2 {
                    let mut val: i16 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut i16 as *mut c_void);
                    if r.is_ok() && val > 0 {
                        code = (val as u16) as u32;
                    }
                    r
                } else if elem_vt == VT_UI2
                    || (elem_vt == VT_EMPTY && elem_size == size_of::<u16>())
                {
                    let mut val: u16 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut u16 as *mut c_void);
                    if r.is_ok() && val > 0 {
                        code = val as u32;
                    }
                    r
                } else if elem_vt == VT_UI1 || (elem_vt == VT_EMPTY && elem_size == size_of::<u8>())
                {
                    let mut val: u8 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut u8 as *mut c_void);
                    if r.is_ok() && val > 0 {
                        code = val as u32;
                    }
                    r
                } else if elem_vt == VT_I1 {
                    let mut val: i8 = 0;
                    let r = SafeArrayGetElement(parray, &i, &mut val as *mut i8 as *mut c_void);
                    if r.is_ok() && val > 0 {
                        code = (val as u8) as u32;
                    }
                    r
                } else {
                    continue;
                };

                if hr.is_ok() && code != 0 {
                    units.push(code as u16);
                }
            }

            let mut out = String::from_utf16_lossy(&units);
            while out.ends_with(|c: char| c == '\0' || c.is_whitespace()) {
                out.pop();
            }
            out
        }
    }
    pub fn backend_type(&self) -> BackendType {
        BackendType::Wmi
    }

    pub fn read_brightness(&mut self, monitor_id: &str) -> Result<Percent, CoreError> {
        self.get_brightness(monitor_id)
            .map(Percent::new_clamped)
            .ok_or_else(|| CoreError::Backend(format!("WMI read failed for {monitor_id}")))
    }

    pub fn write_brightness(&mut self, monitor_id: &str, value: Percent) -> Result<(), CoreError> {
        if self.set_brightness(monitor_id, value.as_i32()) {
            Ok(())
        } else {
            Err(CoreError::Backend(format!(
                "WMI write failed for {monitor_id}"
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{
        COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, SAFEARRAYBOUND,
    };
    use windows::Win32::System::Ole::{SafeArrayCreate, SafeArrayPutElement};
    use windows::Win32::System::Variant::VariantClear;

    fn make_safearray_variant(vt: VARENUM, codes: &[i32]) -> VARIANT {
        // SAFETY: Allocates a 1D `SAFEARRAY` of `vt`, populates elements matching `vt`,
        // and transfers ownership into the returned `VARIANT`.
        unsafe {
            let bound = SAFEARRAYBOUND {
                cElements: codes.len() as u32,
                lLbound: 0,
            };
            let psa = SafeArrayCreate(vt, 1, &bound);
            assert!(!psa.is_null());
            for (idx, &code) in codes.iter().enumerate() {
                let i = idx as i32;
                if vt == VT_I4 {
                    let v = code;
                    SafeArrayPutElement(psa, &i, &v as *const i32 as *const c_void).unwrap();
                } else if vt == VT_UI2 {
                    let v = code as u16;
                    SafeArrayPutElement(psa, &i, &v as *const u16 as *const c_void).unwrap();
                }
            }
            let mut var = VARIANT::default();
            (*var.Anonymous.Anonymous).vt = VARENUM(VT_ARRAY.0 | vt.0);
            (*var.Anonymous.Anonymous).Anonymous.parray = psa;
            var
        }
    }

    #[test]
    fn test_wmi_matching_and_safearray() {
        assert!(WmiBackend::matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8388688_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID8388688#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!WmiBackend::matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8388688_0",
            r"\\?\DISPLAY#DELA1B2#5&9999&0&UID1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        // Regression: no bidirectional substring collision (UID8 vs UID80) and no _digits stripping on devicePath
        assert!(!WmiBackend::matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID80#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!WmiBackend::matches_device_path(
            r"DISPLAY\BOE08B4\4&1a2b3c&0&UID8_0",
            r"\\?\DISPLAY#BOE08B4#4&1a2b3c&0&UID8_1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}"
        ));
        assert!(!WmiBackend::matches_device_path(
            "",
            r"\\?\DISPLAY#BOE08B4#1"
        ));

        // VT_ARRAY | VT_I4 (4-byte elements, real WmiMonitorID.UserFriendlyName shape)
        let mut v_i4 = make_safearray_variant(
            VT_I4,
            &[
                '2' as i32, '4' as i32, 'B' as i32, '3' as i32, '6' as i32, 'X' as i32, 'E' as i32,
                0, 0,
            ],
        );
        assert_eq!(WmiBackend::decode_uint16_safearray(&v_i4), "24B36XE");
        // SAFETY: `v_i4` owns a valid `SAFEARRAY` allocated by `make_safearray_variant`.
        unsafe {
            let _ = VariantClear(&mut v_i4);
        }

        // VT_ARRAY | VT_UI2
        let mut v_u16 = make_safearray_variant(
            VT_UI2,
            &[
                'D' as i32, 'e' as i32, 'l' as i32, 'l' as i32, ' ' as i32, 0,
            ],
        );
        assert_eq!(WmiBackend::decode_uint16_safearray(&v_u16), "Dell");
        // SAFETY: `v_u16` owns a valid `SAFEARRAY` allocated by `make_safearray_variant`.
        unsafe {
            let _ = VariantClear(&mut v_u16);
        }

        // Empty VARIANT
        let v_empty = VARIANT::default();
        assert!(WmiBackend::decode_uint16_safearray(&v_empty).is_empty());

        // Live read-only EnumerateFriendlyNames sanity check
        // SAFETY: `CoInitializeEx` paired with `CoUninitialize` only when `hr.is_ok()`.
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let mut wmi = WmiBackend::new();
            let names = wmi.enumerate_friendly_names();
            for entry in &names {
                assert!(!entry.instance_name.is_empty());
                assert!(!entry.friendly_name.is_empty());
            }
            drop(wmi);
            if hr.is_ok() {
                CoUninitialize();
            }
        }
    }
}
