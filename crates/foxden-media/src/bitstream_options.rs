//! `BitstreamOptions`: the bitstream filter options of the ffmpeg found
//! (`SupportsBitStreamFilterWithOption`), which decide whether a copy can
//! drop dynamic HDR metadata (`HdrMetadataRemoval`).

use std::process::Stdio;

use crate::ffmpeg_binary;

/// `BitStreamFilterOptionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitstreamOption {
    HevcMetadataRemoveDovi,
    HevcMetadataRemoveHdr10Plus,
    Av1MetadataRemoveDovi,
    Av1MetadataRemoveHdr10Plus,
    DoviRpuStrip,
}

impl BitstreamOption {
    const ALL: [Self; 5] = [
        Self::HevcMetadataRemoveDovi,
        Self::HevcMetadataRemoveHdr10Plus,
        Self::Av1MetadataRemoveDovi,
        Self::Av1MetadataRemoveHdr10Plus,
        Self::DoviRpuStrip,
    ];

    /// The filter and its option.
    #[must_use]
    pub fn filter_and_option(self) -> (&'static str, &'static str) {
        match self {
            Self::HevcMetadataRemoveDovi => ("hevc_metadata", "remove_dovi"),
            Self::HevcMetadataRemoveHdr10Plus => ("hevc_metadata", "remove_hdr10plus"),
            Self::Av1MetadataRemoveDovi => ("av1_metadata", "remove_dovi"),
            Self::Av1MetadataRemoveHdr10Plus => ("av1_metadata", "remove_hdr10plus"),
            Self::DoviRpuStrip => ("dovi_rpu", "strip"),
        }
    }

    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// The options an ffmpeg supports (none without one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BitstreamOptions(u8);

impl BitstreamOptions {
    /// Every option (jellyfin-ffmpeg 7 has them all).
    #[must_use]
    pub fn all() -> Self {
        Self::from_options(&BitstreamOption::ALL)
    }

    /// Exactly `options`.
    #[must_use]
    pub fn from_options(options: &[BitstreamOption]) -> Self {
        let mut bits = 0;
        for option in options {
            bits |= option.bit();
        }
        Self(bits)
    }

    /// Whether `option` is supported.
    #[must_use]
    pub fn contains(self, option: BitstreamOption) -> bool {
        self.0 & option.bit() != 0
    }

    /// `CheckBitStreamFilterWithOption` for each option (blocking: runs
    /// `ffmpeg -h bsf=<filter>` once per filter).
    #[must_use]
    pub fn probe(ffmpeg: &str) -> Self {
        let mut supported = Vec::new();
        let mut helps: Vec<(&str, String)> = Vec::new();
        for option in BitstreamOption::ALL {
            let (filter, name) = option.filter_and_option();
            if !helps.iter().any(|(known, _)| *known == filter) {
                helps.push((filter, filter_help(ffmpeg, filter)));
            }
            let help = helps
                .iter()
                .find(|(known, _)| *known == filter)
                .map(|(_, help)| help.as_str())
                .unwrap_or_default();
            if help.contains(&format!("Bit stream filter {filter}")) && help.contains(name) {
                supported.push(option);
            } else {
                tracing::warn!(
                    filter,
                    option = name,
                    "bit stream filter option not available"
                );
            }
        }
        Self::from_options(&supported)
    }
}

/// `ffmpeg -h bsf=<filter>`, with a startup probe's environment.
fn filter_help(ffmpeg: &str, filter: &str) -> String {
    ffmpeg_binary::probe_command(ffmpeg)
        .args(["-hide_banner", "-h", &format!("bsf={filter}")])
        .stderr(Stdio::null())
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::BitstreamOption;
    use super::BitstreamOptions;

    #[test]
    fn sets() {
        let some = BitstreamOptions::from_options(&[BitstreamOption::DoviRpuStrip]);
        assert!(some.contains(BitstreamOption::DoviRpuStrip));
        assert!(!some.contains(BitstreamOption::HevcMetadataRemoveDovi));
        assert!(BitstreamOptions::all().contains(BitstreamOption::Av1MetadataRemoveHdr10Plus));
        assert!(!BitstreamOptions::default().contains(BitstreamOption::DoviRpuStrip));
        assert_eq!(
            BitstreamOptions::probe("/nonexistent/ffmpeg"),
            BitstreamOptions::default()
        );
    }
}
