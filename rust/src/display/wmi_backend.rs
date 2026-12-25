//! WMI internal monitor brightness backend.
//! Mirror of `src/display/wmi_backend.h` and `src/display/wmi_backend.cpp`.

use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{w, BSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};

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
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

use crate::core::types::clamp_brightness;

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

fn normalize_pnp_segment(raw: &str, strip_wmi_instance_suffix: bool) -> String {
    let mut s: String = raw
        .chars()
        .map(|ch| {
            let mapped = if ch == '#' { '\\' } else { ch };
            mapped.to_lowercase().next().unwrap_or(mapped)
        })
        .collect();

    if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    if let Some(brace_pos) = s.find(r"\{") {
        s.truncate(brace_pos);
    }
    while s.ends_with('\\') {
        s.pop();
    }
    // Strip trailing _0 suffix from WMI InstanceName only (never from DisplayConfig devicePath)
    if strip_wmi_instance_suffix {
        if let Some(under_pos) = s.rfind('_') {
            let suffix = &s[under_pos + 1..];
            if !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()) {
                s.truncate(under_pos);
            }
        }
    }
    s
}

fn variant_to_brightness(v: &VARIANT) -> i32 {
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
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        if inner.vt == VT_BSTR && !inner.Anonymous.bstrVal.is_empty() {
            Some(String::from_utf16_lossy(&*inner.Anonymous.bstrVal))
        } else {
            None
        }
    }
}

fn variant_is_false_bool(v: &VARIANT) -> bool {
    unsafe {
        let inner = &v.Anonymous.Anonymous;
        inner.vt == VT_BOOL && !inner.Anonymous.boolVal.as_bool()
    }
}

