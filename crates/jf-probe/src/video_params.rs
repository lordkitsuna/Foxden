//! `VideoParams`: codec-level video fields (profile, level, pixel format,
//! colour, field order, aspect ratio) and how ffprobe combines them with
//! what the container says.

use crate::SideData;
use crate::StreamInfo;
use crate::rational::Rational;

/// Colour description as ffmpeg's enums (`AVCOL_*`); `None` is
/// "unspecified".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Colour {
    /// 1 = limited ("tv"), 2 = full ("pc").
    pub range: Option<u32>,
    pub primaries: Option<u32>,
    pub transfer: Option<u32>,
    pub matrix: Option<u32>,
}

impl Colour {
    /// `self` with the fields `later` specifies replacing ours (a decoder's
    /// bitstream values over the container's).
    #[must_use]
    pub fn overridden_by(self, later: Self) -> Self {
        Self {
            range: later.range.or(self.range),
            primaries: later.primaries.or(self.primaries),
            transfer: later.transfer.or(self.transfer),
            matrix: later.matrix.or(self.matrix),
        }
    }

    /// A bitstream value as ffmpeg keeps it: unnamed values become
    /// unspecified (`ff_h2645_decode_common_vui_params`, `mov_read_colr`).
    #[must_use]
    pub fn named(primaries: u32, transfer: u32, matrix: u32) -> Self {
        let keep = |value: u32, name: fn(u32) -> Option<&'static str>| {
            name(value).filter(|name| *name != "unknown").map(|_| value)
        };
        Self {
            range: None,
            primaries: keep(primaries, primaries_name),
            transfer: keep(transfer, transfer_name),
            matrix: keep(matrix, space_name),
        }
    }
}

/// `av_color_range_name`.
#[must_use]
pub fn range_name(value: u32) -> Option<&'static str> {
    match value {
        1 => Some("tv"),
        2 => Some("pc"),
        _ => None,
    }
}

/// `av_color_primaries_name`.
#[must_use]
pub fn primaries_name(value: u32) -> Option<&'static str> {
    const NAMES: [&str; 13] = [
        "reserved",
        "bt709",
        "unknown",
        "reserved",
        "bt470m",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "film",
        "bt2020",
        "smpte428",
        "smpte431",
        "smpte432",
    ];
    if value == 22 {
        return Some("ebu3213");
    }
    NAMES.get(usize::try_from(value).ok()?).copied()
}

/// `av_color_transfer_name`.
#[must_use]
pub fn transfer_name(value: u32) -> Option<&'static str> {
    const NAMES: [&str; 19] = [
        "reserved",
        "bt709",
        "unknown",
        "reserved",
        "bt470m",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "linear",
        "log100",
        "log316",
        "iec61966-2-4",
        "bt1361e",
        "iec61966-2-1",
        "bt2020-10",
        "bt2020-12",
        "smpte2084",
        "smpte428",
        "arib-std-b67",
    ];
    NAMES.get(usize::try_from(value).ok()?).copied()
}

/// `av_color_space_name`.
#[must_use]
pub fn space_name(value: u32) -> Option<&'static str> {
    const NAMES: [&str; 18] = [
        "gbr",
        "bt709",
        "unknown",
        "reserved",
        "fcc",
        "bt470bg",
        "smpte170m",
        "smpte240m",
        "ycgco",
        "bt2020nc",
        "bt2020c",
        "smpte2085",
        "chroma-derived-nc",
        "chroma-derived-c",
        "ictcp",
        "ipt-c2",
        "ycgco-re",
        "ycgco-ro",
    ];
    NAMES.get(usize::try_from(value).ok()?).copied()
}

/// `AVFieldOrder` as ffprobe prints it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldOrder {
    Progressive,
    TopFirst,
    BottomFirst,
    /// Top coded first, bottom displayed first.
    TopBottom,
    BottomTop,
}

