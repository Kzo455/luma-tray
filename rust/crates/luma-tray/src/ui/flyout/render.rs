//! Direct2D rendering for the brightness flyout window.

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use luma_core::ui::layout::flyout::{self as layout, FlyoutButton};
use luma_core::ui::layout::px_to_dip;
use luma_platform::d2d::{
    color_from_ref, color_rgba, create_hwnd_render_target, pt_f, rect_f, rect_f_from_core,
    rounded_rect, to_wide,
};
use luma_platform::theme::{apps_use_light_theme, get_windows_accent_color};
use luma_platform::types::{MonitorInfo, SyncMode, backend_type_name};

use super::FlyoutState;

struct Palette {
    light: bool,
    bg_tint: D2D1_COLOR_F,
    card_bg: D2D1_COLOR_F,
    btn_bg: D2D1_COLOR_F,
    btn_hover_bg: D2D1_COLOR_F,
    border_col: D2D1_COLOR_F,
    fg_col: D2D1_COLOR_F,
    sub_fg_col: D2D1_COLOR_F,
    track_col: D2D1_COLOR_F,
    accent_col: D2D1_COLOR_F,
}

impl Palette {
    fn from_theme(light: bool, backdrop_supported: bool) -> Self {
        Self {
            light,
            bg_tint: if backdrop_supported {
                color_rgba(0.0, 0.0, 0.0, 0.0)
            } else if light {
                color_rgba(0.95 * 0.95, 0.95 * 0.95, 0.96 * 0.95, 0.95)
            } else {
                color_rgba(0.13 * 0.95, 0.13 * 0.95, 0.14 * 0.95, 0.95)
            },
            card_bg: if light {
                color_rgba(1.0, 1.0, 1.0, 0.55)
            } else {
                color_rgba(1.0, 1.0, 1.0, 0.06)
            },
            btn_bg: if light {
                color_rgba(0.0, 0.0, 0.0, 0.06)
            } else {
                color_rgba(1.0, 1.0, 1.0, 0.09)
            },
            btn_hover_bg: if light {
                color_rgba(0.0, 0.0, 0.0, 0.12)
            } else {
                color_rgba(1.0, 1.0, 1.0, 0.15)
            },
            border_col: if light {
                color_rgba(0.0, 0.0, 0.0, 0.09)
            } else {
                color_rgba(1.0, 1.0, 1.0, 0.11)
            },
            fg_col: if light {
                color_rgba(0.10, 0.10, 0.10, 1.0)
            } else {
                color_rgba(0.96, 0.96, 0.96, 1.0)
            },
            sub_fg_col: if light {
                color_rgba(0.35, 0.35, 0.38, 1.0)
            } else {
                color_rgba(0.72, 0.72, 0.76, 1.0)
            },
            track_col: if light {
                color_rgba(0.0, 0.0, 0.0, 0.16)
            } else {
                color_rgba(1.0, 1.0, 1.0, 0.20)
            },
            accent_col: color_from_ref(get_windows_accent_color(), 1.0),
        }
    }
}

impl FlyoutState {
    fn ensure_device_resources(&mut self) {
        if self.render_target.is_some() || self.hwnd.is_invalid() {
            return;
        }
        let Some(ref factory) = self.d2d_factory else {
            return;
        };
        if let Ok(rt) = create_hwnd_render_target(factory, self.hwnd, self.dpi) {
            self.render_target = Some(rt);
        }
    }

