//! The Matroska peak bitrate (ADR 0019) taken through the `Cues` against
//! the cluster walk: the same file with its `Cues` turned into a Void
//! element of the same length, as `scripts/gen-probe-fixtures.sh` makes
//! `keyframes_no_cues.mkv`.

use std::io::Cursor;
use std::path::PathBuf;

/// The `Cues` element's id.
const CUES_ID: [u8; 4] = [0x1C, 0x53, 0xBB, 0x6B];

fn media_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media")
}

/// `bytes` with its `Cues` element (the last one, with a one-byte size)
/// turned into a Void: the 4-byte id becomes the 1-byte Void id, and the
/// size takes the 3 spare bytes.
fn without_cues(mut bytes: Vec<u8>) -> Vec<u8> {
    let at = bytes
        .windows(4)
        .rposition(|window| window == CUES_ID)
        .expect("a Cues element");
    let size = bytes[at + 4];
    assert!(size & 0x80 != 0, "a one-byte size: {size:#x}");
    bytes[at..at + 5].copy_from_slice(&[0xEC, 0x10, 0x00, 0x00, size & 0x7F]);
    bytes
}

fn peak(bytes: &[u8]) -> Option<i64> {
    let size = u64::try_from(bytes.len()).expect("small");
    foxden_probe::probe_reader(&mut Cursor::new(bytes), size)
        .expect("probe")
        .peak_bitrate
}

/// `keyframes_cues.mkv` cues keyframes 8 s apart, so its runs are walked;
/// `gpu_vp9_opus.webm` cues both clusters, read from the Cues alone.
#[test]
fn cues_give_the_walk_peak() {
    for name in ["keyframes_cues.mkv", "gpu_vp9_opus.webm"] {
        let bytes = std::fs::read(media_dir().join(name)).expect("clip");
        let cued = peak(&bytes);
        assert!(cued.is_some(), "{name}: a peak");
        assert_eq!(cued, peak(&without_cues(bytes)), "{name}");
    }
    let cued = std::fs::read(media_dir().join("keyframes_cues.mkv")).expect("clip");
    let walked = foxden_probe::probe_file(&media_dir().join("keyframes_no_cues.mkv"))
        .expect("probe")
        .peak_bitrate;
    assert_eq!(peak(&cued), walked, "the fixture made without Cues");
}

/// A playback's probe (`probe_file_streams`) leaves the peak and the
/// keyframes out (both walk the clusters here) and gives the same streams
/// and format as the scan's.
#[test]
fn a_streams_probe_has_no_peak() {
    let path = media_dir().join("keyframes_no_cues.mkv");
    let full = foxden_probe::probe_file(&path).expect("probe");
    let streams = foxden_probe::probe_file_streams(&path).expect("probe");
    assert!(full.peak_bitrate.is_some(), "the scan's peak");
    assert_eq!(streams.peak_bitrate, None);
    assert!(full.keyframes.is_some(), "the scan's keyframes");
    assert_eq!(streams.keyframes, None);
    assert_eq!(streams.streams, full.streams);
    assert_eq!(streams.format, full.format);
}
