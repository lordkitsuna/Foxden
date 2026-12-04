//! `apply`: an MP4 video track's codec-level fields. The container part
//! (`colr`, `pasp`, `fiel`, the display matrix and track size) follows
//! `mov.c`; codec headers come from the codec's parser.

use std::io::Read;
use std::io::Seek;

use crate::DoviRecord;
use crate::ProbeError;
use crate::StreamInfo;
use crate::av1;
use crate::byte_cursor;
use crate::h264;
use crate::hevc;
use crate::mp4::mp4_probe::IDENTITY;
use crate::mp4::sample_entry::SampleEntry;
use crate::mp4::track::Track;
use crate::mpeg_video;
use crate::mpeg_video::Parser;
use crate::rational::Rational;
use crate::video_params;
use crate::video_params::Colour;
use crate::video_params::ContainerVideo;
use crate::video_params::FieldOrder;
use crate::video_params::VideoParams;
use crate::vp9;

/// The most of a first sample read for its headers.
const FIRST_SAMPLE_LIMIT: u32 = 4 * 1024 * 1024;

/// Fills the codec-level fields of `stream` (a video track).
///
/// # Errors
/// Reading the first sample fails.
pub fn apply<R: Read + Seek>(
    reader: &mut R,
    stream: &mut StreamInfo,
    track: &Track,
    movie_matrix: [i32; 9],
) -> Result<(), ProbeError> {
    let Some(entry) = &track.entry else {
        return Ok(());
    };
    let container = container_video(stream, track, entry, movie_matrix);
    let parsed = matches!(
        &entry.fourcc,
        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" | b"av01" | b"vp09" | b"mp4v"
    );
    let first = match track.first_sample.filter(|_| parsed) {
        Some((offset, size)) => Some(byte_cursor::read_at(
            reader,
            offset,
            u64::from(size.min(FIRST_SAMPLE_LIMIT)),
        )?),
        None => None,
    };
    let params = match &entry.fourcc {
        b"avc1" | b"avc3" => entry
            .config_box(b"avcC")
            .and_then(|avcc| h264::video_params(avcc, first.as_deref(), container.colour)),
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => hevc::video_params(
            entry.config_box(b"hvcC").unwrap_or_default(),
            first.as_deref(),
        ),
        b"av01" => av1::video_params(
            entry.config_box(b"av1C").unwrap_or_default(),
            first.as_deref(),
        ),
        b"vp09" => first
            .as_deref()
            .and_then(|first| vp9::video_params(first, container.colour)),
        b"mp4v" => {
            let extradata = entry.specific_info().unwrap_or_default();
            let first = first.as_deref().unwrap_or_default();
            match stream.codec_name.as_deref() {
                Some("mpeg4") => mpeg_video::mpeg4_params(extradata, first, container.colour),
                // ffmpeg's MP4 reader parses MPEG-1 video, not MPEG-2.
                Some("mpeg1video") => {
                    mpeg_video::mpeg12_params(extradata, first, container.colour, Parser::Runs)
                }
                Some("mpeg2video") => {
                    mpeg_video::mpeg12_params(extradata, first, container.colour, Parser::Absent)
                }
                _ => None,
            }
        }
        _ => None,
    };
    let params = params.unwrap_or_else(|| VideoParams {
        colour: container.colour,
        ..VideoParams::default()
    });
    params.apply(stream, &container);
    Ok(())
}

fn container_video(
    stream: &StreamInfo,
    track: &Track,
    entry: &SampleEntry,
    movie_matrix: [i32; 9],
) -> ContainerVideo {
    let matrix = combined_matrix(track.matrix, movie_matrix);
    let mut container = ContainerVideo {
        colour: container_colour(entry),
        field_order: entry.config_box(b"fiel").and_then(field_order),
        ..ContainerVideo::default()
    };
    // Dolby Vision records come with the sample entry, before the
    // matrix (added when the header is done).
    container.side_data.extend(
        entry
            .config
            .iter()
            .filter(|(kind, _)| matches!(kind, b"dvcC" | b"dvvC" | b"dvwC"))
            .filter_map(|(_, record)| DoviRecord::side_data(record)),
    );
    if matrix != IDENTITY {
        container
            .side_data
            .push(video_params::display_matrix(matrix));
    }
    container.sample_aspect_ratio =
        sample_aspect_ratio(stream, track, entry, (matrix != IDENTITY).then_some(matrix));
    container
}

/// The track matrix times the movie matrix, as `mov_read_tkhd` does.
fn combined_matrix(track: [i32; 9], movie: [i32; 9]) -> [i32; 9] {
    let shifts = [16, 16, 30];
    let mut result = [0_i32; 9];
    for row in 0..3 {
        for column in 0..3 {
            let sum: i64 = (0..3)
                .map(|inner| {
                    (i64::from(track[row * 3 + inner]) * i64::from(movie[inner * 3 + column]))
                        >> shifts[inner]
                })
                .sum();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "ffmpeg stores the result in an int"
            )]
            let sum = sum as i32;
            result[row * 3 + column] = sum;
        }
    }
    result
}

