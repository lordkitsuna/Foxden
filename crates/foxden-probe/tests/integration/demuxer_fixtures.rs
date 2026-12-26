//! The demuxers against ffprobe's packets (`<name>.packets.txt`, made by
//! `scripts/gen-probe-fixtures.sh`): stream, pts, duration, size, the
//! keyframe flag (video only: ffmpeg marks every packet of intra-only
//! codecs) and the data's CRC-32. A duration the container leaves out is
//! not compared (ffmpeg fills it from the codec's frame size), and
//! attached pictures (packets ffmpeg makes from attachments) are skipped.
//! Packets are compared stream by stream: ffmpeg's interleaving of MP4
//! tracks with edit lists is not reproduced exactly.

use std::fs::File;
use std::path::Path;
use std::path::PathBuf;

use foxden_probe::MatroskaDemuxer;
use foxden_probe::Mp4Demuxer;
use foxden_probe::Packet;

/// Codecs whose last frame ffprobe reports at its full length (from the
/// codec's frame size) where the container gives the trimmed end.
const FULL_LAST_FRAME: &[&str] = &["ac3", "eac3"];

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

/// CRC-32 (IEEE, as ffmpeg's `CRC32` hash prints it).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn optional(value: Option<i64>) -> String {
    value.map_or_else(|| "N/A".to_owned(), |value| value.to_string())
}

/// Our packet in the oracle's columns.
fn line(packet: &Packet, is_video: bool) -> String {
    let flag = if !is_video || packet.keyframe {
        'K'
    } else {
        '_'
    };
    format!(
        "{},{},{},{},{flag},CRC32:{:08x}",
        packet.stream_index,
        optional(packet.pts),
        optional(packet.duration),
        packet.data.len(),
        crc32(&packet.data),
    )
}

/// The oracle line in the same form (flags reduced to the keyframe one,
/// the duration left out where ours has none).
fn oracle_line(line: &str, is_video: &[bool], ours: Option<&String>) -> String {
    let fields: Vec<&str> = line.split(',').collect();
    let stream: usize = fields[0].parse().expect("stream index");
    let key = if is_video.get(stream) == Some(&true) {
        fields[4].chars().next().unwrap_or('_')
    } else {
        'K'
    };
    let ours_unknown = ours.is_some_and(|ours| ours.split(',').nth(2) == Some("N/A"));
    let duration = if ours_unknown { "N/A" } else { fields[2] };
    format!(
        "{},{},{duration},{},{key},{}",
        fields[0], fields[1], fields[3], fields[5]
    )
}

/// Every packet of `clip`, by the demuxer its extension calls for.
fn demux_all(clip: &Path) -> Vec<Packet> {
    demux(clip, None)
}

/// The packets of `clip`, of the `selected` streams only when given.
fn demux(clip: &Path, selected: Option<&[usize]>) -> Vec<Packet> {
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut packets = Vec::new();
    let extension = clip.extension().and_then(|extension| extension.to_str());
    if matches!(extension, Some("mp4" | "mov" | "m4a")) {
        let mut demuxer = Mp4Demuxer::open(file, size).expect("open");
        if let Some(streams) = selected {
            demuxer.select_streams(streams);
        }
        while let Some(packet) = demuxer.next_packet().expect("packet") {
            packets.push(packet);
        }
    } else {
        let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
        if let Some(streams) = selected {
            demuxer.select_streams(streams);
        }
        while let Some(packet) = demuxer.next_packet().expect("packet") {
            packets.push(packet);
        }
    }
    packets
}

#[test]
fn selected_streams_read_alone() {
    let cases: [(&str, &[usize]); 5] = [
        ("edge_blocks.mkv", &[1, 2]),
        ("ass_vtt_subs.mkv", &[2]),
        ("h264_aac_subs.mkv", &[0, 3]),
        ("hevc_ac3_eac3_subs.mp4", &[3]),
        ("styled_subs.mp4", &[1]),
    ];
    for (name, streams) in cases {
        let clip = media_dir().join(name);
        let mut expected = demux_all(&clip);
        expected.retain(|packet| streams.contains(&packet.stream_index));
        assert!(!expected.is_empty(), "{name} has packets in {streams:?}");
        assert_eq!(
            demux(&clip, Some(streams)),
            expected,
            "{name}: the selected streams' packets, in the same order"
        );
    }
}

/// A packet line without its duration column.
fn without_duration(line: &str) -> String {
    let mut fields: Vec<&str> = line.split(',').collect();
    fields.remove(2);
    fields.join(",")
}

