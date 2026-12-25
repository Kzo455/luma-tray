# LumaTray

A lightweight Windows system tray utility written in Rust for controlling display brightness (WMI, DDC/CI, HDR) and system audio, with HID, mouse chord, and power-state input support.

## Features

- **Display Control**: WMI, DDC/CI, and HDR brightness/display management (`luma-platform::display`, `luma-tray::services::monitor_manager`).
- **Audio Control**: System audio controller (`luma-platform::audio`).
- **Input & Power**: HID listener, mouse chord detection, and power event listener (`luma-platform::input`, `luma-core::input`).
- **System Tray UI**: Tray icon, flyout window, OSD window, and Windows startup integration (`luma-tray::ui`, `luma-platform::startup`).

## Requirements

- Windows 10/11
- Rust toolchain pinned in [`rust/rust-toolchain.toml`](rust/rust-toolchain.toml) (`stable-x86_64-pc-windows-gnullvm`)
- `llvm-mingw` toolchain (used for compiling Windows resources via `embed-resource`)

## Build & Test

```powershell
cd rust
cargo build --release
cargo test --workspace
```

The release executable is written to `rust/target/release/luma-tray.exe`.

## Project Structure

- `rust/crates/luma-core/` — Pure domain logic (`#![forbid(unsafe_code)]`, no `windows` dependency): config, sync engine, display rules, HID/mouse processors, UI layout math
- `rust/crates/luma-platform/` — Win32/COM/D2D/WMI/DXVA2/HID/Audio platform wrappers
- `rust/crates/luma-tray/` — Application composition root, typed `AppEvent` loop, monitor manager service, tray icon, flyout, and OSD windows
- `resources/` — Application manifest, resource script, icons, and resource ID header
- [`rust/ARCHITECTURE.md`](rust/ARCHITECTURE.md) — Crate graph, event flow, and `unsafe` policy
