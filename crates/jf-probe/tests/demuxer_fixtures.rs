//! The demuxers against ffprobe's packets (`<name>.packets.txt`, made by
//! `scripts/gen-probe-fixtures.sh`): stream, pts, duration, size, the
//! keyframe flag (video only: ffmpeg marks every packet of intra-only
//! codecs) and the data's CRC-32. A duration the container leaves out is
//! not compared (ffmpeg fills it from the codec's frame size), and
//! attached pictures (packets ffmpeg makes from attachments) are skipped.

use std::fs::File;
use std::path::Path;
use std::path::PathBuf;

use jf_probe::MatroskaDemuxer;
use jf_probe::Packet;

/// (fixture, packet, why): packets whose values differ from ffprobe's on
/// purpose.
const KNOWN_DIFFERENCES: &[(&str, usize, &str)] = &[(
    "hevc_ac3_flac",
    131,
    "the last AC-3 block's BlockDuration (16 ms, the trimmed end) where \
     ffprobe reports the frame's full 32 ms",
)];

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

fn compare(clip: &Path, oracle: &Path) -> Vec<String> {
    let probed = jf_probe::probe_file(clip).expect("probe");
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
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let mut ours = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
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
            expected.push(oracle_line(line, &is_video, ours.get(expected.len())));
        }
    }
    let mut problems = Vec::new();
    if ours.len() != expected.len() {
        problems.push(format!(
            "{} packets, ffprobe {}",
            ours.len(),
            expected.len()
        ));
    }
    let stem = clip
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    for (index, (ours, theirs)) in ours.iter().zip(&expected).enumerate() {
        let known = KNOWN_DIFFERENCES
            .iter()
            .any(|(fixture, packet, _)| *fixture == stem && *packet == index);
        if ours != theirs && !known {
            problems.push(format!("packet {index}: ours {ours}, ffprobe {theirs}"));
        }
    }
    problems
}

#[test]
fn matroska_packets_match_ffprobe() {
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
        for extension in ["mkv", "mka", "webm"] {
            let clip = media_dir().join(format!("{stem}.{extension}"));
            if clip.exists() {
                for problem in compare(&clip, &path).into_iter().take(5) {
                    problems.push(format!("{stem}: {problem}"));
                }
                checked += 1;
            }
        }
    }
    assert!(checked >= 8, "only {checked} Matroska oracles found");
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
