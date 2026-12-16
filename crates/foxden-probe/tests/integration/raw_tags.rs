//! The raw tag fields native probes keep for ATL-style reading (ADR 0013).

use std::path::PathBuf;

use foxden_probe::RawTags;

fn raw(name: &str) -> RawTags {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/media")
        .join(name);
    foxden_probe::probe_file(&path)
        .expect("probes natively")
        .raw_tags
}

#[test]
fn mp3_frames_and_id3v1() {
    let mp3 = raw("cbr_cover.mp3");
    let ids: Vec<&str> = mp3.id3v2.iter().map(|frame| frame.id.as_str()).collect();
    for id in ["TIT2", "TPE1", "TALB", "TRCK", "TCON", "APIC"] {
        assert!(ids.contains(&id), "{id} in {ids:?}");
    }
    let title = mp3
        .id3v2
        .iter()
        .find(|frame| frame.id == "TIT2")
        .expect("TIT2");
    assert_eq!(title.version, 3, "ffmpeg writes ID3v2.3");
    assert_eq!(title.data[0], 0, "Latin-1 encoding byte");
    assert!(
        title.data[1..].starts_with(b"Mp3 Title"),
        "then the text: {:?}",
        title.data
    );
    assert!(mp3.id3v1.is_some(), "ffmpeg also writes an ID3v1 tag");
    let old = raw("id3v1_only.mp3");
    assert!(old.id3v2.is_empty());
    assert_eq!(
        old.id3v1.as_deref().map(|tail| &tail[..3]),
        Some(b"TAG".as_slice())
    );
}

#[test]
fn vorbis_comments() {
    let flac = raw("cover.flac");
    let names: Vec<(&str, &str)> = flac
        .vorbis
        .iter()
        .map(|field| (field.name.as_str(), field.value.as_str()))
        .collect();
    assert!(
        names.contains(&("title", "Flac Title")),
        "names as written: {names:?}"
    );
    assert!(names.contains(&("TRACKNUMBER", "2/9")));
    let prefixed = raw("id3_prefixed.flac");
    assert!(
        prefixed.id3v2.iter().any(|frame| frame.id == "TIT2"),
        "ID3v2 in front of FLAC"
    );
    assert!(!raw("vorbis.ogg").vorbis.is_empty(), "Ogg comment header");
}

#[test]
fn mp4_items_and_matroska_tags() {
    let m4a = raw("aac_tags.m4a");
    let atoms: Vec<&str> = m4a.mp4.iter().map(|item| item.atom.as_str()).collect();
    assert!(
        atoms.contains(&"\u{a9}nam") && atoms.contains(&"trkn"),
        "{atoms:?}"
    );
    let title = m4a
        .mp4
        .iter()
        .find(|item| item.atom == "\u{a9}nam")
        .expect("title");
    assert_eq!(title.data[0].kind, 1, "UTF-8 text");
    assert_eq!(title.data[0].value, b"Fixture Song");
    let mka = raw("image_attachments.mka");
    let encoder = mka
        .matroska
        .iter()
        .find(|tag| tag.name == "ENCODER")
        .expect("ENCODER");
    assert_eq!(
        encoder.target_type, 30,
        "no TargetTypeValue: a track, as ATL assumes"
    );
}
