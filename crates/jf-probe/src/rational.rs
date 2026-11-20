//! `Rational`: a fraction as ffmpeg reduces and prints it, and
//! [`rescale`] (`av_rescale`).

use std::fmt;

/// A fraction `num/den`, printed as ffprobe does (`"24000/1001"`, `"0/0"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rational {
    pub num: i64,
    pub den: i64,
}

impl Rational {
    /// ffprobe's unknown rate.
    pub const UNKNOWN: Self = Self { num: 0, den: 0 };

    /// `num/den` in lowest terms.
    #[must_use]
    pub fn exact(num: i64, den: i64) -> Self {
        let divisor =
            i64::try_from(gcd(num.unsigned_abs(), den.unsigned_abs()).max(1)).unwrap_or(1);
        Self {
            num: num / divisor,
            den: den / divisor,
        }
    }

    /// `av_reduce`: the closest fraction whose terms are at most `max`
    /// (continued fractions).
    #[must_use]
    pub fn reduced(num: i64, den: i64, max: i64) -> Self {
        let negative = (num < 0) != (den < 0);
        let common = gcd(num.unsigned_abs(), den.unsigned_abs());
        let (mut num, mut den) = match (
            num.unsigned_abs().checked_div(common),
            den.unsigned_abs().checked_div(common),
        ) {
            (Some(num), Some(den)) => (i128::from(num), i128::from(den)),
            _ => (i128::from(num), i128::from(den)),
        };
        let max = i128::from(max);
        let (mut a0_num, mut a0_den) = (0_i128, 1_i128);
        let (mut a1_num, mut a1_den) = (1_i128, 0_i128);
        if num <= max && den <= max {
            (a1_num, a1_den) = (num, den);
            den = 0;
        }
        while den != 0 {
            let mut x = num / den;
            let next_den = num - den * x;
            let a2_num = x * a1_num + a0_num;
            let a2_den = x * a1_den + a0_den;
            if a2_num > max || a2_den > max {
                if a1_num != 0 {
                    x = (max - a0_num) / a1_num;
                }
                if a1_den != 0 {
                    x = x.min((max - a0_den) / a1_den);
                }
                if den * (2 * x * a1_den + a0_den) > num * a1_den {
                    (a1_num, a1_den) = (x * a1_num + a0_num, x * a1_den + a0_den);
                }
                break;
            }
            (a0_num, a0_den) = (a1_num, a1_den);
            (a1_num, a1_den) = (a2_num, a2_den);
            num = den;
            den = next_den;
        }
        let num = i64::try_from(a1_num).unwrap_or(i64::MAX);
        Self {
            num: if negative { -num } else { num },
            den: i64::try_from(a1_den).unwrap_or(i64::MAX),
        }
    }
}

impl fmt::Display for Rational {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.num, self.den)
    }
}

/// `av_rescale(value, multiplier, divisor)`: rounded to nearest, halves
/// away from zero.
#[must_use]
pub fn rescale(value: i64, multiplier: i64, divisor: i64) -> i64 {
    if divisor == 0 {
        return 0;
    }
    let product = i128::from(value) * i128::from(multiplier);
    let divisor = i128::from(divisor);
    let half = divisor / 2;
    let rounded = if product >= 0 {
        (product + half) / divisor
    } else {
        (product - half) / divisor
    };
    i64::try_from(rounded).unwrap_or(if rounded > 0 { i64::MAX } else { i64::MIN })
}

fn gcd(mut left: u64, mut right: u64) -> u64 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_rounding() {
        assert_eq!(Rational::exact(12_288 * 48, 24_576).to_string(), "24/1");
        assert_eq!(Rational::exact(30_000, 1001).to_string(), "30000/1001");
        assert_eq!(rescale(5, 1, 2), 3);
        assert_eq!(rescale(-5, 1, 2), -3);
    }

    #[test]
    fn reduced_like_av_reduce() {
        // Matroska default durations in nanoseconds.
        assert_eq!(
            Rational::reduced(1_000_000_000, 41_666_666, 30_000).to_string(),
            "24/1"
        );
        assert_eq!(
            Rational::reduced(1_000_000_000, 41_708_333, 30_000).to_string(),
            "24000/1001"
        );
        assert_eq!(
            Rational::reduced(1_000_000_000, 33_366_666, 30_000).to_string(),
            "30000/1001"
        );
        assert_eq!(Rational::reduced(-6, 4, 100).to_string(), "-3/2");
        assert_eq!(
            Rational::reduced(1_000_000, 1_000_000_000, i64::from(i32::MAX)).to_string(),
            "1/1000"
        );
    }
}