impl FieldOrder {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Progressive => "progressive",
            Self::TopFirst => "tt",
            Self::BottomFirst => "bb",
            Self::TopBottom => "tb",
            Self::BottomTop => "bt",
        }
    }
}

/// What the container says about a video stream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContainerVideo {
    /// The stream's sample aspect ratio (MP4 `pasp`/`tkhd`, Matroska
    /// display size).
    pub sample_aspect_ratio: Option<Rational>,
    pub colour: Colour,
    pub field_order: Option<FieldOrder>,
    pub side_data: Vec<SideData>,
}

/// What the codec's headers say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoParams {
    pub profile: Option<String>,
    pub level: Option<i32>,
    pub pix_fmt: Option<String>,
    pub bits_per_raw_sample: Option<u32>,
    pub refs: Option<u32>,
    pub sample_aspect_ratio: Option<Rational>,
    /// The colour the decoder ends up with (container values with the
    /// bitstream's on top).
    pub colour: Colour,
    pub field_order: Option<FieldOrder>,
    pub is_avc: Option<bool>,
    pub nal_length_size: Option<u32>,
    /// The picture size, when the decoder sets it over the container's.
    pub size: Option<(u32, u32)>,
    /// Side data from decoding, after the container's.
    pub side_data: Vec<SideData>,
    /// A bit rate the codec's headers set over the container's.
    pub bit_rate: Option<u64>,
}

impl VideoParams {
    /// Fills a video stream's codec-level fields as ffprobe prints them.
    pub fn apply(&self, stream: &mut StreamInfo, container: &ContainerVideo) {
        if let Some((width, height)) = self.size {
            stream.width = Some(width);
            stream.height = Some(height);
        }
        stream.profile.clone_from(&self.profile);
        // ffprobe prints AV_LEVEL_UNKNOWN for video it knows no level of.
        stream.level = Some(self.level.unwrap_or(-99));
        stream.pix_fmt.clone_from(&self.pix_fmt);
        stream.bits_per_raw_sample = self.bits_per_raw_sample.map(|bits| bits.to_string());
        stream.refs = self.refs;
        stream.is_avc = self.is_avc.map(|avc| avc.to_string());
        stream.nal_length_size = self.nal_length_size.map(|size| size.to_string());
        let colour = self.colour;
        stream.color_range = colour.range.and_then(range_name).map(str::to_owned);
        stream.color_space = colour
            .matrix
            .and_then(space_name)
            .filter(|name| *name != "unknown")
            .map(str::to_owned);
        stream.color_transfer = colour
            .transfer
            .and_then(transfer_name)
            .filter(|name| *name != "unknown")
            .map(str::to_owned);
        stream.color_primaries = colour
            .primaries
            .and_then(primaries_name)
            .filter(|name| *name != "unknown")
            .map(str::to_owned);
        // The parser only fills an order the container left unknown.
        stream.field_order = container
            .field_order
            .or(self.field_order)
            .map(|order| order.name().to_owned());
        if let Some(sar) =
            guess_sample_aspect_ratio(container.sample_aspect_ratio, self.sample_aspect_ratio)
        {
            stream.sample_aspect_ratio = Some(format!("{}:{}", sar.num, sar.den));
            let (width, height) = (
                i64::from(stream.width.unwrap_or(0)),
                i64::from(stream.height.unwrap_or(0)),
            );
            let dar = Rational::reduced(width * sar.num, height * sar.den, 1024 * 1024);
            stream.display_aspect_ratio = Some(format!("{}:{}", dar.num, dar.den));
        }
        stream.side_data_list.clone_from(&container.side_data);
        stream.side_data_list.extend(self.side_data.iter().cloned());
        if let Some(bit_rate) = self.bit_rate {
            stream.bit_rate = Some(bit_rate.to_string());
        }
    }
}

