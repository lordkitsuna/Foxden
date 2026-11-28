//! `video_params`: an HEVC stream's codec fields as ffmpeg's decoder
//! exports them when it opens (`hevc_decode_extradata`,
//! `export_stream_params`). No parser runs for HEVC in MP4 or Matroska,
//! and the decoder overwrites the container's colour.

use crate::bit_reader::unescape_nal;
use crate::common_vui::CommonVui;
use crate::hevc::hevc_config::HevcConfig;
use crate::hevc::hevc_sps::Sps;
use crate::rational::Rational;
use crate::video_params;
use crate::video_params::Colour;
use crate::video_params::VideoParams;

/// NAL unit types.
const VPS: u8 = 32;
const SPS: u8 = 33;
const SEI_PREFIX: u8 = 39;
/// `SEI_TYPE_ALTERNATIVE_TRANSFER_CHARACTERISTICS`.
const ALTERNATIVE_TRANSFER: u32 = 147;
/// `AVCOL_TRC_UNSPECIFIED`.
const TRANSFER_UNSPECIFIED: u32 = 2;

/// The fields for a stream with `extradata` (`hvcC` or Annex B); the first
/// sample's parameter sets stand in when the extradata has none. `None`
/// when no SPS can be read.
#[must_use]
pub fn video_params(extradata: &[u8], first_sample: Option<&[u8]>) -> Option<VideoParams> {
    let config = HevcConfig::parse(extradata);
    let units: Vec<&[u8]> = config.nal_units.iter().map(Vec::as_slice).collect();
    let mut sets = ParameterSets::read(&units);
    if sets.first().is_none()
        && let Some(sample) = first_sample
    {
        sets = ParameterSets::read(&config.sample_units(sample));
    }
    let sps = sets.first()?;
    let colour = decoder_colour(sps.vui, sets.alternative_transfer);
    Some(VideoParams {
        profile: Some(profile_name(sps.profile_idc)),
        level: i32::try_from(sps.level_idc).ok(),
        pix_fmt: Some(pixel_format(sps, colour)),
        // ffprobe's own decoder context keeps the default.
        refs: Some(1),
        sample_aspect_ratio: sps
            .vui
            .map_or(Some(Rational { num: 0, den: 1 }), |vui| vui.sar),
        colour,
        size: Some(sps.output_size()),
        ..VideoParams::default()
    })
}

/// `export_stream_params` and `export_stream_params_from_sei`: limited
/// range without a signal type, the described colour or unspecified, then
/// a named alternative transfer over the VUI's.
fn decoder_colour(vui: Option<CommonVui>, alternative_transfer: Option<u32>) -> Colour {
    let mut colour = vui.unwrap_or_default().colour();
    colour.range.get_or_insert(1);
    if let Some(transfer) = alternative_transfer.filter(|transfer| {
        *transfer != TRANSFER_UNSPECIFIED && video_params::transfer_name(*transfer).is_some()
    }) {
        colour.transfer = Some(transfer);
    }
    colour
}

/// The parameter sets and SEI values of a run of NAL units.
#[derive(Debug, Default)]
struct ParameterSets {
    vps_ids: Vec<u32>,
    /// By id; a later SPS with the same id replaces the earlier one.
    sps_list: Vec<Sps>,
    alternative_transfer: Option<u32>,
}

impl ParameterSets {
    fn read(units: &[&[u8]]) -> Self {
        let mut sets = Self::default();
        for unit in units {
            let Some(&header) = unit.first() else {
                continue;
            };
            match (header >> 1) & 0x3F {
                VPS => {
                    if let Some(&byte) = unit.get(2) {
                        sets.vps_ids.push(u32::from(byte >> 4));
                    }
                }
                SPS => {
                    if let Some(sps) =
                        Sps::parse(unit).filter(|sps| sets.vps_ids.contains(&sps.vps_id))
                    {
                        sets.sps_list.retain(|known| known.id != sps.id);
                        sets.sps_list.push(sps);
                    }
                }
                SEI_PREFIX => {
                    if let Some(transfer) = alternative_transfer(unit) {
                        sets.alternative_transfer = Some(transfer);
                    }
                }
                _ => {}
            }
        }
        sets
    }

    /// The SPS with the lowest id: the one the decoder exports first.
    fn first(&self) -> Option<&Sps> {
        self.sps_list.iter().min_by_key(|sps| sps.id)
    }
}

