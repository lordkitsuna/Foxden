//! `GetFrameRate`: ffprobe's `num/den` frame rates as `float`.

use crate::normalizer::tag_values;

/// `num/den` as a single-precision rate; `None` without a slash, with a
/// part that is not an integer, or with a zero denominator.
#[must_use]
pub fn frame_rate(text: &str) -> Option<f32> {
    let (dividend, divisor) = text.split_once('/')?;
    let dividend: f32 = tag_values::integer_text(dividend)?.parse().ok()?;
    let divisor: f32 = tag_values::integer_text(divisor)?.parse().ok()?;
    (divisor != 0.0).then(|| dividend / divisor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(frame_rate("24000/1001"), Some(24_000.0 / 1_001.0));
        assert_eq!(frame_rate("25/1"), Some(25.0));
        assert_eq!(frame_rate("0/0"), None);
        assert_eq!(frame_rate("25"), None);
        assert_eq!(frame_rate("2.5/1"), None);
    }
}
