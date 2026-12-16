//! `blurhash::encode`: the BlurHash of an RGB image (woltapp's algorithm,
//! which Jellyfin's BlurHashSharp ports).

use std::f64::consts::PI;

const BASE83: &[u8; 83] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

/// Pixels as rows of RGB bytes.
#[derive(Debug, Clone, Copy)]
pub struct RgbPixels<'a> {
    pub width: usize,
    pub height: usize,
    pub data: &'a [u8],
}

/// The hash of `pixels` with `x_components` by `y_components` cosine
/// components (each 1 to 9).
///
/// # Panics
/// A component count outside 1 to 9, or `data` shorter than the size.
#[must_use]
pub fn encode(x_components: usize, y_components: usize, pixels: RgbPixels<'_>) -> String {
    assert!(
        (1..=9).contains(&x_components) && (1..=9).contains(&y_components),
        "component counts are 1 to 9"
    );
    assert!(
        pixels.data.len() >= pixels.width * pixels.height * 3,
        "the pixels fill the size"
    );
    let linear: Vec<f64> = pixels
        .data
        .iter()
        .map(|&value| srgb_to_linear(value))
        .collect();
    let mut factors = Vec::with_capacity(x_components * y_components);
    for j in 0..y_components {
        for i in 0..x_components {
            factors.push(factor(i, j, pixels, &linear));
        }
    }
    let mut hash = String::new();
    push_base83(&mut hash, (x_components - 1) + (y_components - 1) * 9, 1);
    let (dc, ac) = factors.split_first().expect("at least one component");
    let maximum = if ac.is_empty() {
        push_base83(&mut hash, 0, 1);
        1.0
    } else {
        let actual = ac
            .iter()
            .flat_map(|color| color.iter().map(|value| value.abs()))
            .fold(0.0, f64::max);
        let quantised = (actual * 166.0 - 0.5).floor().clamp(0.0, 82.0);
        push_base83(&mut hash, quantised as usize, 1);
        (quantised + 1.0) / 166.0
    };
    let dc_value =
        (linear_to_srgb(dc[0]) << 16) + (linear_to_srgb(dc[1]) << 8) + linear_to_srgb(dc[2]);
    push_base83(&mut hash, dc_value, 4);
    for color in ac {
        let quantise = |value: f64| {
            (sign_pow(value / maximum, 0.5) * 9.0 + 9.5)
                .floor()
                .clamp(0.0, 18.0) as usize
        };
        let value = quantise(color[0]) * 19 * 19 + quantise(color[1]) * 19 + quantise(color[2]);
        push_base83(&mut hash, value, 2);
    }
    hash
}

/// The average color weighted by one cosine basis, scaled.
fn factor(i: usize, j: usize, pixels: RgbPixels<'_>, linear: &[f64]) -> [f64; 3] {
    let mut sum = [0.0; 3];
    let (width, height) = (pixels.width as f64, pixels.height as f64);
    for y in 0..pixels.height {
        let vertical = (PI * j as f64 * y as f64 / height).cos();
        for x in 0..pixels.width {
            let basis = (PI * i as f64 * x as f64 / width).cos() * vertical;
            let at = (y * pixels.width + x) * 3;
            sum[0] += basis * linear[at];
            sum[1] += basis * linear[at + 1];
            sum[2] += basis * linear[at + 2];
        }
    }
    let normalisation = if i == 0 && j == 0 { 1.0 } else { 2.0 };
    let scale = normalisation / (width * height);
    sum.map(|value| value * scale)
}

fn srgb_to_linear(value: u8) -> f64 {
    let v = f64::from(value) / 255.0;
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(value: f64) -> usize {
    let v = value.clamp(0.0, 1.0);
    let srgb = if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0 + 0.5) as usize
}

fn sign_pow(value: f64, exponent: f64) -> f64 {
    value.abs().powf(exponent).copysign(value)
}

fn push_base83(hash: &mut String, value: usize, length: u32) {
    for digit in 1..=length {
        let index = (value / 83usize.pow(length - digit)) % 83;
        hash.push(char::from(BASE83[index]));
    }
}
