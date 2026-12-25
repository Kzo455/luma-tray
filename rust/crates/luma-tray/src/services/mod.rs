//! Background application services.

pub mod monitor_manager;

pub use monitor_manager::{MonitorManager, PendingWriteState, WriteFnForTest};
