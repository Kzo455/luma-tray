# LumaTray Rust Port Guide

> **Note:** The original C++ sources were removed from the tree after the port was completed; see git history (commit `e5c1122` on `master`) for the reference implementation.

This directory contains the Rust port of LumaTray (originally C++20 Win32).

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

| # | C++ Test Function | Rust Test Function(s) | Status |
|---|---|---|---|
| 1 | `TestConfig` | `core::config::tests::test_config` | PASS |
| 2 | `TestSyncEngineAbsoluteAndAntiLoop` | `core::sync_engine::tests::test_sync_engine_absolute_and_anti_loop` | PASS |
| 3 | `TestSyncEngineRelativeAndPerMonitor` | `core::sync_engine::tests::test_sync_engine_relative_and_per_monitor` | PASS |
| 4 | `TestHidProcessorRepeatAndCustom` | `input::hid_listener::tests::test_hid_processor_repeat_and_custom` | PASS |
| 5 | `TestCoalescingQueue` | `display::coalescing_queue::tests::test_coalescing_queue` | PASS |
| 6 | `TestDisplayTopologyAndWmiMatching` | `display::display_topology::tests::test_display_topology_helpers_and_live_enum`, `display::wmi_backend::tests::test_wmi_matching_and_safearray` | PASS |
| 7 | `TestTwinkleTrayExternalMonitorMatchingAndRules` | `display::ddcci_backend::tests::test_twinkle_tray_external_monitor_matching_and_rules`, `display::ddcci_backend::tests::test_ddcci_live_probe_sanity`, `display::hdr_backend::tests::test_hdr_nits_percent_conversion` | PASS |
| 8 | `TestEdgeCases` | `core::sync_engine::tests::test_edge_cases_core`, `input::hid_listener::tests::test_hid_inspector_disabled_produces_no_logs` | PASS |
| 9 | `TestFlyoutWindowDpiAndLayout` | `ui::flyout_window::tests::test_flyout_window_dpi_and_layout` | PASS |
| 10 | `TestHidListenerRegisterUnregister` | `input::hid_listener::tests::test_hid_listener_register_unregister` | PASS |
| 11 | `TestMonitorManagerLiveRefresh` | `display::monitor_manager::tests::test_monitor_manager_live_refresh` | PASS |
| 12 | `TestMonitorManagerWorkerWriteFailureAndSeqRace` | `display::monitor_manager::tests::test_monitor_manager_worker_write_failure_and_seq_race` | PASS |
| 13 | `TestTrayWheelAndDeltaSync` | `ui::tray_icon::tests::test_wheel_delta_accumulator`, `ui::tray_icon::tests::test_wheel_message_and_step_clamping`, `ui::tray_icon::tests::test_is_non_tray_explorer_class` | PASS |
| 14 | `TestElevationUipiAndStartupHelpers` | `core::elevation::tests::test_elevation_and_uipi_helpers`, `ui::startup::tests::test_startup_helpers_and_path_matching` | PASS |
| 15 | `TestMouseChordProcessorAndExcludedProcesses` | `input::mouse_chord::tests::test_mouse_chord_processor_and_excluded_processes` | PASS |
| 16 | `TestAudioControllerAndOsdSmoke` | `audio::audio_controller::tests::test_audio_controller_smoke`, `ui::osd_window::tests::test_osd_window_smoke` | PASS |
| 17 | `TestUnifiedGlobalMouseHookAndTrayNoDoubleStep` | `input::mouse_chord::tests::test_unified_global_mouse_hook_part`, `ui::tray_icon::tests::test_tray_hover_hook_and_raw_mouse_fallback` | PASS |

Additional Rust-only tests:
- `input::power_listener::tests::handle_power_broadcast_brightness_and_wake`
- `ui::theme_utils::tests::fluent_blue_fallback_matches_rgb_0_120_212`
- `ui::theme_utils::tests::read_reg_dword_missing_key_returns_none`
- `ui::theme_utils::tests::theme_helpers_do_not_panic`

## Final Verification Results (`rust-port`)

