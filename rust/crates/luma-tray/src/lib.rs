#![deny(unsafe_code)]

//! LumaTray application crate: composition root, background services, and UI windows.
//!
//! `unsafe` is denied by default across `luma-tray`. Only explicit UI/interop
//! modules carrying `#[allow(unsafe_code)]` may call Win32 FFI directly while
//! Phase B refactors migrate remaining raw calls into `luma-platform`.

pub mod app;
pub mod services;
pub mod ui;
