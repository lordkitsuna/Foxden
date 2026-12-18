//! `DownMixAlgorithm`: how multichannel audio is mixed to stereo when the
//! server transcodes (`DownMixStereoAlgorithms`, `DownMixAlgorithmsHelper`).
//! Dave750 is our default (ADR 0011; Jellyfin's is `None`).

use foxden_core::MediaStream;

/// `DownMixStereoAlgorithms`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DownMixAlgorithm {
    /// ffmpeg's own `-ac 2` mix.
    None,
    /// Centre kept, surrounds lowered.
    #[default]
    Dave750,
    /// Dialogue raised, the rest lowered.
    NightmodeDialogue,
    /// The Opus specification's matrices.
    Rfc7845,
    /// The AC-4 decoder's matrices.
    Ac4,
}

/// 7.1 (or 7.0) first folded to 5.1 (5.0) as AC-4 does.
const SEVEN_ONE_TO_FIVE_ONE: &str =
    "pan=5.1(side)|c0=c0|c1=c1|c2=c2|c3=c3|c4=0.707*c4+0.707*c6|c5=0.707*c5+0.707*c7";
const DAVE750_FIVE_ONE: &str =
    "pan=stereo|c0=0.5*c2+0.707*c0+0.707*c4+0.5*c3|c1=0.5*c2+0.707*c1+0.707*c5+0.5*c3";
const NIGHTMODE_FIVE_ONE: &str = "pan=stereo|c0=c2+0.30*c0+0.30*c4|c1=c2+0.30*c1+0.30*c5";
const AC4_FIVE_ZERO: &str = "pan=stereo|c0=c0+0.707*c2+0.707*c3|c1=c1+0.707*c2+0.707*c4";
const AC4_FIVE_ONE: &str = "pan=stereo|c0=c0+0.707*c2+0.707*c4|c1=c1+0.707*c2+0.707*c5";

impl DownMixAlgorithm {
    /// The `-af` filter for a source of `layout`
    /// (`AlgorithmFilterStrings`); `None` leaves the mix to `-ac`.
    #[must_use]
    pub fn filter(self, layout: &str) -> Option<String> {
        let fixed = match (self, layout) {
            (Self::Dave750, "5.1") => DAVE750_FIVE_ONE,
            (Self::NightmodeDialogue, "5.1") => NIGHTMODE_FIVE_ONE,
            (Self::Rfc7845, "3.0") => {
                "pan=stereo|c0=0.414214*c2+0.585786*c0|c1=0.414214*c2+0.585786*c1"
            }
            (Self::Rfc7845, "quad") => {
                "pan=stereo|c0=0.422650*c0+0.366025*c2+0.211325*c3|c1=0.422650*c1+0.366025*c3+0.211325*c2"
            }
            (Self::Rfc7845, "5.0") => {
                "pan=stereo|c0=0.460186*c2+0.650802*c0+0.563611*c3+0.325401*c4|c1=0.460186*c2+0.650802*c1+0.563611*c4+0.325401*c3"
            }
            (Self::Rfc7845, "5.1") => {
                "pan=stereo|c0=0.374107*c2+0.529067*c0+0.458186*c4+0.264534*c5+0.374107*c3|c1=0.374107*c2+0.529067*c1+0.458186*c5+0.264534*c4+0.374107*c3"
            }
            (Self::Rfc7845, "6.1") => {
                "pan=stereo|c0=0.321953*c2+0.455310*c0+0.394310*c5+0.227655*c6+0.278819*c4+0.321953*c3|c1=0.321953*c2+0.455310*c1+0.394310*c6+0.227655*c5+0.278819*c4+0.321953*c3"
            }
            (Self::Rfc7845, "7.1") => {
                "pan=stereo|c0=0.274804*c2+0.388631*c0+0.336565*c6+0.194316*c7+0.336565*c4+0.194316*c5+0.274804*c3|c1=0.274804*c2+0.388631*c1+0.336565*c7+0.194316*c6+0.336565*c5+0.194316*c4+0.274804*c3"
            }
            (Self::Ac4, "3.0") => "pan=stereo|c0=c0+0.707*c2|c1=c1+0.707*c2",
            (Self::Ac4, "5.0") => AC4_FIVE_ZERO,
            (Self::Ac4, "5.1") => AC4_FIVE_ONE,
            (Self::Ac4, "7.0") => {
                return Some(format!(
                    "pan=5.0(side)|c0=c0|c1=c1|c2=c2|c3=0.707*c3+0.707*c5|c4=0.707*c4+0.707*c6,{AC4_FIVE_ZERO}"
                ));
            }
            (Self::Dave750, "7.1") => {
                return Some(format!("{SEVEN_ONE_TO_FIVE_ONE},{DAVE750_FIVE_ONE}"));
            }
            (Self::NightmodeDialogue, "7.1") => {
                return Some(format!("{SEVEN_ONE_TO_FIVE_ONE},{NIGHTMODE_FIVE_ONE}"));
            }
            (Self::Ac4, "7.1") => return Some(format!("{SEVEN_ONE_TO_FIVE_ONE},{AC4_FIVE_ONE}")),
            _ => return None,
        };
        Some(fixed.to_owned())
    }

