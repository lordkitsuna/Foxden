//! The native probe against ffprobe's own output for each fixture in
//! `testdata/media` (made by `scripts/gen-probe-fixtures.sh`).
//!
//! Fields that come from codec bitstreams (profile, level, pixel format,
//! channel layout, ...) are P5.4 and not compared yet; neither are the few
//! values ffmpeg takes from them listed in `BITSTREAM_GAPS`.

use std::path::Path;
use std::path::PathBuf;

use serde_json::Value;

/// Stream fields the container alone decides.
const STREAM_FIELDS: &[&str] = &[
    "index",
    "codec_name",
    "codec_long_name",
    "codec_type",
    "codec_tag_string",
    "codec_tag",
    "width",
    "height",
    "sample_rate",
    "channels",
    "id",
    "r_frame_rate",
    "avg_frame_rate",
    "time_base",
    "start_pts",
    "start_time",
    "duration_ts",
    "duration",
    "bit_rate",
    "nb_frames",
    "disposition",
    "tags",
];

/// Codec-level fields compared per codec once P5.4 covers it: the ones
/// Jellyfin's normalizer reads.
const CODEC_FIELDS: &[(&str, &[&str])] = &[
    ("h264", VIDEO_FIELDS),
    ("hevc", VIDEO_FIELDS),
    ("av1", VIDEO_FIELDS),
    ("vp9", VIDEO_FIELDS),
    ("mpeg1video", VIDEO_FIELDS),
    ("mpeg2video", VIDEO_FIELDS),
    ("mpeg4", VIDEO_FIELDS),
    ("aac", AUDIO_FIELDS),
    ("ac3", AUDIO_FIELDS),
    ("eac3", AUDIO_FIELDS),
    ("mp3", AUDIO_FIELDS),
    ("mp2", AUDIO_FIELDS),
    ("flac", AUDIO_FIELDS),
    ("alac", AUDIO_FIELDS),
    ("opus", AUDIO_FIELDS),
    ("vorbis", AUDIO_FIELDS),
    ("pcm_s16le", AUDIO_FIELDS),
    ("pcm_s24le", AUDIO_FIELDS),
    ("pcm_u8", AUDIO_FIELDS),
    ("pcm_s16be", AUDIO_FIELDS),
    ("pcm_s32le", AUDIO_FIELDS),
    ("dts", AUDIO_FIELDS),
    ("truehd", AUDIO_FIELDS),
    ("mlp", AUDIO_FIELDS),
];

/// What the audio codecs' headers give.
const AUDIO_FIELDS: &[&str] = &[
    "profile",
    "channel_layout",
    "bits_per_sample",
    "bits_per_raw_sample",
];

/// What the video codecs' headers give (fields a codec doesn't set must
/// be absent on both sides).
const VIDEO_FIELDS: &[&str] = &[
    "profile",
    "level",
    "pix_fmt",
    "bits_per_raw_sample",
    "refs",
    "sample_aspect_ratio",
    "display_aspect_ratio",
    "field_order",
    "color_range",
    "color_space",
    "color_transfer",
    "color_primaries",
    "is_avc",
    "nal_length_size",
    "side_data_list",
];

/// (fixture, stream index, field): values ffmpeg reads from the codec
/// bitstream rather than the container (P5.4).
const BITSTREAM_GAPS: &[(&str, usize, &str)] = &[];

/// (fixture, stream index, field): timing ffmpeg leaves to the file for
/// these text tracks, though their first blocks fall inside its analysis
/// (it sets a stream's start only once a packet has a decode time; when
/// the Matroska demuxer gives text packets one is not yet ported).
/// Jellyfin reads no subtitle start times.
const TIMING_GAPS: &[(&str, usize, &str)] = &[
    ("edge_blocks.mkv", 1, "start_pts"),
    ("edge_blocks.mkv", 1, "start_time"),
    ("edge_blocks.mkv", 1, "duration_ts"),
    ("edge_blocks.mkv", 1, "duration"),
    ("edge_blocks.mkv", 2, "start_pts"),
    ("edge_blocks.mkv", 2, "start_time"),
    ("edge_blocks.mkv", 2, "duration_ts"),
    ("edge_blocks.mkv", 2, "duration"),
    ("ass_vtt_subs.mkv", 1, "start_pts"),
    ("ass_vtt_subs.mkv", 1, "start_time"),
    ("ass_vtt_subs.mkv", 1, "duration_ts"),
    ("ass_vtt_subs.mkv", 1, "duration"),
    ("ass_vtt_subs.mkv", 2, "start_pts"),
    ("ass_vtt_subs.mkv", 2, "start_time"),
    ("ass_vtt_subs.mkv", 2, "duration_ts"),
    ("ass_vtt_subs.mkv", 2, "duration"),
];

fn media_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

