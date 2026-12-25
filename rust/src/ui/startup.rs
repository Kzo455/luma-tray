//! Windows startup registration (Registry Run key + Task Scheduler).
//! Mirror of `src/ui/startup.h`.

pub struct StartupManager;

impl StartupManager {
    pub fn is_enabled() -> bool {
        todo!("port StartupManager::IsEnabled")
    }

    pub fn set_enabled(_enabled: bool) -> bool {
        todo!("port StartupManager::SetEnabled")
    }

    pub fn migrate_legacy_startup_if_needed() {
        todo!("port StartupManager::MigrateLegacyStartupIfNeeded")
    }

    pub fn is_registry_startup_enabled(_value_name: &str) -> bool {
        todo!("port StartupManager::IsRegistryStartupEnabled")
    }

    pub fn set_registry_startup_enabled(_enabled: bool, _value_name: &str) -> bool {
        todo!("port StartupManager::SetRegistryStartupEnabled")
    }

    pub fn is_scheduled_task_enabled(_task_name: &str) -> bool {
        todo!("port StartupManager::IsScheduledTaskEnabled")
    }

    pub fn set_scheduled_task_enabled(_enabled: bool, _task_name: &str) -> bool {
        todo!("port StartupManager::SetScheduledTaskEnabled")
    }

    pub fn matches_executable_path(_command_line: &str, _exe_path: &str) -> bool {
        todo!("port StartupManager::MatchesExecutablePath")
    }
}