/// `av_guess_sample_aspect_ratio`: the stream's ratio when valid, else the
/// codec's.
#[must_use]
pub fn guess_sample_aspect_ratio(
    stream: Option<Rational>,
    codec: Option<Rational>,
) -> Option<Rational> {
    let valid = |ratio: Option<Rational>| {
        let ratio = ratio?;
        let reduced = Rational::reduced(ratio.num, ratio.den, i64::from(i32::MAX));
        (reduced.num > 0 && reduced.den > 0).then_some(reduced)
    };
    valid(stream).or_else(|| valid(codec))
}

/// "Display Matrix" side data for a non-identity 3×3 matrix (16.16 fixed
/// point, the last column 2.30), with ffmpeg's rotation.
#[must_use]
pub fn display_matrix(matrix: [i32; 9]) -> SideData {
    let mut text = String::from("\n");
    for (row, values) in matrix.chunks(3).enumerate() {
        text.push_str(&format!("{row:08x}: "));
        for value in values {
            text.push_str(&format!(" {value:11}"));
        }
        text.push('\n');
    }
    let fixed = |value: i32| f64::from(value) / 65536.0;
    let scale = [
        fixed(matrix[0]).hypot(fixed(matrix[3])),
        fixed(matrix[1]).hypot(fixed(matrix[4])),
    ];
    let rotation = if scale[0] == 0.0 || scale[1] == 0.0 {
        0.0
    } else {
        -(fixed(matrix[1]) / scale[1])
            .atan2(fixed(matrix[0]) / scale[0])
            .to_degrees()
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ffprobe prints the rotation as an integer"
    )]
    let rotation = rotation as i64;
    SideData {
        side_data_type: "Display Matrix".to_owned(),
        displaymatrix: Some(text),
        rotation: Some(rotation),
        ..SideData::default()
    }
}

/// `av_d2q`: the fraction nearest `value` with terms up to `max`.
#[must_use]
pub fn double_to_rational(value: f64, max: i64) -> Rational {
    if value.is_nan() || value.is_infinite() {
        return Rational::UNKNOWN;
    }
    #[expect(clippy::cast_possible_truncation, reason = "a binary exponent")]
    let exponent = (value.abs().log2().floor() as i64 + 1).max(0);
    let denominator = 1_i64 << (61 - exponent.min(61));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "ffmpeg's llrint"
    )]
    let numerator = (value * denominator as f64).round() as i64;
    Rational::reduced(numerator, denominator, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_merging() {
        assert_eq!(primaries_name(9), Some("bt2020"));
        assert_eq!(primaries_name(13), None);
        assert_eq!(transfer_name(16), Some("smpte2084"));
        assert_eq!(space_name(0), Some("gbr"));
        let container = Colour {
            range: Some(1),
            primaries: Some(1),
            ..Colour::default()
        };
        let stream = Colour::named(9, 16, 9);
        let merged = container.overridden_by(stream);
        assert_eq!(
            merged,
            Colour {
                range: Some(1),
                primaries: Some(9),
                transfer: Some(16),
                matrix: Some(9)
            }
        );
        assert_eq!(
            Colour::named(2, 2, 2),
            Colour::default(),
            "unspecified stays unspecified"
        );
    }

    #[test]
    fn aspect_ratios_and_rotation() {
        let square = Rational { num: 1, den: 1 };
        let wide = Rational { num: 4, den: 3 };
        assert_eq!(
            guess_sample_aspect_ratio(Some(wide), Some(square)),
            Some(wide)
        );
        assert_eq!(
            guess_sample_aspect_ratio(Some(Rational { num: 0, den: 1 }), Some(square)),
            Some(square)
        );
        assert_eq!(guess_sample_aspect_ratio(None, None), None);
        // 90° clockwise: [0, 1, 0; -1, 0, 0; 0, 0, 1].
        let rotated = display_matrix([0, 65536, 0, -65536, 0, 0, 0, 0, 1 << 30]);
        assert_eq!(rotated.rotation, Some(-90));
        assert_eq!(
            double_to_rational(1.5, i64::from(i32::MAX)),
            Rational { num: 3, den: 2 }
        );
    }
}
