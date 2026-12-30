//! Context menu construction IDs and command classification.
//!
//! All menu ID constants (`2001..=2014`, `2100..=2149`) match C++
//! `src/ui/tray_icon.h` and `rust/PORTING.md` exactly.

use luma_platform::types::{
    MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN, MouseButtonMode,
    MouseButtonTrigger, MouseChordTarget, SyncMode,
};

/// Numeric Win32 menu item identifiers (parity with C++ `src/ui/tray_icon.h`).
#[allow(non_camel_case_types)]
pub mod menu_id {
    pub const IDM_MODE_ABSOLUTE: u32 = 2001;
    pub const IDM_MODE_RELATIVE: u32 = 2002;
    pub const IDM_TOGGLE_OSD: u32 = 2003;
    pub const IDM_TOGGLE_INSPECTOR: u32 = 2005;
    pub const IDM_OPEN_INSPECTOR_LOG: u32 = 2006;
    pub const IDM_OPEN_CONFIG: u32 = 2007;
    pub const IDM_REFRESH_MONITORS: u32 = 2008;
    pub const IDM_TOGGLE_STARTUP: u32 = 2009;
    pub const IDM_EXIT: u32 = 2010;
    pub const IDM_RUN_AS_ADMIN: u32 = 2011;
    pub const IDM_RELOAD_CONFIG: u32 = 2014;

    pub const IDM_OPEN_DISPLAY_SETTINGS: u32 = 2020;
    pub const IDM_OPEN_SOUND_SETTINGS: u32 = 2021;
    pub const IDM_OPEN_VOLUME_MIXER: u32 = 2022;
    pub const IDM_SYNC_ALL_MONITORS: u32 = 2023;

    pub const IDM_MONITOR_BASE: u32 = 2200;
    pub const MONITOR_ID_STRIDE: u32 = 8;
    pub const MAX_MENU_MONITORS: usize = 16;
    pub const MONITOR_OFFSET_DEC10: u32 = 0;
    pub const MONITOR_OFFSET_INC10: u32 = 1;
    pub const MONITOR_OFFSET_SET_0: u32 = 2;
    pub const MONITOR_OFFSET_SET_25: u32 = 3;
    pub const MONITOR_OFFSET_SET_50: u32 = 4;
    pub const MONITOR_OFFSET_SET_75: u32 = 5;
    pub const MONITOR_OFFSET_SET_100: u32 = 6;
    pub const MONITOR_OFFSET_TOGGLE_LOCK: u32 = 7;

    pub const IDM_MOUSE_BRIGHTNESS_NONE: u32 = 2100;
    pub const IDM_MOUSE_BRIGHTNESS_X1: u32 = 2101;
    pub const IDM_MOUSE_BRIGHTNESS_X2: u32 = 2102;
    pub const IDM_MOUSE_BRIGHTNESS_MIDDLE: u32 = 2103;
    pub const IDM_MOUSE_BRIGHTNESS_RIGHT: u32 = 2104;
    pub const IDM_MOUSE_BRIGHTNESS_WHEEL: u32 = 2105;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_CTRL: u32 = 2106;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_ALT: u32 = 2107;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_SHIFT: u32 = 2108;
    pub const IDM_MOUSE_BRIGHTNESS_MOD_WIN: u32 = 2109;

    pub const IDM_MOUSE_VOLUME_NONE: u32 = 2110;
    pub const IDM_MOUSE_VOLUME_X1: u32 = 2111;
    pub const IDM_MOUSE_VOLUME_X2: u32 = 2112;
    pub const IDM_MOUSE_VOLUME_MIDDLE: u32 = 2113;
    pub const IDM_MOUSE_VOLUME_RIGHT: u32 = 2114;
    pub const IDM_MOUSE_VOLUME_WHEEL: u32 = 2115;
    pub const IDM_MOUSE_VOLUME_MOD_CTRL: u32 = 2116;
    pub const IDM_MOUSE_VOLUME_MOD_ALT: u32 = 2117;
    pub const IDM_MOUSE_VOLUME_MOD_SHIFT: u32 = 2118;
    pub const IDM_MOUSE_VOLUME_MOD_WIN: u32 = 2119;

