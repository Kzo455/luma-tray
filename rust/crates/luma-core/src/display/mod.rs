//! Pure display domain logic (coalescing write queue, topology/backend rules).

pub mod coalescing_queue;

pub use coalescing_queue::{BrightnessCommand, CoalescingQueue};
