//! `AudioMix`: the channel steps ffmpeg runs for a job's audio as
//! Jellyfin asks for them (`GetAudioFilterParam` then `-ac`), as a
//! jf-audio `ChannelMixer`: the ADR 0011 downmix (`pan` filters parsed
//! from the text `DownMixAlgorithm` writes) and the boost (`volume`) for
//! stereo out of more channels, then swresample's rematrix to the
//! default layout of the channel count asked for.

use jf_audio::ChannelLayout;
use jf_audio::ChannelMixer;
use jf_audio::MixMatrix;
use jf_audio::MixStep;
use jf_audio::SampleType;

use crate::audio_arguments::AudioEncodingSettings;

/// A stream's audio and the channels asked of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioMix {
    /// The decoded audio's layout.
    pub input: ChannelLayout,
    /// The layout Jellyfin knows the stream by (`InferChannelLayout`),
    /// which picks the downmix filter.
    pub stored_layout: String,
    /// `-ac`, if given.
    pub output_channels: Option<u16>,
}

impl AudioMix {
    /// The mixer, for an encoder of `samples` (swresample keeps the
    /// rematrix within full scale for integers); none when ffmpeg would
    /// mix what it cannot.
    #[must_use]
    pub fn mixer(
        &self,
        settings: &AudioEncodingSettings,
        samples: SampleType,
    ) -> Option<ChannelMixer> {
        let mut steps = Vec::new();
        let mut layout = self.input;
        if self.output_channels == Some(2) && self.input.channel_count() > 2 {
            if let Some(filter) = settings.down_mix.filter(&self.stored_layout) {
                for pan in filter.split(',') {
                    let matrix = pan_matrix(pan, layout)?;
                    layout = matrix.output_layout();
                    steps.push(MixStep::Matrix(matrix));
                }
            }
            #[expect(clippy::float_cmp, reason = "Jellyfin's Equals(1)")]
            if settings.down_mix_boost != 1.0 {
                steps.push(MixStep::Volume(settings.down_mix_boost));
            }
        }
        if let Some(channels) = self.output_channels {
            let target = ChannelLayout::default_for(channels)?;
            if target != layout {
                let matrix = MixMatrix::rematrix(layout, target, samples)?;
                steps.push(MixStep::Matrix(matrix));
            }
        }
        ChannelMixer::try_new(usize::from(self.input.channel_count()), steps)
    }
}

/// A `pan=<layout>|c0=<gain>*c<n>+…|…` filter over audio of `input`:
/// its matrix. Gains read as `sscanf("%lf")` reads
/// plain decimals; a term without a gain has gain 1.
fn pan_matrix(filter: &str, input: ChannelLayout) -> Option<MixMatrix> {
    let arguments = filter.trim().strip_prefix("pan=")?;
    let mut parts = arguments.split('|');
    let output = ChannelLayout::from_name(parts.next()?)?;
    let inputs = usize::from(input.channel_count());
    let outputs = usize::from(output.channel_count());
    let mut gains = vec![0.0; inputs * outputs];
    for part in parts {
        let (target, terms) = part.split_once('=')?;
        let target: usize = target.trim().strip_prefix('c')?.parse().ok()?;
        if target >= outputs {
            return None;
        }
        for term in terms.split('+') {
            let (gain, channel) = match term.split_once('*') {
                Some((gain, channel)) => (gain.trim().parse::<f64>().ok()?, channel),
                None => (1.0, term),
            };
            let channel: usize = channel.trim().strip_prefix('c')?.parse().ok()?;
            if channel >= inputs {
                return None;
            }
            gains[target * inputs + channel] += gain;
        }
    }
    MixMatrix::try_new(input, output, gains)
}

#[cfg(test)]
mod tests {
    use jf_audio::ChannelLayout;
    use jf_audio::SampleType;

    use super::AudioMix;
    use crate::audio_arguments::AudioEncodingSettings;
    use crate::down_mix_algorithm::DownMixAlgorithm;

    fn mix(layout: &str, stored: &str, channels: Option<u16>) -> AudioMix {
        AudioMix {
            input: ChannelLayout::from_name(layout).expect("named"),
            stored_layout: stored.to_owned(),
            output_channels: channels,
        }
    }

    #[test]
    fn pan_matrices_follow_the_filter_text() {
        let five_one = ChannelLayout::from_name("5.1").expect("named");
        let matrix = super::pan_matrix(
            "pan=stereo|c0=c2+0.30*c0+0.30*c4|c1=c2+0.30*c1+0.30*c5",
            five_one,
        )
        .expect("parses");
        assert_eq!(matrix.output_layout(), ChannelLayout::STEREO);
        assert_eq!(matrix.gain(0, 2), 1.0);
        assert_eq!(matrix.gain(1, 5), 0.30);
        assert_eq!(matrix.gain(1, 0), 0.0);
        assert!(
            super::pan_matrix("pan=stereo|c2=c0", five_one).is_none(),
            "no third output"
        );
        assert!(
            super::pan_matrix("pan=stereo|c0=c6", five_one).is_none(),
            "no seventh input"
        );
    }

    #[test]
    fn the_steps_jellyfin_asks_for() {
        let settings = AudioEncodingSettings::default();
        let dave = mix("5.1", "5.1", Some(2))
            .mixer(&settings, SampleType::Float)
            .expect("mixes");
        assert_eq!(dave.output_channels(), 2);
        let seven = mix("7.1", "7.1", Some(2))
            .mixer(&settings, SampleType::Float)
            .expect("two pans");
        assert_eq!(seven.output_channels(), 2);
        let plain = AudioEncodingSettings {
            down_mix: DownMixAlgorithm::None,
            down_mix_boost: 1.0,
            ..settings
        };
        let rematrix = mix("5.1(side)", "5.1", Some(2))
            .mixer(&plain, SampleType::Float)
            .expect("-ac 2");
        assert_eq!(rematrix.output_channels(), 2);
        let untouched = mix("stereo", "stereo", Some(2))
            .mixer(&settings, SampleType::Float)
            .expect("nothing to do");
        assert!(untouched.is_identity());
        assert!(
            mix("stereo", "stereo", None)
                .mixer(&settings, SampleType::Float)
                .expect("kept")
                .is_identity()
        );
    }
}
