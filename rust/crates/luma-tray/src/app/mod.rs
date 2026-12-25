//! Application orchestration layer (event enum, controller, commands, menu).

pub mod commands;
pub mod controller;
pub mod events;
pub mod menu;

pub use controller::{AppController, HOST_CLASS_NAME, HOST_WINDOW_TITLE};
pub use events::{AppEvent, EventReceiver, EventSender, WM_APP_EVENT_WAKE, event_channel};
pub use menu::{MenuAction, classify_menu_command, menu_id};
