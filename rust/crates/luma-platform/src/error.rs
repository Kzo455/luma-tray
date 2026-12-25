//! Platform error types wrapping Win32/COM errors.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("Win32/COM error: {0}")]
    Win32(#[from] windows_core::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("domain error: {0}")]
    Core(#[from] luma_core::CoreError),

    #[error("registry error ({operation}): {detail}")]
    Registry {
        operation: &'static str,
        detail: String,
    },

    #[error("window error: {0}")]
    Window(String),

    #[error("COM initialization failed: {0:#x}")]
    ComInit(i32),

    #[error("{0}")]
    Other(String),
}