- `cargo test`: **30 passed, 0 failed, 0 ignored** (+ 0 doc-tests)
- `cargo clippy --no-deps`: **0 errors** (22 minor style warnings in lib, 2 in bin)
- `cargo build --release`: **OK** (0 errors, 0 warnings)
- Release binary: `rust/target/release/luma-tray.exe` — **975,872 bytes (0.93 MB)**
- Smoke launch: `luma-tray.exe` launched (`pid=20524`) and exited cleanly with `exitCode=0` (no crash/panic).
- C++ reference untouched: `git diff master..rust-port --stat -- src tests CMakeLists.txt CMakePresets.json resources README.md` is empty.
- No remaining `todo!()` / `unimplemented!()` macros in `rust/src/`.

## Known Non-Blocking Gaps / Follow-ups

1. `rust/src/input/hid_listener.rs`: uses local `default_inspector_log_path()` (reading `APPDATA`) instead of `ConfigManager::get_inspector_log_path()`.
2. `rust/src/display/monitor_manager.rs`: defines a private `ComInitGuard` duplicating `crate::core::com_utils::ComInitGuard`.
3. `rust/src/input/mouse_chord.rs`: test-only `default_mouse_config()` duplicates default `AppConfig` locally (stale comment at line 4021 referencing `todo!()`). Production `flush_latency_logs()` already calls `ConfigManager::get_mouse_latency_log_path()`.
4. Local Win32 constants defined where `windows 0.101.0` omits them or to avoid extra `Cargo.toml` features:
   - `display/display_topology.rs`: `EDD_GET_DEVICE_INTERFACE_NAME` (`0x1`)
   - `display/wmi_backend.rs`: `RPC_C_AUTHN_WINNT` (`10`), `RPC_C_AUTHZ_NONE` (`0`)
   - `display/hdr_backend.rs`: `DEVICE_INFO_*`, `DISPLAYCONFIG_COLOR_ENCODING_RGB` (`0`)
   - `ui/tray_icon.rs`: `NIN_KEYSELECT = NIN_SELECT | 0x1`, pure-Rust `mul_div`
   - `ui/startup.rs`: pure-Rust `expand_env_vars` (avoids `Win32_System_Environment`)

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


## Refactor Results (`rust-refactor`)

Refactored into a 3-crate Cargo workspace (edition 2024, resolver 3) — see [`ARCHITECTURE.md`](./ARCHITECTURE.md) for the crate graph and module ownership.

- **Crates**: `luma-core` (`#![forbid(unsafe_code)]`, zero `windows` dep), `luma-platform` (shared Win32/COM foundation & OS adapters), `luma-tray` (`#![deny(unsafe_code)]` at root, `AppEvent` architecture, thin `main.rs`).
- **Workspace Lints**: `unsafe_op_in_unsafe_fn = "deny"`, `clippy::all = "deny"`, `clippy::undocumented_unsafe_blocks = "deny"`, `missing_debug_implementations = "warn"`.
- **Verification**:
  - `cargo fmt --all --check`: OK
  - `cargo clippy --workspace --all-targets -- -D warnings`: OK (0 errors, 0 warnings)
  - `cargo test --workspace`: **62 passed, 0 failed, 0 ignored** (`luma-core`: 35, `luma-platform`: 15, `luma-tray`: 12) — up from 30 on `rust-port`
  - `cargo build --release` (`lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true`): **678,912 bytes (663.0 KB)** vs 975,872 bytes on `rust-port` (-30.4%) and 731,648 bytes C++ (-7.2%)
  - Smoke launch: exited cleanly with code `0`
- **All 3 known non-blocking gaps resolved**:
  1. `hid_device.rs` now uses `ConfigManager::get_inspector_log_path()`.
  2. `monitor_manager.rs` uses shared `luma_platform::com::ComInitGuard` (0 `unsafe` in production code).
  3. Stale `todo!()` comment removed in `mouse_hook/tests.rs`.
- **Branch isolation**: `rust-port` untouched at `2bec99e`; zero changes to original C++ files vs `master`.
