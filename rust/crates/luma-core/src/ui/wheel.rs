//! High-resolution mouse wheel delta accumulator.
//!
//! Pure domain logic (no Win32 dependency) mirroring `WheelDeltaAccumulator`
//! from `src/ui/tray_icon.h`.

/// Accumulates raw wheel deltas (e.g., from precision trackpads or high-res mice)
/// into discrete brightness/volume steps per detent notch.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WheelDeltaAccumulator {
    remainder: i32,
}

impl WheelDeltaAccumulator {
    /// Standard Win32 `WHEEL_DELTA` per detent notch.
    pub const WHEEL_DELTA_PER_NOTCH: i32 = 120;
    /// Default percentage step applied per full detent notch.
    pub const DEFAULT_STEP_PER_NOTCH: i32 = 5;

    /// Create a new accumulator with zero remainder.
    pub const fn new() -> Self {
        Self { remainder: 0 }
    }

    /// Feed a raw wheel delta and return the total step change for any completed notches.
    ///
    /// Reversing scroll direction discards any stale partial remainder.
    /// Zero delta or non-positive `step_per_notch` returns `0` without changing state.
    pub fn accumulate(&mut self, raw_wheel_delta: i32, step_per_notch: i32) -> i32 {
        if raw_wheel_delta == 0 || step_per_notch <= 0 {
            return 0;
        }
        if (raw_wheel_delta > 0 && self.remainder < 0)
            || (raw_wheel_delta < 0 && self.remainder > 0)
        {
            self.remainder = 0;
        }
        self.remainder += raw_wheel_delta;
        let notches = self.remainder / Self::WHEEL_DELTA_PER_NOTCH;
        self.remainder %= Self::WHEEL_DELTA_PER_NOTCH;
        notches * step_per_notch
    }

    /// Clear any accumulated fractional remainder.
    pub fn reset(&mut self) {
        self.remainder = 0;
    }

    /// Current sub-notch remainder.
    pub const fn remainder(&self) -> i32 {
        self.remainder
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accumulates_standard_and_multiple_notches() {
        let mut acc = WheelDeltaAccumulator::new();
        assert_eq!(acc.accumulate(0, 5), 0);
        assert_eq!(acc.accumulate(120, 0), 0);
        assert_eq!(acc.accumulate(120, -3), 0);
        assert_eq!(acc.remainder(), 0);

        assert_eq!(acc.accumulate(120, 5), 5);
        assert_eq!(acc.remainder(), 0);
        assert_eq!(acc.accumulate(-120, 5), -5);
        assert_eq!(acc.remainder(), 0);
        assert_eq!(acc.accumulate(240, 5), 10);
        assert_eq!(acc.remainder(), 0);
    }

    #[test]
    fn accumulates_fractional_high_res_deltas() {
        let mut acc = WheelDeltaAccumulator::new();
        assert_eq!(acc.accumulate(40, 5), 0);
        assert_eq!(acc.remainder(), 40);
        assert_eq!(acc.accumulate(40, 5), 0);
        assert_eq!(acc.remainder(), 80);
        assert_eq!(acc.accumulate(40, 5), 5);
        assert_eq!(acc.remainder(), 0);
    }

    #[test]
    fn reversing_direction_discards_stale_remainder() {
        let mut acc = WheelDeltaAccumulator::new();
        assert_eq!(acc.accumulate(80, 5), 0);
        assert_eq!(acc.remainder(), 80);
        assert_eq!(acc.accumulate(-120, 5), -5);
        assert_eq!(acc.remainder(), 0);

        assert_eq!(acc.accumulate(-60, 5), 0);
        assert_eq!(acc.remainder(), -60);
        assert_eq!(acc.accumulate(60, 5), 0);
        assert_eq!(acc.remainder(), 60);

        acc.reset();
        assert_eq!(acc.remainder(), 0);
    }
}
