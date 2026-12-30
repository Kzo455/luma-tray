//! Typed application event enum decoupling OS callbacks from `AppController`.
//!
//! Callbacks push [`AppEvent`] values into an `std::sync::mpsc` channel via
//! [`EventSender`], which coalesces a single [`WM_APP_EVENT_WAKE`] message to
//! wake the Win32 UI message loop. Existing `WM_APP_*` message IDs in
//! `luma_platform::msg` remain unchanged for Windows/tray/flyout/OSD/test parity.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use luma_core::types::{HidAction, MouseChordTarget, SyncMode};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

/// Single wake message posted to the host window when the [`AppEvent`] queue
/// transitions from empty/idle to having pending events.
///
/// Uses `WM_APP + 51` to avoid colliding with existing parity messages
/// (`WM_APP + 1..=11` and `WM_APP + 50`).
pub const WM_APP_EVENT_WAKE: u32 = WM_APP + 51;

/// Events dispatched to the application controller on the UI thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEvent {
    TrayLeftClick,
    TrayWheel {
        delta: i32,
    },
    TrayHoverCheck,
    MenuCommand {
        id: u32,
    },
    SetMonitorBrightness {
        monitor_id: String,
        value: i32,
    },
    ToggleMonitorLock {
        monitor_id: String,
    },
    SyncAllMonitors,
    SetSyncMode {
        mode: SyncMode,
    },
    ToggleSyncMode,
    RefreshMonitors,
    ReloadConfig,
    MonitorsUpdated,
    MouseChordWheel {
        target: MouseChordTarget,
        step_override: i32,
        raw_wheel_delta: i32,
        generation: u32,
    },
    MouseChordReplay {
        code: usize,
    },
    MouseLatencyFlush,
    AudioEndpointChanged,
    HidAction {
        action: HidAction,
        step_override: i32,
        is_absolute: bool,
        value: i32,
    },
    InternalPowerBrightness {
        percent: i32,
    },
    PowerStateChanged,
    DisplayChanged,
    ThemeChanged,
    ShowFlyout,
    RequestElevate,
    Exit,
}

/// Cloneable, thread-safe producer handle for [`AppEvent`].
#[derive(Debug, Clone)]
pub struct EventSender {
    tx: mpsc::Sender<AppEvent>,
    hwnd: isize,
    wake_pending: Arc<AtomicBool>,
}

impl EventSender {
    /// Enqueue an event and post [`WM_APP_EVENT_WAKE`] if no wake is currently pending.
    #[allow(unsafe_code)]
    pub fn send(&self, event: AppEvent) -> bool {
        if self.tx.send(event).is_err() {
            return false;
        }
        if self.hwnd != 0 && !self.wake_pending.swap(true, Ordering::AcqRel) {
            let hwnd = HWND(self.hwnd as *mut _);
            // SAFETY: `self.hwnd` is stored from a valid host window created by
            // `AppController::initialize`; `PostMessageW` safely rejects invalid
            // handles with an error without UB.
            let posted = unsafe {
                PostMessageW(Some(hwnd), WM_APP_EVENT_WAKE, WPARAM(0), LPARAM(0)).is_ok()
            };
            if !posted {
                self.wake_pending.store(false, Ordering::Release);
            }
        }
        true
    }
}

/// Single-consumer receiver handle owned by `AppController` on the UI thread.
#[derive(Debug)]
pub struct EventReceiver {
    rx: mpsc::Receiver<AppEvent>,
    wake_pending: Arc<AtomicBool>,
}

impl EventReceiver {
    /// Clear the pending-wake flag and drain all queued events in FIFO order.
    ///
    /// Clearing `wake_pending` **before** draining prevents lost wakeups: any
    /// event sent after the store sees `false` and posts a fresh wake message,
    /// while any event sent before is observed by the `try_recv` loop.
    pub fn drain(&self, mut handler: impl FnMut(AppEvent)) {
        self.wake_pending.store(false, Ordering::Release);
        while let Ok(event) = self.rx.try_recv() {
            handler(event);
        }
    }
}

/// Create a bounded-free [`AppEvent`] channel bound to `hwnd` for UI wakeups.
///
/// Passing `HWND::default()` creates an in-memory channel that never calls
/// `PostMessageW` (useful for unit tests).
pub fn event_channel(hwnd: HWND) -> (EventSender, EventReceiver) {
    let (tx, rx) = mpsc::channel();
    let wake_pending = Arc::new(AtomicBool::new(false));
    let sender = EventSender {
        tx,
        hwnd: hwnd.0 as isize,
        wake_pending: Arc::clone(&wake_pending),
    };
    let receiver = EventReceiver { rx, wake_pending };
    (sender, receiver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_channel_preserves_fifo_order() {
        let (tx, rx) = event_channel(HWND::default());
        assert!(tx.send(AppEvent::TrayLeftClick));
        assert!(tx.send(AppEvent::TrayWheel { delta: 5 }));
        assert!(tx.send(AppEvent::MenuCommand { id: 2001 }));
        assert!(tx.send(AppEvent::Exit));

        let mut received = Vec::new();
        rx.drain(|ev| received.push(ev));

        assert_eq!(
            received,
            vec![
                AppEvent::TrayLeftClick,
                AppEvent::TrayWheel { delta: 5 },
                AppEvent::MenuCommand { id: 2001 },
                AppEvent::Exit,
            ]
        );

        let mut empty = Vec::new();
        rx.drain(|ev| empty.push(ev));
        assert!(empty.is_empty());
    }

    #[test]
    fn wake_message_does_not_collide_with_parity_messages() {
        assert_eq!(WM_APP_EVENT_WAKE, WM_APP + 51);
        assert_ne!(WM_APP_EVENT_WAKE, luma_platform::msg::WM_APP_SHOW_FLYOUT);
        assert_ne!(
            WM_APP_EVENT_WAKE,
            luma_platform::msg::WM_APP_MOUSE_LATENCY_FLUSH
        );
    }
}
