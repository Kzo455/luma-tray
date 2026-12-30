//! Win32 popup context menu construction for [`TrayIcon`].

use luma_platform::elevation::is_process_elevated;
use luma_platform::input::mouse_hook::{
    find_primary_binding_for_target, format_mouse_trigger_display, get_effective_target_step,
};
use luma_platform::types::{
    AppConfig, MOUSE_MOD_ALT, MOUSE_MOD_CTRL, MOUSE_MOD_NONE, MOUSE_MOD_SHIFT, MOUSE_MOD_WIN,
    MouseButtonMode, MouseButtonTrigger, MouseChordTarget, MouseShortcutBinding, SyncMode,
};
use luma_platform::wide::to_wide_null;
use windows::Win32::Foundation::{LPARAM, POINT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, IsWindow, MENU_ITEM_FLAGS, MF_CHECKED,
    MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TrackPopupMenuEx, WM_NULL,
};
use windows::core::PCWSTR;

use super::{TrayIcon, menu_id};

fn append_str(menu: HMENU, flags: u32, id: usize, label: &str) {
    let label_w = to_wide_null(label);
    // SAFETY: `menu` is a valid `HMENU` and `label_w` is null-terminated UTF-16 for the call.
    unsafe {
        let _ = AppendMenuW(menu, MENU_ITEM_FLAGS(flags), id, PCWSTR(label_w.as_ptr()));
    }
}

#[allow(clippy::too_many_arguments)]
fn build_trigger_submenu(
    binding: Option<&MouseShortcutBinding>,
    id_none: u32,
    id_x1: u32,
    id_x2: u32,
    id_middle: u32,
    id_right: u32,
    id_wheel_only: u32,
    id_mod_ctrl: u32,
    id_mod_alt: u32,
    id_mod_shift: u32,
    id_mod_win: u32,
) -> Option<HMENU> {
    // SAFETY: `CreatePopupMenu` has no preconditions.
    let sub = unsafe { CreatePopupMenu() }.ok()?;
    let has_binding = binding.is_some();
    let active_btn = binding
        .map(|b| b.button)
        .unwrap_or(MouseButtonTrigger::None);
    let active_mods = binding.map(|b| b.modifiers).unwrap_or(MOUSE_MOD_NONE);

    let chk = |cond: bool| -> u32 { if cond { MF_CHECKED.0 } else { 0 } };

    append_str(
        sub,
        MF_STRING.0 | chk(!has_binding),
        id_none as usize,
        "Disabled",
    );
    append_str(sub, MF_SEPARATOR.0, 0, "");
    append_str(
        sub,
        MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::XButton1),
        id_x1 as usize,
        "Mouse 4 (Back / X1)",
    );
    append_str(
        sub,
        MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::XButton2),
        id_x2 as usize,
        "Mouse 5 (Forward / X2)",
    );
    append_str(
        sub,
        MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::Middle),
        id_middle as usize,
        "Middle Button (Mouse 3)",
    );
    append_str(
        sub,
        MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::Right),
        id_right as usize,
        "Right Button (Mouse 2)",
    );
    append_str(
        sub,
        MF_STRING.0 | chk(has_binding && active_btn == MouseButtonTrigger::None),
        id_wheel_only as usize,
        "Wheel Only (with Modifier)",
    );
    append_str(sub, MF_SEPARATOR.0, 0, "");
    append_str(
        sub,
        MF_STRING.0 | chk((active_mods & MOUSE_MOD_CTRL) != 0),
        id_mod_ctrl as usize,
        "Modifier: Ctrl",
    );
    append_str(
        sub,
        MF_STRING.0 | chk((active_mods & MOUSE_MOD_ALT) != 0),
        id_mod_alt as usize,
        "Modifier: Alt",
    );
    append_str(
        sub,
        MF_STRING.0 | chk((active_mods & MOUSE_MOD_SHIFT) != 0),
        id_mod_shift as usize,
        "Modifier: Shift",
    );
    append_str(
        sub,
        MF_STRING.0 | chk((active_mods & MOUSE_MOD_WIN) != 0),
        id_mod_win as usize,
        "Modifier: Win",
    );
    Some(sub)
}

