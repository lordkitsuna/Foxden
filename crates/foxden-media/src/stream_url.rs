//! `StreamInfo.ToUrl` and `GetSubtitleProfiles`: the URLs a client plays
//! a decision and its subtitles from.

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

use crate::device_profile::ProfileType;
use crate::device_profile::StreamProtocol;
use crate::device_profile::SubtitleDeliveryMethod;
use crate::device_profile::SubtitleProfile;
use crate::device_profile::TranscodeSeekInfo;
use crate::media_source::MediaProtocol;
use crate::play_method::PlayMethod;
use crate::stream_info::StreamInfo;
use crate::subtitle_decision;
use crate::subtitle_decision::SubtitleTarget;

/// .NET's `bool.ToString()`.
const fn dotnet_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// The item id as .NET writes a `Guid` (`D`: lowercase with dashes).
fn item_id(info: &StreamInfo<'_>) -> String {
    info.item_id
        .map(|id| id.as_uuid())
        .unwrap_or_default()
        .hyphenated()
        .to_string()
}

/// `ToUrl`: `/audio|videos/{id}/stream.{container}` or `master.m3u8`,
/// with the decision as query parameters.
#[must_use]
pub fn to_url(
    info: &StreamInfo<'_>,
    base_url: Option<&str>,
    access_token: Option<&str>,
    query: Option<&str>,
) -> String {
    let mut url = base_url
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_owned();
    url.push_str(if info.media_type == ProfileType::Audio {
        "/audio/"
    } else {
        "/videos/"
    });
    url.push_str(&item_id(info));
    let is_hls = info.sub_protocol == StreamProtocol::Hls;
    let container = info
        .container
        .as_deref()
        .filter(|container| !container.is_empty());
    if is_hls {
        url.push_str("/master.m3u8?");
    } else {
        url.push_str("/stream");
        if let Some(container) = container {
            url.push('.');
            url.push_str(container);
        }
        url.push('?');
    }
    let mut add = |name: &str, value: &str| {
        url.push('&');
        url.push_str(name);
        url.push('=');
        url.push_str(value);
    };
    add_selection(info, &mut add);
    add_segments(info, container, &mut add);
    for (name, value) in [
        ("PlaySessionId", info.play_session_id.as_deref()),
        ("ApiKey", access_token),
        ("LiveStreamId", info.media_source.live_stream_id.as_deref()),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            add(name, value);
        }
    }
    if !info.is_direct_stream() {
        add_transcoding(info, &mut add);
    }
    add_tail(info, &mut add);
    if let Some(query) = query.filter(|query| !query.is_empty()) {
        url.push_str(query);
    }
    url
}

/// HLS segment settings, or the start position of a plain stream.
fn add_segments(info: &StreamInfo<'_>, container: Option<&str>, add: &mut impl FnMut(&str, &str)) {
    let is_hls = info.sub_protocol == StreamProtocol::Hls;
    if is_hls {
        if let Some(container) = container {
            add("SegmentContainer", container);
        }
        if let Some(length) = info.segment_length {
            add("SegmentLength", &length.to_string());
        }
        if let Some(minimum) = info.min_segments {
            add("MinSegments", &minimum.to_string());
        }
        add(
            "BreakOnNonKeyFrames",
            dotnet_bool(info.break_on_non_key_frames),
        );
    } else if info.start_position_ticks != 0 {
        add("StartTimeTicks", &info.start_position_ticks.to_string());
    }
}

