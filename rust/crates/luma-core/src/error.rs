//! Domain error types for `luma-core`.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("brightness value {0} is out of range 0..=100")]
    BrightnessOutOfRange(i32),

    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("monitor not found: {0}")]
    MonitorNotFound(String),

    #[error("backend error: {0}")]
    Backend(String),

    #[error("audio control error: {0}")]
    Audio(String),
}
