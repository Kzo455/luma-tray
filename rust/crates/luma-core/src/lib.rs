#![forbid(unsafe_code)]

//! Pure, cross-platform domain logic for LumaTray.
//!
//! This crate has NO dependency on `windows` and forbids all `unsafe` code.
//! It can be built and unit-tested on any host platform.

pub mod config;
pub mod display;
pub mod error;
pub mod input;
pub mod sync;
pub mod types;
pub mod ui;

pub use error::CoreError;
pub use types::*;
