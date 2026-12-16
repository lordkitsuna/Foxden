//! The bytes of attached pictures come with the probe, one image file per
//! attached-picture stream.

use std::path::Path;

fn media(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name)
}

#[test]
fn attached_pictures_carry_their_bytes() {
    for name in [
        "cover.flac",
        "cbr_cover.mp3",
        "covr.m4a",
        "opus.opus",
        "id3_edge.mp3",
        "image_attachments.mka",
    ] {
        let path = media(name);
        if !path.exists() {
            continue;
        }
        let probe = foxden_probe::probe_file(&path).expect("probes");
        let attached: Vec<usize> = probe
            .streams
            .iter()
            .filter(|stream| stream.disposition.attached_pic == 1)
            .map(|stream| stream.index)
            .collect();
        assert!(!attached.is_empty(), "{name}: has pictures");
        let indexes: Vec<usize> = probe
            .pictures
            .iter()
            .map(|picture| picture.stream_index)
            .collect();
        assert_eq!(indexes, attached, "{name}: one per attached-picture stream");
        for picture in &probe.pictures {
            let jpeg = picture.data.starts_with(&[0xFF, 0xD8]);
            let png = picture.data.starts_with(&[0x89, b'P', b'N', b'G']);
            assert!(jpeg || png, "{name}: an image file");
        }
    }
}
