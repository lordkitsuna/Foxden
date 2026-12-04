//! `apply`: a Matroska video track's codec-level fields. The container
//! part (display size, cropping, `FlagInterlaced`/`FieldOrder`, `Colour`)
//! follows `mkv_parse_video` and `mkv_parse_video_color`; codec headers
//! come from the codec's parser, fed `CodecPrivate` and the first frame.

use crate::DoviRecord;
use crate::SideData;
use crate::StreamInfo;
use crate::av1;
use crate::h264;
use crate::hevc;
use crate::matroska::matroska_track::ColourFields;
use crate::matroska::matroska_track::MatroskaTrack;
use crate::matroska::matroska_track::VideoFields;
use crate::mpeg_video;
use crate::mpeg_video::Parser;
use crate::rational::Rational;
use crate::video_params::Colour;
use crate::video_params::ContainerVideo;
use crate::video_params::FieldOrder;
use crate::video_params::VideoParams;
use crate::vp9;

/// `BlockAddIDType`s of Dolby Vision configuration records.
const DOVI_CONFIG: u64 = u64::from_be_bytes(*b"\0\0\0\0dvcC");
const DOVI_VIDEO_CONFIG: u64 = u64::from_be_bytes(*b"\0\0\0\0dvvC");
/// `DisplayUnit` 4 ("unknown") and above set no aspect ratio.
const DISPLAY_UNIT_UNKNOWN: u64 = 4;

/// Fills the codec-level fields of `stream` from `track` and its first
/// frame (`None` when not read).
pub fn apply(
    stream: &mut StreamInfo,
    track: &MatroskaTrack,
    first_frame: Option<&[u8]>,
    muxing_app: Option<&str>,
) {
    let mut container = container_video(&track.video, muxing_app);
    container.side_data.extend(
        track
            .block_additions
            .iter()
            .filter(|(kind, _)| matches!(*kind, DOVI_CONFIG | DOVI_VIDEO_CONFIG))
            .filter_map(|(_, record)| DoviRecord::side_data(record)),
    );
    let codec_id = track.codec_id.as_deref().unwrap_or_default();
    // Compressed or encrypted frames can't be parsed as they are.
    let first_frame = first_frame.filter(|_| !track.has_encodings);
    let params = if codec_id.starts_with("V_MPEG4/ISO/AVC") {
        h264::video_params(&track.codec_private, first_frame, container.colour)
    } else if codec_id.starts_with("V_MPEGH/ISO/HEVC") {
        hevc::video_params(&track.codec_private, first_frame)
    } else if codec_id.starts_with("V_AV1") {
        av1::video_params(&track.codec_private, first_frame)
    } else if codec_id.starts_with("V_VP9") {
        first_frame.and_then(|frame| vp9::video_params(frame, container.colour))
    } else {
        let first = first_frame.unwrap_or_default();
        // VfW tracks keep the codec's extradata after the bitmap header.
        let extradata = if codec_id == "V_MS/VFW/FOURCC" {
            track.codec_private.get(40..).unwrap_or_default()
        } else {
            &track.codec_private
        };
        match stream.codec_name.as_deref() {
            Some("mpeg4") => mpeg_video::mpeg4_params(extradata, first, container.colour),
            Some("mpeg1video" | "mpeg2video") => {
                mpeg_video::mpeg12_params(extradata, first, container.colour, Parser::Runs)
            }
            _ => None,
        }
    };
    let params = params.unwrap_or_else(|| VideoParams {
        colour: container.colour,
        ..VideoParams::default()
    });
    params.apply(stream, &container);
}

fn container_video(video: &VideoFields, muxing_app: Option<&str>) -> ContainerVideo {
    let [top, bottom, left, right] = video.crop;
    // ffmpeg rejects the file when the crop leaves nothing; ignore it here.
    let cropped = if left.saturating_add(right) < video.pixel_width
        && top.saturating_add(bottom) < video.pixel_height
    {
        (
            video.pixel_width - left - right,
            video.pixel_height - top - bottom,
        )
    } else {
        (video.pixel_width, video.pixel_height)
    };
    let mut container = ContainerVideo {
        sample_aspect_ratio: sample_aspect_ratio(video, cropped),
        colour: video.colour.map(colour).unwrap_or_default(),
        field_order: field_order(video, muxing_app),
        side_data: Vec::new(),
    };
    if cropped != (video.pixel_width, video.pixel_height) {
        let value = |crop: u64| Some(u32::try_from(crop).unwrap_or(u32::MAX));
        container.side_data.push(SideData {
            side_data_type: "Frame Cropping".to_owned(),
            crop_top: value(top),
            crop_bottom: value(bottom),
            crop_left: value(left),
            crop_right: value(right),
            ..SideData::default()
        });
    }
    container
}