/// The stream's sample aspect ratio: from a scaling display matrix, then
/// `pasp`, else from a track size that differs from the coded size.
fn sample_aspect_ratio(
    stream: &StreamInfo,
    track: &Track,
    entry: &SampleEntry,
    matrix: Option<[i32; 9]>,
) -> Option<Rational> {
    let (track_width, track_height) = track.track_size;
    let mut ratio = None;
    if let Some(matrix) = matrix.filter(|_| track_width != 0 && track_height != 0) {
        let scale = |column: usize| f64::from(matrix[column]).hypot(f64::from(matrix[3 + column]));
        let (horizontal, vertical) = (scale(0), scale(1));
        let limit = f64::from(1_u32 << 24);
        if horizontal > 1.0
            && vertical > 1.0
            && horizontal < limit
            && vertical < limit
            && (horizontal / vertical - 1.0).abs() > 0.01
        {
            ratio = Some(video_params::double_to_rational(
                horizontal / vertical,
                i64::from(i32::MAX),
            ));
        }
    }
    if let Some(pasp) = entry.config_box(b"pasp") {
        let mut cursor = crate::ByteCursor::new(pasp);
        if let (Ok(horizontal), Ok(vertical)) = (cursor.i32(), cursor.i32())
            && horizontal != 0
            && vertical != 0
        {
            ratio = Some(Rational::reduced(
                i64::from(horizontal),
                i64::from(vertical),
                i64::from(i32::MAX),
            ));
        }
    }
    let (width, height) = (
        i64::from(stream.width.unwrap_or(0)),
        i64::from(stream.height.unwrap_or(0)),
    );
    let (shown_width, shown_height) = (i64::from(track_width >> 16), i64::from(track_height >> 16));
    if ratio.is_none_or(|ratio| ratio.num == 0)
        && width != 0
        && height != 0
        && shown_width != 0
        && shown_height != 0
        && (width != shown_width || height != shown_height)
    {
        ratio = Some(Rational::reduced(
            height * shown_width,
            width * shown_height,
            i64::from(i32::MAX),
        ));
    }
    ratio
}

/// `colr` and `vpcC`, in box order: each sets the fields it has.
fn container_colour(entry: &SampleEntry) -> Colour {
    entry
        .config
        .iter()
        .fold(Colour::default(), |found, (kind, payload)| match kind {
            b"colr" => found.overridden_by(colour(payload)),
            b"vpcC" => found.overridden_by(vp_codec_colour(payload)),
            _ => found,
        })
}

/// `vpcC` version 1: range, primaries, transfer and matrix
/// (`mov_read_vpcc`); unnamed values are unspecified.
fn vp_codec_colour(vpcc: &[u8]) -> Colour {
    let &[
        1,
        _,
        _,
        _,
        _,
        _,
        depth_and_range,
        primaries,
        transfer,
        matrix,
        0,
        0,
        ..,
    ] = vpcc
    else {
        return Colour::default();
    };
    Colour {
        range: Some(if depth_and_range & 1 == 1 { 2 } else { 1 }),
        ..Colour::named(primaries.into(), transfer.into(), matrix.into())
    }
}

/// `colr`: `nclx` (with range) or `nclc`; ICC profiles are not colour
/// fields.
fn colour(colr: &[u8]) -> Colour {
    let kind = colr.get(..4).unwrap_or_default();
    if kind != b"nclx" && kind != b"nclc" {
        return Colour::default();
    }
    let word = |at: usize| {
        colr.get(at..at + 2).map_or(2, |bytes| {
            u32::from(u16::from_be_bytes([bytes[0], bytes[1]]))
        })
    };
    let mut colour = Colour::named(word(4), word(6), word(8));
    if kind == b"nclx" {
        colour.range = Some(if colr.get(10).is_some_and(|byte| byte >> 7 == 1) {
            2
        } else {
            1
        });
    }
    colour
}

/// `fiel`: progressive, or the field order of interlaced video.
fn field_order(fiel: &[u8]) -> Option<FieldOrder> {
    let value = u16::from_be_bytes([*fiel.first()?, *fiel.get(1)?]);
    match (value >> 8, value & 0xFF) {
        (1, _) => Some(FieldOrder::Progressive),
        (2, 0x01) => Some(FieldOrder::TopFirst),
        (2, 0x06) => Some(FieldOrder::BottomFirst),
        (2, 0x09) => Some(FieldOrder::TopBottom),
        (2, 0x0E) => Some(FieldOrder::BottomTop),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vp_codec_configuration_colour() {
        // Version 1, flags, profile, level, 10-bit 4:2:0 full range,
        // BT.2020, PQ, BT.2020 non-constant, no initialisation data.
        let vpcc = [1, 0, 0, 0, 2, 31, 0b1010_0011, 9, 16, 9, 0, 0];
        assert_eq!(
            vp_codec_colour(&vpcc),
            Colour {
                range: Some(2),
                primaries: Some(9),
                transfer: Some(16),
                matrix: Some(9),
            }
        );
        assert_eq!(vp_codec_colour(&[0; 12]), Colour::default(), "version 0");
    }
}