    pub(super) fn paint(&mut self) {
        self.ensure_device_resources();
        let Some(rt) = self.render_target.clone() else {
            return;
        };

        let mut rc = RECT::default();
        // SAFETY: Valid window handle and writable `RECT`.
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let width_dip = px_to_dip((rc.right - rc.left) as f32, self.dpi);
        let height_dip = px_to_dip((rc.bottom - rc.top) as f32, self.dpi);
        let palette = Palette::from_theme(apps_use_light_theme(), self.backdrop_supported);

        // SAFETY: Valid COM render target; BeginDraw is paired with EndDraw below.
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&palette.bg_tint));
        }

        let brush: Option<ID2D1SolidColorBrush> =
            // SAFETY: Valid render target between BeginDraw and EndDraw.
            unsafe { rt.CreateSolidColorBrush(&palette.fg_col, None).ok() };

        if let Some(ref brush) = brush {
            // Outer subtle border
            // SAFETY: Valid render target and brush between BeginDraw and EndDraw.
            unsafe {
                brush.SetColor(&palette.border_col);
                rt.DrawRoundedRectangle(
                    &rounded_rect(
                        rect_f(0.5, 0.5, width_dip - 0.5, height_dip - 0.5),
                        8.0,
                        8.0,
                    ),
                    brush,
                    1.0,
                    None,
                );
            }

            self.draw_header(&rt, brush, &palette, width_dip);

            if self.controllable_monitors.is_empty() {
                self.draw_empty_state(&rt, brush, &palette, width_dip);
            } else {
                for (i, m) in self.controllable_monitors.iter().enumerate() {
                    self.draw_monitor_row(&rt, brush, &palette, width_dip, i, m);
                }
            }
        }

        // SAFETY: Closing the BeginDraw frame started above.
        let end_res = unsafe { rt.EndDraw(None, None) };
        if end_res == Err(D2DERR_RECREATE_TARGET.into()) {
            self.discard_device_resources();
        }
    }

    fn draw_header(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        palette: &Palette,
        width_dip: f32,
    ) {
        let mode_rect = rect_f_from_core(layout::mode_button_rect());
        let sync_rect = rect_f_from_core(layout::sync_all_button_rect());

        // SAFETY: All calls execute between BeginDraw and EndDraw with valid COM pointers.
        unsafe {
            if let Some(ref tf) = self.title_format {
                brush.SetColor(&palette.fg_col);
                let title_w = to_wide("LumaTray");
                rt.DrawText(
                    &title_w,
                    tf,
                    &rect_f(18.0, 8.0, 180.0, 44.0),
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(if self.hovered_button == FlyoutButton::Mode {
                &palette.btn_hover_bg
            } else {
                &palette.btn_bg
            });
            rt.FillRoundedRectangle(&rounded_rect(mode_rect, 5.0, 5.0), brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&palette.fg_col);
                let mode_str = if self.config.sync_mode == SyncMode::Absolute {
                    "Absolute"
                } else {
                    "Relative"
                };
                let mode_w = to_wide(mode_str);
                rt.DrawText(
                    &mode_w,
                    sf,
                    &mode_rect,
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(if self.hovered_button == FlyoutButton::SyncAll {
                &palette.btn_hover_bg
            } else {
                &palette.btn_bg
            });
            rt.FillRoundedRectangle(&rounded_rect(sync_rect, 5.0, 5.0), brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&palette.fg_col);
                let sync_w = to_wide("Sync All");
                rt.DrawText(
                    &sync_w,
                    sf,
                    &sync_rect,
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(&palette.border_col);
            rt.DrawLine(
                pt_f(16.0, layout::HEADER_HEIGHT_DIP - 1.0),
                pt_f(width_dip - 16.0, layout::HEADER_HEIGHT_DIP - 1.0),
                brush,
                1.0,
                None,
            );
        }
    }

    fn draw_empty_state(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        palette: &Palette,
        width_dip: f32,
    ) {
        let refresh_rect = rect_f_from_core(layout::empty_refresh_button_rect());
        // SAFETY: All calls execute between BeginDraw and EndDraw with valid COM pointers.
        unsafe {
            if let Some(ref lf) = self.label_format {
                brush.SetColor(&palette.sub_fg_col);
                let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let msg_w = to_wide("No WMI, DDC/CI, or HDR monitors detected.");
                rt.DrawText(
                    &msg_w,
                    lf,
                    &rect_f(
                        20.0,
                        layout::HEADER_HEIGHT_DIP + 12.0,
                        width_dip - 20.0,
                        layout::HEADER_HEIGHT_DIP + 40.0,
                    ),
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(if self.hovered_button == FlyoutButton::Refresh {
                &palette.btn_hover_bg
            } else {
                &palette.btn_bg
            });
            rt.FillRoundedRectangle(&rounded_rect(refresh_rect, 5.0, 5.0), brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&palette.fg_col);
                let ref_w = to_wide("Refresh");
                rt.DrawText(
                    &ref_w,
                    sf,
                    &refresh_rect,
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }
        }
    }

    fn draw_monitor_row(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        palette: &Palette,
        width_dip: f32,
        idx: usize,
        m: &MonitorInfo,
    ) {
        let row_top = layout::HEADER_HEIGHT_DIP + idx as f32 * layout::ROW_HEIGHT_DIP + 6.0;
        let card_rect = rect_f(
            14.0,
            row_top,
            width_dip - 14.0,
            row_top + layout::ROW_HEIGHT_DIP - 8.0,
        );
        let locked = self.config.is_monitor_locked(&m.id);
        let lock_rect = rect_f(
            width_dip - 170.0,
            row_top + 9.0,
            width_dip - 122.0,
            row_top + 25.0,
        );
        let badge_rect = rect_f(
            width_dip - 118.0,
            row_top + 9.0,
            width_dip - 72.0,
            row_top + 25.0,
        );

        let track_cy = row_top + 44.0;
        let track_half_h = 2.5;
        let thumb_x = layout::slider_thumb_x(m.brightness);

        let active = !locked
            && (self.dragging_slider_idx == idx as i32 || self.hovered_slider_idx == idx as i32);
        let outer_r = if active { 9.0 } else { 8.0 };
        let inner_r = if self.dragging_slider_idx == idx as i32 && !locked {
            3.5
        } else if active {
            5.5
        } else {
            4.5
        };
        let outer_fill = if palette.light {
            color_rgba(1.0, 1.0, 1.0, 1.0)
        } else {
            color_rgba(0.28, 0.28, 0.30, 1.0)
        };
        let fill_col = if locked {
            palette.sub_fg_col
        } else {
            palette.accent_col
        };

        // SAFETY: All calls execute between BeginDraw and EndDraw with valid COM pointers.
        unsafe {
            brush.SetColor(&palette.card_bg);
            rt.FillRoundedRectangle(&rounded_rect(card_rect, 6.0, 6.0), brush);

            if let Some(ref lf) = self.label_format {
                brush.SetColor(&palette.fg_col);
                let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let name_w = to_wide(&m.name);
                rt.DrawText(
                    &name_w,
                    lf,
                    &rect_f(
                        layout::SLIDER_LEFT_DIP,
                        row_top + 6.0,
                        width_dip - 174.0,
                        row_top + 28.0,
                    ),
                    brush,
                    Default::default(),
                    Default::default(),
                );

                let pct_w = to_wide(&format!("{}%", m.brightness));
                let _ = lf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
                if locked {
                    brush.SetColor(&palette.sub_fg_col);
                }
                rt.DrawText(
                    &pct_w,
                    lf,
                    &rect_f(
                        width_dip - 72.0,
                        row_top + 6.0,
                        layout::SLIDER_RIGHT_DIP,
                        row_top + 28.0,
                    ),
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            let lock_hover = self.hovered_lock_idx == idx as i32;
            let lock_bg = if locked {
                color_rgba(
                    palette.accent_col.r,
                    palette.accent_col.g,
                    palette.accent_col.b,
                    if lock_hover { 0.30 } else { 0.22 },
                )
            } else if lock_hover {
                palette.btn_hover_bg
            } else {
                palette.btn_bg
            };
            brush.SetColor(&lock_bg);
            rt.FillRoundedRectangle(&rounded_rect(lock_rect, 3.0, 3.0), brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(if locked {
                    &palette.accent_col
                } else {
                    &palette.sub_fg_col
                });
                let l_w = to_wide(if locked { "Locked" } else { "Lock" });
                rt.DrawText(
                    &l_w,
                    sf,
                    &lock_rect,
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(&palette.btn_bg);
            rt.FillRoundedRectangle(&rounded_rect(badge_rect, 3.0, 3.0), brush);
            if let Some(ref sf) = self.small_format {
                brush.SetColor(&palette.sub_fg_col);
                let b_w = to_wide(backend_type_name(m.backend));
                rt.DrawText(
                    &b_w,
                    sf,
                    &badge_rect,
                    brush,
                    Default::default(),
                    Default::default(),
                );
            }

            brush.SetColor(&palette.track_col);
            rt.FillRoundedRectangle(
                &rounded_rect(
                    rect_f(
                        layout::SLIDER_LEFT_DIP,
                        track_cy - track_half_h,
                        layout::SLIDER_RIGHT_DIP,
                        track_cy + track_half_h,
                    ),
                    track_half_h,
                    track_half_h,
                ),
                brush,
            );

            if thumb_x > layout::SLIDER_LEFT_DIP {
                brush.SetColor(&fill_col);
                rt.FillRoundedRectangle(
                    &rounded_rect(
                        rect_f(
                            layout::SLIDER_LEFT_DIP,
                            track_cy - track_half_h,
                            thumb_x,
                            track_cy + track_half_h,
                        ),
                        track_half_h,
                        track_half_h,
                    ),
                    brush,
                );
            }

            let ellipse = D2D1_ELLIPSE {
                point: pt_f(thumb_x, track_cy),
                radiusX: outer_r,
                radiusY: outer_r,
            };
            brush.SetColor(&outer_fill);
            rt.FillEllipse(&ellipse, brush);
            brush.SetColor(&palette.border_col);
            rt.DrawEllipse(&ellipse, brush, 1.0, None);

            brush.SetColor(&fill_col);
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: pt_f(thumb_x, track_cy),
                    radiusX: inner_r,
                    radiusY: inner_r,
                },
                brush,
            );
        }
    }
}