/// Device, source, codecs, streams and limits.
fn add_selection(info: &StreamInfo<'_>, add: &mut impl FnMut(&str, &str)) {
    for (name, value) in [
        ("DeviceProfileId", info.device_profile_id.as_deref()),
        ("DeviceId", info.device_id.as_deref()),
        ("MediaSourceId", Some(info.media_source.id.as_str())),
    ] {
        if let Some(value) = value.filter(|value| !value.is_empty()) {
            add(name, value);
        }
    }
    if info.is_direct_stream() {
        add("Static", "true");
    }
    if !info.video_codecs.is_empty() {
        add("VideoCodec", &info.video_codecs.join(","));
    }
    if !info.audio_codecs.is_empty() {
        add("AudioCodec", &info.audio_codecs.join(","));
    }
    if let Some(index) = info.audio_stream_index {
        add("AudioStreamIndex", &index.to_string());
    }
    let burns_in = info.always_burn_in_subtitle_when_transcoding
        || info.subtitle_delivery_method != SubtitleDeliveryMethod::External;
    if let Some(index) = info
        .subtitle_stream_index
        .filter(|index| burns_in && *index != -1)
    {
        add("SubtitleStreamIndex", &index.to_string());
    }
    for (name, value) in [
        ("VideoBitrate", info.video_bitrate),
        ("AudioBitrate", info.audio_bitrate),
        ("AudioSampleRate", info.audio_sample_rate),
    ] {
        if let Some(value) = value {
            add(name, &value.to_string());
        }
    }
    if let Some(framerate) = info.max_framerate {
        add("MaxFramerate", &framerate.to_string());
    }
    if let Some(width) = info.max_width {
        add("MaxWidth", &width.to_string());
    }
    if let Some(height) = info.max_height {
        add("MaxHeight", &height.to_string());
    }
}

/// The transcoding switches.
fn add_transcoding(info: &StreamInfo<'_>, add: &mut impl FnMut(&str, &str)) {
    if info.require_non_anamorphic {
        add("RequireNonAnamorphic", "True");
    }
    if let Some(channels) = info.transcoding_max_audio_channels {
        add("TranscodingMaxAudioChannels", &channels.to_string());
    }
    for (name, value) in [
        (
            "EnableSubtitlesInManifest",
            info.enable_subtitles_in_manifest,
        ),
        ("EnableMpegtsM2TsMode", info.enable_mpegts_m2ts_mode),
        ("EstimateContentLength", info.estimate_content_length),
    ] {
        if value {
            add(name, "True");
        }
    }
    if info.transcode_seek_info != TranscodeSeekInfo::Auto {
        add("TranscodeSeekInfo", info.transcode_seek_info.as_str());
    }
    if info.copy_timestamps {
        add("CopyTimestamps", "True");
    }
    add(
        "RequireAvc",
        if info.require_avc { "true" } else { "false" },
    );
    add(
        "EnableAudioVbrEncoding",
        if info.enable_audio_vbr_encoding {
            "true"
        } else {
            "false"
        },
    );
}

/// The tag, subtitle method, codec options and reasons.
fn add_tail(info: &StreamInfo<'_>, add: &mut impl FnMut(&str, &str)) {
    if let Some(etag) = info
        .media_source
        .etag
        .as_deref()
        .filter(|etag| !etag.is_empty())
    {
        add("Tag", etag);
    }
    let method = info.subtitle_delivery_method;
    if info.subtitle_stream_index.is_some() && method != SubtitleDeliveryMethod::External {
        add("SubtitleMethod", method.as_str());
    }
    if info.subtitle_stream_index.is_some()
        && method == SubtitleDeliveryMethod::Embed
        && !info.subtitle_codecs.is_empty()
    {
        add("SubtitleCodec", &info.subtitle_codecs.join(","));
    }
    for (name, value) in info.stream_options() {
        // Spaces stripped: h264 profile names need no encoding then.
        add(name, &value.replace(' ', ""));
    }
    let reasons: Vec<&str> = info.transcode_reasons.names().collect();
    if !info.is_direct_stream() && !reasons.is_empty() {
        add("TranscodeReasons", &reasons.join(","));
    }
}

