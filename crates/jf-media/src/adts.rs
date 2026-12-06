//! `Adts`: the ADTS header MPEG-TS puts before each AAC frame, from the
//! AudioSpecificConfig (ffmpeg's `adts` muxer header).

/// What ADTS headers repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adts {
    /// MPEG-4 audio object type less one (0 Main, 1 LC, 2 SSR, 3 LTP).
    pub profile: u8,
    pub sampling_index: u8,
    pub channel_configuration: u8,
}

impl Adts {
    /// From an AudioSpecificConfig; HE-AAC (SBR, PS) signalled
    /// explicitly is written as its AAC-LC core, as ffmpeg does. `None`
    /// for object types ADTS cannot carry or an explicit sample rate.
    #[must_use]
    pub fn from_config(config: &[u8]) -> Option<Self> {
        let bits = |start: usize, count: usize| -> Option<u8> {
            let mut value = 0_u32;
            for index in start..start + count {
                let byte = config.get(index / 8)?;
                value = (value << 1) | u32::from((byte >> (7 - index % 8)) & 1);
            }
            u8::try_from(value).ok()
        };
        let mut object_type = bits(0, 5)?;
        let sampling_index = bits(5, 4)?;
        let channel_configuration = bits(9, 4)?;
        if matches!(object_type, 5 | 29) {
            // The extension's sample rate index, then the core's type.
            object_type = bits(17, 5)?;
        }
        if !(1..=4).contains(&object_type) || sampling_index > 12 {
            return None;
        }
        Some(Self {
            profile: object_type - 1,
            sampling_index,
            channel_configuration,
        })
    }

    /// The 7-byte header for a frame of `payload` bytes.
    #[must_use]
    pub fn header(&self, payload: usize) -> [u8; 7] {
        let length = u32::try_from(payload + 7).unwrap_or(0x1FFF).min(0x1FFF);
        let channels = self.channel_configuration;
        [
            0xFF,
            0xF1, // MPEG-4, layer 0, no CRC
            (self.profile << 6) | (self.sampling_index << 2) | (channels >> 2),
            ((channels & 3) << 6) | u8::try_from(length >> 11).unwrap_or(0),
            u8::try_from((length >> 3) & 0xFF).unwrap_or(0),
            (u8::try_from(length & 7).unwrap_or(0) << 5) | 0x1F,
            0xFC,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::Adts;

    #[test]
    fn stereo_lc_at_48_khz() {
        // AAC-LC (2), 48 kHz (3), stereo (2).
        let adts = Adts::from_config(&[0x11, 0x90]).expect("config");
        assert_eq!(adts.header(100), [0xFF, 0xF1, 0x4C, 0x80, 0x0D, 0x7F, 0xFC]);
        assert_eq!(
            Adts::from_config(&[0x2B, 0x10]),
            None,
            "object type 5 core cut short"
        );
    }
}
