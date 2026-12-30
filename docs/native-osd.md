# Native Windows 11 24H2 OSD Integration

All findings below were verified directly on the target OS (`Windows 10 IoT Enterprise LTSC 2024 / 24H2`, build `26100.10251`, `EditionID: IoTEnterpriseS`) with two external DDC/CI monitors (`DISPLAY\AOC2403` / `24B36XE`, `DISPLAY\RTK2555` / `Generic Monitor`) and no internal WMI laptop panel (`WmiMonitorBrightness` returns `Not supported`).

## Host Window

On Windows 11 24H2, the native bottom-center OSD pill is rendered by an `explorer.exe`-owned window:

- Class: `XamlExplorerHostIslandWindow`
- Band: `18` (above standard desktop bands; `EnumWindows` does **not** report its visibility transitions — locate it with `FindWindowExW` + `GetWindowBand`)
- Idle geometry (1920x1080, taskbar top at `y=1032`): `(875, 971, 1044, 1032)` (`169x61`)
- Volume pill geometry: `(843, 970, 1077, 1032)` (`234x62`)
- Brightness pill geometry: `(854, 971, 1066, 1032)` (`212x61`)

## Empirical Behavior Matrix

| Method | Volume / State Change | Native OSD Visible | Notes |
|---|---|---|---|
| `IAudioEndpointVolume::SetMasterVolumeLevelScalar(val, NULL)` | Exact `1%` | No | Silent |
| `IAudioEndpointVolume::SetMasterVolumeLevelScalar(val, &guid)` | Exact `1%` | No | Silent |
| `IAudioEndpointVolume::VolumeStepUp(NULL)` | `+2%` (51-step grid) | No | Silent |
| `SendInput(VK_VOLUME_UP/DOWN)` | Snaps to 51-step (`2%`) grid (e.g. `13%` -> `16%`) | Yes | Loses exact `1%` step |
| `WM_APPCOMMAND` (`0x0319`) to `Shell_TrayWnd` | Snaps to 51-step (`2%`) grid | Yes | Overwrites `0ms` scalar follow-up; jumps temporarily |
| **`SetMasterVolumeLevelScalar(target, NULL)` then `PostMessageW(explorer WorkerW, WM_SHELLHOOK, 0x0C, APPCOMMAND_VOLUME_UP/DOWN << 16)`** | **Exact `1%` (zero jump)** | **Yes** | **Used by LumaTray (`luma_platform::shell_osd`)** |
| `WM_SHELLHOOK` (`0x0C`, `lParam=0`) | None | No | Requires `APPCOMMAND_* << 16` |
| `WM_SHELLHOOK` (`0x37`, `0`) to `Shell_TrayWnd` | None | No | Wrong target HWND |
| **`PowerWriteACValueIndex` + `PowerSetActiveScheme` then `WM_SHELLHOOK` (`0x37`, `0`) to `explorer WorkerW`** | None (updates scheme index only when no WMI panel exists) | **Yes** | **Used by LumaTray; native sun bar accurately reflects `%` (still no numeric text)** |
| `PowerWriteACValueIndex` *without* `PowerSetActiveScheme`, then `WM_SHELLHOOK` (`0x37`, `0`) | Updates stored index | Yes | Bar stays stale at old value (e.g. 100%) |
| `WM_SHELLHOOK` (`0x38` / `0x36` / `0x39`) to `explorer WorkerW` or `HWND_BROADCAST` | None | No | Ignored on build `26100.10251` |

## Why `WorkerW` Resolution Matters

Sending `WM_SHELLHOOK` to `Shell_TrayWnd` fails silently. Both `HSHELL_APPCOMMAND` (`0x0C`) and `0x37` are handled by an `explorer.exe` `WorkerW` top-level window (never hardcode its HWND — `luma_platform::shell_osd` resolves `Shell_TrayWnd`'s PID dynamically and sends non-blocking `PostMessageW` to all `WorkerW` windows owned by that PID). This survives Explorer restarts and avoids stalling on hung windows from `HWND_BROADCAST`.

## Known Platform Limits

1. **Brightness bar on external monitors:** On desktops without a WMI laptop panel, the native brightness OSD pill reads the active power scheme's `Display brightness` index (`SUB_VIDEO` `7516b95f-f776-4464-8c53-06167f40cc99`, setting `aded5e82-b909-4619-9949-f5d71dac0bcb`), which defaults to `0x64` (`100`). Updating it via `PowerWriteACValueIndex` (or `DC` on battery) **plus** `PowerSetActiveScheme` moves the native orange bar to the exact DDC/CI level (without requiring admin privileges and without triggering `PBT_POWERSETTINGCHANGE` loops). Windows still omits the numeric `%` text, and `lParam` on `WM_SHELLHOOK(0x37)` is ignored. On laptops with an internal WMI panel, `commands.rs` passes `None` so it never interferes with the hardware backlight.
2. **COM shell interfaces:** `ImmersiveShell` (`{C2F03A33-21F5-47FA-B4BB-156362A2F239}`) and `QueryService({41f9d2fb-7834-4ab6-8b1b-73e74064b465})` both succeed (`S_OK`, backed by `OneCoreUAPCommonProxyStub.dll` / `twinui.dll`) on build `26100.10251`, but are not needed because `WM_SHELLHOOK` already triggers both native pills cleanly.
3. **Internal shell hook contract:** `WM_SHELLHOOK` `0x37` and `HSHELL_APPCOMMAND` forwarding rely on `explorer.exe` behavior. Failures are non-fatal: audio and DDC/CI adjustments still execute normally if the shell hook post returns `false`.

## Implementation

- Helper module: `rust/crates/luma-platform/src/shell_osd.rs` (`show_native_volume_osd`, `show_native_brightness_osd`, `NativeVolumeDirection`)
- Call sites: `rust/crates/luma-tray/src/app/commands.rs` (`adjust_brightness_by_delta`, `handle_mouse_chord_wheel`, `handle_hid_action`)
- Gating: controlled by `show_osd` in `%APPDATA%\LumaTray\config.ini` (toggled via tray menu item **Show Native OSD on Shortcuts**) and suppressed while `FlyoutWindow` is visible.
- Custom D2D `OsdWindow` (`rust/crates/luma-tray/src/ui/osd/`) has been removed; `FlyoutWindow` (taskbar left-click popup) is retained.