/// The preferred transfer in a prefix SEI's
/// alternative-transfer-characteristics message.
fn alternative_transfer(unit: &[u8]) -> Option<u32> {
    let payload = unescape_nal(unit.get(2..)?);
    let mut at = 0;
    let mut found = None;
    // Messages until the RBSP trailing bits.
    while at < payload.len() && payload[at..] != [0x80] {
        let mut read_value = || {
            let mut value = 0_u32;
            loop {
                let byte = *payload.get(at)?;
                at += 1;
                value = value.checked_add(u32::from(byte))?;
                if byte != 0xFF {
                    return Some(value);
                }
            }
        };
        let kind = read_value()?;
        let size = usize::try_from(read_value()?).ok()?;
        let body = payload.get(at..at + size)?;
        if kind == ALTERNATIVE_TRANSFER {
            found = Some(u32::from(*body.first()?));
        }
        at += size;
    }
    found
}

/// `ff_hevc_profiles`, or the number.
fn profile_name(profile_idc: u32) -> String {
    match profile_idc {
        1 => "Main".to_owned(),
        2 => "Main 10".to_owned(),
        3 => "Main Still Picture".to_owned(),
        4 => "Rext".to_owned(),
        6 => "Multiview Main".to_owned(),
        9 => "Scc".to_owned(),
        other => other.to_string(),
    }
}

/// `map_pixel_format`, then the VUI's full range (8-bit 4:2:0 only) and
/// RGB matrix (4:4:4).
fn pixel_format(sps: &Sps, colour: Colour) -> String {
    let full = sps
        .vui
        .is_some_and(|vui| vui.video_signal_type && vui.full_range);
    let rgb = colour.matrix == Some(0);
    let depth = match sps.bit_depth {
        8 => String::new(),
        depth => format!("{depth}le"),
    };
    match sps.chroma_format_idc {
        0 if depth.is_empty() => "gray".to_owned(),
        0 => format!("gray{depth}"),
        1 if full && depth.is_empty() => "yuvj420p".to_owned(),
        1 => format!("yuv420p{depth}"),
        2 => format!("yuv422p{depth}"),
        _ if rgb && sps.bit_depth != 9 => format!("gbrp{depth}"),
        _ => format!("yuv444p{depth}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_colour_defaults_and_alternative_transfer() {
        assert_eq!(
            decoder_colour(None, None),
            Colour {
                range: Some(1),
                ..Colour::default()
            },
            "no VUI: limited range, the rest unspecified"
        );
        let hlg = CommonVui {
            video_signal_type: true,
            colour_description: Some((9, 14, 9)),
            ..CommonVui::default()
        };
        assert_eq!(decoder_colour(Some(hlg), Some(18)).transfer, Some(18));
        assert_eq!(
            decoder_colour(Some(hlg), Some(2)).transfer,
            Some(14),
            "unspecified is ignored"
        );
        assert_eq!(
            decoder_colour(Some(hlg), Some(200)).transfer,
            Some(14),
            "unnamed too"
        );
    }

    #[test]
    fn pixel_formats() {
        let mut sps = Sps {
            chroma_format_idc: 1,
            bit_depth: 8,
            ..Sps::default()
        };
        assert_eq!(pixel_format(&sps, Colour::default()), "yuv420p");
        sps.vui = Some(CommonVui {
            video_signal_type: true,
            full_range: true,
            ..CommonVui::default()
        });
        assert_eq!(pixel_format(&sps, Colour::default()), "yuvj420p");
        sps.bit_depth = 10;
        assert_eq!(
            pixel_format(&sps, Colour::default()),
            "yuv420p10le",
            "yuvj is 8-bit only"
        );
        sps.chroma_format_idc = 3;
        let rgb = Colour {
            matrix: Some(0),
            ..Colour::default()
        };
        assert_eq!(pixel_format(&sps, rgb), "gbrp10le");
        sps.chroma_format_idc = 0;
        assert_eq!(pixel_format(&sps, rgb), "gray10le");
    }

    #[test]
    fn alternative_transfer_message() {
        // Header, a mastering display message (type 137, 24 bytes), then
        // alternative transfer (147) = 18, trailing bits.
        let mut unit = vec![SEI_PREFIX << 1, 1, 137, 24];
        unit.extend([1_u8; 24]);
        unit.extend([147, 1, 18, 0x80]);
        assert_eq!(alternative_transfer(&unit), Some(18));
        assert_eq!(profile_name(2), "Main 10");
        assert_eq!(profile_name(7), "7");
    }
}
