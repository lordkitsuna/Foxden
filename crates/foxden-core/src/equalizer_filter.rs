//! `EqualizerFilter`: one band of a parametric equalizer (PLAN P23.8p),
//! as EqualizerAPO and AutoEQ describe them: a kind, a frequency, a gain
//! and a Q.

use serde::Deserialize;
use serde::Serialize;

/// The kinds of band (EqualizerAPO's `PK`, `LS`/`LSC`, `HS`/`HSC`, `LP`,
/// `HP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterKind {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

impl FilterKind {
    /// Whether its gain is heard (passes have none).
    #[must_use]
    pub const fn has_gain(self) -> bool {
        !matches!(self, Self::LowPass | Self::HighPass)
    }
}

/// One band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqualizerFilter {
    pub kind: FilterKind,
    /// The centre or corner frequency, in hertz.
    pub frequency: f64,
    /// In decibels; 0 for passes.
    pub gain: f64,
    pub q: f64,
}
