//! Domain error types for `luma-core`.

use thiserror::Error;

/// Structured errors produced while parsing or validating INI configuration values.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ConfigError {
    #[error("unknown sync mode: {0:?}")]
    UnknownSyncMode(String),

    #[error("unknown HID action: {0:?}")]
    UnknownHidAction(String),

    #[error("unknown HID value mode: {0:?}")]
    UnknownHidValueMode(String),

    #[error("unknown mouse button trigger: {0:?}")]
    UnknownMouseButtonTrigger(String),

    #[error("unknown mouse chord target: {0:?}")]
    UnknownMouseChordTarget(String),

    #[error("unknown mouse button mode: {0:?}")]
    UnknownMouseButtonMode(String),

    #[error("invalid integer value: {0:?}")]
    InvalidInteger(String),

    #[error("invalid boolean value: {0:?}")]
    InvalidBoolean(String),

    #[error("invalid binding syntax: {0}")]
    InvalidBinding(String),
}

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

impl From<ConfigError> for CoreError {
    fn from(err: ConfigError) -> Self {
        Self::InvalidConfig(err.to_string())
    }
}
