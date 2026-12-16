//! AV1 film grain in libplacebo's form (`pl_av1_grain_data`, as its
//! libavutil helper fills it).

use foxden_placebo_sys::ffi;

use crate::film_grain::FilmGrain;
use crate::film_grain::ScalingPoint;

/// The `pl_frame.film_grain` that applies `grain`.
pub(crate) fn data(grain: &FilmGrain) -> ffi::pl_film_grain_data {
    let mut av1 = ffi::pl_av1_grain_data {
        num_points_y: count(&grain.luma_points),
        chroma_scaling_from_luma: grain.chroma_scaling_from_luma,
        num_points_uv: [
            count(&grain.chroma_points[0]),
            count(&grain.chroma_points[1]),
        ],
        scaling_shift: i32::from(grain.scaling_shift),
        ar_coeff_lag: i32::from(grain.ar_coeff_lag),
        ar_coeffs_y: grain.luma_coefficients,
        ar_coeffs_uv: grain.chroma_coefficients,
        ar_coeff_shift: i32::from(grain.ar_coeff_shift),
        grain_scale_shift: i32::from(grain.grain_scale_shift),
        uv_mult: grain.chroma_multipliers,
        uv_mult_luma: grain.chroma_luma_multipliers,
        uv_offset: grain.chroma_offsets,
        overlap: grain.overlap,
        ..Default::default()
    };
    fill(&mut av1.points_y, &grain.luma_points);
    for (points, given) in av1.points_uv.iter_mut().zip(&grain.chroma_points) {
        fill(points, given);
    }
    ffi::pl_film_grain_data {
        type_: ffi::pl_film_grain_type::PL_FILM_GRAIN_AV1,
        seed: u64::from(grain.seed),
        params: ffi::pl_film_grain_data__bindgen_ty_1 { av1 },
    }
}

/// The number of points, as libplacebo counts them (`FilmGrain` holds
/// no more than its arrays do).
fn count(points: &[ScalingPoint]) -> i32 {
    i32::try_from(points.len()).expect("a few points")
}

/// Writes `points` as `[value, scaling]` pairs.
fn fill(pairs: &mut [[u8; 2]], points: &[ScalingPoint]) {
    for (pair, point) in pairs.iter_mut().zip(points) {
        *pair = [point.value, point.scaling];
    }
}