#[allow(clippy::too_many_arguments)]
fn build_step_submenu(
    current_step: i32,
    id1: u32,
    id2: u32,
    id3: u32,
    id5: u32,
    id10: u32,
    id15: u32,
    id20: u32,
    id_inc: u32,
    id_dec: u32,
    id_inc5: u32,
    id_dec5: u32,
) -> Option<HMENU> {
    // SAFETY: `CreatePopupMenu` has no preconditions.
    let sub = unsafe { CreatePopupMenu() }.ok()?;
    let presets: [(i32, u32, &str); 7] = [
        (1, id1, "1% per notch"),
        (2, id2, "2% per notch"),
        (3, id3, "3% per notch"),
        (5, id5, "5% per notch"),
        (10, id10, "10% per notch"),
        (15, id15, "15% per notch"),
        (20, id20, "20% per notch"),
    ];
    let mut matched = false;
    for (step, id, label) in presets {
        let checked = current_step == step;
        if checked {
            matched = true;
        }
        let flag = MF_STRING.0 | if checked { MF_CHECKED.0 } else { 0 };
        append_str(sub, flag, id as usize, label);
    }
    if !matched {
        let custom = format!("{current_step}% per notch (Custom)");
        append_str(sub, MF_STRING.0 | MF_CHECKED.0 | MF_GRAYED.0, 0, &custom);
    }
    append_str(sub, MF_SEPARATOR.0, 0, "");
    let hi_flag = MF_STRING.0 | if current_step >= 50 { MF_GRAYED.0 } else { 0 };
    let lo_flag = MF_STRING.0 | if current_step <= 1 { MF_GRAYED.0 } else { 0 };
    append_str(sub, hi_flag, id_inc as usize, "+1% (Increase)");
    append_str(sub, lo_flag, id_dec as usize, "-1% (Decrease)");
    append_str(sub, hi_flag, id_inc5 as usize, "+5%");
    append_str(sub, lo_flag, id_dec5 as usize, "-5%");
    Some(sub)
}

