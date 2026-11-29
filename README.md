# LumaTray

A lightweight Windows system tray utility written in C++20 for controlling display brightness (WMI, DDC/CI, HDR) and system audio, with HID, mouse chord, and power-state input support.

## Features

- **Display Control**: WMI, DDC/CI, and HDR brightness/display management (`src/display/`).
- **Audio Control**: System audio controller (`src/audio/`).
- **Input & Power**: HID listener, mouse chord detection, and power event listener (`src/input/`).
- **System Tray UI**: Tray icon, flyout window, OSD window, and Windows startup integration (`src/ui/`).

## Requirements

- Windows 10/11 (`_WIN32_WINNT=0x0A00`)
- CMake 3.24+
- C++20 compiler (e.g. MinGW-w64 GCC / Clang)

## Build

```powershell
cmake --preset default
cmake --build build
```

Or manually:

```powershell
cmake -B build
cmake --build build
```

## Project Structure

- `src/core/` — Configuration, elevation, sync engine, and shared types
- `src/display/` — Monitor manager, WMI, DDC/CI, HDR backends, and display topology
- `src/audio/` — Audio controller
- `src/input/` — HID, mouse chord, and power listeners
- `src/ui/` — Tray icon, flyout, OSD, and startup helpers
- `resources/` — Application manifest, icons, and resource scripts
- `tests/` — Unit tests
