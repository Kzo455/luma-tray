//! Pure UI layout metrics, DPI scaling, hit-testing, and slider value mapping.
//!
//! Zero Win32 dependency — all calculations are in DIPs or abstract pixel bounds.

/// Standard Windows baseline DPI (100% scaling).
pub const BASE_DPI: u32 = 96;

/// Platform-independent integer rectangle in physical pixels.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
}

/// Platform-independent floating-point rectangle in DIPs.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    #[inline]
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    #[inline]
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    #[inline]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

/// Normalize a queried DPI value, falling back to `BASE_DPI` (96) when zero.
#[inline]
pub const fn sanitize_dpi(dpi: u32) -> u32 {
    if dpi == 0 { BASE_DPI } else { dpi }
}

/// Compute the DPI scale factor relative to 96 DPI.
#[inline]
pub fn dpi_scale(dpi: u32) -> f32 {
    sanitize_dpi(dpi) as f32 / BASE_DPI as f32
}

/// Convert DIPs to rounded physical pixels for the given DPI.
#[inline]
pub fn dip_to_px(dip: f32, dpi: u32) -> i32 {
    (dip * dpi_scale(dpi)).round() as i32
}

/// Convert physical pixels to DIPs for the given DPI.
#[inline]
pub fn px_to_dip(px: f32, dpi: u32) -> f32 {
    px / dpi_scale(dpi)
}

/// Flyout window DIP layout metrics and hit-testing math.
pub mod flyout {
    use super::{RectF, RectI, dip_to_px};

    pub const WIDTH_DIP: f32 = 360.0;
    pub const PADDING_DIP: f32 = 16.0;
    pub const HEADER_HEIGHT_DIP: f32 = 52.0;
    pub const ROW_HEIGHT_DIP: f32 = 72.0;
    pub const SLIDER_LEFT_DIP: f32 = 26.0;
    pub const SLIDER_RIGHT_DIP: f32 = 334.0;
    pub const EMPTY_BODY_HEIGHT_DIP: f32 = 104.0;
    pub const LIST_BOTTOM_PADDING_DIP: f32 = 12.0;
    pub const GAP_DIP: f32 = 12.0;