fn compare(name: &str) -> Vec<String> {
    let path = media_dir().join(name);
    let ours = serde_json::to_value(foxden_probe::probe_file(&path).expect("probe")).expect("json");
    let oracle_path = path.with_file_name(format!(
        "{}.ffprobe.json",
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .expect("stem")
    ));
    let oracle: Value =
        serde_json::from_str(&std::fs::read_to_string(oracle_path).expect("oracle"))
            .expect("oracle json");
    let mut differences = Vec::new();
    let empty = Vec::new();
    let oracle_streams = oracle["streams"].as_array().unwrap_or(&empty);
    let our_streams = ours["streams"].as_array().unwrap_or(&empty);
    if oracle_streams.len() != our_streams.len() {
        differences.push(format!(
            "{name}: {} streams, expected {}",
            our_streams.len(),
            oracle_streams.len()
        ));
    }
    for (index, (expected, actual)) in oracle_streams.iter().zip(our_streams).enumerate() {
        let codec = expected
            .get("codec_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let codec_fields = CODEC_FIELDS
            .iter()
            .find(|(name, _)| *name == codec)
            .map_or(&[][..], |(_, fields)| *fields);
        for field in STREAM_FIELDS.iter().chain(codec_fields) {
            if BITSTREAM_GAPS.contains(&(name, index, field))
                || TIMING_GAPS.contains(&(name, index, field))
            {
                continue;
            }
            if expected.get(*field) != actual.get(*field) {
                differences.push(format!(
                    "{name} stream {index} {field}: {:?}, expected {:?}",
                    actual.get(*field),
                    expected.get(*field)
                ));
            }
        }
    }
    differences.extend(compare_format(name, &ours, &oracle));
    let no_chapters = Value::Array(Vec::new());
    let our_chapters = ours.get("chapters").unwrap_or(&no_chapters);
    if oracle["chapters"] != *our_chapters {
        differences.push(format!(
            "{name} chapters: {our_chapters}, expected {}",
            oracle["chapters"]
        ));
    }
    differences
}

fn compare_format(name: &str, ours: &Value, oracle: &Value) -> Vec<String> {
    let mut differences = Vec::new();
    let format_fields = oracle["format"]
        .as_object()
        .map(|format| format.keys().cloned().collect::<Vec<_>>())
        .unwrap_or_default();
    for field in format_fields {
        if field == "filename" || field == "probe_score" {
            continue;
        }
        if oracle["format"].get(&field) != ours["format"].get(&field) {
            differences.push(format!(
                "{name} format {field}: {:?}, expected {:?}",
                ours["format"].get(&field),
                oracle["format"].get(&field)
            ));
        }
    }
    differences
}

/// Every clip in `testdata/media`, each compared with its oracle.
const FIXTURES: &[&str] = &[
    "h264_aac.mp4",
    "h264_aac_moov_last.mp4",
    "hevc_ac3_eac3_subs.mp4",
    "av1_opus.mp4",
    "aac_tags.m4a",
    "h264_alac.mov",
    "h264_aac_subs.mkv",
    "vp9_opus.webm",
    "hevc_ac3_flac.mkv",
    "edge_cases.mkv",
    "tags.wav",
    "surround.wav",
    "broadcast_rf64.wav",
    "cue_points.wav",
    "cover.flac",
    "lyrics.flac",
    "edge_cues.flac",
    "cbr_cover.mp3",
    "vbr.mp3",
    "noxing.mp3",
    "id3_edge.mp3",
    "id3v1_only.mp3",
    "id3_prefixed.flac",
    "vorbis.ogg",
    "vorbis_cut.ogg",
    "opus.opus",
    "flac.oga",
    "h264_baseline.mp4",
    "h264_high10.mp4",
    "h264_422.mkv",
    "h264_444.mkv",
    "h264_full_range.mkv",
    "h264_bt2020_pq.mp4",
    "h264_interlaced.mp4",
    "h264_interlaced_bb.mkv",
    "h264_sar.mkv",
    "h264_pixel_aspect.mp4",
    "h264_rotated.mp4",
    "h264_container_colour.mkv",
    "hevc_main10_pq.mkv",
    "hevc_hlg.mp4",
    "hevc_full_range.mkv",
    "hevc_444.mkv",
    "hevc_422_10.mp4",
    "hevc_gray.mkv",
    "hevc_gbr.mkv",
    "hevc_sar.mp4",
    "hevc_container_colour.mkv",
    "hevc_dovi_p8.mp4",
    "hevc_dovi_p5.mp4",
    "hevc_dovi_p8_blocks.mkv",
    "hevc_dovi_p5_blocks.mkv",
    "av1_10bit_pq.mkv",
    "av1_full_range.mp4",
    "vp9_444.webm",
    "vp9_440.mkv",
    "vp9_10bit_hdr.mkv",
    "vp9_444_12bit.webm",
    "vp9_gbr.mkv",
    "vp9_full_range.mp4",
    "vp9_container_colour.mkv",
    "vp9_vpcc_colour.mp4",
    "covr.m4a",
    "image_attachments.mka",
    "mpeg2_dvd.mkv",
    "mpeg2_422.mkv",
    "mpeg2_progressive.mp4",
    "mpeg1.mkv",
    "mpeg4_asp.mkv",
    "mpeg4_simple.mp4",
    "mpeg4_interlaced.mkv",
    "aac_51.m4a",
    "aac_stereo.mka",
    "ac3_51.mkv",
    "eac3_51.mp4",
    "mp2_stereo.mka",
    "flac_51_24bit.flac",
    "flac_71.mka",
    "alac_24bit.m4a",
    "opus_51.mka",
    "opus_stereo.mp4",
    "vorbis_51.ogg",
    "pcm_s24le.mka",
    "pcm_s32le_51.wav",
    "pcm_twos.mov",
    "dts_51.mka",
    "truehd_51.mka",
    "dts_stereo.mka",
    "truehd_stereo.mp4",
    "mlp_51.mka",
    "keyframes_bframes.mp4",
    "keyframes_cues.mkv",
    "keyframes_no_cues.mkv",
    "edge_blocks.mkv",
    "eac3_stereo.mka",
    "mp3_stereo.mka",
    "alac_stereo.mka",
    "ass_vtt_subs.mkv",
    "styled_subs.mp4",
    "styled_vtt.mkv",
    "pgs_subs.mkv",
    "gpu_h264_aac.mp4",
    "gpu_hevc_aac.mp4",
    "gpu_hevc10_aac.mp4",
    "gpu_hevc_hdr10_aac.mp4",
    "gpu_hevc_dovi_p8_aac.mp4",
    "gpu_av1_aac.mp4",
    "gpu_av1_hdr10_aac.mp4",
    "gpu_vp9_opus.webm",
];

/// A subtitle extraction oracle (`<name>.<index>.<ext>`, foxden-media's
/// extraction tests).
fn is_subtitle_oracle(file: &str) -> bool {
    let mut parts = file.rsplit('.');
    let extension = parts.next().unwrap_or_default();
    let index = parts.next().unwrap_or_default();
    matches!(extension, "srt" | "ass" | "ssa" | "sup")
        && !index.is_empty()
        && index.bytes().all(|byte| byte.is_ascii_digit())
}

#[test]
fn every_clip_is_a_listed_fixture() {
    let names = FIXTURES;
    let mut unlisted: Vec<String> = std::fs::read_dir(media_dir())
        .expect("media dir")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|file| {
            !file.ends_with(".ffprobe.json")
                && !file.ends_with(".keyframes.txt")
                && !file.ends_with(".packets.txt")
                && !file.ends_with(".entries.txt")
                && file != "README.md"
                && !is_subtitle_oracle(file)
        })
        .filter(|file| !names.contains(&file.as_str()))
        .collect();
    unlisted.sort_unstable();
    assert!(unlisted.is_empty(), "fixtures not compared: {unlisted:?}");
}