/// `SubtitleStreamInfo`: one subtitle stream and how the client gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleStreamInfo {
    pub url: Option<String>,
    pub language: Option<String>,
    pub name: String,
    pub is_forced: bool,
    pub format: Option<String>,
    pub display_title: Option<String>,
    pub index: i32,
    pub delivery_method: SubtitleDeliveryMethod,
    pub is_external_url: bool,
}

/// What `GetSubtitleProfiles` is asked for.
#[derive(Clone, Copy)]
pub struct SubtitleRequest<'a> {
    /// The device's subtitle profiles.
    pub profiles: &'a [SubtitleProfile],
    pub selected_only: bool,
    /// One entry per profile instead of the best one.
    pub all_profiles: bool,
    pub base_url: &'a str,
    pub access_token: Option<&'a str>,
    /// `DisplayTitle` for a stream.
    pub display_title: &'a dyn Fn(&MediaStream) -> Option<String>,
}

/// `GetSubtitleProfiles`: the selected subtitle stream first, then (unless
/// only it is asked for) the others.
#[must_use]
pub fn subtitle_profiles(
    info: &StreamInfo<'_>,
    request: &SubtitleRequest<'_>,
) -> Vec<SubtitleStreamInfo> {
    let source = info.media_source;
    let start = if info.sub_protocol == StreamProtocol::Hls
        || info.play_method != PlayMethod::Transcode
        || info.copy_timestamps
    {
        0
    } else {
        info.start_position_ticks
    };
    let subtitles = || {
        source
            .streams
            .iter()
            .filter(|stream| stream.kind == MediaStreamType::Subtitle)
    };
    let mut list = Vec::new();
    let selected = info.subtitle_stream_index;
    for stream in subtitles().filter(|stream| Some(stream.index) == selected) {
        add_profiles(&mut list, info, stream, request, start);
    }
    if !request.selected_only {
        for stream in subtitles().filter(|stream| Some(stream.index) != selected) {
            add_profiles(&mut list, info, stream, request, start);
        }
    }
    list
}

fn add_profiles(
    list: &mut Vec<SubtitleStreamInfo>,
    info: &StreamInfo<'_>,
    stream: &MediaStream,
    request: &SubtitleRequest<'_>,
    start: i64,
) {
    if request.all_profiles {
        for profile in request.profiles {
            list.push(subtitle_stream_info(
                info,
                stream,
                request,
                std::slice::from_ref(profile),
                start,
            ));
        }
    } else {
        list.push(subtitle_stream_info(
            info,
            stream,
            request,
            request.profiles,
            start,
        ));
    }
}

