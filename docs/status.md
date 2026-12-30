# LumaTray — Project Status

**Updated:** 2026-12-30  
**Repo:** `c:\Users\Kzo\Documents\luma-tray` (`origin`: `https://github.com/Kzo455/luma-tray.git`)

## Repository & Toolchain

- **Active branch:** `master` @ `9c554f5` (tracks `origin/master`, plus uncommitted local changes below).
  - `bf9784f`: `Merge rust-refactor: idiomatic Rust rewrite of LumaTray`
  - `9c554f5`: `Remove legacy C++ implementation; Rust workspace is now the only codebase` (retains `resources/` for `luma-tray/build.rs`).
  - Original C++ reference remains in git history at commit `e5c1122`.
- **Toolchain (`rust/rust-toolchain.toml`):** `stable-x86_64-pc-windows-gnullvm` (`rustc 1.101.0`, `cargo 1.101.0`, `llvm-mingw` clang `23.1.7`).
  ```powershell
  $env:CARGO_HOME = "C:\Users\Kzo\scoop\persist\rustup\.cargo"
  $env:RUSTUP_HOME = "C:\Users\Kzo\scoop\persist\rustup\.rustup"
  $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
  ```

## Current Working Changes (Uncommitted on `master`)

1. **HID short-packet regression fix** (`rust/crates/luma-platform/src/input/raw_input.rs`)
   - Originally introduced in commit `aa941e8` (in `rust/src/input/hid_listener.rs`, later moved to `raw_input.rs` in `f8a750b`).
   - `parse_hid_header` checked `buf_slice.len() < size_of::<RAWINPUT>()` (`48 B` on x64 due to `RAWMOUSE`), silently dropping 33–40 B Consumer Control reports (`0x0C:0x6F` / `0x0C:0x70`).
   - Fixed via `size_of::<RAWINPUTHEADER>()` + `std::mem::offset_of!(RAWINPUT, data.hid.*)` + bounds checks with unit tests.
2. **HID step override fix** (`rust/crates/luma-tray/src/app/{events,controller,commands}.rs`)
   - Originally introduced in `1c93fc4` (`refactor/app`), where `AppEvent::HidAction` hardcoded `delta = ±1` and bypassed `SyncEngine::handle_hid_action`.
   - Restored `(HidAction, step_override, is_absolute, value)` end-to-end and wired `engine.handle_hid_action`.
3. **Tray monitor summaries, per-monitor submenus, and Settings links** (`rust/crates/luma-tray/src/app/menu.rs`, `rust/crates/luma-tray/src/ui/tray_icon/{mod.rs,menu_builder.rs,tests.rs}`)
   - Added multiline per-monitor `%` tooltip, IDs `2020..=2023` (`ms-settings:display`, `ms-settings:sound`, `ms-settings:apps-volume`, `SyncAllMonitors`), and IDs `2200..=2327` (up to 16 monitors, stride 8).
4. **Native Windows 11 24H2 OSD & removal of custom `OsdWindow`** (`rust/crates/luma-platform/src/shell_osd.rs`, `rust/crates/luma-tray/src/app/{commands,controller}.rs`, `rust/crates/luma-tray/src/ui/mod.rs`, `rust/crates/luma-tray/src/ui/tray_icon/menu_builder.rs`)
   - Deleted custom D2D `rust/crates/luma-tray/src/ui/osd/`; retained `FlyoutWindow` (taskbar left-click popup).
   - Volume mouse chords keep exact `1%` steps via `IAudioEndpointVolume::SetMasterVolumeLevelScalar` and trigger Windows' native Volume OSD via `WM_SHELLHOOK` (`HSHELL_APPCOMMAND = 0x0C`, `APPCOMMAND_VOLUME_UP/DOWN << 16`).
   - Brightness adjustments trigger Windows' native Brightness OSD pill via `WM_SHELLHOOK` (`0x37`, `0`); on desktops without an internal WMI panel, `luma_platform::shell_osd` syncs the active power scheme's `Display brightness` AC/DC index (`PowerWriteACValueIndex` + `PowerSetActiveScheme`) first so the orange bar tracks real DDC/CI brightness instead of staying stuck at 100%.
   - Tray menu item renamed to **Show Native OSD on Shortcuts** (`config.show_osd`).
   - See [`docs/native-osd.md`](native-osd.md) for verified OS measurements and caveats.
