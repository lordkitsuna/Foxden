//! Jellyfin's `StreamBuilderTests` (10.11.11) on its own fixtures
//! (`testdata/stream-builder`): device profiles through the API's DTO
//! conversion, read as the API reads request bodies; media sources read
//! the way Jellyfin's tests read them.
//! The cases are Jellyfin's `InlineData` rows (`cases.txt`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use foxden_api::device_profile_dto;
use foxden_core::DolbyVisionConfig;
use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::MediaOptions;
use foxden_media::MediaSource;
use foxden_media::PlayMethod;
use foxden_media::StreamBuilder;
use foxden_media::StreamInfo;
use foxden_media::TranscodeReasons;
use foxden_media::TranscoderSupport;
use foxden_media::device_profile::StreamProtocol;
use foxden_media::device_profile::TranscodeSeekInfo;
use foxden_media::stream_url;
use foxden_model::generated::objects;
use serde_json::Value;

/// Jellyfin's tests mock the transcoder: it supports nothing.
struct Nothing;

impl TranscoderSupport for Nothing {
    fn can_encode_to_audio_codec(&self, _codec: &str) -> bool {
        false
    }
}

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/stream-builder")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).expect("fixture JSON")
}

/// `MediaStreamType` by number, as some fixtures write it (absent is 0).
fn stream_type_names(source: &mut Value) {
    const NAMES: [&str; 6] = [
        "Audio",
        "Video",
        "Subtitle",
        "EmbeddedImage",
        "Data",
        "Lyric",
    ];
    let Some(streams) = source.get_mut("MediaStreams").and_then(Value::as_array_mut) else {
        return;
    };
    for stream in streams {
        let number = match stream.get("Type") {
            Some(Value::Number(number)) => number.as_u64().expect("a stream type"),
            Some(_) => continue,
            None => 0,
        };
        let name = NAMES[usize::try_from(number).expect("small")];
        stream["Type"] = Value::from(name);
    }
}

fn media_stream(dto: &objects::MediaStream) -> MediaStream {
    let kind: MediaStreamType = dto.r#type.as_str().parse().expect("stream type");
    let mut stream = MediaStream::new(dto.index, kind);
    stream.codec.clone_from(&dto.codec);
    stream.codec_tag.clone_from(&dto.codec_tag);
    stream.profile.clone_from(&dto.profile);
    stream.level = dto.level;
    stream.language.clone_from(&dto.language);
    stream.bit_rate = dto.bit_rate;
    stream.bit_depth = dto.bit_depth;
    stream.is_external = dto.is_external;
    stream.path.clone_from(&dto.path);
    stream.flags.is_default = dto.is_default;
    stream.flags.is_forced = dto.is_forced;
    stream.audio.channels = dto.channels;
    stream.audio.sample_rate = dto.sample_rate;
    let video = &mut stream.video;
    video.width = dto.width;
    video.height = dto.height;
    video.is_anamorphic = dto.is_anamorphic;
    video.is_interlaced = dto.is_interlaced;
    video.average_frame_rate = dto.average_frame_rate;
    video.real_frame_rate = dto.real_frame_rate;
    video.ref_frames = dto.ref_frames;
    video.is_avc = dto.is_avc;
    video.color_transfer.clone_from(&dto.color_transfer);
    video.hdr10_plus_present = dto.hdr10_plus_present_flag;
    video.dolby_vision = dto.dv_profile.map(|profile| DolbyVisionConfig {
        version_major: dto.dv_version_major.unwrap_or_default(),
        version_minor: dto.dv_version_minor.unwrap_or_default(),
        profile,
        level: dto.dv_level.unwrap_or_default(),
        rpu_present: dto.rpu_present_flag.unwrap_or_default(),
        el_present: dto.el_present_flag.unwrap_or_default(),
        bl_present: dto.bl_present_flag.unwrap_or_default(),
        bl_signal_compatibility_id: dto.dv_bl_signal_compatibility_id.unwrap_or_default(),
    });
    stream
}

fn media_source(name: &str) -> MediaSource {
    let mut json = fixture(&format!("MediaSourceInfo-{name}"));
    stream_type_names(&mut json);
    let bytes = serde_json::to_vec(&json).expect("JSON");
    let dto: objects::MediaSourceInfo =
        foxden_model::lenient::from_slice(&bytes).expect("MediaSourceInfo");
    let mut source = MediaSource::new(dto.id.clone().unwrap_or_default());
    source.path.clone_from(&dto.path);
    source.container.clone_from(&dto.container);
    source.size = dto.size;
    source.bitrate = dto.bitrate;
    source.run_time_ticks = dto.run_time_ticks;
    source.is_remote = dto.is_remote;
    source.is_infinite_stream = dto.is_infinite_stream;
    source.supports_direct_play = dto.supports_direct_play;
    source.supports_direct_stream = dto.supports_direct_stream;
    source.supports_transcoding = dto.supports_transcoding;
    source.use_most_compatible_transcoding_profile = dto.use_most_compatible_transcoding_profile;
    source.default_audio_stream_index = dto.default_audio_stream_index;
    source.default_subtitle_stream_index = dto.default_subtitle_stream_index;
    let streams = dto.media_streams.as_deref().unwrap_or_default();
    source.streams = streams.iter().map(media_stream).collect();
    let scores: BTreeMap<i32, i32> = streams
        .iter()
        .filter_map(|stream| Some((stream.index, stream.score?)))
        .collect();
    source.subtitle_scores = scores;
    source
}

