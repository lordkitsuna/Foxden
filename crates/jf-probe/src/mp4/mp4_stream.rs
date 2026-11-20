//! `stream_info`: one MP4 track as an ffprobe stream.

use std::collections::BTreeMap;

use crate::CodecName;
use crate::Disposition;
use crate::StreamInfo;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::mp4::boxes;
use crate::mp4::metadata;
use crate::mp4::sample_entry::EntryFields;
use crate::mp4::timing;
use crate::mp4::track::Track;
use crate::probe_result;
use crate::rational::Rational;

/// The stream type ffmpeg gives a handler; chapter tracks become data.
fn codec_type(track: &Track, is_chapter_track: bool) -> &'static str {
    if is_chapter_track {
        return "data";
    }
    match &track.handler {
        b"vide" => "video",
        b"soun" => "audio",
        b"sbtl" | b"subt" | b"text" | b"clcp" => "subtitle",
        _ => "data",
    }
}

fn codec(track: &Track, is_chapter_track: bool) -> Option<CodecName> {
    if is_chapter_track {
        return Some(codec_names::BIN_DATA);
    }
    let entry = track.entry.as_ref()?;
    match &entry.fourcc {
        b"mp4a" | b"mp4v" | b"mp4s" => entry.object_type().and_then(codec_names::mp4_object_type),
        fourcc => codec_names::mp4_sample_entry(*fourcc),
    }
}

/// The stream for track `index`.
#[must_use]
pub fn stream_info(
    index: usize,
    track: &Track,
    movie_timescale: u32,
    is_chapter_track: bool,
) -> StreamInfo {
    let kind = codec_type(track, is_chapter_track);
    let codec = codec(track, is_chapter_track);
    let timescale = i64::from(track.timescale.max(1));
    let timing = timing::timing(track, movie_timescale);
    let mut stream = StreamInfo {
        index,
        codec_name: codec.map(|codec| codec.name.to_owned()),
        codec_long_name: codec.map(|codec| codec.long_name.to_owned()),
        codec_type: Some(kind.to_owned()),
        id: Some(format!("0x{:x}", track.track_id)),
        time_base: Some(format!("1/{timescale}")),
        start_pts: Some(timing.start_pts),
        start_time: Some(probe_result::seconds_text(timing.start_pts, 1, timescale)),
        duration_ts: Some(timing.duration_ts),
        duration: Some(probe_result::seconds_text(timing.duration_ts, 1, timescale)),
        nb_frames: Some(track.sample_count.to_string()),
        disposition: Disposition {
            default: u8::from(track.enabled),
            ..Disposition::default()
        },
        ..StreamInfo::default()
    };
    (stream.r_frame_rate, stream.avg_frame_rate) = frame_rates(track, kind == "video");
    if track.media_duration > 0 {
        // `mov_build_index`: integer division over the mdhd duration.
        let bits = u128::from(track.sample_bytes) * 8 * u128::from(track.timescale);
        stream.bit_rate = Some((bits / u128::from(track.media_duration)).to_string());
    }
    let mut tags = BTreeMap::new();
    entry_fields(&mut stream, track, &mut tags);
    if let Some(created) = track.creation_time.and_then(metadata::creation_time) {
        tags.insert("creation_time".to_owned(), created);
    }
    if let Some(language) = &track.language {
        tags.insert("language".to_owned(), language.clone());
    }
    if let Some(name) = &track.handler_name {
        tags.insert("handler_name".to_owned(), name.clone());
    }
    stream.tags = tags;
    stream
}

/// Codec tag, dimensions, audio format and vendor from the sample entry.
fn entry_fields(stream: &mut StreamInfo, track: &Track, tags: &mut BTreeMap<String, String>) {
    if let Some(entry) = &track.entry {
        stream.codec_tag_string = Some(boxes::fourcc_text(entry.fourcc));
        stream.codec_tag = Some(CodecTag::from_fourcc(entry.fourcc).hex());
        match &entry.fields {
            EntryFields::Visual {
                width,
                height,
                vendor,
                compressor,
            } => {
                stream.width = Some(u32::from(*width));
                stream.height = Some(u32::from(*height));
                tags.insert("vendor_id".to_owned(), boxes::fourcc_text(*vendor));
                if let Some(compressor) = compressor {
                    tags.insert("encoder".to_owned(), compressor.clone());
                }
            }
            EntryFields::Audio {
                channels,
                sample_rate,
                vendor,
            } => {
                stream.channels = Some(*channels);
                stream.sample_rate = Some(sample_rate.to_string());
                tags.insert("vendor_id".to_owned(), boxes::fourcc_text(*vendor));
            }
            EntryFields::Other => {}
        }
    }
}

/// `r_frame_rate` and `avg_frame_rate`: for video, the average over all
/// samples, and the first delta's rate when the deltas are constant (or
/// only the last differs); "0/0" otherwise.
fn frame_rates(track: &Track, is_video: bool) -> (Option<String>, Option<String>) {
    let unknown = || Some("0/0".to_owned());
    let total = timing::decode_duration(track);
    if !is_video || track.sample_count == 0 || total == 0 {
        return (unknown(), unknown());
    }
    let samples = i64::try_from(track.sample_count).unwrap_or(i64::MAX);
    let average = Rational::exact(i64::from(track.timescale) * samples, total).to_string();
    let constant = match track.deltas.as_slice() {
        [only] => Some(only.delta),
        [first, last] if last.count == 1 => Some(first.delta),
        _ => None,
    };
    let real = constant.filter(|delta| *delta > 0).map_or_else(
        || average.clone(),
        |delta| Rational::exact(i64::from(track.timescale), i64::from(delta)).to_string(),
    );
    (Some(real), Some(average))
}
