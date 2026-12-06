//! fMP4 output read back by jellyfin-ffmpeg: the init segment and two
//! media segments made from fixtures' packets must demux to the same
//! packets (times, sizes and data) and decode without errors. Runs when
//! jellyfin-ffmpeg is at `JELLYFIN_FFMPEG_DIR` or the dev environment's
//! `/home/claude/tools/jellyfin-ffmpeg` (docs/dev-environment.md).

use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;

use jf_media::AudioSampleEntry;
use jf_media::InitSegment;
use jf_media::MediaSegment;
use jf_media::VideoSampleEntry;
use jf_media::decode_times;
use jf_media::init_segment::Fmp4Track;
use jf_media::init_segment::TrackKind;
use jf_media::media_segment::Fmp4Sample;
use jf_media::media_segment::TrackFragment;
use jf_media::video_sample_entry::DolbyVisionSignal;
use jf_probe::MatroskaDemuxer;
use jf_probe::Mp4Demuxer;
use jf_probe::Packet;

/// Where the cut between the two segments falls (a keyframe), in ms.
const CUT_MS: i64 = 1000;

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

fn ffmpeg_dir() -> Option<PathBuf> {
    let dir = std::env::var_os("JELLYFIN_FFMPEG_DIR").map_or_else(
        || PathBuf::from("/home/claude/tools/jellyfin-ffmpeg"),
        PathBuf::from,
    );
    dir.join("ffprobe").exists().then_some(dir)
}

/// A track's packets with decode times, ready to cut.
struct TrackPackets {
    track: Fmp4Track,
    /// (decode time, packet), times already shifted to start at 0 or later.
    packets: Vec<(i64, Packet)>,
    /// Added to every time.
    shift: i64,
    /// Time base denominator (ms here for Matroska).
    timescale: i64,
}

/// Decode times for packets: stored ones, else guessed from the
/// presentation times.
fn with_decode_times(packets: Vec<Packet>, frame_duration: i64) -> Vec<(i64, Packet)> {
    if packets.iter().all(|packet| packet.dts.is_some()) {
        return packets
            .into_iter()
            .map(|packet| (packet.dts.unwrap_or(0), packet))
            .collect();
    }
    let pts: Vec<i64> = packets
        .iter()
        .map(|packet| packet.pts.expect("pts"))
        .collect();
    let depth = decode_times::reorder_depth(&pts);
    let times = decode_times::decode_times(&pts, depth, frame_duration);
    times.into_iter().zip(packets).collect()
}

fn track_packets(
    track: Fmp4Track,
    packets: Vec<Packet>,
    timescale: i64,
    frame_duration: i64,
) -> TrackPackets {
    let packets = with_decode_times(packets, frame_duration);
    let first = packets.iter().map(|(dts, _)| *dts).min().unwrap_or(0);
    let shift = (-first).max(0);
    let mut track = track;
    track.edit_media_time = (shift > 0).then(|| u32::try_from(shift).expect("small shift"));
    TrackPackets {
        track,
        packets,
        shift,
        timescale,
    }
}

/// The samples of `packets` whose presentation (in ms) is in `range`.
fn fragment(track: &TrackPackets, range: std::ops::Range<i64>, video: bool) -> TrackFragment {
    let in_range = |index: usize| {
        let (_, packet) = &track.packets[index];
        let pts = packet.pts.expect("pts");
        // Video is cut at its keyframe in decode order; audio by time.
        let key = if video {
            let keyframe = track.packets.iter().position(|(_, packet)| {
                packet.keyframe && packet.pts.expect("pts") * 1000 / track.timescale >= CUT_MS
            });
            if keyframe.is_some_and(|cut| index >= cut) {
                CUT_MS
            } else {
                0
            }
        } else {
            pts * 1000 / track.timescale
        };
        range.contains(&key)
    };
    let chosen: Vec<usize> = (0..track.packets.len())
        .filter(|index| in_range(*index))
        .collect();
    let mut samples = Vec::new();
    for index in &chosen {
        let (dts, packet) = &track.packets[*index];
        let next = track.packets.get(index + 1).map(|(next, _)| *next);
        // Sample times add up from tfdt, so durations are decode time
        // differences; the last sample keeps the container's.
        let duration = next.map(|next| next - dts).or(packet.duration).unwrap_or(0);
        samples.push(Fmp4Sample {
            duration: u32::try_from(duration).expect("duration"),
            composition_offset: i32::try_from(packet.pts.expect("pts") - dts).expect("offset"),
            keyframe: packet.keyframe,
            data: packet.data.clone(),
        });
    }
    let base = chosen
        .first()
        .map_or(0, |index| track.packets[*index].0 + track.shift);
    TrackFragment {
        track_id: track.track.track_id,
        base_decode_time: u64::try_from(base).expect("non-negative"),
        samples,
    }
}