/// `GetMediaOptions`.
fn media_options(device: &str, source: &str) -> MediaOptions {
    let bytes = serde_json::to_vec(&fixture(&format!("DeviceProfile-{device}"))).expect("JSON");
    // As the API reads request bodies (numbers in strings, any case).
    let dto: objects::DeviceProfile =
        foxden_model::lenient::from_slice(&bytes).expect("DeviceProfile");
    let source = media_source(source);
    let mut options = MediaOptions::new(device_profile_dto::to_media_profile(&dto));
    options.item_id = Some(ItemId::from_uuid(uuid::uuid!(
        "11D229B7-2D48-4B95-9F9B-49F6AB75E613"
    )));
    options.media_source_id = Some(source.id.clone());
    options.media_sources = vec![source];
    options.device_id = Some("test-deviceId".to_owned());
    options.allow_audio_stream_copy = true;
    options.allow_video_stream_copy = true;
    options.enable_direct_stream = false;
    options
}

/// One `InlineData` row of `cases.txt`.
struct Case {
    device: String,
    source: String,
    method: Option<PlayMethod>,
    why: TranscodeReasons,
    /// "DirectStream", "Remux" or "Transcode".
    mode: String,
    /// "HLS.ts", "HLS.mp4" or "http".
    protocol: String,
}

impl Case {
    fn label(&self) -> String {
        format!("{} / {}", self.device, self.source)
    }
}

/// The rows under `[theory]`.
fn cases(theory: &str) -> Vec<Case> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stream-builder/cases.txt");
    let text = std::fs::read_to_string(path).expect("cases.txt");
    let section = format!("[{theory}]");
    let mut rows = Vec::new();
    let mut inside = false;
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        if line.starts_with('[') {
            inside = line == section;
        } else if inside {
            rows.push(parse_case(line));
        }
    }
    assert!(!rows.is_empty(), "no cases for {theory}");
    rows
}

fn parse_case(line: &str) -> Case {
    let fields: Vec<&str> = line.split('|').map(str::trim).collect();
    let field = |at: usize| fields.get(at).copied().unwrap_or_default();
    let method = match field(2) {
        "DirectPlay" => Some(PlayMethod::DirectPlay),
        "Transcode" => Some(PlayMethod::Transcode),
        "null" => None,
        other => panic!("play method {other}"),
    };
    let mut why = TranscodeReasons::NONE;
    for name in field(3).split(',').filter(|name| !name.is_empty()) {
        why |= TranscodeReasons::from_name(name).unwrap_or_else(|| panic!("reason {name}"));
    }
    let or = |value: &str, default: &str| {
        if value.is_empty() {
            default.to_owned()
        } else {
            value.to_owned()
        }
    };
    Case {
        device: field(0).to_owned(),
        source: field(1).to_owned(),
        method,
        why,
        mode: or(field(4), "DirectStream"),
        protocol: or(field(5), "HLS.ts"),
    }
}

/// Failed checks of one case.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn ensure(&mut self, holds: bool, what: impl FnOnce() -> String) {
        if !holds {
            self.0.push(what());
        }
    }

    fn equal<T: PartialEq + std::fmt::Debug>(&mut self, actual: T, expected: T, what: &str) {
        if actual != expected {
            self.0
                .push(format!("{what}: {actual:?}, expected {expected:?}"));
        }
    }
}

/// Runs `prepare` and the checks on every case of `theory`, reporting all
/// failures at once.
fn run_theory(theory: &str, prepare: fn(&mut MediaOptions)) {
    let mut report = Vec::new();
    let cases = cases(theory);
    for case in &cases {
        let mut options = media_options(&case.device, &case.source);
        prepare(&mut options);
        let failures = check(case, &options);
        if !failures.0.is_empty() {
            report.push(format!("{}: {}", case.label(), failures.0.join("; ")));
        }
    }
    assert!(
        report.is_empty(),
        "{} of {} cases failed:\n{}",
        report.len(),
        cases.len(),
        report.join("\n")
    );
}

