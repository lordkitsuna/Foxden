//! `media_stream` on ffprobe's own output for the fixtures, and on
//! hand-made streams for the rules the fixtures don't reach.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_probe::FormatInfo;
use foxden_probe::ProbeResult;
use foxden_probe::ProbedItem;
use foxden_probe::StreamInfo;

/// The fixture's ffprobe oracle, normalized as `item`.
fn normalized(stem: &str, item: ProbedItem) -> Vec<Option<MediaStream>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../testdata/media/{stem}.ffprobe.json"));
    let text = fs::read_to_string(&path).expect("oracle exists");
    let probe: ProbeResult = serde_json::from_str(&text).expect("oracle parses");
    let mut streams = Vec::new();
    for stream in &probe.streams {
        streams.push(foxden_probe::media_stream(stream, &probe.format, item));
    }
    streams
}

fn only(stem: &str, item: ProbedItem) -> MediaStream {
    normalized(stem, item).remove(0).expect("a media stream")
}

#[test]
fn anamorphic_video_takes_the_container_bit_rate() {
    let video = only("h264_sar", ProbedItem::Video);
    assert_eq!(video.kind, MediaStreamType::Video);
    assert_eq!(video.video.aspect_ratio.as_deref(), Some("2.35:1"));
    assert_eq!(video.video.is_anamorphic, Some(true));
    assert_eq!(video.bit_rate, Some(57_704));
    assert_eq!(video.bit_depth, Some(8));
    assert_eq!(video.codec_tag, None, "[0][0][0][0] is filler");
    assert_eq!(video.video.is_avc, Some(true), "avcC-based H.264");
}

#[test]
fn interlacing_rotation_and_dolby_vision() {
    let interlaced = only("h264_interlaced", ProbedItem::Video);
    assert!(interlaced.video.is_interlaced, "tt is interlaced");
    assert_eq!(interlaced.video.aspect_ratio.as_deref(), Some("5:3"));
    assert_eq!(interlaced.title, None, "no handler-name title for video");
    assert!(interlaced.flags.is_default, "default disposition");
    assert_eq!(interlaced.codec_tag.as_deref(), Some("avc1"));
    assert!(
        only("h264_rotated", ProbedItem::Video)
            .video
            .rotation
            .is_some(),
        "display matrix"
    );
    let dovi = only("hevc_dovi_p8", ProbedItem::Video)
        .video
        .dolby_vision
        .expect("DOVI record");
    assert_eq!(dovi.profile, 8);
}

#[test]
fn audio_layout_and_subtitles() {
    let dts = only("dts_51", ProbedItem::Video);
    assert_eq!(dts.audio.channel_layout.as_deref(), Some("5.1"));
    assert_eq!(dts.audio.channels, Some(6));
    assert_eq!(dts.audio.sample_rate, Some(48_000));
    assert_eq!(dts.bit_rate, Some(768_000));
    assert_eq!(dts.level, Some(0.0), "Jellyfin's int default");
    let streams = normalized("h264_aac_subs", ProbedItem::Video);
    let audio = streams[1].as_ref().expect("audio");
    assert_eq!(audio.title.as_deref(), Some("Main audio"));
    assert_eq!(audio.language.as_deref(), Some("jpn"));
    let signs = streams[2].as_ref().expect("subtitle");
    assert_eq!(signs.kind, MediaStreamType::Subtitle);
    assert_eq!(signs.codec.as_deref(), Some("subrip"));
    assert!(signs.flags.is_forced, "forced disposition");
    assert_eq!(signs.video.width, Some(0));
    assert_eq!(streams[4], None, "attachments are not media streams");
}

