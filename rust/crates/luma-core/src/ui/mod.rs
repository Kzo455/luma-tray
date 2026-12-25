//! Pure UI layout math, hit-testing, and wheel accumulation.
//!
//! Zero Win32 dependency — all logic here is cross-platform unit-testable.

pub mod layout;
pub mod wheel;

pub use wheel::WheelDeltaAccumulator;