    pub const IDM_MOUSE_BRIGHTNESS_STEP_1: u32 = 2120;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_2: u32 = 2121;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_3: u32 = 2122;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_5: u32 = 2123;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_10: u32 = 2124;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_15: u32 = 2125;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_20: u32 = 2126;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC: u32 = 2127;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC: u32 = 2128;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_INC5: u32 = 2129;

    pub const IDM_MOUSE_VOLUME_STEP_1: u32 = 2130;
    pub const IDM_MOUSE_VOLUME_STEP_2: u32 = 2131;
    pub const IDM_MOUSE_VOLUME_STEP_3: u32 = 2132;
    pub const IDM_MOUSE_VOLUME_STEP_5: u32 = 2133;
    pub const IDM_MOUSE_VOLUME_STEP_10: u32 = 2134;
    pub const IDM_MOUSE_VOLUME_STEP_15: u32 = 2135;
    pub const IDM_MOUSE_VOLUME_STEP_20: u32 = 2136;
    pub const IDM_MOUSE_VOLUME_STEP_INC: u32 = 2137;
    pub const IDM_MOUSE_VOLUME_STEP_DEC: u32 = 2138;
    pub const IDM_MOUSE_VOLUME_STEP_INC5: u32 = 2139;

    pub const IDM_MOUSE_SWAP_TARGETS: u32 = 2140;
    pub const IDM_MOUSE_INVERT_BRIGHTNESS: u32 = 2141;
    pub const IDM_MOUSE_INVERT_VOLUME: u32 = 2142;
    pub const IDM_MOUSE_BRIGHTNESS_STEP_DEC5: u32 = 2143;
    pub const IDM_MOUSE_VOLUME_STEP_DEC5: u32 = 2144;

    pub const IDM_MOUSE_BTN_MODE_AUTO: u32 = 2145;
    pub const IDM_MOUSE_BTN_MODE_DEFER: u32 = 2146;
    pub const IDM_MOUSE_BTN_MODE_PASSTHROUGH: u32 = 2147;
    pub const IDM_MOUSE_TOGGLE_LATENCY_LOG: u32 = 2148;
    pub const IDM_MOUSE_OPEN_LATENCY_LOG: u32 = 2149;
}

/// Typed action decoded from a Win32 tray context menu command ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    SetSyncMode(SyncMode),
    ClearTargetButton(MouseChordTarget),
    SetTargetButton {
        target: MouseChordTarget,
        button: MouseButtonTrigger,
    },
    ToggleTargetModifier {
        target: MouseChordTarget,
        modifier: u8,
    },
    SetTargetStep {
        target: MouseChordTarget,
        step: i32,
    },
    AdjustTargetStep {
        target: MouseChordTarget,
        delta: i32,
    },
    SwapTargets,
    ToggleInvert(MouseChordTarget),
    SetButtonMode(MouseButtonMode),
    ToggleLatencyLog,
    OpenLatencyLog,
    ToggleOsd,
    ToggleInspector,
    OpenInspectorLog,
    OpenConfig,
    ReloadAndRefresh,
    OpenDisplaySettings,
    OpenSoundSettings,
    OpenVolumeMixer,
    SyncAllMonitors,
    AdjustMonitorBrightness {
        index: usize,
        delta: i32,
    },
    SetMonitorBrightness {
        index: usize,
        percent: i32,
    },
    ToggleMonitorLock {
        index: usize,
    },
    ToggleStartup,
    RunAsAdmin,
    Exit,
}

