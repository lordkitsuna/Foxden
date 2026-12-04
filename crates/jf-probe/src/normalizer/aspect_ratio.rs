//! Jellyfin's display aspect ratio names and anamorphic test
//! (`GetAspectRatio` and the `IsAnamorphic` rules in
//! `ProbeResultNormalizer`).

use crate::normalizer::tag_values;

/// Named ratios and how far a ratio may be from each, in Jellyfin's order.
const NAMED: [NamedRatio; 9] = [
    NamedRatio::new(1.777_777_778, 0.03, "16:9"),
    NamedRatio::new(1.333_333_333_3, 0.05, "4:3"),
    NamedRatio::new(1.41, CLOSE, "1.41:1"),
    NamedRatio::new(1.5, CLOSE, "1.5:1"),
    NamedRatio::new(1.6, CLOSE, "1.6:1"),
    NamedRatio::new(1.666_666_666_67, CLOSE, "5:3"),
    NamedRatio::new(1.85, 0.02, "1.85:1"),
    NamedRatio::new(2.35, 0.025, "2.35:1"),
    NamedRatio::new(2.4, 0.025, "2.40:1"),
];
/// `IsClose`'s default variance.
const CLOSE: f64 = 0.005;

struct NamedRatio {
    ratio: f64,
    variance: f64,
    name: &'static str,
}

impl NamedRatio {
    const fn new(ratio: f64, variance: f64, name: &'static str) -> Self {
        Self {
            ratio,
            variance,
            name,
        }
    }
}

/// The aspect ratio clients see: a name for the display aspect ratio (or,
/// without a usable one, width:height) when it is close to a known ratio,
/// otherwise ffprobe's `display_aspect_ratio` as it is.
#[must_use]
pub fn aspect_ratio(display: Option<&str>, width: i32, height: i32) -> Option<String> {
    let (width, height) = display
        .and_then(ratio_parts)
        .filter(|(width, height)| *width > 0 && *height > 0)
        .unwrap_or((width, height));
    if width > 0 && height > 0 {
        let ratio = f64::from(width) / f64::from(height);
        for named in &NAMED {
            if (ratio - named.ratio).abs() <= named.variance {
                return Some(named.name.to_owned());
            }
        }
    }
    display.map(str::to_owned)
}

/// Whether the picture is stretched for display, from ffprobe's sample
/// and display aspect ratios.
#[must_use]
pub fn is_anamorphic(sample: Option<&str>, display: Option<&str>, width: i32, height: i32) -> bool {
    let empty = |text: Option<&str>| text.is_none_or(str::is_empty);
    if empty(sample) && empty(display) || sample == Some("1:1") {
        return false;
    }
    if sample != Some("0:1") {
        return true;
    }
    if display == Some("0:1") {
        return false;
    }
    display != aspect_ratio(None, width, height).as_deref()
}

/// `w:h` as two `int.TryParse` values.
fn ratio_parts(text: &str) -> Option<(i32, i32)> {
    let mut parts = text.split(':');
    let width = tag_values::parse_int(parts.next()?)?;
    let height = tag_values::parse_int(parts.next()?)?;
    parts.next().is_none().then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_close_ratios() {
        assert_eq!(
            aspect_ratio(Some("16:9"), 1920, 1080).as_deref(),
            Some("16:9")
        );
        assert_eq!(aspect_ratio(Some("64:27"), 0, 0).as_deref(), Some("2.35:1"));
        assert_eq!(aspect_ratio(None, 1920, 800).as_deref(), Some("2.40:1"));
        assert_eq!(aspect_ratio(Some("0:1"), 720, 540).as_deref(), Some("4:3"));
        assert_eq!(
            aspect_ratio(Some("1:1"), 0, 0).as_deref(),
            Some("1:1"),
            "unnamed"
        );
        assert_eq!(aspect_ratio(None, 0, 0), None);
    }

    #[test]
    fn anamorphic_rules() {
        assert!(!is_anamorphic(None, None, 720, 480));
        assert!(!is_anamorphic(Some("1:1"), Some("16:9"), 1920, 1080));
        assert!(is_anamorphic(Some("32:27"), Some("16:9"), 720, 480));
        assert!(
            is_anamorphic(None, Some("16:9"), 1920, 1080),
            "no SAR but a DAR"
        );
        assert!(!is_anamorphic(Some("0:1"), Some("0:1"), 720, 480));
        assert!(!is_anamorphic(Some("0:1"), Some("16:9"), 1920, 1080));
        assert!(is_anamorphic(Some("0:1"), Some("4:3"), 1920, 1080));
    }
}
