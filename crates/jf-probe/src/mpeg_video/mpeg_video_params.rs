//! `mpeg12_params` and `mpeg4_params`: MPEG-1/2 and MPEG-4 part 2 codec
//! fields. Nothing is known before decoding, so ffmpeg decodes the first
//! picture after the extradata (`mpeg_decode_postinit`; the MPEG-4 decoder
//! through `ff_mpeg4_decode_picture_header`).

use crate::SideData;
use crate::mpeg_video::mpeg4_headers::Mpeg4Headers;
use crate::mpeg_video::mpeg12_headers::Mpeg12Headers;
use crate::rational::Rational;
use crate::video_params;
use crate::video_params::Colour;
use crate::video_params::VideoParams;

/// `ff_mpeg1_aspect`: the pixel aspect (height over width) by index.
const MPEG1_ASPECT: [f64; 16] = [
    0.0, 1.0, 0.6735, 0.7031, 0.7615, 0.8055, 0.8437, 0.8935, 0.9157, 0.9815, 1.0255, 1.0695,
    1.0950, 1.1575, 1.2015, 0.0,
];

/// Whether ffmpeg runs its MPEG video parser on the stream (Matroska and
/// MPEG-1 in MP4 do, MPEG-2 in MP4 does not).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parser {
    Runs,
    Absent,
}

/// The fields for an MPEG-1/2 stream. With the parser running, its
/// first-packet field order fills one the container left unknown.
#[must_use]
pub fn mpeg12_params(
    extradata: &[u8],
    first_packet: &[u8],
    container: Colour,
    parser: Parser,
) -> Option<VideoParams> {
    let parsed = parser == Parser::Runs;
    let headers = Mpeg12Headers::read(extradata, first_packet)?;
    let profile = headers
        .profile_level
        .map(|(profile, _)| mpeg2_profile_name(profile));
    let pix_fmt = match headers.chroma_format {
        2 => "yuv422p",
        3 => "yuv444p",
        _ => "yuv420p",
    };
    let mut colour = Colour {
        // The decoder starts out limited range.
        range: Some(1),
        ..container
    };
    if let Some((primaries, transfer, matrix)) = headers.colour_description {
        let named = Colour::named(primaries, transfer, matrix);
        (colour.primaries, colour.transfer, colour.matrix) =
            (named.primaries, named.transfer, named.matrix);
    }
    let mut side_data = Vec::new();
    let max_bit_rate = headers.max_bit_rate();
    if headers.buffer_size > 0 || max_bit_rate > 0 {
        side_data.push(cpb_properties(max_bit_rate, headers.buffer_size));
    }
    Some(VideoParams {
        profile,
        level: headers
            .profile_level
            .and_then(|(_, level)| i32::try_from(level).ok()),
        pix_fmt: Some(pix_fmt.to_owned()),
        refs: Some(1),
        sample_aspect_ratio: Some(mpeg12_aspect(&headers)),
        colour,
        field_order: headers.field_order.filter(|_| parsed),
        size: Some((headers.width, headers.height)),
        bit_rate: headers.stream_bit_rate(parsed),
        side_data,
        ..VideoParams::default()
    })
}

/// The fields for an MPEG-4 part 2 stream.
#[must_use]
pub fn mpeg4_params(
    extradata: &[u8],
    first_packet: &[u8],
    container: Colour,
) -> Option<VideoParams> {
    let headers = Mpeg4Headers::read(extradata, first_packet)?;
    let mut colour = container;
    if let Some(range) = headers.range {
        colour.range = Some(range);
    }
    if let Some((primaries, transfer, matrix)) = headers.colour_description {
        let named = Colour::named(primaries, transfer, matrix);
        (colour.primaries, colour.transfer, colour.matrix) =
            (named.primaries, named.transfer, named.matrix);
    }
    Some(VideoParams {
        profile: headers
            .profile_level
            .map(|(profile, _)| mpeg4_profile_name(profile)),
        level: headers
            .profile_level
            .and_then(|(_, level)| i32::try_from(level).ok()),
        pix_fmt: Some("yuv420p".to_owned()),
        refs: Some(1),
        sample_aspect_ratio: headers.sample_aspect_ratio,
        colour,
        size: headers.size,
        ..VideoParams::default()
    })
}