    /// Interactive buttons inside the flyout window.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    pub enum FlyoutButton {
        #[default]
        None = 0,
        Mode = 1,
        SyncAll = 2,
        Refresh = 3,
    }

    /// Total flyout height in DIPs for the given controllable monitor count.
    #[inline]
    pub fn total_height_dip(monitor_count: usize) -> f32 {
        if monitor_count == 0 {
            HEADER_HEIGHT_DIP + EMPTY_BODY_HEIGHT_DIP
        } else {
            HEADER_HEIGHT_DIP + monitor_count as f32 * ROW_HEIGHT_DIP + LIST_BOTTOM_PADDING_DIP
        }
    }

    /// Flyout dimensions in physical pixels at `dpi`.
    #[inline]
    pub fn window_size_px(monitor_count: usize, dpi: u32) -> (i32, i32) {
        (
            dip_to_px(WIDTH_DIP, dpi),
            dip_to_px(total_height_dip(monitor_count), dpi),
        )
    }

    #[inline]
    pub const fn mode_button_rect() -> RectF {
        RectF::new(WIDTH_DIP - 156.0, 13.0, WIDTH_DIP - 88.0, 39.0)
    }

    #[inline]
    pub const fn sync_all_button_rect() -> RectF {
        RectF::new(WIDTH_DIP - 80.0, 13.0, WIDTH_DIP - 16.0, 39.0)
    }

    #[inline]
    pub const fn empty_refresh_button_rect() -> RectF {
        RectF::new(
            20.0,
            HEADER_HEIGHT_DIP + 50.0,
            118.0,
            HEADER_HEIGHT_DIP + 80.0,
        )
    }

    /// Compute slider hit-test rectangles in DIPs for `monitor_count` rows.
    pub fn slider_hit_rects(monitor_count: usize) -> Vec<RectF> {
        let mut rects = Vec::with_capacity(monitor_count);
        for i in 0..monitor_count {
            let row_top = HEADER_HEIGHT_DIP + i as f32 * ROW_HEIGHT_DIP;
            rects.push(RectF::new(
                SLIDER_LEFT_DIP - 8.0,
                row_top + 34.0,
                SLIDER_RIGHT_DIP + 8.0,
                row_top + 62.0,
            ));
        }
        rects
    }

    /// Compute per-row lock toggle pill rectangles in DIPs for `monitor_count` rows.
    pub fn lock_button_rects(monitor_count: usize) -> Vec<RectF> {
        let mut rects = Vec::with_capacity(monitor_count);
        for i in 0..monitor_count {
            let card_top = HEADER_HEIGHT_DIP + i as f32 * ROW_HEIGHT_DIP + 6.0;
            rects.push(RectF::new(
                WIDTH_DIP - 170.0,
                card_top + 9.0,
                WIDTH_DIP - 122.0,
                card_top + 25.0,
            ));
        }
        rects
    }

    /// Hit-test a DIP coordinate against the per-row lock toggle pill rectangles.
    pub fn hit_test_lock_button(rects: &[RectF], dip_x: f32, dip_y: f32) -> Option<usize> {
        rects.iter().position(|r| r.contains(dip_x, dip_y))
    }

    /// Hit-test a DIP coordinate against the slider hit rectangles.
    pub fn hit_test_slider(rects: &[RectF], dip_x: f32, dip_y: f32) -> Option<usize> {
        rects.iter().position(|r| r.contains(dip_x, dip_y))
    }

    /// Fallback row lookup used for mouse-wheel events when hovering a card outside the slider bar.
    pub fn hit_test_slider_row_fallback(dip_y: f32, monitor_count: usize) -> Option<usize> {
        if monitor_count == 0 || dip_y < HEADER_HEIGHT_DIP {
            return None;
        }
        let row = ((dip_y - HEADER_HEIGHT_DIP) / ROW_HEIGHT_DIP) as usize;
        if row < monitor_count { Some(row) } else { None }
    }

    /// Hit-test a DIP coordinate against the flyout's action buttons.
    pub fn hit_test_button(dip_x: f32, dip_y: f32, is_empty: bool) -> FlyoutButton {
        if mode_button_rect().contains(dip_x, dip_y) {
            FlyoutButton::Mode
        } else if sync_all_button_rect().contains(dip_x, dip_y) {
            FlyoutButton::SyncAll
        } else if is_empty && empty_refresh_button_rect().contains(dip_x, dip_y) {
            FlyoutButton::Refresh
        } else {
            FlyoutButton::None
        }
    }

    /// Map a horizontal DIP coordinate on the slider track to a clamped `0..=100` brightness value.
    #[inline]
    pub fn brightness_from_slider_x(dip_x: f32) -> i32 {
        let norm =
            ((dip_x - SLIDER_LEFT_DIP) / (SLIDER_RIGHT_DIP - SLIDER_LEFT_DIP)).clamp(0.0, 1.0);
        ((norm * 100.0).round() as i32).clamp(0, 100)
    }

    /// Map a brightness percentage (`0..=100`) to its horizontal thumb center coordinate in DIPs.
    #[inline]
    pub fn slider_thumb_x(brightness: i32) -> f32 {
        let norm = brightness.clamp(0, 100) as f32 / 100.0;
        SLIDER_LEFT_DIP + (SLIDER_RIGHT_DIP - SLIDER_LEFT_DIP) * norm
    }

    /// Clamp a window top-left origin so it stays within `work_area` with at least `gap_px` padding.
    pub fn clamp_window_origin(
        x: i32,
        y: i32,
        w_px: i32,
        h_px: i32,
        work_area: RectI,
        gap_px: i32,
    ) -> (i32, i32) {
        let min_x = work_area.left + gap_px;
        let max_x = min_x.max(work_area.right - w_px - gap_px);
        let min_y = work_area.top + gap_px;
        let max_y = min_y.max(work_area.bottom - h_px - gap_px);
        (x.clamp(min_x, max_x), y.clamp(min_y, max_y))
    }
}