#[test]
fn every_fixture_matches_ffprobe() {
    let names = FIXTURES;
    let mut stems: Vec<&str> = names
        .iter()
        .filter_map(|name| name.rsplit_once('.').map(|(stem, _)| stem))
        .collect();
    stems.sort_unstable();
    stems.dedup();
    assert_eq!(
        stems.len(),
        names.len(),
        "each fixture needs its own oracle file name"
    );
    let mut differences = Vec::new();
    for name in names {
        differences.extend(compare(name));
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[test]
fn other_containers_are_unsupported_and_broken_files_invalid() {
    let mut avi = b"RIFF\0\0\0\0AVI LIST".to_vec();
    avi.resize(64, 0);
    assert!(matches!(
        foxden_probe::probe_reader(&mut std::io::Cursor::new(avi), 64),
        Err(foxden_probe::ProbeError::Unsupported("AVI"))
    ));
    let mut matroska = std::io::Cursor::new(vec![0x1A, 0x45, 0xDF, 0xA3, 0x80, 0x18, 0x53]);
    assert!(
        matches!(
            foxden_probe::probe_reader(&mut matroska, 7),
            Err(foxden_probe::ProbeError::Invalid { .. })
        ),
        "an EBML header without a segment"
    );
    // An `ftyp` and nothing else: no movie box.
    let mut bytes = 16_u32.to_be_bytes().to_vec();
    bytes.extend_from_slice(b"ftypisom\0\0\0\0");
    let size = bytes.len() as u64;
    assert!(matches!(
        foxden_probe::probe_reader(&mut std::io::Cursor::new(bytes), size),
        Err(foxden_probe::ProbeError::Invalid { .. })
    ));
}