/// `BuildVideoItemSimpleTest`'s checks that need no URL, and the explicit
/// stream tests' index checks.
fn check(case: &Case, options: &MediaOptions) -> Failures {
    let mut failures = Failures::default();
    let info = match StreamBuilder::new(&Nothing).optimal_video_stream(options) {
        Ok(Some(info)) => info,
        other => {
            failures.0.push(format!(
                "no decision: {:?}",
                other.map(|info| info.is_some())
            ));
            return failures;
        }
    };
    if let Some(method) = case.method {
        failures.equal(info.play_method, method, "play method");
    }
    let names = |reasons: TranscodeReasons| reasons.names().collect::<Vec<_>>();
    failures.equal(names(info.transcode_reasons), names(case.why), "reasons");
    if options.audio_stream_index.is_some() {
        failures.equal(
            info.audio_stream_index,
            options.audio_stream_index,
            "audio index",
        );
        failures.equal(
            info.subtitle_stream_index,
            options.subtitle_stream_index,
            "subtitle index",
        );
    }
    check_url(case, &info, &mut failures);
    let video = info.target_video_stream();
    let audio = info.target_audio_stream();
    match case.method {
        Some(PlayMethod::DirectPlay) => {
            if let Some(codec) = video.and_then(|video| video.codec.clone()) {
                failures.equal(info.target_video_codec(), vec![codec], "video codec");
            }
            if let Some(codec) = audio.and_then(|audio| audio.codec.clone()) {
                failures.equal(info.target_audio_codec(), vec![codec], "audio codec");
            }
        }
        Some(PlayMethod::Transcode) => check_transcode(case, options, &info, &mut failures),
        Some(PlayMethod::DirectStream) => {}
        None => {
            failures.equal(info.sub_protocol, StreamProtocol::Http, "protocol");
            failures.ensure(!info.estimate_content_length, || {
                "estimates the length".to_owned()
            });
            failures.equal(
                info.transcode_seek_info,
                TranscodeSeekInfo::Auto,
                "seek info",
            );
        }
    }
    failures
}

/// `ParseUri`'s checks: the URL's file name and extension.
fn check_url(case: &Case, info: &StreamInfo<'_>, failures: &mut Failures) {
    let url = stream_url::to_url(info, Some("media:"), Some("ACCESSTOKEN"), None);
    let path = url.split('?').next().unwrap_or_default();
    let file = path.rsplit('/').next().unwrap_or_default();
    let (filename, extension) = file.rsplit_once('.').unwrap_or((file, ""));
    match case.method {
        Some(PlayMethod::DirectPlay) => {
            // Jellyfin has written the single container onto the source.
            let container = info
                .source_container
                .as_deref()
                .or(info.media_source.container.as_deref());
            let listed = container
                .unwrap_or_default()
                .split(',')
                .any(|entry| entry == extension);
            failures.ensure(listed, || {
                format!("{url}: extension not among {container:?}")
            });
            if case.mode == "DirectStream" {
                failures.equal(info.container.as_deref(), Some(extension), "URL container");
            }
        }
        Some(PlayMethod::Transcode) if case.protocol == "http" => {
            failures.equal(info.container.as_deref(), Some(extension), "URL container");
            failures.equal(filename, "stream", "URL file");
        }
        Some(PlayMethod::Transcode) => {
            failures.equal(extension, "m3u8", "URL extension");
            failures.equal(filename, "master", "URL file");
        }
        _ => failures.equal(filename, "stream", "URL file"),
    }
}

fn check_transcode(
    case: &Case,
    options: &MediaOptions,
    info: &StreamInfo<'_>,
    failures: &mut Failures,
) {
    failures.ensure(info.container.is_some(), || "no container".to_owned());
    failures.ensure(!info.video_codecs.is_empty(), || {
        "no video codecs".to_owned()
    });
    failures.ensure(!info.audio_codecs.is_empty(), || {
        "no audio codecs".to_owned()
    });
    let (container, protocol) = match case.protocol.as_str() {
        "http" => (info.container.as_deref(), StreamProtocol::Http),
        "HLS.mp4" => (Some("mp4"), StreamProtocol::Hls),
        _ => (Some("ts"), StreamProtocol::Hls),
    };
    failures.equal(info.container.as_deref(), container, "container");
    failures.equal(info.sub_protocol, protocol, "protocol");
    if case.mode == "Transcode" {
        let exempt = TranscodeReasons::CONTAINER
            | TranscodeReasons::DirectPlayError
            | TranscodeReasons::VideoRangeTypeNotSupported;
        if !info.transcode_reasons.intersects(exempt) {
            let source_videos = info
                .media_source
                .streams
                .iter()
                .filter(|stream| stream.kind == MediaStreamType::Video);
            for codec in source_videos.filter_map(|stream| stream.codec.clone()) {
                failures.ensure(!info.video_codecs.contains(&codec), || {
                    format!("{codec} is not transcoded")
                });
            }
        }
        return;
    }
    check_copies(case, info, failures);
    if case
        .why
        .intersects(TranscodeReasons::AudioCodecNotSupported)
    {
        check_audio_not_copied(options, info, failures);
    }
}

