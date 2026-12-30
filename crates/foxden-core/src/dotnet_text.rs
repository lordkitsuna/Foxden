//! Parsing text the way .NET's invariant culture does (`string.IsNullOrWhiteSpace`,
//! `int.TryParse`, `float.TryParse`), for values Jellyfin reads with C#,
//! and numbers written as it writes them (`ToString("000")`).

/// `string.IsNullOrWhiteSpace` for a present string.
#[must_use]
pub fn is_blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// `number.ToString("000")` with `width` zeros: the digits padded to
/// `width`, a minus sign before them (`-001`, where Rust's `{:03}` counts
/// the sign in the width: `-01`).
#[must_use]
pub fn zero_padded(number: i32, width: usize) -> String {
    let digits = number.unsigned_abs();
    if number < 0 {
        format!("-{digits:0width$}")
    } else {
        format!("{digits:0width$}")
    }
}

/// `int.TryParse` with `NumberStyles.Integer`: surrounding white space and
/// a sign allowed.
#[must_use]
pub fn parse_int(text: &str) -> Option<i32> {
    integer_text(text)?.parse().ok()
}

/// `long.TryParse` with `NumberStyles.Integer`.
#[must_use]
pub fn parse_long(text: &str) -> Option<i64> {
    integer_text(text)?.parse().ok()
}

/// `text` without the white space `NumberStyles.Integer` allows around a
/// number, when what is left is an optionally signed run of digits.
#[must_use]
pub fn integer_text(text: &str) -> Option<&str> {
    let trimmed = text.trim_matches(|c: char| matches!(c, '\t'..='\r' | ' '));
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(trimmed)
}

/// `float.TryParse` with the default `NumberStyles.Float |
/// NumberStyles.AllowThousands`: white space, a sign, a decimal point, an
/// exponent and `,` group separators.
#[must_use]
pub fn parse_float(text: &str) -> Option<f32> {
    float_text(text)?.parse().ok()
}

/// `double.TryParse` with `NumberStyles.Float | NumberStyles.AllowThousands`
/// (as [`parse_float`]).
#[must_use]
pub fn parse_double(text: &str) -> Option<f64> {
    float_text(text)?.parse().ok()
}

/// The number in `text` without white space and group separators, when
/// it is one `NumberStyles.Float | NumberStyles.AllowThousands` accepts.
fn float_text(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(|c: char| matches!(c, '\t'..='\r' | ' '));
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let whole_ok = whole
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b',')
        && !whole.starts_with(',');
    let fraction_ok = fraction.bytes().all(|byte| byte.is_ascii_digit());
    let has_digits = whole.bytes().any(|byte| byte.is_ascii_digit()) || !fraction.is_empty();
    let exponent_ok = exponent.is_none_or(|exponent| {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    if !(whole_ok && fraction_ok && has_digits && exponent_ok) {
        return None;
    }
    Some(trimmed.replace(',', ""))
}

/// `float.TryParse` with only `NumberStyles.AllowDecimalPoint`: digits and
/// one decimal point, nothing else.
#[must_use]
pub fn parse_decimal(text: &str) -> Option<f32> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(whole) || !digits(fraction) || (whole.is_empty() && fraction.is_empty()) {
        return None;
    }
    text.parse().ok()
}

/// `bool.Parse`/`bool.TryParse`: `True` or `False` in any case, with
/// white space (and NUL characters after it) around.
#[must_use]
pub fn parse_bool(text: &str) -> Option<bool> {
    let trimmed = text
        .trim_matches(char::is_whitespace)
        .trim_end_matches('\0')
        .trim_end_matches(char::is_whitespace);
    if trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_padded_as_dotnet_pads_them() {
        assert_eq!(zero_padded(7, 3), "007");
        assert_eq!(zero_padded(1234, 3), "1234");
        assert_eq!(zero_padded(-1, 3), "-001");
        assert_eq!(zero_padded(-12, 4), "-0012");
        assert_eq!(zero_padded(i32::MIN, 3), "-2147483648");
    }

    #[test]
    fn integers_like_int_try_parse() {
        assert_eq!(parse_int(" +42 "), Some(42));
        assert_eq!(parse_int("-7"), Some(-7));
        assert_eq!(parse_int("4.0"), None);
        assert_eq!(parse_int("3000000000"), None, "beyond i32");
        assert_eq!(parse_long("3000000000"), Some(3_000_000_000));
    }

    #[test]
    fn floats() {
        assert_eq!(parse_float(" -1,234.5 "), Some(-1234.5));
        assert_eq!(parse_float("1e3"), Some(1000.0));
        assert_eq!(parse_float("abc"), None);
        assert_eq!(parse_float("."), None);
        assert_eq!(parse_decimal("6.194"), Some(6.194));
        assert_eq!(parse_decimal("-6"), None, "no sign");
        assert_eq!(parse_decimal(" 6"), None, "no white space");
    }

    #[test]
    fn booleans_in_any_case_with_white_space() {
        assert_eq!(parse_bool(" TRUE "), Some(true));
        assert_eq!(parse_bool("false\0"), Some(false));
        assert_eq!(parse_bool("False"), Some(false));
        assert_eq!(parse_bool("1"), None, "no numbers");
        assert_eq!(parse_bool("yes"), None);
    }
}
