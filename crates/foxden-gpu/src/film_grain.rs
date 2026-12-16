//! `FilmGrain`: AV1 film grain synthesis parameters (7.18.3), for the
//! libplacebo stage to apply to a picture as shown. The decoder gives the
//! reconstruction without grain (ADR 0052).

use cros_codecs::codec::av1::parser::FilmGrainParams;

/// The most luma points, and Cb or Cr points, a frame may give.
pub(crate) const MAX_LUMA_POINTS: usize = 14;
pub(crate) const MAX_CHROMA_POINTS: usize = 10;

/// One point of a piecewise linear scaling function.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ScalingPoint {
    pub(crate) value: u8,
    pub(crate) scaling: u8,
}

/// A frame's film grain, with the coded offsets removed (the values the
/// synthesis process uses).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmGrain {
    pub(crate) seed: u16,
    pub(crate) luma_points: Vec<ScalingPoint>,
    pub(crate) chroma_scaling_from_luma: bool,
    /// Cb, then Cr.
    pub(crate) chroma_points: [Vec<ScalingPoint>; 2],
    /// `grain_scaling_minus_8` + 8.
    pub(crate) scaling_shift: u8,
    pub(crate) ar_coeff_lag: u8,
    /// The luma auto-regressive coefficients (`2 * lag * (lag + 1)` used).
    pub(crate) luma_coefficients: [i8; 24],
    /// Cb, then Cr (one more than luma used when luma has points).
    pub(crate) chroma_coefficients: [[i8; 25]; 2],
    /// `ar_coeff_shift_minus_6` + 6.
    pub(crate) ar_coeff_shift: u8,
    pub(crate) grain_scale_shift: u8,
    /// `cb_mult` - 128, `cr_mult` - 128.
    pub(crate) chroma_multipliers: [i8; 2],
    /// `cb_luma_mult` - 128, `cr_luma_mult` - 128.
    pub(crate) chroma_luma_multipliers: [i8; 2],
    /// `cb_offset` - 256, `cr_offset` - 256.
    pub(crate) chroma_offsets: [i16; 2],
    pub(crate) overlap: bool,
}

impl FilmGrain {
    /// The grain a frame header's `film_grain_params` give (as loaded
    /// for `update_grain` 0 and frames shown again); `None` when no
    /// grain is applied, or when the parameters break the
    /// specification's limits (more points than libplacebo holds, point
    /// values not increasing: libplacebo does not check them).
    pub(crate) fn from_av1(params: &FilmGrainParams) -> Option<Self> {
        if !params.apply_grain || !within_limits(params) {
            return None;
        }
        let points = |values: &[u8], scalings: &[u8], count: u8| -> Vec<ScalingPoint> {
            values
                .iter()
                .zip(scalings)
                .take(usize::from(count))
                .map(|(&value, &scaling)| ScalingPoint { value, scaling })
                .collect()
        };
        Some(Self {
            seed: params.grain_seed,
            luma_points: points(
                &params.point_y_value,
                &params.point_y_scaling,
                params.num_y_points,
            ),
            chroma_scaling_from_luma: params.chroma_scaling_from_luma,
            chroma_points: [
                points(
                    &params.point_cb_value,
                    &params.point_cb_scaling,
                    params.num_cb_points,
                ),
                points(
                    &params.point_cr_value,
                    &params.point_cr_scaling,
                    params.num_cr_points,
                ),
            ],
            scaling_shift: params.grain_scaling_minus_8 + 8,
            ar_coeff_lag: u8::try_from(params.ar_coeff_lag).expect("a 2-bit lag"),
            luma_coefficients: coefficients(&params.ar_coeffs_y_plus_128),
            chroma_coefficients: [
                coefficients(&params.ar_coeffs_cb_plus_128),
                coefficients(&params.ar_coeffs_cr_plus_128),
            ],
            ar_coeff_shift: params.ar_coeff_shift_minus_6 + 6,
            grain_scale_shift: params.grain_scale_shift,
            chroma_multipliers: [minus_128(params.cb_mult), minus_128(params.cr_mult)],
            chroma_luma_multipliers: [
                minus_128(params.cb_luma_mult),
                minus_128(params.cr_luma_mult),
            ],
            chroma_offsets: [
                i16::try_from(params.cb_offset).expect("a 9-bit offset") - 256,
                i16::try_from(params.cr_offset).expect("a 9-bit offset") - 256,
            ],
            overlap: params.overlap_flag,
        })
    }
}

