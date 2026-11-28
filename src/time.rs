//! Integer time conversions for the editing core. Callers must choose where to round.
use serde::{Deserialize, Serialize};

/// The exact time base shared by FilmCraft and EffectCraft.
pub const TICKS_PER_SECOND: i64 = 254_016_000_000;
const TICKS_PER_MILLISECOND: i64 = TICKS_PER_SECOND / 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TimeError {
    #[error("rate numerator and denominator must be positive")]
    InvalidRate,
    #[error("time or frame count must be nonnegative")]
    Negative,
    #[error("time is not aligned to the target unit")]
    Inexact,
    #[error("time conversion result is outside the i64 range")]
    Overflow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RationalRate {
    pub num: u32,
    pub den: u32,
}

impl RationalRate {
    pub const fn per_second(num: u32) -> Self {
        Self { num, den: 1 }
    }

    /// Only for native command parameters that require a numeric FPS, not for edit math.
    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// Convert whole frames to ticks, rejecting a fractional tick.
    pub fn ticks_for_frames(self, frames: i64) -> Result<i64, TimeError> {
        let (num, den) = self.tick_ratio()?;
        scale(frames, num, den, Rounding::Exact)
    }

    /// Frame boundary on a clock that floors fractional ticks.
    pub fn floor_ticks_for_frames(self, frames: i64) -> Result<i64, TimeError> {
        let (num, den) = self.tick_ratio()?;
        scale(frames, num, den, Rounding::Floor)
    }

    /// Convert an exact frame boundary to a frame count.
    pub fn frames_for_ticks(self, ticks: i64) -> Result<i64, TimeError> {
        let (num, den) = self.tick_ratio()?;
        scale(ticks, den, num, Rounding::Exact)
    }

    /// Find the latest frame whose floored start tick is at or before `ticks`.
    /// Flooring the fractional frame index instead would select the previous
    /// frame at a start tick that was rounded down.
    pub fn frame_at_tick(self, ticks: i64) -> Result<i64, TimeError> {
        let (num, den) = self.tick_ratio()?;
        let ticks = nonnegative(ticks)?;
        // floor(frame * num / den) <= ticks iff frame * num < (ticks + 1) * den.
        narrow(((ticks + 1) * den - 1) / num)
    }

    /// Convert a frame count between rates, rounding to nearest with ties upward.
    pub fn rescale_frames_nearest(self, frames: i64, output: Self) -> Result<i64, TimeError> {
        let (from_num, from_den) = self.positive_parts()?;
        let (to_num, to_den) = output.positive_parts()?;
        scale(frames, from_den * to_num, from_num * to_den, Rounding::Nearest)
    }

    fn positive_parts(self) -> Result<(i128, i128), TimeError> {
        if self.num == 0 || self.den == 0 { return Err(TimeError::InvalidRate); }
        Ok((i128::from(self.num), i128::from(self.den)))
    }

    fn tick_ratio(self) -> Result<(i128, i128), TimeError> {
        let (num, den) = self.positive_parts()?;
        Ok((i128::from(TICKS_PER_SECOND) * den, num))
    }
}

pub fn ticks_for_millis(ms: i64) -> Result<i64, TimeError> {
    scale(ms, i128::from(TICKS_PER_MILLISECOND), 1, Rounding::Exact)
}

pub fn millis_for_ticks(ticks: i64) -> Result<i64, TimeError> {
    scale(ticks, 1, i128::from(TICKS_PER_MILLISECOND), Rounding::Exact)
}

pub fn floor_millis_for_ticks(ticks: i64) -> Result<i64, TimeError> {
    scale(ticks, 1, i128::from(TICKS_PER_MILLISECOND), Rounding::Floor)
}

enum Rounding { Exact, Floor, Nearest }

fn scale(value: i64, num: i128, den: i128, rounding: Rounding) -> Result<i64, TimeError> {
    // num is at most TICKS_PER_SECOND * u32::MAX or u32::MAX squared.
    // Either product with a nonnegative i64 fits in i128; den is positive.
    let product = nonnegative(value)? * num;
    let quotient = product / den;
    let remainder = product % den;
    let rounded = match rounding {
        Rounding::Exact if remainder != 0 => return Err(TimeError::Inexact),
        Rounding::Nearest if remainder * 2 >= den => quotient + 1,
        _ => quotient,
    };
    narrow(rounded)
}

fn nonnegative(value: i64) -> Result<i128, TimeError> {
    if value < 0 { return Err(TimeError::Negative); }
    Ok(i128::from(value))
}

fn narrow(value: i128) -> Result<i64, TimeError> {
    i64::try_from(value).map_err(|_| TimeError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: RationalRate = RationalRate { num: 30_000, den: 1_001 };
    const NTSC_FRAME_TICKS: i64 = 8_475_667_200;

    #[test]
    fn ntsc_frame_math_crosses_the_old_intermediate_overflow_boundary() {
        assert_eq!(RationalRate::per_second(30).ticks_for_frames(180), Ok(1_524_096_000_000));
        assert_eq!(NTSC.ticks_for_frames(1), Ok(NTSC_FRAME_TICKS));
        assert_eq!(NTSC.ticks_for_frames(30_000), Ok(1_001 * TICKS_PER_SECOND));
        assert_eq!(NTSC.ticks_for_frames(36_273), Ok(307_437_876_345_600));
        assert_eq!(NTSC.ticks_for_frames(36_274), Ok(307_446_352_012_800));
        assert_eq!(NTSC.ticks_for_frames(216_000), Ok(1_830_744_115_200_000));
    }

    #[test]
    fn exact_rate_round_trips_and_frame_ownership_hold_across_the_range() {
        for (rate, frame_ticks) in [
            (RationalRate::per_second(24), 10_584_000_000),
            (RationalRate { num: 24_000, den: 1_001 }, 10_594_584_000),
            (NTSC, NTSC_FRAME_TICKS),
            (RationalRate { num: 60_000, den: 1_001 }, 4_237_833_600),
        ] {
            let last = i64::MAX / frame_ticks;
            // Sample the representable range, including adjacent frames at both ends.
            let frames = (0..=256).chain((last - 256)..=last).chain((0..=4096).map(|n| last * n / 4096));
            for frame in frames {
                let ticks = rate.ticks_for_frames(frame).unwrap();
                assert_eq!(ticks, frame * frame_ticks);
                assert_eq!(rate.frames_for_ticks(ticks), Ok(frame));
                assert_eq!(rate.frame_at_tick(ticks), Ok(frame));
                assert_eq!(rate.frame_at_tick(ticks + 1), Ok(frame));
                if frame > 0 {
                    assert_eq!(rate.frames_for_ticks(ticks - 1), Err(TimeError::Inexact));
                    assert_eq!(rate.frame_at_tick(ticks - 1), Ok(frame - 1));
                }
            }
            assert_eq!(rate.ticks_for_frames(last + 1), Err(TimeError::Overflow));
            assert_eq!(rate.frame_at_tick(i64::MAX), Ok(last));
        }
    }

    #[test]
    fn fractional_ticks_require_an_explicit_floor() {
        let rate = RationalRate::per_second(29);
        assert_eq!(rate.ticks_for_frames(1), Err(TimeError::Inexact));
        assert_eq!(rate.ticks_for_frames(29), Ok(TICKS_PER_SECOND));
        let start = 8_759_172_413;
        assert_eq!(rate.floor_ticks_for_frames(1), Ok(start));
        assert_eq!(rate.frames_for_ticks(start), Err(TimeError::Inexact));
        assert_eq!(rate.frame_at_tick(start - 1), Ok(0));
        assert_eq!(rate.frame_at_tick(start), Ok(1));
        for frame in 0..=1_000 {
            let ticks = rate.floor_ticks_for_frames(frame).unwrap();
            assert_eq!(rate.frame_at_tick(ticks), Ok(frame));
        }
    }

    #[test]
    fn rejects_zero_rates_and_negative_times() {
        for rate in [RationalRate::per_second(0), RationalRate { num: 1, den: 0 }] {
            assert_eq!(rate.ticks_for_frames(0), Err(TimeError::InvalidRate));
            assert_eq!(rate.frames_for_ticks(0), Err(TimeError::InvalidRate));
            assert_eq!(rate.frame_at_tick(0), Err(TimeError::InvalidRate));
            assert_eq!(NTSC.rescale_frames_nearest(1, rate), Err(TimeError::InvalidRate));
        }
        assert_eq!(NTSC.ticks_for_frames(i64::MIN), Err(TimeError::Negative));
        assert_eq!(NTSC.frames_for_ticks(-1), Err(TimeError::Negative));
        assert_eq!(NTSC.frame_at_tick(-1), Err(TimeError::Negative));
    }

    #[test]
    fn millis_conversions_check_range_and_alignment() {
        let end = i64::MAX / TICKS_PER_MILLISECOND;
        for ms in [0, 1, 1_000, 3_600_001, end] {
            let ticks = ticks_for_millis(ms).unwrap();
            assert_eq!(ticks, ms * TICKS_PER_MILLISECOND);
            assert_eq!(millis_for_ticks(ticks), Ok(ms));
            assert_eq!(millis_for_ticks(ticks + 1), Err(TimeError::Inexact));
            assert_eq!(floor_millis_for_ticks(ticks + 1), Ok(ms));
        }
        assert_eq!(floor_millis_for_ticks(i64::MAX), Ok(end));
        assert_eq!(ticks_for_millis(end + 1), Err(TimeError::Overflow));
        assert_eq!(ticks_for_millis(-1), Err(TimeError::Negative));
        assert_eq!(floor_millis_for_ticks(-1), Err(TimeError::Negative));
    }

    #[test]
    fn nearest_frame_rescaling_rounds_ties_up_without_intermediate_overflow() {
        let from = RationalRate::per_second(60);
        let to = RationalRate::per_second(30);
        assert_eq!(from.rescale_frames_nearest(147, to), Ok(74));
        assert_eq!(from.rescale_frames_nearest(148, to), Ok(74));
        let unreduced = RationalRate { num: u32::MAX, den: u32::MAX };
        assert_eq!(unreduced.rescale_frames_nearest(i64::MAX, unreduced), Ok(i64::MAX));
        assert_eq!(to.rescale_frames_nearest(i64::MAX, from), Err(TimeError::Overflow));
    }
}