fn compare(clip: &Path, oracle: &Path) -> Vec<String> {
    let probed = foxden_probe::probe_file(clip).expect("probe");
    let is_video: Vec<bool> = probed
        .streams
        .iter()
        .map(|stream| stream.codec_type.as_deref() == Some("video"))
        .collect();
    let is_picture: Vec<bool> = probed
        .streams
        .iter()
        .map(|stream| stream.disposition.attached_pic == 1)
        .collect();
    let mut ours = Vec::new();
    for packet in demux_all(clip) {
        ours.push(line(&packet, is_video[packet.stream_index]));
    }
    let text = std::fs::read_to_string(oracle).expect("oracle");
    let mut expected = Vec::new();
    for line in text.lines() {
        let stream: usize = line
            .split(',')
            .next()
            .and_then(|index| index.parse().ok())
            .expect("stream index");
        if !is_picture[stream] {
            expected.push(line);
        }
    }
    let mut problems = Vec::new();
    for (stream, info) in probed.streams.iter().enumerate() {
        let full_last_frame =
            FULL_LAST_FRAME.contains(&info.codec_name.as_deref().unwrap_or_default());
        let prefix = format!("{stream},");
        let ours_stream: Vec<&String> = ours
            .iter()
            .filter(|line| line.starts_with(&prefix))
            .collect();
        let theirs: Vec<String> = expected
            .iter()
            .filter(|line| line.starts_with(&prefix))
            .zip(
                ours_stream
                    .iter()
                    .map(|line| Some(*line))
                    .chain(std::iter::repeat(None)),
            )
            .map(|(line, ours)| oracle_line(line, &is_video, ours))
            .collect();
        problems.extend(compare_stream(
            stream,
            &ours_stream,
            &theirs,
            full_last_frame,
        ));
    }
    problems
}

/// One stream's packets against ffprobe's.
fn compare_stream(
    stream: usize,
    ours: &[&String],
    theirs: &[String],
    full_last_frame: bool,
) -> Vec<String> {
    let mut problems = Vec::new();
    let count = theirs.len();
    if ours.len() != count {
        problems.push(format!(
            "stream {stream}: {} packets, ffprobe {count}",
            ours.len()
        ));
    }
    for (index, (ours, theirs)) in ours.iter().zip(theirs).enumerate() {
        let allowed = index + 1 == count
            && full_last_frame
            && without_duration(ours) == without_duration(theirs);
        if **ours != *theirs && !allowed {
            problems.push(format!(
                "stream {stream} packet {index}: ours {ours}, ffprobe {theirs}"
            ));
        }
    }
    problems
}