/// At most 14 luma and 10 Cb and Cr points, each function's values
/// increasing.
fn within_limits(params: &FilmGrainParams) -> bool {
    let increasing = |values: &[u8], count: u8, limit: usize| {
        let count = usize::from(count);
        count <= limit && values[..count].windows(2).all(|pair| pair[0] < pair[1])
    };
    increasing(&params.point_y_value, params.num_y_points, MAX_LUMA_POINTS)
        && increasing(
            &params.point_cb_value,
            params.num_cb_points,
            MAX_CHROMA_POINTS,
        )
        && increasing(
            &params.point_cr_value,
            params.num_cr_points,
            MAX_CHROMA_POINTS,
        )
}

/// The first `N` coded auto-regressive coefficients, offsets removed.
fn coefficients<const N: usize>(coded: &[u8]) -> [i8; N] {
    let mut coefficients = [0_i8; N];
    for (coefficient, &coded) in coefficients.iter_mut().zip(coded) {
        *coefficient = minus_128(coded);
    }
    coefficients
}

/// A coded `x + 128` byte as `x`.
fn minus_128(coded: u8) -> i8 {
    coded.wrapping_sub(128).cast_signed()
}

#[cfg(test)]
mod tests {
    use cros_codecs::codec::av1::parser::FilmGrainParams;

    use super::FilmGrain;
    use super::ScalingPoint;

    #[test]
    fn no_grain_without_apply_grain() {
        assert_eq!(
            FilmGrain::from_av1(&FilmGrainParams::default()),
            None,
            "nothing applied"
        );
    }

    #[test]
    fn parameters_past_the_limits_give_no_grain() {
        let mut too_many = FilmGrainParams {
            apply_grain: true,
            num_y_points: 15,
            ..FilmGrainParams::default()
        };
        for (index, value) in too_many.point_y_value.iter_mut().enumerate() {
            *value = u8::try_from(index * 10).expect("small");
        }
        assert_eq!(FilmGrain::from_av1(&too_many), None, "15 luma points");
        let mut repeated = FilmGrainParams {
            apply_grain: true,
            num_y_points: 2,
            ..FilmGrainParams::default()
        };
        repeated.point_y_value[..2].copy_from_slice(&[40, 40]);
        assert_eq!(FilmGrain::from_av1(&repeated), None, "a repeated value");
        let chroma = FilmGrainParams {
            apply_grain: true,
            num_cr_points: 11,
            ..FilmGrainParams::default()
        };
        assert_eq!(FilmGrain::from_av1(&chroma), None, "11 Cr points");
    }

    #[test]
    fn coded_offsets_are_removed() {
        let mut params = FilmGrainParams {
            apply_grain: true,
            grain_seed: 1234,
            num_y_points: 2,
            grain_scaling_minus_8: 3,
            ar_coeff_lag: 1,
            ar_coeff_shift_minus_6: 1,
            cb_mult: 128 + 5,
            cr_mult: 128 - 5,
            cb_luma_mult: 192,
            cr_luma_mult: 64,
            cb_offset: 256 + 10,
            cr_offset: 0,
            overlap_flag: true,
            ..FilmGrainParams::default()
        };
        params.point_y_value[..2].copy_from_slice(&[16, 235]);
        params.point_y_scaling[..2].copy_from_slice(&[40, 20]);
        params.ar_coeffs_y_plus_128[..4].copy_from_slice(&[128, 130, 126, 0]);
        params.ar_coeffs_cr_plus_128[4] = 255;
        let grain = FilmGrain::from_av1(&params).expect("grain");
        assert_eq!(grain.seed, 1234, "seed");
        assert_eq!(
            grain.luma_points,
            [
                ScalingPoint {
                    value: 16,
                    scaling: 40
                },
                ScalingPoint {
                    value: 235,
                    scaling: 20
                }
            ],
            "luma points"
        );
        assert!(grain.chroma_points[0].is_empty(), "no Cb points");
        assert_eq!(
            (grain.scaling_shift, grain.ar_coeff_shift),
            (11, 7),
            "shifts"
        );
        assert_eq!(grain.luma_coefficients[..4], [0, 2, -2, -128], "luma");
        assert_eq!(grain.chroma_coefficients[1][4], 127, "Cr");
        assert_eq!(grain.chroma_multipliers, [5, -5], "multipliers");
        assert_eq!(grain.chroma_luma_multipliers, [64, -64], "luma multipliers");
        assert_eq!(grain.chroma_offsets, [10, -256], "offsets");
    }
}