/// `mpeg_decode_postinit`'s aspect ratio, then `av_image_check_sar`.
fn mpeg12_aspect(headers: &Mpeg12Headers) -> Rational {
    let (width, height) = (i64::from(headers.width), i64::from(headers.height));
    let info = usize::try_from(headers.aspect_ratio_info).unwrap_or(0);
    let max = i64::from(i32::MAX);
    let ratio = if headers.profile_level.is_none() {
        let inverse = video_params::double_to_rational(MPEG1_ASPECT[info.min(15)], 255);
        Rational {
            num: inverse.den,
            den: inverse.num,
        }
    } else {
        let aspect = mpeg2_aspect(info);
        if info > 1 {
            let (pan_width, pan_height) =
                (i64::from(headers.pan_scan.0), i64::from(headers.pan_scan.1));
            let pan_valid = pan_width != 0 && pan_height != 0;
            let dar = pan_valid.then(|| {
                Rational::reduced(
                    aspect.num * pan_height * width,
                    aspect.den * pan_width * height,
                    max,
                )
            });
            let standard = dar.is_some_and(|dar| {
                dar == Rational { num: 4, den: 3 } || dar == Rational { num: 16, den: 9 }
            });
            if standard {
                Rational::reduced(aspect.num * pan_height, aspect.den * pan_width, max)
            } else {
                Rational::reduced(aspect.num * height, aspect.den * width, max)
            }
        } else {
            aspect
        }
    };
    if sample_aspect_ratio_valid(headers.width, headers.height, ratio) {
        ratio
    } else {
        Rational { num: 0, den: 1 }
    }
}

/// `ff_mpeg2_aspect`.
fn mpeg2_aspect(info: usize) -> Rational {
    let (num, den) = match info {
        1 => (1, 1),
        2 => (4, 3),
        3 => (16, 9),
        4 => (221, 100),
        _ => (0, 1),
    };
    Rational { num, den }
}

/// `av_image_check_sar`.
fn sample_aspect_ratio_valid(width: u32, height: u32, ratio: Rational) -> bool {
    if ratio.den <= 0 || ratio.num < 0 {
        return false;
    }
    if ratio.num == 0 || ratio.num == ratio.den {
        return true;
    }
    let scaled = if ratio.num < ratio.den {
        i64::from(width) * ratio.num / ratio.den
    } else {
        i64::from(height) * ratio.den / ratio.num
    };
    scaled > 0
}

/// "CPB properties", which `avformat_find_stream_info` adds from the
/// decoder's buffer size and maximum rate.
fn cpb_properties(max_bit_rate: u64, buffer_size: u64) -> SideData {
    SideData {
        side_data_type: "CPB properties".to_owned(),
        cpb: Some(crate::CpbProperties {
            max_bitrate: i64::try_from(max_bit_rate).unwrap_or(i64::MAX),
            min_bitrate: 0,
            avg_bitrate: 0,
            buffer_size: i64::try_from(buffer_size).unwrap_or(i64::MAX),
            vbv_delay: -1,
        }),
        ..SideData::default()
    }
}

/// `ff_mpeg2_video_profiles`, or the number.
fn mpeg2_profile_name(profile: u32) -> String {
    match profile {
        0 => "4:2:2".to_owned(),
        1 => "High".to_owned(),
        2 => "Spatially Scalable".to_owned(),
        3 => "SNR Scalable".to_owned(),
        4 => "Main".to_owned(),
        5 => "Simple".to_owned(),
        other => other.to_string(),
    }
}

/// `ff_mpeg4_video_profiles`.
fn mpeg4_profile_name(profile: u32) -> String {
    const NAMES: [&str; 16] = [
        "Simple Profile",
        "Simple Scalable Profile",
        "Core Profile",
        "Main Profile",
        "N-bit Profile",
        "Scalable Texture Profile",
        "Simple Face Animation Profile",
        "Basic Animated Texture Profile",
        "Hybrid Profile",
        "Advanced Real Time Simple Profile",
        "Core Scalable Profile",
        "Advanced Coding Efficiency Profile",
        "Advanced Core Profile",
        "Advanced Scalable Texture Profile",
        "Simple Studio Profile",
        "Advanced Simple Profile",
    ];
    usize::try_from(profile)
        .ok()
        .and_then(|index| NAMES.get(index))
        .map_or_else(|| profile.to_string(), |name| (*name).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mpeg2_and_mpeg1_aspect_ratios() {
        let dvd = Mpeg12Headers {
            width: 720,
            height: 480,
            aspect_ratio_info: 2,
            profile_level: Some((4, 8)),
            ..Mpeg12Headers::default()
        };
        assert_eq!(mpeg12_aspect(&dvd), Rational { num: 8, den: 9 });
        let square = Mpeg12Headers {
            aspect_ratio_info: 1,
            ..dvd
        };
        assert_eq!(mpeg12_aspect(&square), Rational { num: 1, den: 1 });
        let mpeg1 = Mpeg12Headers {
            width: 352,
            height: 240,
            aspect_ratio_info: 1,
            ..Mpeg12Headers::default()
        };
        assert_eq!(mpeg12_aspect(&mpeg1), Rational { num: 1, den: 1 });
        let forbidden = Mpeg12Headers {
            aspect_ratio_info: 15,
            ..mpeg1
        };
        assert_eq!(
            mpeg12_aspect(&forbidden),
            Rational { num: 0, den: 1 },
            "1/0 is not a valid ratio"
        );
        assert_eq!(mpeg2_profile_name(0), "4:2:2");
        assert_eq!(mpeg4_profile_name(15), "Advanced Simple Profile");
    }
}
