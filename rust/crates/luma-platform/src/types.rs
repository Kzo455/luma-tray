//! Platform types module.
//!
//! Re-exports pure types from `luma_core::types` and temporarily hosts
//! `MonitorInfo` (which still carries Win32 `HMONITOR` and `LUID`).
//!
//! TODO(Phase B / domain-display): decouple `MonitorInfo` from `HMONITOR`/`LUID`
//! and move it to `luma-core`.

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Gdi::HMONITOR;

pub use crate::msg::*;
pub use luma_core::types::*;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    pub id: String,
    pub name: String,
    pub gdi_device_name: String,
    pub device_path: String,
    pub wmi_instance_name: String,
    pub h_monitor: HMONITOR,
    pub adapter_id: LUID,
    pub target_id: u32,
    pub is_internal: bool,
    pub backend: BackendType,
    pub brightness: i32, // 0..100
    pub supports_brightness: bool,
}

impl Default for MonitorInfo {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            gdi_device_name: String::new(),
            device_path: String::new(),
            wmi_instance_name: String::new(),
            h_monitor: HMONITOR::default(),
            adapter_id: LUID::default(),
            target_id: 0,
            is_internal: false,
            backend: BackendType::None,
            brightness: 50,
            supports_brightness: false,
        }
    }
}

// SAFETY: HMONITOR is an opaque Win32 handle safe to send between threads when used as an identifier.
unsafe impl Send for MonitorInfo {}
// SAFETY: HMONITOR is an opaque Win32 handle safe to share across threads when used as an identifier.
unsafe impl Sync for MonitorInfo {}