5. **Per-monitor brightness lock** (`luma-core/src/{types.rs,config/,sync/mod.rs,ui/layout.rs}`, `luma-tray/src/app/{events,menu,commands,controller}.rs`, `luma-tray/src/ui/{flyout/,tray_icon/}`)
   - Added persistent `locked_monitors=id1,id2` under `[General]` in `config.ini` (`AppConfig::is_monitor_locked` / `toggle_monitor_lock`).
   - `SyncEngine` skips locked monitors on HID actions, mouse chords, power-brightness sync, `Sync All`, and direct individual writes, and computes the native OSD level from unlocked monitors (suppressing OSD when all monitors are locked).
   - Tray menu adds **Lock Brightness** at reserved offset `7` in each monitor's submenu (marking locked displays `[Locked]` in the menu and `(Locked)` in the tooltip).
   - `FlyoutWindow` adds a per-row **Lock** / **Locked** toggle pill next to the backend badge, disables dragging/scrolling on locked sliders, and dims locked slider fills.
6. **Manifest cleanup** (`rust/Cargo.toml`, `rust/crates/luma-platform/Cargo.toml`, `rust/crates/luma-tray/Cargo.toml`)
   - Removed unused `log` dependency from the workspace and both crates.

## Latest Verification

- `cargo fmt --all --manifest-path rust/Cargo.toml --check`: pass
- `cargo clippy --workspace --all-targets --manifest-path rust/Cargo.toml -- -D warnings`: pass (0 errors, 0 warnings)
- `cargo test --workspace --manifest-path rust/Cargo.toml`: **68 passed, 0 failed, 0 ignored** (`luma-core`: 36, `luma-platform`: 19, `luma-tray`: 13)
- `cargo build --release --manifest-path rust/Cargo.toml`: `rust/target/release/luma-tray.exe` — **690,688 bytes (~674.5 KB)**

## Environment Notes

- **OS:** Windows 10 IoT Enterprise LTSC 2024 / 24H2 (`26100.10251`, `IoTEnterpriseS`).
- **Monitors:** `DISPLAY\AOC2403` (`24B36XE`) and `DISPLAY\RTK2555` (`Generic Monitor`). No internal WMI panel (`WmiMonitorBrightness: Not supported`).
- **Audio endpoint:** 51 discrete steps (`2%` grid for `VK_VOLUME_*`), `[-60.00, 0.00] dB`, `0.50 dB` increment; `SetMasterVolumeLevelScalar` provides `1%` precision.
- **Config (`%APPDATA%\LumaTray\config.ini`):** `sync_mode=relative`, `hid_step=10`, `show_osd=1`, `hid_inspector=0`, `binding0=mouse4,brightness,0,0`, `binding1=mouse5,volume,0,0`, `brightness_step=5`, `volume_step=1`, `button_mode=auto`, `latency_log=1`, HID bindings `0x0C:0x6F` up / `0x0C:0x70` down (`step_override=0`).
- **HID devices present:** Consumer Control endpoints under `VID_1C4F`, `VID_046D`, `VID_001F`, and Bluetooth `VID_038F`.

## Manual Verification Checklist

Launch `rust/target/release/luma-tray.exe` directly and confirm:

1. Mouse5 + wheel steps volume by `1%` and displays the native bottom-center Windows Volume OSD with exact odd/even numbers and no jump.
2. Mouse4 + wheel adjusts DDC/CI brightness on `24B36XE` and `RTK2555` and shows the native Windows brightness sun pill whose orange bar reflects the real `%` (without numeric text).
3. Physical hardware brightness keys step by `hid_step` (`10%`) — if any key is missed, enable `hid_inspector=1` and inspect `%APPDATA%\LumaTray\hid_inspector.log`.
4. Left-clicking the tray icon opens `FlyoutWindow`; right-clicking shows per-monitor submenus, Settings links, and **Show Native OSD on Shortcuts**.
5. Commit and push to `origin/master` once satisfied.
