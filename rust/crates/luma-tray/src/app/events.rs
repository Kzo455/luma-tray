//! Typed application event enum decoupling OS callbacks from `AppController`.
//!
//! Phase B owner: `domain-app` will wire all `main.rs` callbacks through `AppEvent`.

use luma_core::types::{MouseChordTarget, SyncMode};

/// Events dispatched to the application controller on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    TrayLeftClick,
    TrayWheel { delta: i32 },
    TrayHoverCheck,
    MenuCommand { id: u32 },
    SetMonitorBrightness { monitor_id: String, value: i32 },
    SyncAllMonitors,
    SetSyncMode { mode: SyncMode },
    ToggleSyncMode,
    RefreshMonitors,
    ReloadConfig,
    MonitorsUpdated,
    MouseChordWheel { target: MouseChordTarget, step_override: i32, raw_wheel_delta: i32, generation: u32 },
    MouseChordReplay { code: usize },
    MouseLatencyFlush,
    AudioEndpointChanged,
    HidAction { delta: i32, is_absolute: bool, value: i32 },
    InternalPowerBrightness { percent: i32 },
    PowerStateChanged,
    DisplayChanged,
    ThemeChanged,
    ShowFlyout,
    RequestElevate,
    Exit,
}
