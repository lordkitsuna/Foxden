//! `ToneMapAlgorithm`: how HDR pictures are brought into SDR.

/// Jellyfin's `TonemappingAlgorithm` as its libplacebo filter applies it
/// (`none` clips).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToneMapAlgorithm {
    Clip,
    Linear,
    Gamma,
    Reinhard,
    Hable,
    Mobius,
    /// ITU-R BT.2390 EETF, Jellyfin's default.
    #[default]
    Bt2390,
}
