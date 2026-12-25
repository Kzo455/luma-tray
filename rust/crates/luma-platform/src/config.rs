//! Platform configuration wrapper around pure [`luma_core::config`].
//!
//! Only OS-specific known-folder path resolution (`%APPDATA%\LumaTray\...`) lives here;
//! all INI parsing, serialization, defaults, and clamping live in `luma-core`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

pub use luma_core::config::{
    create_default, default_hid_bindings, default_mouse_shortcuts, load_from_file, parse_ini,
    save_to_file, serialize_ini,
};
use luma_core::types::AppConfig;

#[derive(Debug)]
pub struct ConfigManager;

impl ConfigManager {
    pub fn get_default_config_dir() -> PathBuf {
        // SAFETY: `SHGetKnownFolderPath` allocates a task-memory UTF-16 string on success;
        // we read it immediately and free it with `CoTaskMemFree` before returning.
        let base = unsafe {
            SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, None)
                .ok()
                .and_then(|pwstr| {
                    let s = pwstr.to_string().ok();
                    CoTaskMemFree(Some(pwstr.0 as *const c_void));
                    s
                })
        }
        .or_else(|| std::env::var("APPDATA").ok())
        .unwrap_or_else(|| ".".to_string());

        PathBuf::from(base).join("LumaTray")
    }

    pub fn get_default_config_path() -> PathBuf {
        Self::get_default_config_dir().join("config.ini")
    }

    pub fn get_inspector_log_path() -> PathBuf {
        Self::get_default_config_dir().join("hid_inspector.log")
    }

    pub fn get_mouse_latency_log_path() -> PathBuf {
        Self::get_default_config_dir().join("mouse_latency.log")
    }

    pub fn create_default() -> AppConfig {
        luma_core::config::create_default()
    }

    pub fn load_from_file(path: &Path) -> Option<AppConfig> {
        luma_core::config::load_from_file(path)
    }

    pub fn save_to_file(path: &Path, config: &AppConfig) -> bool {
        luma_core::config::save_to_file(path, config)
    }

    pub fn load_or_create_default(path: Option<&Path>) -> AppConfig {
        let target = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::get_default_config_path);
        if let Some(cfg) = Self::load_from_file(&target) {
            return cfg;
        }
        let cfg = Self::create_default();
        let _ = Self::save_to_file(&target, &cfg);
        cfg
    }

    pub fn parse_ini(content: &str) -> AppConfig {
        luma_core::config::parse_ini(content)
    }

    pub fn serialize_ini(config: &AppConfig) -> String {
        luma_core::config::serialize_ini(config)
    }
}