    /// The filter for `stream`'s layout.
    #[must_use]
    pub fn filter_for(self, stream: &MediaStream) -> Option<String> {
        self.filter(&channel_layout(stream))
    }
}

/// `InferChannelLayout`: the probed layout (stored without ffprobe's
/// `(side)` suffix, as Jellyfin stores it), else one guessed from the
/// channel count.
#[must_use]
pub fn channel_layout(stream: &MediaStream) -> String {
    if let Some(layout) = stream
        .audio
        .channel_layout
        .as_deref()
        .filter(|layout| !layout.trim().is_empty())
    {
        return layout.to_owned();
    }
    stream.audio.channels.map_or("", guessed_layout).to_owned()
}

/// The layout `InferChannelLayout` guesses for `channels` channels;
/// empty past eight.
#[must_use]
pub fn guessed_layout(channels: i32) -> &'static str {
    match channels {
        1 => "mono",
        2 => "stereo",
        3 => "2.1",
        4 => "4.0",
        5 => "5.0",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::DownMixAlgorithm;

    fn audio(layout: Option<&str>, channels: Option<i32>) -> MediaStream {
        let mut stream = MediaStream::new(1, MediaStreamType::Audio);
        stream.audio.channel_layout = layout.map(str::to_owned);
        stream.audio.channels = channels;
        stream
    }

    #[test]
    fn layouts() {
        assert_eq!(super::channel_layout(&audio(Some("5.1"), Some(6))), "5.1");
        assert_eq!(
            super::channel_layout(&audio(Some("quad"), Some(4))),
            "quad",
            "not guessed"
        );
        assert_eq!(super::channel_layout(&audio(Some("7.1"), Some(8))), "7.1");
        assert_eq!(super::channel_layout(&audio(None, Some(6))), "5.1");
        assert_eq!(super::channel_layout(&audio(None, Some(3))), "2.1");
        assert_eq!(super::channel_layout(&audio(None, None)), "");
    }

    #[test]
    fn filters() {
        assert_eq!(
            DownMixAlgorithm::Dave750.filter("7.1").as_deref(),
            Some(
                "pan=5.1(side)|c0=c0|c1=c1|c2=c2|c3=c3|c4=0.707*c4+0.707*c6|c5=0.707*c5+0.707*c7,pan=stereo|c0=0.5*c2+0.707*c0+0.707*c4+0.5*c3|c1=0.5*c2+0.707*c1+0.707*c5+0.5*c3"
            )
        );
        assert_eq!(
            DownMixAlgorithm::Ac4.filter("7.0").as_deref(),
            Some(
                "pan=5.0(side)|c0=c0|c1=c1|c2=c2|c3=0.707*c3+0.707*c5|c4=0.707*c4+0.707*c6,pan=stereo|c0=c0+0.707*c2+0.707*c3|c1=c1+0.707*c2+0.707*c4"
            )
        );
        assert_eq!(
            DownMixAlgorithm::Dave750.filter("5.0"),
            None,
            "not in Jellyfin's table"
        );
        assert_eq!(DownMixAlgorithm::None.filter("5.1"), None);
        let mut count = 0;
        for algorithm in [
            DownMixAlgorithm::None,
            DownMixAlgorithm::Dave750,
            DownMixAlgorithm::NightmodeDialogue,
            DownMixAlgorithm::Rfc7845,
            DownMixAlgorithm::Ac4,
        ] {
            for layout in [
                "mono", "stereo", "2.1", "3.0", "quad", "4.0", "5.0", "5.1", "6.1", "7.0", "7.1",
            ] {
                count += usize::from(algorithm.filter(layout).is_some());
            }
        }
        assert_eq!(count, 15, "Jellyfin's table has 15 entries");
    }
}
