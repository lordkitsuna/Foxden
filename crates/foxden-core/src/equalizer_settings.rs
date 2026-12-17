//! `EqualizerSettings`: a parametric equalizer's preamp and bands (PLAN
//! P23.8p), checked against sane limits, and read from AutoEQ's
//! `ParametricEq.txt` (EqualizerAPO's configuration format).

use crate::equalizer_filter::EqualizerFilter;
use crate::equalizer_filter::FilterKind;

/// The most bands kept (AutoEQ writes ten).
pub const MAX_FILTERS: usize = 64;
/// The frequency range accepted, in hertz (below the Nyquist frequency
/// of 44.1 kHz audio).
pub const FREQUENCY_RANGE: std::ops::RangeInclusive<f64> = 10.0..=22_000.0;
/// The gain range accepted for the preamp and each band, in decibels.
pub const GAIN_RANGE: std::ops::RangeInclusive<f64> = -30.0..=30.0;
/// The Q range accepted.
pub const Q_RANGE: std::ops::RangeInclusive<f64> = 0.025..=40.0;
/// The Q of a shelf or pass written without one (Butterworth).
pub const DEFAULT_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// A preamp and its bands, in order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EqualizerSettings {
    /// In decibels, applied before the bands.
    pub preamp: f64,
    pub filters: Vec<EqualizerFilter>,
}

/// Why settings are refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EqualizerError {
    #[error("line {line}: {reason}")]
    Line { line: usize, reason: String },
    #[error("no preamp and no filters")]
    Empty,
    #[error("more than {MAX_FILTERS} filters")]
    TooManyFilters,
    #[error("the preamp is outside -30 to 30 dB")]
    Preamp,
    #[error("filter {index}: {reason}")]
    Filter { index: usize, reason: &'static str },
}

impl EqualizerSettings {
    /// Settings read from EqualizerAPO's format, as AutoEQ's
    /// `ParametricEq.txt` writes it:
    ///
    /// ```text
    /// Preamp: -6.2 dB
    /// Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70
    /// Filter 2: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53
    /// ```
    ///
    /// Blank lines, `#` comments and filters switched `OFF` are skipped;
    /// a shelf or pass without a Q gets 0.71; anything else is refused
    /// with its line number.
    ///
    /// # Errors
    /// A line is not understood, or the settings are out of range.
    pub fn from_parametric_eq(text: &str) -> Result<Self, EqualizerError> {
        let mut settings = Self::default();
        let mut has_preamp = false;
        for (index, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or_default().trim();
            if line.is_empty() {
                continue;
            }
            let refused = |reason: String| EqualizerError::Line {
                line: index + 1,
                reason,
            };
            let (keyword, rest) = line
                .split_once(':')
                .ok_or_else(|| refused(format!("not a setting: {line}")))?;
            let keyword = keyword.trim();
            if keyword.eq_ignore_ascii_case("preamp") {
                settings.preamp = preamp(rest).map_err(refused)?;
                has_preamp = true;
            } else if is_filter_keyword(keyword) {
                if let Some(filter) = filter(rest).map_err(refused)? {
                    settings.filters.push(filter);
                }
            } else {
                return Err(refused(format!("not supported: {keyword}")));
            }
        }
        if !has_preamp && settings.filters.is_empty() {
            return Err(EqualizerError::Empty);
        }
        settings.check()?;
        Ok(settings)
    }

    /// Whether the settings are within the accepted limits.
    ///
    /// # Errors
    /// The first value out of range.
    pub fn check(&self) -> Result<(), EqualizerError> {
        if self.filters.len() > MAX_FILTERS {
            return Err(EqualizerError::TooManyFilters);
        }
        if !GAIN_RANGE.contains(&self.preamp) {
            return Err(EqualizerError::Preamp);
        }
        for (index, filter) in self.filters.iter().enumerate() {
            let refused = |reason| EqualizerError::Filter {
                index: index + 1,
                reason,
            };
            if !FREQUENCY_RANGE.contains(&filter.frequency) {
                return Err(refused("the frequency is outside 10 Hz to 22 kHz"));
            }
            if !GAIN_RANGE.contains(&filter.gain) {
                return Err(refused("the gain is outside -30 to 30 dB"));
            }
            if !Q_RANGE.contains(&filter.q) {
                return Err(refused("the Q is outside 0.025 to 40"));
            }
        }
        Ok(())
    }
}

/// `Filter`, `Filter 1`, ...
fn is_filter_keyword(keyword: &str) -> bool {
    let mut words = keyword.split_whitespace();
    let named = words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("filter"));
    let numbered = match words.next() {
        None => true,
        Some(number) => number.parse::<u32>().is_ok() && words.next().is_none(),
    };
    named && numbered
}

/// `-6.2 dB`.
fn preamp(rest: &str) -> Result<f64, String> {
    let mut words = rest.split_whitespace();
    let value = words.next().and_then(|word| word.parse::<f64>().ok());
    match (value, words.next(), words.next()) {
        (Some(value), Some(unit), None) if unit.eq_ignore_ascii_case("db") => Ok(value),
        _ => Err(format!("a preamp is \"Preamp: <gain> dB\", not{rest}")),
    }
}

