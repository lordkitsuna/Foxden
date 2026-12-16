//! `Vp9Config`: the `vpcC` payload for a VP9 stream, derived as ffmpeg's
//! `ff_isom_write_vpcc` derives it (no codec initialisation data).

use foxden_probe::StreamInfo;

use crate::colour_codes::ColourCodes;
use crate::remux_error::RemuxError;

/// The upper bounds of picture size (luma samples) for each VP9 level
/// when the frame rate is not known (`get_vp9_level` without a rate).
const LEVELS_BY_PICTURE_SIZE: &[(u64, u8)] = &[
    (36_864, 10),
    (73_728, 11),
    (122_880, 20),
    (245_760, 21),
    (552_960, 30),
    (983_040, 31),
    (2_228_224, 40),
    (8_912_896, 50),
    (35_651_584, 60),
];

/// `vpcC` fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vp9Config {
    pub profile: u8,
    pub level: u8,
    pub bit_depth: u8,
    /// 0: 4:2:0 vertical, 1: 4:2:0 collocated, 2: 4:2:2, 3: 4:4:4.
    pub chroma_subsampling: u8,
    pub colour: ColourCodes,
}

impl Vp9Config {
    /// The configuration from the probed stream.
    ///
    /// # Errors
    /// The pixel format is unknown or not one VP9 codes.
    pub fn from_stream(stream: &StreamInfo) -> Result<Self, RemuxError> {
        let unsupported = |value: &str| RemuxError::UnsupportedValue {
            codec: "vp9".to_owned(),
            field: "pixel format",
            value: value.to_owned(),
        };
        let pixel_format = stream.pix_fmt.as_deref().unwrap_or_default();
        let (bit_depth, chroma_subsampling) =
            pixel_layout(pixel_format).ok_or_else(|| unsupported(pixel_format))?;
        let profile = stream
            .profile
            .as_deref()
            .and_then(|name| name.strip_prefix("Profile "))
            .and_then(|number| number.parse::<u8>().ok())
            .unwrap_or(match (bit_depth, chroma_subsampling) {
                (8, 0 | 1) => 0,
                (8, _) => 1,
                (_, 0 | 1) => 2,
                _ => 3,
            });
        let level = stream
            .level
            .and_then(|level| u8::try_from(level).ok())
            .unwrap_or_else(|| level_by_size(stream.width, stream.height));
        Ok(Self {
            profile,
            level,
            bit_depth,
            chroma_subsampling,
            colour: ColourCodes::from_stream(stream),
        })
    }

    /// The `vpcC` box payload (version 1).
    #[must_use]
    pub fn to_payload(&self) -> Vec<u8> {
        let colour = &self.colour;
        let narrow = |code: u16| u8::try_from(code).unwrap_or(2);
        vec![
            1,
            0,
            0,
            0,
            self.profile,
            self.level,
            (self.bit_depth << 4) | (self.chroma_subsampling << 1) | u8::from(colour.full_range),
            narrow(colour.primaries),
            narrow(colour.transfer),
            narrow(colour.matrix),
            0,
            0,
        ]
    }
}

/// Bit depth and VP9 chroma subsampling of an ffmpeg pixel format (chroma
/// location unknown, so 4:2:0 counts as collocated).
fn pixel_layout(pixel_format: &str) -> Option<(u8, u8)> {
    let base = pixel_format
        .strip_suffix("le")
        .or_else(|| pixel_format.strip_suffix("be"))
        .unwrap_or(pixel_format);
    let (chroma, depth) = if let Some(depth) = base.strip_prefix("gbrp") {
        (3, depth)
    } else {
        let rest = base
            .strip_prefix("yuvj")
            .or_else(|| base.strip_prefix("yuv"))?;
        let chroma = match rest.get(..3)? {
            "420" => 1,
            "422" => 2,
            "444" => 3,
            _ => return None,
        };
        (chroma, rest.get(3..)?.strip_prefix('p')?)
    };
    let bit_depth = if depth.is_empty() {
        8
    } else {
        depth.parse().ok()?
    };
    Some((bit_depth, chroma))
}

/// The level for a picture size alone.
fn level_by_size(width: Option<u32>, height: Option<u32>) -> u8 {
    let size = u64::from(width.unwrap_or(0)) * u64::from(height.unwrap_or(0));
    if size == 0 {
        return 0;
    }
    LEVELS_BY_PICTURE_SIZE
        .iter()
        .find(|(limit, _)| size <= *limit)
        .map_or(0, |(_, level)| *level)
}

#[cfg(test)]
mod tests {
    use foxden_probe::StreamInfo;

    use super::Vp9Config;

    #[test]
    fn pixel_formats() {
        assert_eq!(super::pixel_layout("yuv420p"), Some((8, 1)));
        assert_eq!(super::pixel_layout("yuv420p10le"), Some((10, 1)));
        assert_eq!(super::pixel_layout("yuv444p12le"), Some((12, 3)));
        assert_eq!(super::pixel_layout("gbrp10le"), Some((10, 3)));
        assert_eq!(super::pixel_layout("yuv440p"), None);
    }

    /// ffmpeg's `vpcC` for `vp9_10bit_hdr.mkv` remuxed to MP4.
    #[test]
    fn ten_bit_hdr_as_ffmpeg_writes_it() {
        let stream = StreamInfo {
            codec_name: Some("vp9".to_owned()),
            profile: Some("Profile 2".to_owned()),
            pix_fmt: Some("yuv420p10le".to_owned()),
            color_space: Some("bt2020nc".to_owned()),
            width: Some(160),
            height: Some(90),
            level: Some(-99),
            ..StreamInfo::default()
        };
        let config = Vp9Config::from_stream(&stream).expect("config");
        assert_eq!(
            config.to_payload(),
            [0x01, 0, 0, 0, 0x02, 0x0a, 0xa2, 0x02, 0x02, 0x09, 0, 0]
        );
    }
}
