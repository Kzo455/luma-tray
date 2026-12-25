//! Configuration persistence (INI format, parity with `src/core/config.h` / `config.cpp`).

use std::path::{Path, PathBuf};

use crate::core::types::AppConfig;

pub struct ConfigManager;

impl ConfigManager {
    pub fn get_default_config_dir() -> PathBuf {
        todo!("port ConfigManager::GetDefaultConfigDir")
    }

    pub fn get_default_config_path() -> PathBuf {
        todo!("port ConfigManager::GetDefaultConfigPath")
    }

    pub fn get_inspector_log_path() -> PathBuf {
        todo!("port ConfigManager::GetInspectorLogPath")
    }

    pub fn get_mouse_latency_log_path() -> PathBuf {
        todo!("port ConfigManager::GetMouseLatencyLogPath")
    }

    pub fn create_default() -> AppConfig {
        todo!("port ConfigManager::CreateDefault")
    }

    pub fn load_from_file(_path: &Path) -> Option<AppConfig> {
        todo!("port ConfigManager::LoadFromFile")
    }

    pub fn save_to_file(_path: &Path, _config: &AppConfig) -> bool {
        todo!("port ConfigManager::SaveToFile")
    }

    pub fn load_or_create_default(_path: Option<&Path>) -> AppConfig {
        todo!("port ConfigManager::LoadOrCreateDefault")
    }

    pub fn parse_ini(_content: &str) -> AppConfig {
        todo!("port ConfigManager::ParseIni")
    }

    pub fn serialize_ini(_config: &AppConfig) -> String {
        todo!("port ConfigManager::SerializeIni")
    }
}