#[derive(Default)]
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

        let locator: IWbemLocator =
            match unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) } {
                Ok(loc) => loc,
                Err(_) => return false,
            };

        let ns = BSTR::from(r"ROOT\WMI");
        let services = match unsafe {
            locator.ConnectServer(&ns, &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
        } {
            Ok(svc) => svc,
            Err(_) => return false,
        };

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

        let wql = BSTR::from("WQL");
        let query =
            BSTR::from("SELECT InstanceName, CurrentBrightness, Active FROM WmiMonitorBrightness");
        let enumerator: IEnumWbemClassObject = match unsafe {
            services.ExecQuery(
                &wql,
                &query,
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
            let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else {
                break;
            };

            let mut v_active = VARIANT::default();
            if unsafe { obj.Get(w!("Active"), 0, &mut v_active, None, None) }.is_ok()
                && variant_is_false_bool(&v_active)
            {
                continue;
            }

            let mut v_name = VARIANT::default();
            if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_name, None, None) }.is_err() {
                continue;
            }
            let Some(instance_name) = variant_to_string(&v_name) else {
                continue;
            };

            let mut v_bright = VARIANT::default();
            let mut pct = 50;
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

        let wql = BSTR::from("WQL");
        let query = BSTR::from("SELECT InstanceName, UserFriendlyName FROM WmiMonitorID");
        let enumerator: IEnumWbemClassObject = match unsafe {
            services.ExecQuery(
                &wql,
                &query,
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
            let hr = unsafe { enumerator.Next(2000, &mut objs, &mut returned) };
            if hr.is_err() || returned == 0 {
                break;
            }
            let Some(obj) = objs[0].take() else {
                break;
            };

            let mut v_inst = VARIANT::default();
            if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_inst, None, None) }.is_err() {
                continue;
            }
            let Some(instance_name) = variant_to_string(&v_inst) else {
                continue;
            };

            let mut v_friendly = VARIANT::default();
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

            let wql = BSTR::from("WQL");
            let query =
                BSTR::from("SELECT InstanceName, __PATH FROM WmiMonitorBrightnessMethods");
            let enumerator: IEnumWbemClassObject = match unsafe {
                services.ExecQuery(
                    &wql,
                    &query,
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
                let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
                if hr.is_err() || returned == 0 {
                    break;
                }
                let Some(obj) = objs[0].take() else {
                    break;
                };

                let mut v_name = VARIANT::default();
                if unsafe { obj.Get(w!("InstanceName"), 0, &mut v_name, None, None) }.is_err() {
                    continue;
                }
                let Some(name) = variant_to_string(&v_name) else {
                    continue;
                };
                if name == instance_name {
                    let mut v_path = VARIANT::default();
                    if unsafe { obj.Get(w!("__PATH"), 0, &mut v_path, None, None) }.is_ok() {
                        if let Some(p) = variant_to_string(&v_path) {
                            target_path = p;
                        }
                    }
                    break;
                }
            }

            if target_path.is_empty() {
                return false;
            }

            let cls_name = BSTR::from("WmiMonitorBrightnessMethods");
            let mut cls: Option<IWbemClassObject> = None;
            if unsafe { services.GetObject(&cls_name, Default::default(), None, Some(&mut cls), None) }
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
            if unsafe { cls.GetMethod(w!("WmiSetBrightness"), 0, &mut in_params_def, std::ptr::null_mut()) }
                .is_err()
            {
                return false;
            }
            let Some(in_params_def) = in_params_def else {
                return false;
            };

            let in_inst = match unsafe { in_params_def.SpawnInstance(0) } {
                Ok(inst) => inst,
                Err(_) => return false,
            };

            let mut v_timeout = VARIANT::default();
            unsafe {
                (*v_timeout.Anonymous.Anonymous).vt = VT_I4;
                (*v_timeout.Anonymous.Anonymous).Anonymous.lVal = 0;
                let _ = in_inst.Put(w!("Timeout"), 0, &v_timeout, 0);
            }

            let mut v_bright = VARIANT::default();
            unsafe {
                (*v_bright.Anonymous.Anonymous).vt = VT_UI1;
                (*v_bright.Anonymous.Anonymous).Anonymous.bVal = clamped as u8;
                let _ = in_inst.Put(w!("Brightness"), 0, &v_bright, 0);
            }

            let obj_path = BSTR::from(target_path.as_str());
            let method_name = BSTR::from("WmiSetBrightness");
            let hr = unsafe {
                services.ExecMethod(&obj_path, &method_name, Default::default(), None, &in_inst, None, None)
            };
            if hr.is_ok() {
                return true;
            }
            self.reset();
        }

        false
    }

    pub fn matches_device_path(wmi_instance_name: &str, device_path: &str) -> bool {
        if wmi_instance_name.is_empty() || device_path.is_empty() {
            return false;
        }
        let norm_wmi = normalize_pnp_segment(wmi_instance_name, true);
        let norm_dev = normalize_pnp_segment(device_path, false);
        if norm_wmi.is_empty() || norm_dev.is_empty() {
            return false;
        }
        norm_wmi == norm_dev
    }

    pub fn decode_uint16_safearray(v: &VARIANT) -> String {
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
                } else if elem_vt == VT_UI1
                    || (elem_vt == VT_EMPTY && elem_size == size_of::<u8>())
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED, SAFEARRAYBOUND,
    };
    use windows::Win32::System::Ole::{SafeArrayCreate, SafeArrayPutElement};
    use windows::Win32::System::Variant::VariantClear;

    fn make_safearray_variant(vt: VARENUM, codes: &[i32]) -> VARIANT {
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
        assert!(!WmiBackend::matches_device_path("", r"\\?\DISPLAY#BOE08B4#1"));

        // VT_ARRAY | VT_I4 (4-byte elements, real WmiMonitorID.UserFriendlyName shape)
        let mut v_i4 = make_safearray_variant(
            VT_I4,
            &[
                '2' as i32, '4' as i32, 'B' as i32, '3' as i32, '6' as i32, 'X' as i32, 'E' as i32,
                0, 0,
            ],
        );
        assert_eq!(WmiBackend::decode_uint16_safearray(&v_i4), "24B36XE");
        unsafe {
            let _ = VariantClear(&mut v_i4);
        }

        // VT_ARRAY | VT_UI2
        let mut v_u16 = make_safearray_variant(
            VT_UI2,
            &['D' as i32, 'e' as i32, 'l' as i32, 'l' as i32, ' ' as i32, 0],
        );
        assert_eq!(WmiBackend::decode_uint16_safearray(&v_u16), "Dell");
        unsafe {
            let _ = VariantClear(&mut v_u16);
        }

        // Empty VARIANT
        let v_empty = VARIANT::default();
        assert!(WmiBackend::decode_uint16_safearray(&v_empty).is_empty());

        // Live read-only EnumerateFriendlyNames sanity check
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