/// Classify a raw Win32 menu command ID into a typed [`MenuAction`].
pub fn classify_menu_command(id: u32) -> Option<MenuAction> {
    use menu_id::*;
    Some(match id {
        IDM_MODE_ABSOLUTE => MenuAction::SetSyncMode(SyncMode::Absolute),
        IDM_MODE_RELATIVE => MenuAction::SetSyncMode(SyncMode::Relative),

        IDM_MOUSE_BRIGHTNESS_NONE => MenuAction::ClearTargetButton(MouseChordTarget::Brightness),
        IDM_MOUSE_BRIGHTNESS_X1 => MenuAction::SetTargetButton {
            target: MouseChordTarget::Brightness,
            button: MouseButtonTrigger::XButton1,
        },
        IDM_MOUSE_BRIGHTNESS_X2 => MenuAction::SetTargetButton {
            target: MouseChordTarget::Brightness,
            button: MouseButtonTrigger::XButton2,
        },
        IDM_MOUSE_BRIGHTNESS_MIDDLE => MenuAction::SetTargetButton {
            target: MouseChordTarget::Brightness,
            button: MouseButtonTrigger::Middle,
        },
        IDM_MOUSE_BRIGHTNESS_RIGHT => MenuAction::SetTargetButton {
            target: MouseChordTarget::Brightness,
            button: MouseButtonTrigger::Right,
        },
        IDM_MOUSE_BRIGHTNESS_WHEEL => MenuAction::SetTargetButton {
            target: MouseChordTarget::Brightness,
            button: MouseButtonTrigger::None,
        },
        IDM_MOUSE_BRIGHTNESS_MOD_CTRL => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Brightness,
            modifier: MOUSE_MOD_CTRL,
        },
        IDM_MOUSE_BRIGHTNESS_MOD_ALT => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Brightness,
            modifier: MOUSE_MOD_ALT,
        },
        IDM_MOUSE_BRIGHTNESS_MOD_SHIFT => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Brightness,
            modifier: MOUSE_MOD_SHIFT,
        },
        IDM_MOUSE_BRIGHTNESS_MOD_WIN => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Brightness,
            modifier: MOUSE_MOD_WIN,
        },

        IDM_MOUSE_VOLUME_NONE => MenuAction::ClearTargetButton(MouseChordTarget::Volume),
        IDM_MOUSE_VOLUME_X1 => MenuAction::SetTargetButton {
            target: MouseChordTarget::Volume,
            button: MouseButtonTrigger::XButton1,
        },
        IDM_MOUSE_VOLUME_X2 => MenuAction::SetTargetButton {
            target: MouseChordTarget::Volume,
            button: MouseButtonTrigger::XButton2,
        },
        IDM_MOUSE_VOLUME_MIDDLE => MenuAction::SetTargetButton {
            target: MouseChordTarget::Volume,
            button: MouseButtonTrigger::Middle,
        },
        IDM_MOUSE_VOLUME_RIGHT => MenuAction::SetTargetButton {
            target: MouseChordTarget::Volume,
            button: MouseButtonTrigger::Right,
        },
        IDM_MOUSE_VOLUME_WHEEL => MenuAction::SetTargetButton {
            target: MouseChordTarget::Volume,
            button: MouseButtonTrigger::None,
        },
        IDM_MOUSE_VOLUME_MOD_CTRL => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Volume,
            modifier: MOUSE_MOD_CTRL,
        },
        IDM_MOUSE_VOLUME_MOD_ALT => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Volume,
            modifier: MOUSE_MOD_ALT,
        },
        IDM_MOUSE_VOLUME_MOD_SHIFT => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Volume,
            modifier: MOUSE_MOD_SHIFT,
        },
        IDM_MOUSE_VOLUME_MOD_WIN => MenuAction::ToggleTargetModifier {
            target: MouseChordTarget::Volume,
            modifier: MOUSE_MOD_WIN,
        },

        IDM_MOUSE_BRIGHTNESS_STEP_1 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 1,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_2 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 2,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_3 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 3,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_5 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 5,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_10 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 10,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_15 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 15,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_20 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Brightness,
            step: 20,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_INC => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Brightness,
            delta: 1,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_DEC => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Brightness,
            delta: -1,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_INC5 => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Brightness,
            delta: 5,
        },
        IDM_MOUSE_BRIGHTNESS_STEP_DEC5 => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Brightness,
            delta: -5,
        },

        IDM_MOUSE_VOLUME_STEP_1 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 1,
        },
        IDM_MOUSE_VOLUME_STEP_2 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 2,
        },
        IDM_MOUSE_VOLUME_STEP_3 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 3,
        },
        IDM_MOUSE_VOLUME_STEP_5 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 5,
        },
        IDM_MOUSE_VOLUME_STEP_10 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 10,
        },
        IDM_MOUSE_VOLUME_STEP_15 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 15,
        },
        IDM_MOUSE_VOLUME_STEP_20 => MenuAction::SetTargetStep {
            target: MouseChordTarget::Volume,
            step: 20,
        },
        IDM_MOUSE_VOLUME_STEP_INC => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Volume,
            delta: 1,
        },
        IDM_MOUSE_VOLUME_STEP_DEC => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Volume,
            delta: -1,
        },
        IDM_MOUSE_VOLUME_STEP_INC5 => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Volume,
            delta: 5,
        },
        IDM_MOUSE_VOLUME_STEP_DEC5 => MenuAction::AdjustTargetStep {
            target: MouseChordTarget::Volume,
            delta: -5,
        },

        IDM_MOUSE_SWAP_TARGETS => MenuAction::SwapTargets,
        IDM_MOUSE_INVERT_BRIGHTNESS => MenuAction::ToggleInvert(MouseChordTarget::Brightness),
        IDM_MOUSE_INVERT_VOLUME => MenuAction::ToggleInvert(MouseChordTarget::Volume),

        IDM_MOUSE_BTN_MODE_AUTO => MenuAction::SetButtonMode(MouseButtonMode::Auto),
        IDM_MOUSE_BTN_MODE_DEFER => MenuAction::SetButtonMode(MouseButtonMode::AlwaysDefer),
        IDM_MOUSE_BTN_MODE_PASSTHROUGH => {
            MenuAction::SetButtonMode(MouseButtonMode::AlwaysPassThrough)
        }

        IDM_MOUSE_TOGGLE_LATENCY_LOG => MenuAction::ToggleLatencyLog,
        IDM_MOUSE_OPEN_LATENCY_LOG => MenuAction::OpenLatencyLog,

        IDM_TOGGLE_OSD => MenuAction::ToggleOsd,
        IDM_TOGGLE_INSPECTOR => MenuAction::ToggleInspector,
        IDM_OPEN_INSPECTOR_LOG => MenuAction::OpenInspectorLog,
        IDM_OPEN_CONFIG => MenuAction::OpenConfig,
        IDM_RELOAD_CONFIG | IDM_REFRESH_MONITORS => MenuAction::ReloadAndRefresh,
        IDM_OPEN_DISPLAY_SETTINGS => MenuAction::OpenDisplaySettings,
        IDM_OPEN_SOUND_SETTINGS => MenuAction::OpenSoundSettings,
        IDM_OPEN_VOLUME_MIXER => MenuAction::OpenVolumeMixer,
        IDM_SYNC_ALL_MONITORS => MenuAction::SyncAllMonitors,
        id if (IDM_MONITOR_BASE
            ..IDM_MONITOR_BASE + (MAX_MENU_MONITORS as u32) * MONITOR_ID_STRIDE)
            .contains(&id) =>
        {
            let rel = id - IDM_MONITOR_BASE;
            let index = (rel / MONITOR_ID_STRIDE) as usize;
            match rel % MONITOR_ID_STRIDE {
                MONITOR_OFFSET_DEC10 => MenuAction::AdjustMonitorBrightness { index, delta: -10 },
                MONITOR_OFFSET_INC10 => MenuAction::AdjustMonitorBrightness { index, delta: 10 },
                MONITOR_OFFSET_SET_0 => MenuAction::SetMonitorBrightness { index, percent: 0 },
                MONITOR_OFFSET_SET_25 => MenuAction::SetMonitorBrightness { index, percent: 25 },
                MONITOR_OFFSET_SET_50 => MenuAction::SetMonitorBrightness { index, percent: 50 },
                MONITOR_OFFSET_SET_75 => MenuAction::SetMonitorBrightness { index, percent: 75 },
                MONITOR_OFFSET_SET_100 => MenuAction::SetMonitorBrightness {
                    index,
                    percent: 100,
                },
                MONITOR_OFFSET_TOGGLE_LOCK => MenuAction::ToggleMonitorLock { index },
                _ => return None,
            }
        }
        IDM_TOGGLE_STARTUP => MenuAction::ToggleStartup,
        IDM_RUN_AS_ADMIN => MenuAction::RunAsAdmin,
        IDM_EXIT => MenuAction::Exit,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_match_cpp_parity_ranges() {
        assert_eq!(menu_id::IDM_MODE_ABSOLUTE, 2001);
        assert_eq!(menu_id::IDM_RELOAD_CONFIG, 2014);
        assert_eq!(menu_id::IDM_MOUSE_BRIGHTNESS_NONE, 2100);
        assert_eq!(menu_id::IDM_MOUSE_OPEN_LATENCY_LOG, 2149);

        for id in 2100..=2149 {
            assert!(
                classify_menu_command(id).is_some(),
                "unmapped mouse menu id {id}"
            );
        }
        assert_eq!(classify_menu_command(2004), None);
        assert_eq!(classify_menu_command(2012), None);
        assert_eq!(classify_menu_command(2013), None);
        assert_eq!(classify_menu_command(9999), None);
    }

    #[test]
    fn classify_menu_command_maps_key_actions() {
        assert_eq!(
            classify_menu_command(menu_id::IDM_MODE_ABSOLUTE),
            Some(MenuAction::SetSyncMode(SyncMode::Absolute))
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_MODE_RELATIVE),
            Some(MenuAction::SetSyncMode(SyncMode::Relative))
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_MOUSE_BTN_MODE_PASSTHROUGH),
            Some(MenuAction::SetButtonMode(
                MouseButtonMode::AlwaysPassThrough
            ))
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_EXIT),
            Some(MenuAction::Exit)
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_OPEN_DISPLAY_SETTINGS),
            Some(MenuAction::OpenDisplaySettings)
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_OPEN_SOUND_SETTINGS),
            Some(MenuAction::OpenSoundSettings)
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_OPEN_VOLUME_MIXER),
            Some(MenuAction::OpenVolumeMixer)
        );
        assert_eq!(
            classify_menu_command(menu_id::IDM_SYNC_ALL_MONITORS),
            Some(MenuAction::SyncAllMonitors)
        );
        let base_m1 = menu_id::IDM_MONITOR_BASE + menu_id::MONITOR_ID_STRIDE;
        assert_eq!(
            classify_menu_command(base_m1 + menu_id::MONITOR_OFFSET_DEC10),
            Some(MenuAction::AdjustMonitorBrightness {
                index: 1,
                delta: -10
            })
        );
        assert_eq!(
            classify_menu_command(base_m1 + menu_id::MONITOR_OFFSET_SET_75),
            Some(MenuAction::SetMonitorBrightness {
                index: 1,
                percent: 75
            })
        );
        assert_eq!(
            classify_menu_command(base_m1 + menu_id::MONITOR_OFFSET_TOGGLE_LOCK),
            Some(MenuAction::ToggleMonitorLock { index: 1 })
        );
        assert_eq!(
            classify_menu_command(
                menu_id::IDM_MONITOR_BASE
                    + (menu_id::MAX_MENU_MONITORS as u32) * menu_id::MONITOR_ID_STRIDE
            ),
            None
        );
    }
}
