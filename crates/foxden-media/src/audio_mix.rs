//! `AudioMix`: the channel steps ffmpeg runs for a job's audio as
//! Jellyfin asks for them (`GetAudioFilterParam` then `-ac`), as a
//! foxden-audio `ChannelMixer`: the ADR 0011 downmix (`pan` filters parsed
//! from the text `DownMixAlgorithm` writes) and the boost (`volume`) for
//! stereo out of more channels, then swresample's rematrix to the
//! default layout of the channel count asked for.

use foxden_audio::ChannelLayout;
use foxden_audio::ChannelMixer;
use foxden_audio::MixMatrix;
use foxden_audio::MixStep;
use foxden_audio::SampleType;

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

/// The two places ffmpeg mixes channels: the `-af` filters (`pan`,
/// `volume`), then swresample's rematrix for `-ac`, which runs inside
/// the resampling stage.
#[derive(Debug, Clone)]
pub struct MixStages {
    /// The `pan` and `volume` filters; none when there are none.
    pub filters: Option<ChannelMixer>,
    /// The rematrix to `-ac`'s default layout; none when the filters
    /// already give it.
    pub rematrix: Option<ChannelMixer>,
    /// The layout after both.
    pub output: ChannelLayout,
}

impl AudioMix {
    /// The mixer, for an encoder of `samples` (swresample keeps the
    /// rematrix within full scale for integers), with the downmix
    /// filters of `settings`; none when ffmpeg would mix what it cannot.
    #[must_use]
    pub fn mixer(
        &self,
        settings: &AudioEncodingSettings,
        samples: SampleType,
    ) -> Option<ChannelMixer> {
        let (mut steps, layout) = self.filter_steps(Some(settings))?;
        if let Rematrix::Matrix(matrix) = self.rematrix(layout, samples)? {
            steps.push(MixStep::Matrix(matrix));
        }
        ChannelMixer::try_new(usize::from(self.input.channel_count()), steps)
    }

    /// The two stages, with the downmix filters of `settings` when the
    /// job runs them (`None` for audio-only HLS, whose arguments have no
    /// `-af`); none when ffmpeg would mix what it cannot.
    #[must_use]
    pub fn stages(
        &self,
        settings: Option<&AudioEncodingSettings>,
        samples: SampleType,
    ) -> Option<MixStages> {
        let (steps, layout) = self.filter_steps(settings)?;
        let filters = if steps.is_empty() {
            None
        } else {
            Some(ChannelMixer::try_new(
                usize::from(self.input.channel_count()),
                steps,
            )?)
        };
        let (rematrix, output) = match self.rematrix(layout, samples)? {
            Rematrix::Unneeded => (None, layout),
            Rematrix::Matrix(matrix) => {
                let output = matrix.output_layout();
                let mixer = ChannelMixer::try_new(
                    usize::from(layout.channel_count()),
                    vec![MixStep::Matrix(matrix)],
                )?;
                (Some(mixer), output)
            }
        };
        Some(MixStages {
            filters,
            rematrix,
            output,
        })
    }

    /// The `pan` and `volume` steps for stereo out of more channels, and
    /// the layout after them.
    fn filter_steps(
        &self,
        settings: Option<&AudioEncodingSettings>,
    ) -> Option<(Vec<MixStep>, ChannelLayout)> {
        let mut steps = Vec::new();
        let mut layout = self.input;
        if let Some(settings) = settings
            && self.output_channels == Some(2)
            && self.input.channel_count() > 2
        {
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
        Some((steps, layout))
    }

    /// `-ac`'s rematrix from `layout`; none when swresample refuses it.
    fn rematrix(&self, layout: ChannelLayout, samples: SampleType) -> Option<Rematrix> {
        let Some(channels) = self.output_channels else {
            return Some(Rematrix::Unneeded);
        };
        let target = ChannelLayout::default_for(channels)?;
        if target == layout {
            return Some(Rematrix::Unneeded);
        }
        Some(Rematrix::Matrix(MixMatrix::rematrix(
            layout, target, samples,
        )?))
    }
}

/// What `-ac` asks of the layout the filters leave.
enum Rematrix {
    /// It is already `-ac`'s layout, or there is no `-ac`.
    Unneeded,
    Matrix(MixMatrix),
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
    use foxden_audio::ChannelLayout;
    use foxden_audio::SampleType;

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
