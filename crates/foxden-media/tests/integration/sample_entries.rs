//! fMP4 sample entries against ffmpeg's mov muxer (`<name>.entries.txt`,
//! made by `scripts/gen-probe-fixtures.sh`), less the `btrt` box ffmpeg
//! adds from whole-stream rates.

use std::fs::File;
use std::path::Path;
use std::path::PathBuf;

use foxden_media::AudioSampleEntry;
use foxden_media::VideoSampleEntry;
use foxden_media::video_sample_entry::DolbyVisionSignal;
use foxden_probe::MatroskaDemuxer;

/// Bytes before a visual sample entry's child boxes.
const VISUAL_FIELDS: usize = 8 + 78;
/// Bytes before an audio sample entry's child boxes.
const AUDIO_FIELDS: usize = 8 + 28;

/// (fixture, stream, why): entries that differ from ffmpeg's on purpose.
const KNOWN_DIFFERENCES: &[(&str, usize, &str)] = &[(
    "hevc_dovi_p8_blocks",
    0,
    "ffmpeg 7.1 leaves out the profile 8 record (dvvC) behind hvc1 even \
     with -strict unofficial; it is kept so Dolby Vision devices see 8.1 \
     (compared without it, and checked by `profile_8_keeps_its_record`)",
)];

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

fn from_hex(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for index in (0..text.len()).step_by(2) {
        bytes.push(u8::from_str_radix(&text[index..index + 2], 16).expect("hex"));
    }
    bytes
}

/// The entry without its `btrt` child, its size fixed.
fn without_btrt(entry: &[u8], fields: usize) -> Vec<u8> {
    let mut kept = entry[..fields].to_vec();
    let mut position = fields;
    while position + 8 <= entry.len() {
        let size = u32::from_be_bytes(
            entry[position..position + 4]
                .try_into()
                .expect("four bytes"),
        );
        let size = usize::try_from(size).expect("size");
        if &entry[position + 4..position + 8] != b"btrt" {
            kept.extend_from_slice(&entry[position..position + size]);
        }
        position += size;
    }
    let total = u32::try_from(kept.len()).expect("small entry");
    kept[..4].copy_from_slice(&total.to_be_bytes());
    kept
}

/// Our entries for the Matroska clip's video streams that the oracle
/// lists, with the differences found.
fn compare_video(clip: &Path, oracle: &str) -> (usize, Vec<String>) {
    let stem = clip
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default();
    let probed = foxden_probe::probe_file(clip).expect("probe");
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let mut checked = 0;
    let mut problems = Vec::new();
    for line in oracle.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let index: usize = fields[0].parse().expect("index");
        let stream = &probed.streams[index];
        if stream.codec_type.as_deref() != Some("video") {
            continue;
        }
        let private = &demuxer.streams()[index].codec_private;
        // A known difference is compared without the Dolby Vision record.
        let signal = if KNOWN_DIFFERENCES
            .iter()
            .any(|(fixture, at, _)| *fixture == stem && *at == index)
        {
            DolbyVisionSignal::Drop
        } else {
            DolbyVisionSignal::Keep
        };
        let expected = without_btrt(&from_hex(fields[2]), VISUAL_FIELDS);
        match VideoSampleEntry::from_matroska(stream, private, signal) {
            Ok(entry) if entry.to_bytes() == expected => {}
            Ok(entry) => problems.push(format!(
                "stream {index}: ours {}\n  ffmpeg {}",
                hex(&entry.to_bytes()),
                hex(&expected)
            )),
            Err(error) => problems.push(format!("stream {index}: {error}")),
        }
        checked += 1;
    }
    (checked, problems)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::new();
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

#[test]
fn video_entries_match_ffmpeg() {
    let mut checked = 0;
    let mut problems = Vec::new();
    for entry in std::fs::read_dir(media_dir()).expect("media dir") {
        let path = entry.expect("entry").path();
        let Some(stem) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".entries.txt"))
        else {
            continue;
        };
        for extension in ["mkv", "webm"] {
            let clip = media_dir().join(format!("{stem}.{extension}"));
            if clip.exists() {
                let oracle = std::fs::read_to_string(&path).expect("oracle");
                let (count, found) = compare_video(&clip, &oracle);
                checked += count;
                for problem in found {
                    problems.push(format!("{stem}: {problem}"));
                }
            }
        }
    }
    assert!(checked >= 10, "only {checked} video entries compared");
    assert!(
        problems.is_empty(),
        "entry mismatches:\n{}",
        problems.join("\n")
    );
}

