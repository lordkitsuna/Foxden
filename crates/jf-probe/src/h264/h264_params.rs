//! `video_params`: an H.264 stream's codec fields as ffmpeg's decoder and
//! parser set them from the active SPS.

use crate::h264::avc_config::AvcConfig;
use crate::h264::first_access_unit;
use crate::h264::h264_pps::Pps;
use crate::h264::h264_sps::Sps;
use crate::rational::Rational;
use crate::video_params::Colour;
use crate::video_params::VideoParams;

/// `AV_PROFILE_H264_CONSTRAINED` and `AV_PROFILE_H264_INTRA`.
const CONSTRAINED: u32 = 1 << 9;
const INTRA: u32 = 1 << 11;

/// The fields for a stream with `extradata` (`avcC` or Annex B) whose
/// first sample is `first_sample`; `container` is the colour the container
/// declares. `None` when no SPS can be read.
#[must_use]
pub fn video_params(
    extradata: &[u8],
    first_sample: Option<&[u8]>,
    container: Colour,
) -> Option<VideoParams> {
    let config = AvcConfig::parse(extradata)?;
    let mut sps_list: Vec<Sps> = Vec::new();
    let mut pps_list: Vec<Pps> = Vec::new();
    for unit in &config.nal_units {
        match unit.first().map(|header| header & 0x1F) {
            Some(7) => sps_list.extend(Sps::parse(unit)),
            Some(8) => pps_list.extend(Pps::parse(unit)),
            _ => {}
        }
    }
    let units = first_sample
        .map(|sample| config.sample_units(sample))
        .unwrap_or_default();
    let field_order = first_access_unit::field_order(&units, &mut sps_list, &mut pps_list);
    let sps = active_sps(&units, &sps_list, &pps_list).or_else(|| sps_list.first())?;
    let vui = sps.vui;
    let mut bitstream = Colour::default();
    if vui.video_signal_type {
        bitstream.range = Some(if vui.full_range { 2 } else { 1 });
        if let Some((primaries, transfer, matrix)) = vui.colour_description {
            bitstream = Colour {
                range: bitstream.range,
                ..Colour::named(primaries, transfer, matrix)
            };
        }
    }
    let colour = container.overridden_by(bitstream);
    Some(VideoParams {
        profile: Some(profile_name(sps)),
        level: i32::try_from(sps.level_idc).ok(),
        pix_fmt: Some(pixel_format(sps, colour)),
        bits_per_raw_sample: Some(sps.bit_depth),
        // ffprobe prints its own decoder context's `refs`, which nothing
        // sets before decoding: the default.
        refs: Some(1),
        sample_aspect_ratio: Some(Rational {
            num: i64::from(vui.sar.0),
            den: i64::from(vui.sar.1),
        }),
        colour,
        field_order,
        is_avc: Some(config.is_avc),
        nal_length_size: Some(u32::try_from(config.nal_length_size).unwrap_or(0)),
    })
}

/// The SPS the first slice refers to (through its PPS).
fn active_sps<'list>(
    units: &[&[u8]],
    sps_list: &'list [Sps],
    pps_list: &[Pps],
) -> Option<&'list Sps> {
    let slice = units
        .iter()
        .find(|unit| matches!(unit.first().map(|header| header & 0x1F), Some(1 | 5)))?;
    let payload = crate::bit_reader::unescape_nal(slice.get(1..)?);
    let mut bits = crate::bit_reader::BitReader::new(&payload);
    bits.ue()?;
    bits.ue()?;
    let pps_id = bits.ue()?;
    let pps = pps_list.iter().find(|pps| pps.id == pps_id)?;
    sps_list.iter().find(|sps| sps.id == pps.sps_id)
}

/// `ff_h264_get_profile`, named as `ff_h264_profiles` (or the number).
fn profile_name(sps: &Sps) -> String {
    let mut profile = sps.profile_idc;
    match profile {
        66 if sps.constraint_flags & (1 << 1) != 0 => profile |= CONSTRAINED,
        110 | 122 | 244 if sps.constraint_flags & (1 << 3) != 0 => profile |= INTRA,
        _ => {}
    }
    let name = match profile {
        66 => "Baseline",
        _ if profile == 66 | CONSTRAINED => "Constrained Baseline",
        77 => "Main",
        88 => "Extended",
        100 => "High",
        110 => "High 10",
        _ if profile == 110 | INTRA => "High 10 Intra",
        122 => "High 4:2:2",
        _ if profile == 122 | INTRA => "High 4:2:2 Intra",
        144 => "High 4:4:4",
        244 => "High 4:4:4 Predictive",
        _ if profile == 244 | INTRA => "High 4:4:4 Intra",
        44 => "CAVLC 4:4:4",
        118 => "Multiview High",
        128 => "Stereo High",
        _ => return profile.to_string(),
    };
    name.to_owned()
}

/// `get_pixel_format` (software formats): chroma format and bit depth,
/// RGB when the matrix says so, and the "j" formats for full-range 8-bit.
fn pixel_format(sps: &Sps, colour: Colour) -> String {
    let rgb = colour.matrix == Some(0);
    let full = colour.range == Some(2);
    let (chroma444, chroma422) = (sps.chroma_format_idc == 3, sps.chroma_format_idc == 2);
    if sps.bit_depth == 8 {
        return match (chroma444, chroma422) {
            (true, _) if rgb => "gbrp",
            (true, _) if full => "yuvj444p",
            (true, _) => "yuv444p",
            (_, true) if full => "yuvj422p",
            (_, true) => "yuv422p",
            _ if full => "yuvj420p",
            _ => "yuv420p",
        }
        .to_owned();
    }
    let depth = sps.bit_depth;
    let base = match (chroma444, chroma422) {
        (true, _) if rgb => "gbrp",
        (true, _) => "yuv444p",
        (_, true) => "yuv422p",
        _ => "yuv420p",
    };
    format!("{base}{depth}le")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_and_formats() {
        let mut sps = Sps {
            profile_idc: 66,
            constraint_flags: 0b11_0000 >> 4 << 4,
            ..Sps::default()
        };
        sps.constraint_flags = 1 << 1;
        assert_eq!(profile_name(&sps), "Constrained Baseline");
        sps.profile_idc = 110;
        sps.constraint_flags = 1 << 3;
        assert_eq!(profile_name(&sps), "High 10 Intra");
        sps.profile_idc = 83;
        assert_eq!(profile_name(&sps), "83");
        let sps = Sps {
            chroma_format_idc: 1,
            bit_depth: 8,
            ..Sps::default()
        };
        assert_eq!(
            pixel_format(
                &sps,
                Colour {
                    range: Some(2),
                    ..Colour::default()
                }
            ),
            "yuvj420p"
        );
        let sps = Sps {
            chroma_format_idc: 2,
            bit_depth: 10,
            ..Sps::default()
        };
        assert_eq!(pixel_format(&sps, Colour::default()), "yuv422p10le");
    }
}
