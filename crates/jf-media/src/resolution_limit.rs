//! `ResolutionLimit`: the largest frame worth sending at a bit rate
//! (Jellyfin's `ResolutionNormalizer`), for transcodes whose request
//! names no size.

/// Widths and the H.264 bit rate (SDR, 30 fps) each needs at most.
const CONFIGURATIONS: [(i32, i32); 8] = [
    (416, 365_000),
    (640, 730_000),
    (768, 1_100_000),
    (960, 3_000_000),
    (1280, 6_000_000),
    (1920, 13_500_000),
    (2560, 28_000_000),
    (3840, 50_000_000),
];

/// The request's ceilings after normalising.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolutionLimit {
    pub max_width: Option<i32>,
    pub max_height: Option<i32>,
}

/// The bit rates `normalize` weighs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BitrateFacts {
    pub input: Option<i32>,
    pub output: i32,
    /// The output bit rate scaled to H.264's efficiency.
    pub h264_equivalent: i32,
    pub target_framerate: Option<f32>,
}

impl ResolutionLimit {
    /// `ResolutionNormalizer.Normalize` (SDR): an unchanged bit rate
    /// keeps given ceilings; otherwise the width is held to what the bit
    /// rate, scaled to 30 fps, supports, and a changed width drops the
    /// height ceiling.
    #[must_use]
    pub fn normalize(self, bitrates: BitrateFacts) -> Self {
        if let Some(input) = bitrates.input
            && bitrates.output >= input
            && (self.max_width.is_some() || self.max_height.is_some())
        {
            return self;
        }
        let fps = bitrates.target_framerate.unwrap_or(30.0);
        let scale = if fps <= 30.0 {
            30.0 / fps
        } else {
            1.0 / (fps / 30.0).sqrt()
        };
        #[expect(
            clippy::cast_precision_loss,
            reason = "Jellyfin multiplies in single precision"
        )]
        let reference = bitrates.h264_equivalent as f32 * scale;
        // `Convert.ToInt32(float)` rounds half to even.
        #[expect(clippy::cast_possible_truncation, reason = "a bit rate")]
        let reference = f64::from(reference).round_ties_even() as i32;
        let Some((width, _)) = CONFIGURATIONS
            .iter()
            .find(|(_, max_bitrate)| reference <= *max_bitrate)
        else {
            return self;
        };
        let max_width = self.max_width.map_or(*width, |given| given.min(*width));
        let max_height = if self.max_width == Some(max_width) {
            self.max_height
        } else {
            None
        };
        Self {
            max_width: Some(max_width),
            max_height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BitrateFacts;
    use super::ResolutionLimit;

    fn facts(input: Option<i32>, output: i32, fps: Option<f32>) -> BitrateFacts {
        BitrateFacts {
            input,
            output,
            h264_equivalent: output,
            target_framerate: fps,
        }
    }

    const NONE: ResolutionLimit = ResolutionLimit {
        max_width: None,
        max_height: None,
    };

    #[test]
    fn widths_follow_the_bit_rate() {
        let limit = |output, fps| {
            NONE.normalize(facts(Some(20_000_000), output, fps))
                .max_width
        };
        assert_eq!(limit(4_000_000, Some(30.0)), Some(1280));
        assert_eq!(
            limit(4_000_000, Some(24.0)),
            Some(1280),
            "4 Mb/s at 24 fps is 5 Mb/s at 30"
        );
        assert_eq!(limit(5_000_000, Some(24.0)), Some(1920), "6.25 Mb/s at 30");
        assert_eq!(
            limit(8_000_000, Some(60.0)),
            Some(1280),
            "60 fps counts √2 less"
        );
        assert_eq!(limit(60_000_000, None), None, "beyond the table");
    }

    #[test]
    fn given_ceilings() {
        let given = ResolutionLimit {
            max_width: Some(1920),
            max_height: Some(1080),
        };
        assert_eq!(
            given.normalize(facts(Some(4_000_000), 8_000_000, None)),
            given,
            "no lower bit rate"
        );
        let lowered = given.normalize(facts(Some(20_000_000), 4_000_000, Some(30.0)));
        assert_eq!(
            lowered,
            ResolutionLimit {
                max_width: Some(1280),
                max_height: None
            }
        );
        let kept = given.normalize(facts(Some(20_000_000), 10_000_000, Some(30.0)));
        assert_eq!(kept, given, "the width did not change, so the height stays");
    }
}