/// The display size over the cropped size; stereo layouts that pack two
/// views side by side (or stacked) double that dimension.
fn sample_aspect_ratio(video: &VideoFields, (width, height): (u64, u64)) -> Option<Rational> {
    if video.display_unit >= DISPLAY_UNIT_UNKNOWN {
        return None;
    }
    let pixels = video.display_unit == 0;
    let display_width = video.display_width.or(pixels.then_some(width))?;
    let display_height = video.display_height.or(pixels.then_some(height))?;
    if display_width == 0 || display_height == 0 {
        return None;
    }
    let (width_mul, height_mul) = match video.stereo_mode.unwrap_or(0) {
        1 | 8 | 9 | 11 => (2, 1),
        2 | 3 | 6 | 7 => (1, 2),
        _ => (1, 1),
    };
    let num = height.checked_mul(display_width)?.checked_mul(width_mul)?;
    let den = width.checked_mul(display_height)?.checked_mul(height_mul)?;
    Some(Rational::reduced(
        i64::try_from(num).ok()?,
        i64::try_from(den).ok()?,
        i64::from(i32::MAX),
    ))
}

/// `Colour`: reserved values are skipped; range only when 1 or 2.
fn colour(fields: ColourFields) -> Colour {
    let value = |value: u64, reserved: &[u64]| {
        u32::try_from(value)
            .ok()
            .filter(|value| !reserved.contains(&u64::from(*value)) && *value != 2)
    };
    Colour {
        range: u32::try_from(fields.range)
            .ok()
            .filter(|range| (1..=2).contains(range)),
        primaries: value(fields.primaries, &[0, 3]),
        transfer: value(fields.transfer, &[0, 3]),
        matrix: value(fields.matrix, &[3]),
    }
}

/// `FlagInterlaced` and `FieldOrder` (`mkv_field_order`), with the
/// bt/tb swap of Lavf 57.36–57.51.
fn field_order(video: &VideoFields, muxing_app: Option<&str>) -> Option<FieldOrder> {
    match video.flag_interlaced {
        1 => {}
        2 => return Some(FieldOrder::Progressive),
        _ => return None,
    }
    let swapped = muxing_app
        .and_then(|app| app.strip_prefix("Lavf57."))
        .and_then(|rest| {
            let (minor, rest) = rest.split_once('.')?;
            let micro: String = rest.chars().take_while(char::is_ascii_digit).collect();
            Some((minor.parse::<u32>().ok()?, micro.parse::<u32>().ok()?))
        })
        .is_some_and(|(minor, micro)| (36..=51).contains(&minor) && micro >= 100);
    match video.field_order {
        0 => Some(FieldOrder::Progressive),
        1 => Some(FieldOrder::TopFirst),
        6 => Some(FieldOrder::BottomFirst),
        9 if swapped => Some(FieldOrder::BottomTop),
        9 => Some(FieldOrder::TopBottom),
        14 if swapped => Some(FieldOrder::TopBottom),
        14 => Some(FieldOrder::BottomTop),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video() -> VideoFields {
        VideoFields {
            pixel_width: 1920,
            pixel_height: 1080,
            field_order: 2,
            ..VideoFields::default()
        }
    }

    #[test]
    fn display_size_crop_and_stereo_set_the_ratio() {
        let mut fields = video();
        assert_eq!(
            sample_aspect_ratio(&fields, (1920, 1080)),
            Some(Rational { num: 1, den: 1 }),
            "the display size defaults to the cropped size"
        );
        fields.display_width = Some(1440);
        fields.display_height = Some(1080);
        assert_eq!(
            sample_aspect_ratio(&fields, (1920, 1080)),
            Some(Rational { num: 3, den: 4 })
        );
        for side_by_side in [1, 8, 9, 11] {
            fields.stereo_mode = Some(side_by_side);
            assert_eq!(
                sample_aspect_ratio(&fields, (1920, 1080)),
                Some(Rational { num: 3, den: 2 })
            );
        }
        fields.stereo_mode = Some(3);
        assert_eq!(
            sample_aspect_ratio(&fields, (1920, 1080)),
            Some(Rational { num: 3, den: 8 })
        );
        fields.display_unit = 4;
        assert_eq!(sample_aspect_ratio(&fields, (1920, 1080)), None);
        let mut cropped = video();
        cropped.crop = [0, 8, 0, 0];
        let container = container_video(&cropped, None);
        assert_eq!(container.side_data[0].crop_bottom, Some(8));
        assert_eq!(
            container.sample_aspect_ratio,
            Some(Rational { num: 1, den: 1 })
        );
    }

    #[test]
    fn interlacing_and_the_old_muxer_swap() {
        let mut fields = video();
        assert_eq!(field_order(&fields, None), None);
        fields.flag_interlaced = 2;
        assert_eq!(field_order(&fields, None), Some(FieldOrder::Progressive));
        fields.flag_interlaced = 1;
        fields.field_order = 9;
        assert_eq!(field_order(&fields, None), Some(FieldOrder::TopBottom));
        assert_eq!(
            field_order(&fields, Some("Lavf57.41.100")),
            Some(FieldOrder::BottomTop)
        );
        assert_eq!(
            field_order(&fields, Some("Lavf57.52.100")),
            Some(FieldOrder::TopBottom)
        );
    }

    #[test]
    fn reserved_colour_values_are_skipped() {
        let colour = colour(ColourFields {
            matrix: 3,
            range: 3,
            transfer: 16,
            primaries: 9,
        });
        assert_eq!(
            colour,
            Colour {
                range: None,
                primaries: Some(9),
                transfer: Some(16),
                matrix: None,
            }
        );
    }
}
