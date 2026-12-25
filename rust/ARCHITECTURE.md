# LumaTray Rust Architecture

This workspace splits LumaTray into three crates with a strict dependency direction:

```
luma-tray  ──►  luma-platform  ──►  luma-core
     └──────────────────────────────▲
```

- **`luma-core`** (`#![forbid(unsafe_code)]`, **no `windows` dependency**)
  - Pure, cross-platform testable domain logic: types, `Percent` newtype, `CoreError`, trait seams (`Clock`, `BrightnessBackend`, `VolumeControl`), coalescing command queue, and (Phase B) INI config parsing, brightness sync engine, HID report matching, mouse chord state machine, and UI layout math.
- **`luma-platform`** (all Win32/COM FFI)
  - Shared foundation: `wide.rs`, `handle.rs`, `com.rs`, `registry.rs`, `window.rs`, `msg.rs`, `timer.rs`, `error.rs`.
  - OS integrations: `elevation.rs`, `startup.rs`, `theme.rs`, `audio.rs`, `d2d.rs`, `display/{topology,wmi,ddcci,hdr}.rs`, `input/{raw_input,hid_device,power,mouse_hook}.rs`.
  - *Temporary Phase A shims* (to be migrated to `luma-core` in Phase B): `types.rs` (`MonitorInfo` with `HMONITOR`/`LUID`), `config.rs`, `sync_engine.rs`.
- **`luma-tray`** (`#![deny(unsafe_code)]` with temporary per-module `#[allow(unsafe_code)]`)
  - Binary composition root (`main.rs`), `app/{events,controller,commands,menu}.rs`, `services/monitor_manager.rs`, and `ui/{tray_icon,flyout,osd}.rs`.
  - `build.rs` compiles `../../../resources/app.rc` via `embed-resource`.
  - `[[bin]] test = false` because `main.rs` is a `#![windows_subsystem = "windows"]` GUI entry point; unit tests live in the `luma_tray` library target (`src/lib.rs`).

## Event Flow

1. OS events arrive at `luma-platform` listeners (`window.rs`, `input/*`, `audio.rs`) or `luma-tray/src/ui/*`.
2. Callbacks emit typed `AppEvent` values (see `luma-tray/src/app/events.rs`).
3. `AppController` executes pure domain transitions via `luma-core` (`SyncEngine`, config, mouse/HID logic), enqueues hardware writes on `MonitorManager`'s `CoalescingQueue`, and updates UI views.
4. `MonitorManager`'s background MTA worker thread pops coalesced writes/refreshes, invokes `luma-platform::display` backends, and posts `WM_APP_MONITORS_UPDATED` back to the host window.

## `unsafe` Policy

- **`luma-core`**: `#![forbid(unsafe_code)]`. Zero `unsafe` allowed ever.
- **`luma-platform`**: `unsafe` permitted only inside FFI wrappers; every `unsafe` block must document its invariants (`// SAFETY: ...`). Workspace lints currently warn on `unsafe_op_in_unsafe_fn`, `missing_debug_implementations`, `clippy::all`, and `clippy::undocumented_unsafe_blocks` (TODO Phase C: flip to `"deny"`).
- **`luma-tray`**: `#![deny(unsafe_code)]` at crate root. Only modules awaiting Phase B migration (`services/monitor_manager.rs`, `ui/{tray_icon,flyout,osd}.rs`, and `main.rs`) carry temporary `#[allow(unsafe_code)]`.

## How to Add a Brightness Backend

1. Add a variant to `BackendType` in `luma-core/src/types.rs` (if new).
2. Implement `luma_core::types::BrightnessBackend` in a new module under `luma-platform/src/display/`.
3. Wire discovery and write dispatch in `luma-tray/src/services/monitor_manager.rs`.
4. Add pure unit tests in `luma-core` using a mock `BrightnessBackend`.

## How to Add a Config / Input Binding

1. Extend the relevant pure struct/enum in `luma-core/src/types.rs`.
2. Update pure INI parsing/serialization and defaults in `luma-core/src/config/mod.rs` (temporarily `luma-platform/src/config.rs`).
3. Update matching logic in `luma-core/src/input/{hid,mouse}/mod.rs`.
4. Add unit tests for parsing round-trips and matching behavior.

## Phase B Domain Worker Ownership

| Worker | Primary Ownership (Exclusive Edit Scope) |
|---|---|
| `domain-core` | `luma-core/src/{config,sync}/`, `luma-platform/src/{config,sync_engine}.rs` |
| `domain-display` | `luma-core/src/display/`, `luma-platform/src/display/`, `luma-platform/src/types.rs` (`MonitorInfo` decoupling), `luma-tray/src/services/monitor_manager.rs` |
| `domain-input` | `luma-core/src/input/hid/`, `luma-platform/src/input/{raw_input,hid_device,power}.rs`, `luma-platform/src/audio.rs` |
| `domain-mouse` | `luma-core/src/input/mouse/`, `luma-platform/src/input/mouse_hook.rs` |
| `domain-ui` | `luma-core/src/ui/`, `luma-platform/src/{d2d,theme,startup,elevation}.rs`, `luma-tray/src/ui/` |
| `domain-app` | `luma-tray/src/main.rs`, `luma-tray/src/app/` |