impl TrayIcon {
    pub(super) fn show_context_menu(&mut self, pt: POINT, cfg: &AppConfig, startup_enabled: bool) {
        if self.in_context_menu || self.hwnd.is_invalid() {
            return;
        }
        // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
        if !unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            return;
        }
        // SAFETY: `CreatePopupMenu` has no preconditions.
        let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
            return;
        };

        self.in_context_menu = true;
        self.stop_hover_tracking();

        let chk = |cond: bool| -> u32 { if cond { MF_CHECKED.0 } else { 0 } };
        let gray = |cond: bool| -> u32 { if cond { MF_GRAYED.0 } else { 0 } };

        // Per-monitor native Win32 brightness submenus
        if !self.monitors.is_empty() {
            for (idx, mon) in self
                .monitors
                .iter()
                .take(menu_id::MAX_MENU_MONITORS)
                .enumerate()
            {
                // SAFETY: `CreatePopupMenu` has no preconditions.
                if let Ok(mon_sub) = unsafe { CreatePopupMenu() } {
                    let base =
                        menu_id::IDM_MONITOR_BASE + (idx as u32) * menu_id::MONITOR_ID_STRIDE;
                    append_str(
                        mon_sub,
                        MF_STRING.0 | gray(mon.locked || mon.brightness <= 0),
                        (base + menu_id::MONITOR_OFFSET_DEC10) as usize,
                        "Decrease (-10%)",
                    );
                    append_str(
                        mon_sub,
                        MF_STRING.0 | gray(mon.locked || mon.brightness >= 100),
                        (base + menu_id::MONITOR_OFFSET_INC10) as usize,
                        "Increase (+10%)",
                    );
                    append_str(mon_sub, MF_SEPARATOR.0, 0, "");
                    for (offset, pct) in [
                        (menu_id::MONITOR_OFFSET_SET_0, 0),
                        (menu_id::MONITOR_OFFSET_SET_25, 25),
                        (menu_id::MONITOR_OFFSET_SET_50, 50),
                        (menu_id::MONITOR_OFFSET_SET_75, 75),
                        (menu_id::MONITOR_OFFSET_SET_100, 100),
                    ] {
                        append_str(
                            mon_sub,
                            MF_STRING.0 | chk(mon.brightness == pct) | gray(mon.locked),
                            (base + offset) as usize,
                            &format!("{pct}%"),
                        );
                    }
                    append_str(mon_sub, MF_SEPARATOR.0, 0, "");
                    append_str(
                        mon_sub,
                        MF_STRING.0 | chk(mon.locked),
                        (base + menu_id::MONITOR_OFFSET_TOGGLE_LOCK) as usize,
                        "Lock Brightness",
                    );
                    let label = if mon.locked {
                        format!("{} — {}% [Locked]", mon.name, mon.brightness)
                    } else {
                        format!("{} — {}%", mon.name, mon.brightness)
                    };
                    append_str(menu, MF_POPUP.0, mon_sub.0 as usize, &label);
                }
            }
            if self.monitors.len() >= 2 {
                append_str(
                    menu,
                    MF_STRING.0,
                    menu_id::IDM_SYNC_ALL_MONITORS as usize,
                    "Sync All Monitors",
                );
            }
            append_str(menu, MF_SEPARATOR.0, 0, "");
        }

        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_DISPLAY_SETTINGS as usize,
            "Windows Display Settings...",
        );
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_SOUND_SETTINGS as usize,
            "Windows Sound Settings...",
        );
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_VOLUME_MIXER as usize,
            "Windows Volume Mixer...",
        );
        append_str(menu, MF_SEPARATOR.0, 0, "");

        // SAFETY: `CreatePopupMenu` has no preconditions.
        if let Ok(sync_sub) = unsafe { CreatePopupMenu() } {
            append_str(
                sync_sub,
                MF_STRING.0 | chk(cfg.sync_mode == SyncMode::Absolute),
                menu_id::IDM_MODE_ABSOLUTE as usize,
                "Absolute (Sync % to Internal)",
            );
            append_str(
                sync_sub,
                MF_STRING.0 | chk(cfg.sync_mode == SyncMode::Relative),
                menu_id::IDM_MODE_RELATIVE as usize,
                "Relative (Keep Offsets)",
            );
            append_str(menu, MF_POPUP.0, sync_sub.0 as usize, "Sync Mode");
            append_str(menu, MF_SEPARATOR.0, 0, "");
        }

        let bright_binding =
            find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Brightness);
        let vol_binding =
            find_primary_binding_for_target(&cfg.mouse_shortcuts, MouseChordTarget::Volume);

        // SAFETY: `CreatePopupMenu` has no preconditions.
        if let Ok(mouse_sub) = unsafe { CreatePopupMenu() } {
            if let Some(sub) = build_trigger_submenu(
                bright_binding,
                menu_id::IDM_MOUSE_BRIGHTNESS_NONE,
                menu_id::IDM_MOUSE_BRIGHTNESS_X1,
                menu_id::IDM_MOUSE_BRIGHTNESS_X2,
                menu_id::IDM_MOUSE_BRIGHTNESS_MIDDLE,
                menu_id::IDM_MOUSE_BRIGHTNESS_RIGHT,
                menu_id::IDM_MOUSE_BRIGHTNESS_WHEEL,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_CTRL,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_ALT,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_SHIFT,
                menu_id::IDM_MOUSE_BRIGHTNESS_MOD_WIN,
            ) {
                let label = format!(
                    "Brightness Trigger: {}",
                    bright_binding
                        .map(format_mouse_trigger_display)
                        .unwrap_or_else(|| "Disabled".to_string())
                );
                append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            if let Some(sub) = build_trigger_submenu(
                vol_binding,
                menu_id::IDM_MOUSE_VOLUME_NONE,
                menu_id::IDM_MOUSE_VOLUME_X1,
                menu_id::IDM_MOUSE_VOLUME_X2,
                menu_id::IDM_MOUSE_VOLUME_MIDDLE,
                menu_id::IDM_MOUSE_VOLUME_RIGHT,
                menu_id::IDM_MOUSE_VOLUME_WHEEL,
                menu_id::IDM_MOUSE_VOLUME_MOD_CTRL,
                menu_id::IDM_MOUSE_VOLUME_MOD_ALT,
                menu_id::IDM_MOUSE_VOLUME_MOD_SHIFT,
                menu_id::IDM_MOUSE_VOLUME_MOD_WIN,
            ) {
                let label = format!(
                    "Volume Trigger: {}",
                    vol_binding
                        .map(format_mouse_trigger_display)
                        .unwrap_or_else(|| "Disabled".to_string())
                );
                append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            append_str(mouse_sub, MF_SEPARATOR.0, 0, "");

            let bright_step = get_effective_target_step(cfg, MouseChordTarget::Brightness);
            if let Some(sub) = build_step_submenu(
                bright_step,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_1,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_2,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_3,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_5,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_10,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_15,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_20,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_INC5,
                menu_id::IDM_MOUSE_BRIGHTNESS_STEP_DEC5,
            ) {
                let label = format!("Brightness Step: {bright_step}%");
                append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            let vol_step = get_effective_target_step(cfg, MouseChordTarget::Volume);
            if let Some(sub) = build_step_submenu(
                vol_step,
                menu_id::IDM_MOUSE_VOLUME_STEP_1,
                menu_id::IDM_MOUSE_VOLUME_STEP_2,
                menu_id::IDM_MOUSE_VOLUME_STEP_3,
                menu_id::IDM_MOUSE_VOLUME_STEP_5,
                menu_id::IDM_MOUSE_VOLUME_STEP_10,
                menu_id::IDM_MOUSE_VOLUME_STEP_15,
                menu_id::IDM_MOUSE_VOLUME_STEP_20,
                menu_id::IDM_MOUSE_VOLUME_STEP_INC,
                menu_id::IDM_MOUSE_VOLUME_STEP_DEC,
                menu_id::IDM_MOUSE_VOLUME_STEP_INC5,
                menu_id::IDM_MOUSE_VOLUME_STEP_DEC5,
            ) {
                let label = format!("Volume Step: {vol_step}%");
                append_str(mouse_sub, MF_POPUP.0, sub.0 as usize, &label);
            }

            append_str(mouse_sub, MF_SEPARATOR.0, 0, "");
            append_str(
                mouse_sub,
                MF_STRING.0 | gray(bright_binding.is_none() && vol_binding.is_none()),
                menu_id::IDM_MOUSE_SWAP_TARGETS as usize,
                "Swap Brightness && Volume",
            );
            append_str(
                mouse_sub,
                MF_STRING.0
                    | chk(bright_binding.map(|b| b.invert).unwrap_or(false))
                    | gray(bright_binding.is_none()),
                menu_id::IDM_MOUSE_INVERT_BRIGHTNESS as usize,
                "Invert Brightness Scroll",
            );
            append_str(
                mouse_sub,
                MF_STRING.0
                    | chk(vol_binding.map(|b| b.invert).unwrap_or(false))
                    | gray(vol_binding.is_none()),
                menu_id::IDM_MOUSE_INVERT_VOLUME as usize,
                "Invert Volume Scroll",
            );

            append_str(mouse_sub, MF_SEPARATOR.0, 0, "");
            // SAFETY: `CreatePopupMenu` has no preconditions.
            if let Ok(btn_mode_sub) = unsafe { CreatePopupMenu() } {
                append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::Auto),
                    menu_id::IDM_MOUSE_BTN_MODE_AUTO as usize,
                    "Auto (Defer Desktop, Pass-Through Games)",
                );
                append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::AlwaysDefer),
                    menu_id::IDM_MOUSE_BTN_MODE_DEFER as usize,
                    "Always Defer Until Release",
                );
                append_str(
                    btn_mode_sub,
                    MF_STRING.0 | chk(cfg.mouse_button_mode == MouseButtonMode::AlwaysPassThrough),
                    menu_id::IDM_MOUSE_BTN_MODE_PASSTHROUGH as usize,
                    "Always Pass-Through (0ms)",
                );

                let mode_tag = match cfg.mouse_button_mode {
                    MouseButtonMode::Auto => "Auto",
                    MouseButtonMode::AlwaysDefer => "Always Defer",
                    MouseButtonMode::AlwaysPassThrough => "Pass-Through",
                };
                let label = format!("Click Behavior (Mouse 4/5): {mode_tag}");
                append_str(mouse_sub, MF_POPUP.0, btn_mode_sub.0 as usize, &label);
            }

            append_str(
                mouse_sub,
                MF_STRING.0 | chk(cfg.mouse_latency_log),
                menu_id::IDM_MOUSE_TOGGLE_LATENCY_LOG as usize,
                "Log Tap Latency (QPC)",
            );
            append_str(
                mouse_sub,
                MF_STRING.0,
                menu_id::IDM_MOUSE_OPEN_LATENCY_LOG as usize,
                "Open Mouse Latency Log...",
            );

            append_str(
                menu,
                MF_POPUP.0,
                mouse_sub.0 as usize,
                "Mouse + Wheel Shortcuts",
            );
        }

        append_str(menu, MF_SEPARATOR.0, 0, "");
        append_str(
            menu,
            MF_STRING.0 | chk(cfg.show_osd),
            menu_id::IDM_TOGGLE_OSD as usize,
            "Show Native OSD on Shortcuts",
        );
        append_str(
            menu,
            MF_STRING.0 | chk(cfg.hid_inspector),
            menu_id::IDM_TOGGLE_INSPECTOR as usize,
            "HID Inspector (Log Input)",
        );
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_INSPECTOR_LOG as usize,
            "Open HID Inspector Log...",
        );
        append_str(menu, MF_SEPARATOR.0, 0, "");
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_REFRESH_MONITORS as usize,
            "Refresh Monitors",
        );
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_OPEN_CONFIG as usize,
            "Open config.ini...",
        );
        append_str(
            menu,
            MF_STRING.0,
            menu_id::IDM_RELOAD_CONFIG as usize,
            "Reload config.ini",
        );
        append_str(
            menu,
            MF_STRING.0 | chk(startup_enabled),
            menu_id::IDM_TOGGLE_STARTUP as usize,
            "Run at Windows Startup",
        );
        if is_process_elevated() {
            append_str(
                menu,
                MF_STRING.0 | MF_CHECKED.0 | MF_GRAYED.0,
                menu_id::IDM_RUN_AS_ADMIN as usize,
                "Running as Administrator",
            );
        } else {
            append_str(
                menu,
                MF_STRING.0,
                menu_id::IDM_RUN_AS_ADMIN as usize,
                "Run as Administrator",
            );
        }
        append_str(menu, MF_SEPARATOR.0, 0, "");
        append_str(menu, MF_STRING.0, menu_id::IDM_EXIT as usize, "Exit");

        // SAFETY: Setting the owner window foreground before `TrackPopupMenuEx` per Win32 docs.
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        // SAFETY: `menu` and `self.hwnd` are valid; returns selected command ID with `TPM_RETURNCMD`.
        let cmd = unsafe {
            TrackPopupMenuEx(
                menu,
                (TPM_RIGHTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_NONOTIFY).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            )
        };
        if !self.hwnd.is_invalid() {
            // SAFETY: `self.hwnd` was checked non-invalid before `IsWindow`.
            if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
                // SAFETY: Valid host window handle; posts `WM_NULL` to dismiss menu cleanly.
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
                }
            }
        }
        // SAFETY: Destroys `menu` and all attached submenus owned by this function.
        unsafe {
            let _ = DestroyMenu(menu);
        }
        self.in_context_menu = false;

        if cmd.0 != 0
            && !self.hwnd.is_invalid()
            && let Some(cb) = self.callbacks.on_menu_command.as_mut()
        {
            cb(cmd.0 as u32);
        }
    }
}