/// On-screen display (OSD) pill window DIP layout metrics and placement math.
pub mod osd {
    use super::dip_to_px;

    pub const WIDTH_DIP: f32 = 224.0;
    pub const HEIGHT_DIP: f32 = 48.0;
    pub const HIDE_TIMER_ID: usize = 3001;
    pub const HIDE_DELAY_MS: u32 = 1500;
    pub const MARGIN_BOTTOM_DIP: f32 = 56.0;
    pub const TRACK_LEFT_DIP: f32 = 44.0;
    pub const TRACK_RIGHT_DIP: f32 = 166.0;

    /// OSD dimensions in physical pixels at `dpi`.
    #[inline]
    pub fn window_size_px(dpi: u32) -> (i32, i32) {
        (dip_to_px(WIDTH_DIP, dpi), dip_to_px(HEIGHT_DIP, dpi))
    }

    /// Compute the centered bottom-aligned OSD origin within a monitor work area.
    #[inline]
    pub fn window_position_px(
        work_left: i32,
        _work_top: i32,
        work_right: i32,
        work_bottom: i32,
        dpi: u32,
    ) -> (i32, i32) {
        let (w_px, h_px) = window_size_px(dpi);
        let margin_bottom_px = dip_to_px(MARGIN_BOTTOM_DIP, dpi);
        let x = work_left + ((work_right - work_left) - w_px) / 2;
        let y = work_bottom - h_px - margin_bottom_px;
        (x, y)
    }