/// Writes the fMP4 file and returns its path.
fn write_fmp4(name: &str, tracks: &[TrackPackets]) -> PathBuf {
    let init = InitSegment {
        tracks: tracks.iter().map(|track| track.track.clone()).collect(),
    };
    let mut bytes = init.to_bytes();
    for (number, range) in [(1, i64::MIN..CUT_MS), (2, CUT_MS..i64::MAX)] {
        let fragments = tracks
            .iter()
            .map(|track| {
                fragment(
                    track,
                    range.clone(),
                    matches!(track.track.kind, TrackKind::Video { .. }),
                )
            })
            .collect();
        bytes.extend(
            MediaSegment {
                sequence_number: number,
                fragments,
            }
            .to_bytes(),
        );
    }
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.fmp4.mp4"));
    std::fs::write(&path, bytes).expect("write");
    path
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

/// ffprobe's packets of `path`: "stream,pts,size,hash" lines.
fn probe_packets(tools: &Path, path: &Path) -> Vec<String> {
    let output = Command::new(tools.join("ffprobe"))
        .args([
            "-v",
            "error",
            "-show_entries",
            "packet=stream_index,pts,size,data_hash",
        ])
        .args(["-show_data_hash", "CRC32", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    assert!(
        output.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A trailing comma marks side data (the skipped priming samples).
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim_end_matches(',').to_owned())
        .collect()
}

/// Decoding errors ffprobe reports for `path` while decoding every frame.
fn decode_errors(tools: &Path, path: &Path) -> String {
    let output = Command::new(tools.join("ffprobe"))
        .args(["-v", "error", "-show_frames", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .expect("ffprobe runs");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Our packets as ffprobe should see them (stream index = track order).
fn expected_packets(tracks: &[TrackPackets]) -> Vec<String> {
    let mut lines = Vec::new();
    for (index, track) in tracks.iter().enumerate() {
        for (_, packet) in &track.packets {
            lines.push(format!(
                "{index},{},{},CRC32:{:08x}",
                packet.pts.expect("pts"),
                packet.data.len(),
                crc32(&packet.data)
            ));
        }
    }
    lines.sort();
    lines
}

fn check(name: &str, tracks: &[TrackPackets]) {
    let Some(tools) = ffmpeg_dir() else {
        eprintln!("jellyfin-ffmpeg not found; {name} not read back");
        return;
    };
    let path = write_fmp4(name, tracks);
    let mut probed = probe_packets(&tools, &path);
    probed.sort();
    assert_eq!(
        probed,
        expected_packets(tracks),
        "{name}: packets read back"
    );
    let errors = decode_errors(&tools, &path);
    assert!(errors.is_empty(), "{name}: decoding reported\n{errors}");
}

fn all_packets(clip: &Path, matroska: bool) -> Vec<Packet> {
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut packets = Vec::new();
    if matroska {
        let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
        while let Some(packet) = demuxer.next_packet().expect("packet") {
            packets.push(packet);
        }
    } else {
        let mut demuxer = Mp4Demuxer::open(file, size).expect("open");
        while let Some(packet) = demuxer.next_packet().expect("packet") {
            packets.push(packet);
        }
    }
    packets
}

fn of_stream(packets: &[Packet], index: usize) -> Vec<Packet> {
    packets
        .iter()
        .filter(|packet| packet.stream_index == index)
        .cloned()
        .collect()
}

/// Tracks for every video and audio stream of a Matroska clip.
fn matroska_tracks(name: &str) -> Vec<TrackPackets> {
    let clip = media_dir().join(name);
    let probed = jf_probe::probe_file(&clip).expect("probe");
    let file = File::open(&clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let packets = all_packets(&clip, true);
    let mut tracks = Vec::new();
    for stream in demuxer.streams() {
        let info = &probed.streams[stream.index];
        let own = of_stream(&packets, stream.index);
        let private = &stream.codec_private;
        let track_id = u32::try_from(tracks.len() + 1).expect("few");
        let (kind, entry) = match info.codec_type.as_deref() {
            Some("video") => (
                TrackKind::Video {
                    width: info.width.unwrap_or(0),
                    height: info.height.unwrap_or(0),
                },
                VideoSampleEntry::from_matroska(info, private, DolbyVisionSignal::Keep)
                    .expect("video entry")
                    .to_bytes(),
            ),
            Some("audio") => (
                TrackKind::Audio,
                AudioSampleEntry::from_matroska(info, private, Some(&own[0].data), track_id)
                    .expect("audio entry")
                    .to_bytes(),
            ),
            _ => continue,
        };
        let mut sorted: Vec<i64> = own.iter().map(|packet| packet.pts.expect("pts")).collect();
        sorted.sort_unstable();
        let frame_duration = sorted.get(1).map_or(1, |second| second - sorted[0]);
        let track = Fmp4Track {
            track_id,
            kind,
            timescale: 1000,
            sample_entry: entry,
            edit_media_time: None,
            language: None,
        };
        tracks.push(track_packets(track, own, 1000, frame_duration));
    }
    tracks
}

#[test]
fn matroska_clips_read_back() {
    for name in [
        "h264_aac_subs.mkv",
        "hevc_ac3_flac.mkv",
        "hevc_main10_pq.mkv",
        "av1_10bit_pq.mkv",
        "vp9_opus.webm",
        "keyframes_cues.mkv",
        "eac3_stereo.mka",
        "alac_stereo.mka",
        "mp3_stereo.mka",
    ] {
        check(name, &matroska_tracks(name));
    }
}

#[test]
fn mp4_sources_copy_their_entries() {
    let clip = media_dir().join("h264_aac.mp4");
    let file = File::open(&clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let demuxer = Mp4Demuxer::open(file, size).expect("open");
    let packets = all_packets(&clip, false);
    let mut tracks = Vec::new();
    for (position, stream) in demuxer.streams().iter().enumerate() {
        let kind = if position == 0 {
            TrackKind::Video {
                width: 160,
                height: 90,
            }
        } else {
            TrackKind::Audio
        };
        let timescale = stream.time_base.den;
        let track = Fmp4Track {
            track_id: u32::try_from(position + 1).expect("few"),
            kind,
            timescale: u32::try_from(timescale).expect("timescale"),
            sample_entry: stream.codec_private.clone(),
            edit_media_time: None,
            language: None,
        };
        tracks.push(track_packets(
            track,
            of_stream(&packets, stream.index),
            timescale,
            0,
        ));
    }
    check("h264_aac", &tracks);
}