/// `GetSubtitleStreamInfo`: an external delivery gets a URL: the server's
/// subtitle endpoint, or the stream's own remote URL when it is used as
/// it is.
fn subtitle_stream_info(
    info: &StreamInfo<'_>,
    stream: &MediaStream,
    request: &SubtitleRequest<'_>,
    profiles: &[SubtitleProfile],
    start: i64,
) -> SubtitleStreamInfo {
    let source = info.media_source;
    let target = SubtitleTarget {
        play_method: info.play_method,
        container: info.container.as_deref(),
        sub_protocol: Some(info.sub_protocol),
    };
    let profile = subtitle_decision::subtitle_profile(source, stream, profiles, target);
    let mut result = SubtitleStreamInfo {
        url: None,
        language: stream.language.clone(),
        name: stream
            .language
            .clone()
            .unwrap_or_else(|| "Unknown".to_owned()),
        is_forced: stream.flags.is_forced,
        format: profile.format.clone(),
        display_title: (request.display_title)(stream),
        index: stream.index,
        delivery_method: profile.method,
        is_external_url: false,
    };
    if profile.method != SubtitleDeliveryMethod::External {
        return result;
    }
    let same_format = match (stream.codec.as_deref(), profile.format.as_deref()) {
        (Some(codec), Some(format)) => codec.eq_ignore_ascii_case(format),
        (None, None) => true,
        _ => false,
    };
    if source.protocol == MediaProtocol::File || !same_format || !stream.is_external {
        let mut url = format!(
            "{}/Videos/{}/{}/Subtitles/{}/{start}/Stream.{}",
            request.base_url,
            item_id(info),
            source.id,
            stream.index,
            profile.format.as_deref().unwrap_or_default(),
        );
        if let Some(token) = request.access_token.filter(|token| !token.is_empty()) {
            url = format!("{url}?ApiKey={token}");
        }
        result.url = Some(url);
    } else {
        result.url.clone_from(&stream.path);
        result.is_external_url = true;
    }
    result
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;
    use foxden_core::VideoType;

    use super::SubtitleRequest;
    use crate::device_profile::ProfileType;
    use crate::device_profile::StreamProtocol;
    use crate::device_profile::SubtitleDeliveryMethod;
    use crate::device_profile::SubtitleProfile;
    use crate::device_profile::TranscodeSeekInfo;
    use crate::media_source::MediaProtocol;
    use crate::media_source::MediaSource;
    use crate::play_method::PlayMethod;
    use crate::stream_info::StreamInfo;
    use crate::transcode_reasons::TranscodeReasons;

    const ID: &str = "0000000000000000000000000000000a";

    fn source() -> MediaSource {
        MediaSource::new(ID.to_owned())
    }

    #[test]
    fn blank() {
        let source = source();
        let info = StreamInfo::new(&source, ProfileType::Audio);
        assert_eq!(
            super::to_url(&info, Some("/test/"), Some("123"), None),
            format!(
                "/test/audio/00000000-0000-0000-0000-000000000000/stream?&MediaSourceId={ID}\
                 &ApiKey=123&RequireAvc=false&EnableAudioVbrEncoding=false"
            )
        );
        let video = StreamInfo::new(&source, ProfileType::Photo);
        assert!(
            super::to_url(&video, None, None, Some("&x=1")).starts_with("/videos/"),
            "not audio"
        );
        assert!(super::to_url(&video, None, None, Some("&x=1")).ends_with("&x=1"));
    }

    #[test]
    fn direct_play() {
        let mut source = source();
        source.etag = Some("tag".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        info.item_id = Some(ItemId::from_uuid(uuid::Uuid::from_u128(0xab)));
        info.play_method = PlayMethod::DirectPlay;
        info.container = Some("mkv".to_owned());
        info.device_id = Some("dev".to_owned());
        info.device_profile_id = Some("prof".to_owned());
        info.video_codecs = vec!["h264".to_owned()];
        info.audio_codecs = vec!["aac".to_owned()];
        info.audio_stream_index = Some(1);
        info.subtitle_stream_index = Some(3);
        info.subtitle_delivery_method = SubtitleDeliveryMethod::External;
        info.start_position_ticks = 50;
        info.transcode_reasons = TranscodeReasons::ContainerNotSupported;
        info.require_avc = true;
        assert_eq!(
            super::to_url(&info, Some(""), None, None),
            format!(
                "/videos/00000000-0000-0000-0000-0000000000ab/stream.mkv?&DeviceProfileId=prof\
                 &DeviceId=dev&MediaSourceId={ID}&Static=true&VideoCodec=h264&AudioCodec=aac\
                 &AudioStreamIndex=1&StartTimeTicks=50&Tag=tag"
            ),
            "no transcoding switches, external subtitles left out"
        );
        info.always_burn_in_subtitle_when_transcoding = true;
        assert!(super::to_url(&info, None, None, None).contains("&SubtitleStreamIndex=3&"));
        source.video_type = Some(VideoType::Dvd);
        let mut disc = StreamInfo::new(&source, ProfileType::Video);
        disc.play_method = PlayMethod::DirectPlay;
        assert!(
            !super::to_url(&disc, None, None, None).contains("Static"),
            "discs never stream as they are"
        );
    }

    #[test]
    fn hls_transcode() {
        let mut source = source();
        source.live_stream_id = Some("live".to_owned());
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        info.sub_protocol = StreamProtocol::Hls;
        info.container = Some("mp4".to_owned());
        info.video_codecs = vec!["h264".to_owned(), "hevc".to_owned()];
        info.subtitle_stream_index = Some(-1);
        info.video_bitrate = Some(2_000_000);
        info.audio_bitrate = Some(128_000);
        info.audio_sample_rate = Some(48_000);
        info.max_framerate = Some(23.976);
        info.max_width = Some(1920);
        info.max_height = Some(1080);
        info.segment_length = Some(6);
        info.min_segments = Some(2);
        info.start_position_ticks = 50;
        info.play_session_id = Some("session".to_owned());
        info.require_non_anamorphic = true;
        info.transcoding_max_audio_channels = Some(2);
        info.enable_subtitles_in_manifest = true;
        info.enable_mpegts_m2ts_mode = true;
        info.estimate_content_length = true;
        info.transcode_seek_info = TranscodeSeekInfo::Bytes;
        info.copy_timestamps = true;
        info.enable_audio_vbr_encoding = true;
        info.set_option(Some("h264"), "profile", "high, main".to_owned());
        info.transcode_reasons =
            TranscodeReasons::VideoCodecNotSupported | TranscodeReasons::ContainerNotSupported;
        assert_eq!(
            super::to_url(&info, Some("http://host/"), Some("key"), None),
            "http://host/videos/00000000-0000-0000-0000-000000000000/master.m3u8?\
             &MediaSourceId=0000000000000000000000000000000a&VideoCodec=h264,hevc\
             &SubtitleStreamIndex=-1&VideoBitrate=2000000&AudioBitrate=128000&AudioSampleRate=48000\
             &MaxFramerate=23.976&MaxWidth=1920&MaxHeight=1080&SegmentContainer=mp4&SegmentLength=6\
             &MinSegments=2&BreakOnNonKeyFrames=False&PlaySessionId=session&ApiKey=key&LiveStreamId=live\
             &RequireNonAnamorphic=True&TranscodingMaxAudioChannels=2&EnableSubtitlesInManifest=True\
             &EnableMpegtsM2TsMode=True&EstimateContentLength=True&TranscodeSeekInfo=Bytes\
             &CopyTimestamps=True&RequireAvc=false&EnableAudioVbrEncoding=true&SubtitleMethod=Encode\
             &h264-profile=high,main&TranscodeReasons=ContainerNotSupported,VideoCodecNotSupported"
                .replace("&SubtitleStreamIndex=-1", ""),
        );
        info.subtitle_delivery_method = SubtitleDeliveryMethod::Embed;
        info.subtitle_codecs = vec!["srt".to_owned()];
        info.break_on_non_key_frames = true;
        let url = super::to_url(&info, None, None, None);
        assert!(url.contains("&BreakOnNonKeyFrames=True&"));
        assert!(url.contains("&SubtitleMethod=Embed&SubtitleCodec=srt&"));
        info.sub_protocol = StreamProtocol::Http;
        let url = super::to_url(&info, None, None, None);
        assert!(
            url.contains("/stream.mp4?") && url.contains("&StartTimeTicks=50&"),
            "{url}"
        );
        assert!(!url.contains("Segment"));
    }

    fn subtitle(index: i32, codec: &str) -> MediaStream {
        let mut stream = MediaStream::new(index, MediaStreamType::Subtitle);
        stream.codec = Some(codec.to_owned());
        stream
    }

    fn subtitle_source() -> MediaSource {
        let mut source = source();
        let mut external = subtitle(2, "srt");
        external.is_external = true;
        external.path = Some("http://subs/a.srt".to_owned());
        external.language = Some("eng".to_owned());
        external.flags.is_forced = true;
        source.streams = vec![
            MediaStream::new(0, MediaStreamType::Video),
            subtitle(1, "pgssub"),
            external,
        ];
        source
    }

    fn external(format: &str) -> SubtitleProfile {
        SubtitleProfile {
            format: Some(format.to_owned()),
            method: SubtitleDeliveryMethod::External,
            didl_mode: None,
            language: None,
            container: None,
        }
    }

    fn title(stream: &MediaStream) -> Option<String> {
        Some(format!("title {}", stream.index))
    }

    #[test]
    fn subtitles() {
        let source = subtitle_source();
        let profiles = [external("srt"), external("vtt")];
        let request = SubtitleRequest {
            profiles: &profiles,
            selected_only: false,
            all_profiles: false,
            base_url: "http://host",
            access_token: Some("key"),
            display_title: &title,
        };
        let mut info = StreamInfo::new(&source, ProfileType::Video);
        info.play_method = PlayMethod::Transcode;
        info.start_position_ticks = 90;
        info.subtitle_stream_index = Some(2);
        let found = super::subtitle_profiles(&info, &request);
        assert_eq!(
            found.iter().map(|info| info.index).collect::<Vec<_>>(),
            [2, 1],
            "selected first"
        );
        let srt = &found[0];
        let expected = format!(
            "http://host/Videos/00000000-0000-0000-0000-000000000000/{ID}/Subtitles/2/90/Stream.srt?ApiKey=key"
        );
        assert_eq!(
            srt.url.as_deref(),
            Some(expected.as_str()),
            "local files go through the server"
        );
        assert!(!srt.is_external_url);
        assert_eq!(
            (
                srt.name.as_str(),
                srt.is_forced,
                srt.display_title.as_deref()
            ),
            ("eng", true, Some("title 2"))
        );
        assert_eq!(found[1].delivery_method, SubtitleDeliveryMethod::Encode);
        assert_eq!(
            (found[1].url.as_deref(), found[1].name.as_str()),
            (None, "Unknown")
        );
        info.play_method = PlayMethod::DirectPlay;
        let found = super::subtitle_profiles(&info, &request);
        let from_start = found[0]
            .url
            .as_deref()
            .is_some_and(|url| url.contains("/2/0/Stream.srt"));
        assert!(from_start, "only transcodes start later");
    }

    #[test]
    fn remote_subtitles() {
        let mut source = subtitle_source();
        source.protocol = MediaProtocol::Http;
        let profiles = [external("srt"), external("vtt")];
        let request = SubtitleRequest {
            profiles: &profiles,
            selected_only: true,
            all_profiles: true,
            base_url: "http://host",
            access_token: None,
            display_title: &title,
        };
        let mut remote = StreamInfo::new(&source, ProfileType::Video);
        remote.subtitle_stream_index = Some(2);
        remote.play_method = PlayMethod::Transcode;
        remote.copy_timestamps = true;
        remote.start_position_ticks = 90;
        let found = super::subtitle_profiles(&remote, &request);
        assert_eq!(found.len(), 2, "one per profile");
        assert_eq!(
            found[0].url.as_deref(),
            Some("http://subs/a.srt"),
            "the remote file itself"
        );
        assert!(found[0].is_external_url);
        let converted = found[1]
            .url
            .as_deref()
            .is_some_and(|url| url.ends_with("/2/0/Stream.vtt"));
        assert!(converted, "converted; timestamps copied");
        let mut unnamed = subtitle(3, "");
        unnamed.codec = None;
        unnamed.is_external = true;
        unnamed.path = Some("http://subs/b".to_owned());
        source.streams = vec![unnamed];
        let any = [SubtitleProfile {
            format: None,
            ..external("srt")
        }];
        let mut remote = StreamInfo::new(&source, ProfileType::Video);
        remote.subtitle_stream_index = Some(3);
        let request = SubtitleRequest {
            profiles: &any,
            ..request
        };
        let found = super::subtitle_profiles(&remote, &request);
        assert_eq!(
            found[0].url.as_deref(),
            Some("http://subs/b"),
            "no codec, no format: the same"
        );
    }
}
