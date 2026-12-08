//! `AssColor`: a colour of an ASS/SSA script (`&HAABBGGRR`, alpha 0 for
//! opaque), as styles and override tags write it (ADR 0036).

/// A colour with its alpha (0 opaque, 255 transparent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AssColor {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl AssColor {
    /// Reads a style's or a tag's colour: `&HAABBGGRR`, `&HBBGGRR&`, or a
    /// decimal number (SSA); like libass, leading junk ends the number
    /// and an unreadable one is black.
    pub fn parse(text: &str) -> Self {
        let text = text.trim();
        let (digits, radix) = match text
            .strip_prefix("&H")
            .or_else(|| text.strip_prefix("&h"))
            .or_else(|| text.strip_prefix('H'))
            .or_else(|| text.strip_prefix('h'))
        {
            Some(hex) => (hex, 16),
            None => (text, 10),
        };
        let (negative, digits) = match digits.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, digits),
        };
        let end = digits
            .find(|character: char| !character.is_digit(radix))
            .unwrap_or(digits.len());
        let digits = &digits[..end];
        // Longer numbers keep their last eight digits, as a 32-bit read.
        let start = if radix == 16 {
            digits.len().saturating_sub(8)
        } else {
            0
        };
        let value = u64::from_str_radix(&digits[start..], radix).unwrap_or(0);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "ASS colours are 32-bit values; higher bits are dropped as libass does"
        )]
        let value = if negative {
            (value as u32).wrapping_neg()
        } else {
            value as u32
        };
        Self::from_value(value)
    }

    /// The colour of a 32-bit `AABBGGRR` value.
    pub fn from_value(value: u32) -> Self {
        let [red, green, blue, alpha] = value.to_le_bytes();
        Self {
            red,
            green,
            blue,
            alpha,
        }
    }

    /// The same colour with another alpha.
    #[must_use]
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self { alpha, ..self }
    }

    /// The same alpha with another colour (`\c` keeps the alpha).
    #[must_use]
    pub const fn with_rgb_of(self, other: Self) -> Self {
        Self {
            red: other.red,
            green: other.green,
            blue: other.blue,
            alpha: self.alpha,
        }
    }

    /// How opaque the colour is, from 0 to 1, after a further `fade`
    /// (0 to 255, as alpha) is applied.
    pub fn opacity(self, fade: f64) -> f64 {
        let alpha = f64::from(self.alpha);
        // libass multiplies the transparencies: a = a + fade - a * fade / 255.
        let combined = alpha + fade - alpha * fade / 255.0;
        (1.0 - combined / 255.0).clamp(0.0, 1.0)
    }

    /// The opaque CSS colour (`rgb(r g b)`).
    pub fn to_css(self) -> String {
        format!("rgb({} {} {})", self.red, self.green, self.blue)
    }
}

/// Reads an alpha value (`&HAA&`, `&HAA`, `AA`): its last two hex digits.
pub fn parse_alpha(text: &str) -> u8 {
    let color = AssColor::parse(text);
    color.red
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_as_libass_reads_them() {
        assert_eq!(
            AssColor::parse("&H6400FFFF"),
            AssColor {
                red: 255,
                green: 255,
                blue: 0,
                alpha: 0x64
            }
        );
        assert_eq!(
            AssColor::parse("&H00FF88&"),
            AssColor {
                red: 0x88,
                green: 0xFF,
                blue: 0,
                alpha: 0
            },
            "override tags omit the alpha"
        );
        assert_eq!(
            AssColor::parse("16777215"),
            AssColor {
                red: 255,
                green: 255,
                blue: 255,
                alpha: 0
            },
            "SSA writes decimals"
        );
        assert_eq!(AssColor::parse("junk"), AssColor::default());
        assert_eq!(parse_alpha("&H80&"), 0x80);
        assert_eq!(parse_alpha("&HFF"), 0xFF);
    }

    #[test]
    fn fades_multiply_transparency() {
        let color = AssColor::parse("&H00FFFFFF");
        assert!((color.opacity(0.0) - 1.0).abs() < 1e-9, "opaque");
        assert!(color.opacity(255.0).abs() < 1e-9, "faded out");
        let half = AssColor::parse("&H80FFFFFF");
        let faded = half.opacity(128.0);
        assert!(
            faded < half.opacity(0.0) && faded > 0.0,
            "both apply: {faded}"
        );
    }
}
