# LumaTray Rust Port Guide

This directory contains the Rust port of LumaTray (originally C++20 Win32).
All original C++ files under `src/`, `tests/`, `resources/`, `CMakeLists.txt`, `CMakePresets.json`, and `README.md` MUST remain untouched as the reference implementation.

## Toolchain & Build

- **Toolchain**: `stable-x86_64-pc-windows-gnullvm` (pinned in [`rust-toolchain.toml`](./rust-toolchain.toml)), matching the installed `llvm-mingw` clang toolchain.
- **Rust / Cargo**: `rustc 1.101.0` / `cargo 1.101.0`
- **Build & Test**:
  ```powershell
  cd rust
  cargo build
  cargo test
  ```
  If `cargo` is not yet in your shell `PATH`:
  ```powershell
  $env:CARGO_HOME = "C:\Users\Kzo\scoop\persist\rustup\.cargo"
  $env:RUSTUP_HOME = "C:\Users\Kzo\scoop\persist\rustup\.rustup"
  $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
  ```
- **Resources**: `build.rs` compiles `../resources/app.rc` (manifest + dark/light icons) using `embed-resource`. Because `app.manifest` requests `level="highestAvailable"`, `[[bin]]` sets `test = false` in `Cargo.toml` so `cargo test` executes library/integration test binaries without triggering UAC elevation error 740 (matching C++ `luma_tests`, which also omits `app.rc`).

## Module Mapping & Ownership

| C++ File(s) | Rust File | Owner Worker |
|---|---|---|
| `src/core/types.h` | `rust/src/core/types.rs` | `architect` (ported in Phase 1) |
| `src/core/com_utils.h` | `rust/src/core/com_utils.rs` | `core` |
| `src/core/config.h`, `src/core/config.cpp` | `rust/src/core/config.rs` | `core` |
| `src/core/elevation.h`, `src/core/elevation.cpp` | `rust/src/core/elevation.rs` | `core` |
| `src/core/sync_engine.h`, `src/core/sync_engine.cpp` | `rust/src/core/sync_engine.rs` | `core` |
| `src/display/coalescing_queue.h` | `rust/src/display/coalescing_queue.rs` | `display` |
| `src/display/display_topology.h`, `src/display/display_topology.cpp` | `rust/src/display/display_topology.rs` | `display` |
| `src/display/wmi_backend.h`, `src/display/wmi_backend.cpp` | `rust/src/display/wmi_backend.rs` | `display` |
| `src/display/ddcci_backend.h`, `src/display/ddcci_backend.cpp` | `rust/src/display/ddcci_backend.rs` | `display` |
| `src/display/hdr_backend.h`, `src/display/hdr_backend.cpp` | `rust/src/display/hdr_backend.rs` | `display` |
| `src/display/monitor_manager.h`, `src/display/monitor_manager.cpp` | `rust/src/display/monitor_manager.rs` | `display` |
| `src/input/hid_listener.h`, `src/input/hid_listener.cpp` | `rust/src/input/hid_listener.rs` | `input` |
| `src/input/power_listener.h`, `src/input/power_listener.cpp` | `rust/src/input/power_listener.rs` | `input` |
| `src/audio/audio_controller.h`, `src/audio/audio_controller.cpp` | `rust/src/audio/audio_controller.rs` | `input` |
| `src/input/mouse_chord.h`, `src/input/mouse_chord.cpp` | `rust/src/input/mouse_chord.rs` | `mouse` |
| `src/ui/theme_utils.h` | `rust/src/ui/theme_utils.rs` | `ui-windows` |
| `src/ui/flyout_window.h`, `src/ui/flyout_window.cpp` | `rust/src/ui/flyout_window.rs` | `ui-windows` |
| `src/ui/osd_window.h`, `src/ui/osd_window.cpp` | `rust/src/ui/osd_window.rs` | `ui-windows` |
| `src/ui/tray_icon.h`, `src/ui/tray_icon.cpp` | `rust/src/ui/tray_icon.rs` | `ui-shell` |
| `src/ui/startup.h`, `src/ui/startup.cpp` | `rust/src/ui/startup.rs` | `ui-shell` |
| `src/main.cpp` | `rust/src/main.rs` | `ui-shell` |

## C++ Test Mapping (17 tests in `tests/test_main.cpp`)

| # | C++ Test Function | Target Rust Module | Owner Worker |
|---|---|---|---|
| 1 | `TestConfig` | `core::config` | `core` |
| 2 | `TestSyncEngineAbsoluteAndAntiLoop` | `core::sync_engine` | `core` |
| 3 | `TestSyncEngineRelativeAndPerMonitor` | `core::sync_engine` | `core` |
| 4 | `TestHidProcessorRepeatAndCustom` | `input::hid_listener` | `input` |
| 5 | `TestCoalescingQueue` | `display::coalescing_queue` | `display` |
| 6 | `TestDisplayTopologyAndWmiMatching` | `display::{display_topology, wmi_backend}` | `display` |
| 7 | `TestTwinkleTrayExternalMonitorMatchingAndRules` | `display::{ddcci_backend, hdr_backend}` | `display` |
| 8 | `TestEdgeCases` | `core::sync_engine` + `input::hid_listener` | `core` / `input` |
| 9 | `TestFlyoutWindowDpiAndLayout` | `ui::flyout_window` | `ui-windows` |
| 10 | `TestHidListenerRegisterUnregister` | `input::hid_listener` | `input` |
| 11 | `TestMonitorManagerLiveRefresh` | `display::monitor_manager` | `display` |
| 12 | `TestMonitorManagerWorkerWriteFailureAndSeqRace` | `display::monitor_manager` | `display` |
| 13 | `TestTrayWheelAndDeltaSync` | `ui::tray_icon` | `ui-shell` |
| 14 | `TestElevationUipiAndStartupHelpers` | `core::elevation` + `ui::startup` | `core` / `ui-shell` |
| 15 | `TestMouseChordProcessorAndExcludedProcesses` | `input::mouse_chord` | `mouse` |
| 16 | `TestAudioControllerAndOsdSmoke` | `audio::audio_controller` + `ui::osd_window` | `input` / `ui-windows` |
| 17 | `TestUnifiedGlobalMouseHookAndTrayNoDoubleStep` | `input::mouse_chord` + `ui::tray_icon` | `mouse` / `ui-shell` |