/// Direct stream and remux: the video is copied with its settings; the
/// audio is copied (remux) or not (direct stream).
fn check_copies(case: &Case, info: &StreamInfo<'_>, failures: &mut Failures) {
    let video = info.target_video_stream();
    let audio = info.target_audio_stream();
    let video_codec: Vec<String> = video
        .and_then(|video| video.codec.clone())
        .into_iter()
        .collect();
    failures.equal(info.target_video_codec(), video_codec, "copied video");
    if case.mode == "DirectStream" {
        if let Some(audio) = audio.filter(|audio| !audio.is_external) {
            if case
                .why
                .intersects(TranscodeReasons::AudioChannelsNotSupported)
            {
                let channels = info.capped_source_channels.or(audio.audio.channels);
                failures.equal(
                    channels,
                    info.transcoding_max_audio_channels,
                    "capped channels",
                );
            } else {
                let codec = audio.codec.clone().unwrap_or_default();
                failures.ensure(!info.audio_codecs.contains(&codec), || {
                    format!("{codec} is not transcoded")
                });
            }
        }
    } else {
        let codec = audio
            .and_then(|audio| audio.codec.clone())
            .unwrap_or_default();
        failures.equal(info.audio_codecs.clone(), vec![codec], "copied audio");
    }
    check_video_settings(info, failures);
}

/// The copied video's settings: profile, level, bit depth and bitrate.
fn check_video_settings(info: &StreamInfo<'_>, failures: &mut Failures) {
    let video = info.target_video_stream();
    failures.ensure(!info.estimate_content_length, || {
        "estimates the length".to_owned()
    });
    failures.equal(
        info.transcode_seek_info,
        TranscodeSeekInfo::Auto,
        "seek info",
    );
    let qualifier = info.target_video_codec().first().cloned();
    let qualifier = qualifier.as_deref();
    let profiles: Vec<String> = info
        .option(qualifier, "profile")
        .map(|profiles| profiles.split(',').map(str::to_lowercase).collect())
        .unwrap_or_default();
    let profile = video
        .and_then(|video| video.profile.as_deref())
        .unwrap_or_default()
        .to_lowercase();
    failures.ensure(profiles.contains(&profile), || {
        format!("profile {profile} not in {profiles:?}")
    });
    failures.equal(
        info.target_video_level(qualifier),
        video.and_then(|video| video.level),
        "level",
    );
    failures.equal(
        info.target_video_bit_depth(qualifier),
        video.and_then(|video| video.bit_depth),
        "bit depth",
    );
    let minimum = video.and_then(|video| video.bit_rate).unwrap_or_default();
    failures.ensure(info.video_bitrate.unwrap_or_default() >= minimum, || {
        "video bitrate below the source's".to_owned()
    });
}

fn check_audio_not_copied(options: &MediaOptions, info: &StreamInfo<'_>, failures: &mut Failures) {
    let audio = info.target_audio_stream();
    let mut not_copied = |stream: &MediaStream| {
        let codec = stream.codec.clone().unwrap_or_default();
        failures.ensure(!info.audio_codecs.contains(&codec), || {
            format!("{codec} is not transcoded")
        });
    };
    if options.audio_stream_index.is_some_and(|index| index >= 0) {
        if let Some(audio) = audio.filter(|audio| !audio.is_external) {
            not_copied(audio);
        }
        return;
    }
    let is_default = audio.is_some_and(|audio| audio.flags.is_default);
    let language = audio.and_then(|audio| audio.language.clone());
    let candidates = info.media_source.streams.iter().filter(|stream| {
        let candidate = if is_default {
            stream.flags.is_default
        } else {
            stream.language == language
        };
        stream.kind == MediaStreamType::Audio && candidate && !stream.is_external
    });
    for stream in candidates {
        not_copied(stream);
    }
}

#[test]
fn build_video_item_simple() {
    run_theory("BuildVideoItemSimple", |_| {});
}

#[test]
fn build_video_item_with_first_explicit_stream() {
    run_theory("BuildVideoItemWithFirstExplicitStream", |options| {
        let count = i32::try_from(options.media_sources[0].streams.len()).expect("few streams");
        options.audio_stream_index = Some(1);
        options.subtitle_stream_index = Some(count - 1);
    });
}

#[test]
fn build_video_item_with_direct_play_explicit_streams() {
    run_theory("BuildVideoItemWithDirectPlayExplicitStreams", |options| {
        let count = i32::try_from(options.media_sources[0].streams.len()).expect("few streams");
        if count > 0 {
            options.audio_stream_index = Some(count - 2);
            options.subtitle_stream_index = Some(count - 1);
        }
    });
}