#[test]
fn pictures_in_audio_files() {
    let streams = normalized("cover", ProbedItem::Audio);
    let flac = streams[0].as_ref().expect("audio");
    assert_eq!(
        flac.bit_rate,
        Some(145_184),
        "an audio item's audio takes the container rate"
    );
    let cover = streams[1].as_ref().expect("picture");
    assert_eq!(cover.kind, MediaStreamType::EmbeddedImage);
    assert_eq!(cover.title, None, "embedded images lose their title");
    assert_eq!(cover.bit_rate, None);
    let video = stream("video", "h264", &[]);
    let in_audio = foxden_probe::media_stream(&video, &FormatInfo::default(), ProbedItem::Audio);
    assert_eq!(
        in_audio.map(|stream| stream.kind),
        Some(MediaStreamType::EmbeddedImage),
        "any picture stream of an audio item"
    );
}

fn stream(codec_type: &str, codec: &str, tags: &[(&str, &str)]) -> StreamInfo {
    let mut tag_map = BTreeMap::new();
    for (key, value) in tags {
        tag_map.insert((*key).to_owned(), (*value).to_owned());
    }
    StreamInfo {
        codec_type: Some(codec_type.to_owned()),
        codec_name: Some(codec.to_owned()),
        tags: tag_map,
        ..StreamInfo::default()
    }
}

#[test]
fn statistics_tags_give_bit_rates() {
    let format = FormatInfo::default();
    let normalize = |stream: &StreamInfo| {
        foxden_probe::media_stream(stream, &format, ProbedItem::Video).expect("stream")
    };
    let bps = stream("audio", "ac3", &[("bps-ENG", "640000")]);
    assert_eq!(normalize(&bps).bit_rate, Some(640_000));
    let bytes = stream(
        "audio",
        "ac3",
        &[
            ("DURATION", "00:00:02.0000000"),
            ("NUMBER_OF_BYTES", "1000"),
        ],
    );
    assert_eq!(normalize(&bytes).bit_rate, Some(4_000));
    let nine_digits = stream(
        "audio",
        "ac3",
        &[
            ("DURATION", "00:00:02.000000000"),
            ("NUMBER_OF_BYTES", "1000"),
        ],
    );
    assert_eq!(
        normalize(&nine_digits).bit_rate,
        Some(4_000),
        "mkvmerge's nine-digit DURATION counts (ADR 0012)"
    );
    let short = stream(
        "audio",
        "ac3",
        &[("DURATION", "00:00:00.5"), ("NUMBER_OF_BYTES", "1000")],
    );
    assert_eq!(normalize(&short).bit_rate, None, "under a second");
    let subtitle = stream("subtitle", "ass", &[("BPS", "100")]);
    assert_eq!(normalize(&subtitle).bit_rate, None, "only audio and video");
}

#[test]
fn codec_and_title_rules() {
    let format = FormatInfo::default();
    let normalize = |stream: &StreamInfo| {
        foxden_probe::media_stream(stream, &format, ProbedItem::Video).expect("stream")
    };
    let mut mjpeg = stream("video", "mjpeg", &[]);
    assert_eq!(normalize(&mjpeg).kind, MediaStreamType::EmbeddedImage);
    mjpeg.codec_tag_string = Some("MJPG".to_owned());
    assert_eq!(normalize(&mjpeg).kind, MediaStreamType::Video);
    let dvd = stream("subtitle", "dvd_subtitle", &[("title", "CC")]);
    let dvd = normalize(&dvd);
    assert_eq!(dvd.codec.as_deref(), Some("DVDSUB"));
    assert_eq!(dvd.title, None, "\"cc\" titles are dropped");
    let handler = stream("audio", "aac", &[("handler_name", "Commentary")]);
    assert_eq!(normalize(&handler).title.as_deref(), Some("Commentary"));
    let default_handler = stream("audio", "aac", &[("handler_name", "soundhandler")]);
    assert_eq!(normalize(&default_handler).title, None);
    let mut yuv = stream("video", "hevc", &[]);
    yuv.pix_fmt = Some("yuv420p10le".to_owned());
    assert_eq!(normalize(&yuv).bit_depth, Some(10));
}