## Parity Rules

1. **Config file location, format, and keys (`config.cpp`)**:
   - Exact same default directory/path (`%APPDATA%\LumaTray\config.ini`), inspector log path, and mouse latency log path.
   - Exact same INI sections (`[General]`, `[HidBindings]`, `[MouseShortcuts]`) and key names.
   - Strip UTF-8 BOM on load; ignore legacy `gamma_*` keys and never emit them.
   - Clamp `hid_step` to `1..=50`, `mouse_brightness_step` / `mouse_volume_step` to `1..=50`, `step_override` to `0..=50`.
   - Support backward-compatible `xbutton1_brightness` / `xbutton2_volume` and aliases for `button_mode` (`auto`, `defer`/`always-defer`/`always_defer`, `passthrough`/`always-pass-through`/`always_pass_through`).
2. **Registry & Task Scheduler entries**:
   - Startup Run key: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value name `LumaTray`.
   - Scheduled task name: `LumaTray` in root folder `\`.
   - Theme registry keys: `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize` (`SystemUsesLightTheme`, `AppsUseLightTheme`).
   - Accent color: `HKCU\Software\Microsoft\Windows\DWM` (`AccentColor`, `0xAABBGGRR`).
3. **Window messages (`WM_APP + N`)**:
   - `WM_APP_TRAY = WM_APP + 1`
   - `WM_APP_MONITORS_UPDATED = WM_APP + 2`
   - `WM_APP_BRIGHTNESS_CHANGED = WM_APP + 3`
   - `WM_APP_SHOW_OSD = WM_APP + 4`
   - `WM_APP_HID_INSPECTOR_EVENT = WM_APP + 5`
   - `WM_APP_TRAY_WHEEL = WM_APP + 6`
   - `WM_APP_TRAY_HOVER_CHECK = WM_APP + 7`
   - `WM_APP_MOUSE_CHORD_WHEEL = WM_APP + 8`
   - `WM_APP_MOUSE_CHORD_REPLAY = WM_APP + 9`
   - `WM_APP_AUDIO_ENDPOINT_CHANGED = WM_APP + 10`
   - `WM_APP_MOUSE_LATENCY_FLUSH = WM_APP + 11`
   - `WM_APP_SHOW_FLYOUT = WM_APP + 50`
4. **Menu IDs, Timer IDs, Mutex & Window Class**:
   - Menu IDs `2001..=2014`, `2100..=2149` (see `ui::tray_icon::menu_id`).
   - Timer IDs: HID repeat `1001`, Tray hover check `2001`, OSD hide `3001`, Refresh debounce `4001`, Mouse watchdog `5001`.
   - Single-instance mutex: `Local\LumaTray_SingleInstance_Mutex`.
   - Host window class: `LumaTray_HostWindow`.
   - Mouse injected extra info magic: `0x4D43_4844`.
5. **Algorithms & Timings**:
   - SyncEngine: `ANTI_LOOP_WINDOW_MS = 600`, `COINCIDENT_POWER_WINDOW_MS = 100`.
   - HidInputProcessor: `INITIAL_REPEAT_DELAY_MS = 400`, `REPEAT_INTERVAL_MS = 120`, `MAX_HOLD_DURATION_MS = 10_000`.
   - MouseChordProcessor: `MAX_HOLD_DURATION_MS = 10_000`, `WATCHDOG_INTERVAL_MS = 1000`.
   - DdcCiBackend: 3-tier matching (`description` -> `display_device` -> `qdc_index`), `MAX_RETRIES = 3`, `RETRY_DELAY_MS = 50`, VCP codes `0x10` / `0x13` / `0x6B`.
   - HdrSdrBackend: `80..=480` nits (step 4) mapped linearly to `0..=100%`.
   - FlyoutWindow: `WIDTH_DIP = 360.0`, `PADDING_DIP = 16.0`, `HEADER_HEIGHT_DIP = 52.0`, `ROW_HEIGHT_DIP = 72.0`.
   - OsdWindow: `WIDTH_DIP = 224.0`, `HEIGHT_DIP = 48.0`, `HIDE_DELAY_MS = 1500`.
   - TrayIcon: `HOVER_CHECK_INTERVAL_MS = 100`, `WHEEL_DELTA_PER_NOTCH = 120`, `DEFAULT_STEP_PER_NOTCH = 5`.