#[test]
fn profile_8_keeps_its_record() {
    let clip = media_dir().join("hevc_dovi_p8_blocks.mkv");
    let probed = foxden_probe::probe_file(&clip).expect("probe");
    let file = File::open(&clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let private = &demuxer.streams()[0].codec_private;
    let kept =
        VideoSampleEntry::from_matroska(&probed.streams[0], private, DolbyVisionSignal::Keep)
            .expect("entry");
    assert_eq!(
        &kept.fourcc, b"hvc1",
        "profile 8 keeps the base codec's entry"
    );
    let (kind, record) = kept.dolby_vision.expect("the record");
    assert_eq!(&kind, b"dvvC");
    // Version 1.0, profile 8, level 4, RPU and base layer, compatibility 1.
    assert_eq!(record[..5], [1, 0, 0x10, 0x25, 0x10]);
    let dropped =
        VideoSampleEntry::from_matroska(&probed.streams[0], private, DolbyVisionSignal::Drop)
            .expect("entry");
    assert_eq!(
        kept.to_bytes().len(),
        dropped.to_bytes().len() + 32,
        "one 32-byte box"
    );
}

/// The entry with the bit rates in its `esds` zeroed (ffmpeg measures them
/// over the whole stream; ours come from the probe).
fn without_esds_rates(mut entry: Vec<u8>) -> Vec<u8> {
    if let Some(at) = entry.windows(4).position(|window| window == b"esds") {
        // Version (4), ES descriptor header (5) and fields (3), decoder
        // config header (5), object type, stream type, buffer size (3).
        let rates = at + 4 + 4 + 5 + 3 + 5 + 1 + 1 + 3;
        entry[rates..rates + 8].fill(0);
    }
    entry
}

/// The first packet of each stream.
fn first_packets(clip: &Path) -> Vec<Option<Vec<u8>>> {
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let mut firsts = vec![None; demuxer.streams().len()];
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if firsts[packet.stream_index].is_none() {
            firsts[packet.stream_index] = Some(packet.data);
        }
        if firsts.iter().all(Option::is_some) {
            break;
        }
    }
    firsts
}

/// Our entries for the Matroska clip's audio streams that the oracle
/// lists, with the differences found.
fn compare_audio(clip: &Path, oracle: &str) -> (usize, Vec<String>) {
    let probed = foxden_probe::probe_file(clip).expect("probe");
    let file = File::open(clip).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let firsts = first_packets(clip);
    let mut checked = 0;
    let mut problems = Vec::new();
    for (position, line) in oracle.lines().enumerate() {
        let fields: Vec<&str> = line.split(' ').collect();
        let index: usize = fields[0].parse().expect("index");
        let stream = &probed.streams[index];
        if stream.codec_type.as_deref() != Some("audio") {
            continue;
        }
        let private = &demuxer.streams()[index].codec_private;
        let track_id = u32::try_from(position + 1).expect("few tracks");
        let expected = without_esds_rates(without_btrt(&from_hex(fields[2]), AUDIO_FIELDS));
        match AudioSampleEntry::from_matroska(stream, private, firsts[index].as_deref(), track_id) {
            Ok(entry) if without_esds_rates(entry.to_bytes()) == expected => {}
            Ok(entry) => problems.push(format!(
                "stream {index}: ours {}\n  ffmpeg {}",
                hex(&without_esds_rates(entry.to_bytes())),
                hex(&expected)
            )),
            Err(error) => problems.push(format!("stream {index}: {error}")),
        }
        checked += 1;
    }
    (checked, problems)
}

#[test]
fn audio_entries_match_ffmpeg() {
    let mut checked = 0;
    let mut problems = Vec::new();
    for entry in std::fs::read_dir(media_dir()).expect("media dir") {
        let path = entry.expect("entry").path();
        let Some(stem) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".entries.txt"))
        else {
            continue;
        };
        for extension in ["mkv", "mka", "webm"] {
            let clip = media_dir().join(format!("{stem}.{extension}"));
            if clip.exists() {
                let oracle = std::fs::read_to_string(&path).expect("oracle");
                let (count, found) = compare_audio(&clip, &oracle);
                checked += count;
                for problem in found {
                    problems.push(format!("{stem}: {problem}"));
                }
            }
        }
    }
    assert!(checked >= 11, "only {checked} audio entries compared");
    assert!(
        problems.is_empty(),
        "entry mismatches:\n{}",
        problems.join("\n")
    );
}
