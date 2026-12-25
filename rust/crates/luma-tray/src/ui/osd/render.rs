//! Direct2D rendering for the OSD pill window.

use windows::Win32::Foundation::D2DERR_RECREATE_TARGET;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_SMALL, D2D1_ELLIPSE, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};

use luma_core::ui::layout::osd as layout;
use luma_platform::d2d::{
    color_from_ref, color_rgba, create_hwnd_render_target, pt_f, rect_f, rounded_rect, to_wide,
};
use luma_platform::theme::{apps_use_light_theme, get_windows_accent_color};

use super::{OsdMode, OsdState};

impl OsdState {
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

        let light = apps_use_light_theme();
        let bg_tint = if self.backdrop_supported {
            color_rgba(0.0, 0.0, 0.0, 0.0)
        } else if light {
            color_rgba(0.96 * 0.95, 0.96 * 0.95, 0.96 * 0.95, 0.95)
        } else {
            color_rgba(0.12 * 0.95, 0.12 * 0.95, 0.12 * 0.95, 0.95)
        };
        let border_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.08)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.12)
        };
        let fg_col = if light {
            color_rgba(0.10, 0.10, 0.10, 1.0)
        } else {
            color_rgba(0.95, 0.95, 0.95, 1.0)
        };
        let track_col = if light {
            color_rgba(0.0, 0.0, 0.0, 0.14)
        } else {
            color_rgba(1.0, 1.0, 1.0, 0.18)
        };
        let accent_col = color_from_ref(get_windows_accent_color(), 1.0);

        // SAFETY: Valid COM render target; BeginDraw is paired with EndDraw below.
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&bg_tint));
        }

        let brush: Option<ID2D1SolidColorBrush> =
            // SAFETY: Valid render target between BeginDraw and EndDraw.
            unsafe { rt.CreateSolidColorBrush(&border_col, None).ok() };

        if let Some(ref brush) = brush {
            // SAFETY: Valid render target and brush between BeginDraw and EndDraw.
            unsafe {
                rt.DrawRoundedRectangle(
                    &rounded_rect(
                        rect_f(0.5, 0.5, layout::WIDTH_DIP - 0.5, layout::HEIGHT_DIP - 0.5),
                        8.0,
                        8.0,
                    ),
                    brush,
                    1.0,
                    None,
                );
                brush.SetColor(&fg_col);
            }
            self.draw_icon(&rt, brush);
            self.draw_track(&rt, brush, &track_col, &fg_col, &accent_col);
            if let Some(ref tf) = self.text_format {
                let pct_w = to_wide(&format!("{}%", self.value));
                // SAFETY: Valid render target, text format, and brush between BeginDraw and EndDraw.
                unsafe {
                    brush.SetColor(&fg_col);
                    rt.DrawText(
                        &pct_w,
                        tf,
                        &rect_f(170.0, 0.0, layout::WIDTH_DIP - 14.0, layout::HEIGHT_DIP),
                        brush,
                        Default::default(),
                        Default::default(),
                    );
                }
            }
        }

        // SAFETY: Closing the BeginDraw frame started above.
        let end_res = unsafe { rt.EndDraw(None, None) };
        if end_res == Err(D2DERR_RECREATE_TARGET.into()) {
            self.discard_device_resources();
        }
    }

    fn draw_icon(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        let cy = layout::HEIGHT_DIP * 0.5;
        if self.mode == OsdMode::Brightness {
            let cx = 24.0f32;
            // SAFETY: Valid render target and brush between BeginDraw and EndDraw.
            unsafe {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: pt_f(cx, cy),
                        radiusX: 4.0,
                        radiusY: 4.0,
                    },
                    brush,
                );
                for i in 0..8 {
                    let ang = i as f32 * std::f32::consts::FRAC_PI_4;
                    let c = ang.cos();
                    let s = ang.sin();
                    rt.DrawLine(
                        pt_f(cx + c * 6.0, cy + s * 6.0),
                        pt_f(cx + c * 8.2, cy + s * 8.2),
                        brush,
                        1.5,
                        None,
                    );
                }
            }
            return;
        }

        // Speaker body + cone
        if let Some(ref factory) = self.d2d_factory {
            // SAFETY: Valid D2D factory, geometry sink, render target, and brush.
            unsafe {
                if let Ok(cone_geom) = factory.CreatePathGeometry()
                    && let Ok(sink) = cone_geom.Open()
                {
                    let pts = [
                        pt_f(19.0, cy - 2.5),
                        pt_f(23.0, cy - 6.0),
                        pt_f(23.0, cy + 6.0),
                        pt_f(19.0, cy + 2.5),
                        pt_f(16.0, cy + 2.5),
                    ];
                    sink.BeginFigure(pt_f(16.0, cy - 2.5), D2D1_FIGURE_BEGIN_FILLED);
                    sink.AddLines(&pts);
                    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    let _ = sink.Close();
                    rt.FillGeometry(&cone_geom, brush, None);
                }
            }
        }

        if self.muted {
            // SAFETY: Valid render target and brush between BeginDraw and EndDraw.
            unsafe {
                rt.DrawLine(
                    pt_f(25.5, cy - 2.5),
                    pt_f(30.5, cy + 2.5),
                    brush,
                    1.6,
                    None,
                );
                rt.DrawLine(
                    pt_f(30.5, cy - 2.5),
                    pt_f(25.5, cy + 2.5),
                    brush,
                    1.6,
                    None,
                );
            }
        } else if self.value > 0 {
            self.draw_wave_arc(rt, brush, cy, 3.2, std::f32::consts::FRAC_PI_4);
            if self.value >= 50 {
                self.draw_wave_arc(rt, brush, cy, 6.0, 0.837_758_06);
            }
        }
    }

    fn draw_wave_arc(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        cy: f32,
        r: f32,
        angle_rad: f32,
    ) {
        let Some(ref factory) = self.d2d_factory else {
            return;
        };
        // SAFETY: Valid D2D factory, geometry sink, render target, and brush.
        unsafe {
            if let Ok(arc_geom) = factory.CreatePathGeometry()
                && let Ok(sink) = arc_geom.Open()
            {
                let origin_x = 23.2f32;
                let dx = r * angle_rad.cos();
                let dy = r * angle_rad.sin();
                sink.BeginFigure(pt_f(origin_x + dx, cy - dy), D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt_f(origin_x + dx, cy + dy),
                    size: D2D_SIZE_F {
                        width: r,
                        height: r,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                let _ = sink.Close();
                rt.DrawGeometry(&arc_geom, brush, 1.5, None);
            }
        }
    }

    fn draw_track(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        track_col: &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
        fg_col: &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
        accent_col: &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    ) {
        let track_cy = layout::HEIGHT_DIP * 0.5;
        let track_half_h = 2.5f32;
        let fill_right = layout::track_fill_right(self.value);

        // SAFETY: Valid render target and brush between BeginDraw and EndDraw.
        unsafe {
            brush.SetColor(track_col);
            rt.FillRoundedRectangle(
                &rounded_rect(
                    rect_f(
                        layout::TRACK_LEFT_DIP,
                        track_cy - track_half_h,
                        layout::TRACK_RIGHT_DIP,
                        track_cy + track_half_h,
                    ),
                    track_half_h,
                    track_half_h,
                ),
                brush,
            );

            if fill_right > layout::TRACK_LEFT_DIP {
                if self.mode == OsdMode::Volume && self.muted {
                    let mut muted_fill = *fg_col;
                    muted_fill.a = 0.35;
                    brush.SetColor(&muted_fill);
                } else {
                    brush.SetColor(accent_col);
                }
                rt.FillRoundedRectangle(
                    &rounded_rect(
                        rect_f(
                            layout::TRACK_LEFT_DIP,
                            track_cy - track_half_h,
                            fill_right,
                            track_cy + track_half_h,
                        ),
                        track_half_h,
                        track_half_h,
                    ),
                    brush,
                );
            }
        }
    }
}