/// `ON PK Fc 105 Hz Gain 5.5 dB Q 0.70`; `None` when switched off.
fn filter(rest: &str) -> Result<Option<EqualizerFilter>, String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let state = words.first().copied().unwrap_or_default();
    if state.eq_ignore_ascii_case("off") {
        return Ok(None);
    }
    if !state.eq_ignore_ascii_case("on") {
        return Err(format!("a filter starts with ON or OFF, not \"{state}\""));
    }
    let name = words.get(1).copied().unwrap_or_default();
    let kind = match name.to_ascii_uppercase().as_str() {
        "PK" => FilterKind::Peak,
        "LS" | "LSC" => FilterKind::LowShelf,
        "HS" | "HSC" => FilterKind::HighShelf,
        "LP" | "LPQ" => FilterKind::LowPass,
        "HP" | "HPQ" => FilterKind::HighPass,
        _ => return Err(format!("filter type not supported: {name}")),
    };
    let mut frequency = None;
    let mut gain = None;
    let mut q = None;
    let mut rest = words.get(2..).unwrap_or_default().iter();
    while let Some(word) = rest.next() {
        let number = rest
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .ok_or_else(|| format!("a number after {word}"))?;
        let unit = match word.to_ascii_lowercase().as_str() {
            "fc" => {
                frequency = Some(number);
                Some("hz")
            }
            "gain" => {
                gain = Some(number);
                Some("db")
            }
            "q" => {
                q = Some(number);
                None
            }
            other => return Err(format!("not supported in a filter: {other}")),
        };
        if let Some(unit) = unit
            && !rest
                .next()
                .is_some_and(|written| written.eq_ignore_ascii_case(unit))
        {
            return Err(format!("{word} {number} without its unit"));
        }
    }
    let frequency = frequency.ok_or("a filter without Fc")?;
    let gain = match (kind.has_gain(), gain) {
        (true, Some(gain)) => gain,
        (true, None) => return Err(format!("a {name} filter without Gain")),
        (false, _) => 0.0,
    };
    let q = match (kind, q) {
        (_, Some(q)) => q,
        (FilterKind::Peak, None) => return Err("a PK filter without Q".to_owned()),
        (_, None) => DEFAULT_Q,
    };
    Ok(Some(EqualizerFilter {
        kind,
        frequency,
        gain,
        q,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTOEQ: &str = "Preamp: -6.2 dB\n\
        Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
        Filter 2: ON PK Fc 180 Hz Gain -3.1 dB Q 0.53\n\
        Filter 3: OFF PK Fc 900 Hz Gain 2 dB Q 1\n\
        \n\
        # a comment\n\
        Filter 4: ON HSC Fc 10000 Hz Gain 2.5 dB Q 0.70\n\
        Filter: ON LP Fc 18000 Hz\n";

    #[test]
    fn autoeq_files_are_read() {
        let settings = EqualizerSettings::from_parametric_eq(AUTOEQ).expect("read");
        assert!((settings.preamp + 6.2).abs() < 1e-9);
        let kinds: Vec<FilterKind> = settings.filters.iter().map(|filter| filter.kind).collect();
        assert_eq!(
            kinds,
            [
                FilterKind::LowShelf,
                FilterKind::Peak,
                FilterKind::HighShelf,
                FilterKind::LowPass
            ],
            "OFF skipped"
        );
        assert_eq!(
            settings.filters[1],
            EqualizerFilter {
                kind: FilterKind::Peak,
                frequency: 180.0,
                gain: -3.1,
                q: 0.53
            }
        );
        assert!((settings.filters[3].q - DEFAULT_Q).abs() < 1e-9);
        assert!(settings.filters[3].gain.abs() < 1e-9, "passes have none");
    }

    #[test]
    fn other_lines_are_refused_with_their_number() {
        let refused = |text: &str| EqualizerSettings::from_parametric_eq(text).unwrap_err();
        assert_eq!(
            refused("Preamp: -1 dB\nFilter 1: ON BP Fc 100 Hz Q 1"),
            EqualizerError::Line {
                line: 2,
                reason: "filter type not supported: BP".to_owned()
            }
        );
        assert!(matches!(
            refused("GraphicEQ: 20 -1; 30 -2"),
            EqualizerError::Line { line: 1, .. }
        ));
        assert!(matches!(
            refused("Filter 1: ON PK Fc 100 Hz Gain 3 dB"),
            EqualizerError::Line { line: 1, .. }
        ));
        assert!(matches!(
            refused("Filter 1: ON PK Fc 100 Gain 3 dB Q 1"),
            EqualizerError::Line { line: 1, .. }
        ));
        assert_eq!(refused("# nothing\n"), EqualizerError::Empty);
        assert_eq!(
            refused("Filter 1: ON PK Fc 30000 Hz Gain 3 dB Q 1"),
            EqualizerError::Filter {
                index: 1,
                reason: "the frequency is outside 10 Hz to 22 kHz"
            }
        );
        assert_eq!(refused("Preamp: -40 dB"), EqualizerError::Preamp);
    }
}