    /// Compute the right edge of the OSD progress fill bar in DIPs for a `0..=100` value.
    #[inline]
    pub fn track_fill_right(value: i32) -> f32 {
        let clamped = value.clamp(0, 100) as f32;
        TRACK_LEFT_DIP + (TRACK_RIGHT_DIP - TRACK_LEFT_DIP) * (clamped / 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_scaling_and_conversion() {
        assert_eq!(sanitize_dpi(0), 96);
        assert_eq!(sanitize_dpi(144), 144);
        assert!((dpi_scale(96) - 1.0).abs() < f32::EPSILON);
        assert!((dpi_scale(144) - 1.5).abs() < f32::EPSILON);
        assert_eq!(dip_to_px(360.0, 96), 360);
        assert_eq!(dip_to_px(360.0, 144), 540);
        assert!((px_to_dip(540.0, 144) - 360.0).abs() < 1e-4);
    }

    #[test]
    fn flyout_metrics_and_height() {
        assert_eq!(flyout::WIDTH_DIP, 360.0);
        assert_eq!(flyout::PADDING_DIP, 16.0);
        assert_eq!(flyout::HEADER_HEIGHT_DIP, 52.0);
        assert_eq!(flyout::ROW_HEIGHT_DIP, 72.0);
        assert_eq!(flyout::SLIDER_LEFT_DIP, 26.0);
        assert_eq!(flyout::SLIDER_RIGHT_DIP, 334.0);

        assert_eq!(flyout::total_height_dip(0), 156.0);
        assert_eq!(flyout::total_height_dip(3), 52.0 + 3.0 * 72.0 + 12.0);
        assert_eq!(flyout::window_size_px(3, 144), (540, 420));
    }

    #[test]
    fn flyout_hit_testing_and_slider_mapping() {
        let rects = flyout::slider_hit_rects(3);
        assert_eq!(rects.len(), 3);
        assert_eq!(flyout::hit_test_slider(&rects, 190.0, 52.0 + 46.0), Some(0));
        assert_eq!(
            flyout::hit_test_slider(&rects, 190.0, 52.0 + 72.0 + 46.0),
            Some(1)
        );
        assert_eq!(flyout::hit_test_slider(&rects, 10.0, 10.0), None);

        let lock_rects = flyout::lock_button_rects(2);
        assert_eq!(lock_rects.len(), 2);
        assert_eq!(
            flyout::hit_test_lock_button(&lock_rects, 210.0, 52.0 + 6.0 + 16.0),
            Some(0)
        );
        assert_eq!(
            flyout::hit_test_lock_button(&lock_rects, 210.0, 52.0 + 72.0 + 6.0 + 16.0),
            Some(1)
        );
        assert_eq!(flyout::hit_test_lock_button(&lock_rects, 50.0, 70.0), None);

        assert_eq!(flyout::hit_test_slider_row_fallback(10.0, 3), None);
        assert_eq!(flyout::hit_test_slider_row_fallback(75.0, 3), Some(0));
        assert_eq!(flyout::hit_test_slider_row_fallback(140.0, 3), Some(1));
        assert_eq!(flyout::hit_test_slider_row_fallback(500.0, 3), None);
        assert_eq!(flyout::hit_test_slider_row_fallback(75.0, 0), None);

        assert_eq!(
            flyout::hit_test_button(220.0, 25.0, false),
            flyout::FlyoutButton::Mode
        );
        assert_eq!(
            flyout::hit_test_button(310.0, 25.0, false),
            flyout::FlyoutButton::SyncAll
        );
        assert_eq!(
            flyout::hit_test_button(50.0, 115.0, false),
            flyout::FlyoutButton::None
        );
        assert_eq!(
            flyout::hit_test_button(50.0, 115.0, true),
            flyout::FlyoutButton::Refresh
        );

        assert_eq!(flyout::brightness_from_slider_x(0.0), 0);
        assert_eq!(flyout::brightness_from_slider_x(26.0), 0);
        assert_eq!(flyout::brightness_from_slider_x(180.0), 50);
        assert_eq!(flyout::brightness_from_slider_x(334.0), 100);
        assert_eq!(flyout::brightness_from_slider_x(999.0), 100);
        assert!((flyout::slider_thumb_x(0) - 26.0).abs() < 1e-4);
        assert!((flyout::slider_thumb_x(50) - 180.0).abs() < 1e-4);
        assert!((flyout::slider_thumb_x(100) - 334.0).abs() < 1e-4);
    }

    #[test]
    fn flyout_clamp_origin_respects_work_area_and_gap() {
        let work = RectI::new(0, 0, 1920, 1080);
        assert_eq!(
            flyout::clamp_window_origin(-50, -50, 360, 200, work, 12),
            (12, 12)
        );
        assert_eq!(
            flyout::clamp_window_origin(2000, 2000, 360, 200, work, 12),
            (1920 - 360 - 12, 1080 - 200 - 12)
        );
        // Oversized window pins to min_x / min_y
        assert_eq!(
            flyout::clamp_window_origin(100, 100, 2000, 1500, work, 12),
            (12, 12)
        );
    }

    #[test]
    fn osd_metrics_and_placement() {
        assert_eq!(osd::WIDTH_DIP, 224.0);
        assert_eq!(osd::HEIGHT_DIP, 48.0);
        assert_eq!(osd::HIDE_DELAY_MS, 1500);
        assert_eq!(osd::window_size_px(96), (224, 48));
        assert_eq!(osd::window_size_px(144), (336, 72));
        assert_eq!(osd::window_position_px(0, 0, 1920, 1040, 96), (848, 936));
        assert!((osd::track_fill_right(0) - 44.0).abs() < 1e-4);
        assert!((osd::track_fill_right(50) - 105.0).abs() < 1e-4);
        assert!((osd::track_fill_right(100) - 166.0).abs() < 1e-4);
        assert!((osd::track_fill_right(150) - 166.0).abs() < 1e-4);
    }
}
