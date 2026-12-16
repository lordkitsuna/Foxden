//! Decode times guessed for Matroska video against ffprobe's.

use std::fs::File;
use std::path::PathBuf;

use foxden_media::decode_times;
use foxden_probe::MatroskaDemuxer;

/// ffprobe's (pts, dts) for the first video packets of
/// `keyframes_cues.mkv` (milliseconds; the first two have no dts).
const FFPROBE: [(i64, Option<i64>); 14] = [
    (0, None),
    (167, None),
    (83, Some(0)),
    (42, Some(42)),
    (125, Some(83)),
    (333, Some(125)),
    (250, Some(167)),
    (208, Some(208)),
    (292, Some(250)),
    (500, Some(292)),
    (417, Some(333)),
    (375, Some(375)),
    (458, Some(417)),
    (667, Some(458)),
];

#[test]
fn decode_times_match_ffprobe_and_stay_ordered() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/media/keyframes_cues.mkv");
    let file = File::open(&path).expect("clip");
    let size = file.metadata().expect("metadata").len();
    let mut demuxer = MatroskaDemuxer::open(file, size).expect("open");
    let mut pts = Vec::new();
    while let Some(packet) = demuxer.next_packet().expect("packet") {
        if packet.stream_index == 0 {
            pts.push(packet.pts.expect("pts"));
        }
    }
    let depth = decode_times::reorder_depth(&pts);
    assert_eq!(depth, 2, "x264's B-pyramid here reorders by two");
    let times = decode_times::decode_times(&pts, depth, 42);
    for (index, (shown, expected)) in FFPROBE.iter().enumerate() {
        assert_eq!(pts[index], *shown, "packet {index}");
        if let Some(expected) = expected {
            assert_eq!(times[index], *expected, "packet {index}");
        }
    }
    for (index, pair) in times.windows(2).enumerate() {
        assert!(
            pair[0] <= pair[1],
            "decode times go back at {index}: {pair:?}"
        );
    }
    for (index, (time, shown)) in times.iter().zip(&pts).enumerate() {
        assert!(
            time <= shown,
            "packet {index} decodes at {time}, after it shows at {shown}"
        );
    }
}