#[test]
fn packets_match_ffprobe() {
    let mut checked = 0;
    let mut problems = Vec::new();
    for entry in std::fs::read_dir(media_dir()).expect("media dir") {
        let path = entry.expect("entry").path();
        let Some(stem) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".packets.txt"))
        else {
            continue;
        };
        for extension in ["mkv", "mka", "webm", "mp4", "mov", "m4a"] {
            let clip = media_dir().join(format!("{stem}.{extension}"));
            if clip.exists() {
                for problem in compare(&clip, &path).into_iter().take(5) {
                    problems.push(format!("{stem}: {problem}"));
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 16, "only {checked} oracles found");
    assert!(
        problems.is_empty(),
        "packet mismatches:\n{}",
        problems.join("\n")
    );
}

/// The first video keyframe read after seeking to `time` (milliseconds),
/// and how many packets came before it.
fn keyframe_after_seek(name: &str, time: u64) -> (i64, usize) {
    let file = File::open(media_dir().join(name)).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
    demuxer.seek(0, time).expect("seek");
    let mut skipped = 0;
    loop {
        let packet = demuxer
            .next_packet()
            .expect("packet")
            .expect("a packet after the seek");
        if packet.stream_index == 0 && packet.keyframe {
            return (packet.pts.expect("pts"), skipped);
        }
        skipped += 1;
    }
}

/// Seeking to a keyframe's time reads from the cluster holding it: ffmpeg
/// starts clusters every 5 s (at 0, 5.167 and 10.292 s here), not at
/// keyframes, so the keyframe at 8.25 s comes after other packets of the
/// second cluster.
#[test]
fn seeking_reaches_the_keyframe_from_its_cluster() {
    for name in ["keyframes_cues.mkv", "keyframes_no_cues.mkv"] {
        let (pts, skipped) = keyframe_after_seek(name, 8250);
        assert_eq!(pts, 8250, "{name}");
        assert!(
            skipped > 0 && skipped < 100,
            "{name}: from the second cluster, {skipped} before"
        );
        assert_eq!(
            keyframe_after_seek(name, 0),
            (0, 0),
            "{name}: back to the start"
        );
        assert_eq!(
            keyframe_after_seek(name, 4500).0,
            0,
            "{name}: the first cluster"
        );
    }
    let file = File::open(media_dir().join("edge_blocks.mkv")).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
    // Cues point at both clusters.
    demuxer.seek(0, 1500).expect("seek");
    let packet = demuxer.next_packet().expect("packet").expect("a packet");
    assert_eq!(packet.pts, Some(1000), "the second, unknown-size cluster");
}

fn open_matroska(name: &str) -> MatroskaDemuxer<File> {
    let file = File::open(media_dir().join(name)).expect("clip");
    let size = file.metadata().expect("metadata").len();
    MatroskaDemuxer::open(file, size).expect("open")
}

/// The first packet's stream and time after `demuxer` seeks to `time`
/// (milliseconds).
fn first_after_seek(demuxer: &mut MatroskaDemuxer<File>, time: u64) -> (usize, Option<i64>) {
    demuxer.seek(0, time).expect("seek");
    let packet = demuxer
        .next_packet()
        .expect("packet")
        .expect("a packet after the seek");
    (packet.stream_index, packet.pts)
}

/// One demuxer seeking back and forth lands where a fresh one does each
/// time: with Cues (read at the first seek only) and without them (the
/// clusters stepped over kept for later seeks).
#[test]
fn repeated_seeks_land_where_fresh_ones_do() {
    let times = [8250, 0, 11_500, 4500, 5200, 10_300, 1, 6000, 12_000, 0];
    for name in [
        "keyframes_cues.mkv",
        "keyframes_no_cues.mkv",
        "edge_blocks.mkv",
    ] {
        let mut reused = open_matroska(name);
        for time in times {
            let fresh = first_after_seek(&mut open_matroska(name), time);
            assert_eq!(
                first_after_seek(&mut reused, time),
                fresh,
                "{name} at {time} ms"
            );
        }
    }
}

/// MP4 seeking lands on the sync sample at or before the time, the other
/// tracks on their samples decoding at or before it.
#[test]
fn mp4_seeking_lands_on_a_sync_sample() {
    let file = File::open(media_dir().join("h264_aac.mp4")).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = Mp4Demuxer::open(file, size).expect("open");
    let video_base = demuxer.streams()[0].time_base;
    let audio_base = demuxer.streams()[1].time_base;
    // 1.5 s: the sync sample at 1 s.
    demuxer.seek(0, video_base.den * 3 / 2);
    let mut first_video = None;
    let mut first_audio = None;
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        let slot = if packet.stream_index == 0 {
            &mut first_video
        } else {
            &mut first_audio
        };
        if slot.is_none() {
            *slot = Some(packet);
        }
    }
    let video = first_video.expect("video");
    assert!(video.keyframe, "a sync sample");
    assert_eq!(video.pts, Some(video_base.den), "the one at 1 s");
    let audio = first_audio.expect("audio");
    let audio_dts = audio.dts.expect("dts");
    assert!(
        audio_dts <= audio_base.den && audio_dts > audio_base.den - audio_base.den / 5,
        "audio from just before the sync sample's decode time (1 s less two \
         B-frames): {audio_dts}"
    );
}

/// Seeking an MP4 file to its start reads every track from its first
/// sample: the AAC priming packet (before time 0) included, also when the
/// video starts at 0 (no B-frame shift).
#[test]
fn mp4_seek_to_the_start_keeps_samples_before_zero() {
    let path = media_dir().join("gpu_av1_aac.mp4");
    let first_audio = |seek: bool| {
        let file = File::open(&path).expect("clip");
        let size = file.metadata().expect("metadata").len();
        let mut demuxer = Mp4Demuxer::open(file, size).expect("open");
        if seek {
            demuxer.seek(0, 0);
        }
        loop {
            let packet = demuxer
                .next_packet()
                .expect("packet")
                .expect("an audio packet");
            if packet.stream_index == 1 {
                return packet.pts;
            }
        }
    };
    let unseeked = first_audio(false);
    assert!(
        unseeked.is_some_and(|pts| pts < 0),
        "a priming packet first"
    );
    assert_eq!(first_audio(true), unseeked, "the same after a seek to 0");
}
