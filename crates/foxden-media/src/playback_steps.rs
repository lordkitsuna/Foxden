//! `PlaybackSteps`: changing the preset of a running HLS encode (ADR
//! 0025). One step slower once the encode has run for `hold` and shown
//! headroom (its speed at 1.5 × the margin, or the throttler pausing it
//! far ahead of the client) with no more encodes running than when it
//! started; one step faster as soon as more encodes run, or once it has
//! run for a third of `hold` and its recent speed is under the margin.
//! The band between the margin and 1.5 × the margin, and the hold, keep
//! it from going back and forth. The ladder is `AdaptivePresets`'s:
//! never faster than Jellyfin's default, never slower than medium.

use std::time::Duration;

use crate::adaptive_presets::LADDER;
use crate::adaptive_presets::PresetChoice;
use crate::encoder_preset::EncoderPreset;
use crate::encoder_speeds::EncoderSpeeds;
use crate::encoder_speeds::SpeedKey;

/// The speed (times the margin) a preset must show before a slower one.
const SLOWER_BAND: f32 = 1.5;

/// A running encode, as a preset change goes by it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunningEncode {
    /// Its preset and the number of other encodes when it started.
    pub key: SpeedKey,
    /// Jellyfin's preset for the request, the fastest step.
    pub default: EncoderPreset,
    pub running_for: Duration,
    /// Output seconds per second over the last few seconds since the last
    /// throttle pause.
    pub recent_speed: Option<f32>,
    /// ffmpeg's speed after 10 s of output, before any pause.
    pub speed_sample: Option<f32>,
    /// The throttler has paused it (it was far ahead of the client).
    pub throttled: bool,
}

/// The rule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackSteps {
    /// Times real time a preset must keep.
    pub margin: f32,
    /// How long a preset runs before a slower one is tried.
    pub hold: Duration,
}

impl PlaybackSteps {
    /// The preset `encode` should change to now, with `others` other
    /// encodes running; none to keep it.
    #[must_use]
    pub fn step(
        &self,
        speeds: &EncoderSpeeds,
        encode: &RunningEncode,
        others: usize,
    ) -> Option<PresetChoice> {
        let position = LADDER
            .iter()
            .position(|preset| *preset == encode.key.preset)?;
        let top = LADDER.iter().position(|preset| *preset == encode.default)?;
        let current = encode.key.preset.x26x_name();
        let more_encodes = SpeedKey::others(others) > encode.key.others;
        if position > top {
            let faster = LADDER[position - 1];
            if more_encodes {
                return Some(PresetChoice {
                    preset: faster,
                    reason: format!(
                        "{others} other encodes run now, more than when {current} started"
                    ),
                });
            }
            if encode.running_for >= self.hold / 3
                && let Some(speed) = encode.recent_speed
                && speed < self.margin
            {
                return Some(PresetChoice {
                    preset: faster,
                    reason: format!(
                        "{current} runs at {speed:.2}x, below the {:.2}x margin",
                        self.margin
                    ),
                });
            }
        }
        let slower = *LADDER.get(position + 1)?;
        if more_encodes || encode.running_for < self.hold {
            return None;
        }
        let evidence = self.headroom(encode)?;
        if let Some(learned) = speeds.speed(&encode.key.with_preset(slower))
            && learned.speed < self.margin
        {
            return None;
        }
        Some(PresetChoice {
            preset: slower,
            reason: format!("{evidence}; trying {}", slower.x26x_name()),
        })
    }

    /// Why `encode` has room for a slower preset, if it has.
    fn headroom(&self, encode: &RunningEncode) -> Option<String> {
        let current = encode.key.preset.x26x_name();
        let band = self.margin * SLOWER_BAND;
        match encode.recent_speed.or(encode.speed_sample) {
            Some(speed) if speed >= band => {
                Some(format!("{current} runs at {speed:.2}x, above {band:.2}x"))
            }
            Some(speed) if encode.throttled && speed >= self.margin => Some(format!(
                "{current} runs at {speed:.2}x and was throttled far ahead of the client"
            )),
            None if encode.throttled => {
                Some(format!("{current} was throttled far ahead of the client"))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::PlaybackSteps;
    use super::RunningEncode;
    use crate::encoder_preset::EncoderPreset;
    use crate::encoder_speeds::EncoderSpeeds;
    use crate::encoder_speeds::SpeedKey;

    const RULE: PlaybackSteps = PlaybackSteps {
        margin: 2.0,
        hold: Duration::from_secs(60),
    };

    fn encode(preset: EncoderPreset, seconds: u64, recent_speed: Option<f32>) -> RunningEncode {
        RunningEncode {
            key: SpeedKey {
                height_class: 720,
                source_codec: "h264".to_owned(),
                encoder: "libx264".to_owned(),
                preset,
                others: 0,
                workers: 1,
            },
            default: EncoderPreset::Veryfast,
            running_for: Duration::from_secs(seconds),
            recent_speed,
            speed_sample: None,
            throttled: false,
        }
    }

    fn step(encode: &RunningEncode, others: usize) -> Option<EncoderPreset> {
        RULE.step(&EncoderSpeeds::default(), encode, others)
            .map(|choice| choice.preset)
    }

    #[test]
    fn slower_after_the_hold_with_headroom() {
        let fast = encode(EncoderPreset::Veryfast, 61, Some(3.5));
        assert_eq!(step(&fast, 0), Some(EncoderPreset::Faster));
        assert_eq!(
            step(&encode(EncoderPreset::Veryfast, 59, Some(3.5)), 0),
            None,
            "held"
        );
        assert_eq!(
            step(&encode(EncoderPreset::Veryfast, 61, Some(2.5)), 0),
            None,
            "inside the band"
        );
        assert_eq!(
            step(&encode(EncoderPreset::Medium, 61, Some(9.0)), 0),
            None,
            "medium is the floor"
        );
        assert_eq!(step(&fast, 1), None, "not while more encodes run");
        let mut throttled = encode(EncoderPreset::Faster, 61, Some(2.2));
        throttled.throttled = true;
        assert_eq!(
            step(&throttled, 0),
            Some(EncoderPreset::Fast),
            "throttled ahead"
        );
        let speeds = EncoderSpeeds::default();
        speeds.record(fast.key.with_preset(EncoderPreset::Faster), 1.8);
        assert_eq!(
            RULE.step(&speeds, &fast, 0),
            None,
            "faster is known to fall short"
        );
    }

    #[test]
    fn faster_when_short_or_busier() {
        let slow = encode(EncoderPreset::Fast, 21, Some(1.7));
        let choice = RULE
            .step(&EncoderSpeeds::default(), &slow, 0)
            .expect("a step");
        assert_eq!(choice.preset, EncoderPreset::Faster);
        assert!(
            choice.reason.contains("below the 2.00x margin"),
            "{}",
            choice.reason
        );
        assert_eq!(
            step(&encode(EncoderPreset::Fast, 19, Some(1.7)), 0),
            None,
            "held a little"
        );
        assert_eq!(
            step(&encode(EncoderPreset::Veryfast, 61, Some(0.8)), 0),
            None,
            "the default is the top"
        );
        assert_eq!(
            step(&encode(EncoderPreset::Fast, 1, Some(4.0)), 1),
            Some(EncoderPreset::Faster),
            "load"
        );
    }
}
