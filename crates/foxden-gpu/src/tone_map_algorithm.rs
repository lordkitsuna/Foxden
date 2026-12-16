//! `ToneMapAlgorithm`: how HDR pictures are brought into SDR.

use std::str::FromStr;

use crate::gpu_error::GpuError;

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

impl FromStr for ToneMapAlgorithm {
    type Err = GpuError;

    /// Jellyfin's `TonemappingAlgorithm` names; `none` clips, as its
    /// libplacebo filter arguments do.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "none" | "clip" => Ok(Self::Clip),
            "linear" => Ok(Self::Linear),
            "gamma" => Ok(Self::Gamma),
            "reinhard" => Ok(Self::Reinhard),
            "hable" => Ok(Self::Hable),
            "mobius" => Ok(Self::Mobius),
            "bt2390" => Ok(Self::Bt2390),
            _ => Err(GpuError::NotSupported(format!(
                "the tone mapping algorithm {name}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ToneMapAlgorithm;

    #[test]
    fn jellyfin_names_parse() {
        let parse = |name: &str| name.parse::<ToneMapAlgorithm>().ok();
        assert_eq!(
            parse("bt2390"),
            Some(ToneMapAlgorithm::Bt2390),
            "the default"
        );
        assert_eq!(parse("none"), Some(ToneMapAlgorithm::Clip), "none clips");
        assert_eq!(
            parse("hable"),
            Some(ToneMapAlgorithm::Hable),
            "Jellyfin's lowercase names"
        );
        assert_eq!(
            parse("bt.2390"),
            None,
            "libplacebo's spelling is not Jellyfin's"
        );
    }
}
