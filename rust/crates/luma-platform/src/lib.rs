//! Win32 and COM platform layer for LumaTray.
//!
//! All raw OS/COM FFI lives here behind safe, RAII-guarded Rust APIs.

pub mod audio;
pub mod com;
pub mod config;
pub mod d2d;
pub mod display;
pub mod elevation;
pub mod error;
pub mod handle;
pub mod input;
pub mod msg;
pub mod registry;
pub mod shell_osd;
pub mod startup;
pub mod sync_engine;
pub mod theme;
pub mod timer;
pub mod types;
pub mod wide;
pub mod window;

pub use error::PlatformError;
pub use msg::*;
