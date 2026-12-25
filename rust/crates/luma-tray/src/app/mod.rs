//! Application orchestration layer (event enum, controller, commands, menu).

pub mod commands;
pub mod controller;
pub mod events;
pub mod menu;

pub use events::AppEvent;
