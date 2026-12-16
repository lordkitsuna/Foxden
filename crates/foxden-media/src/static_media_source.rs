//! An item's media source as Jellyfin builds it from the library
//! (`BaseItem.GetVersionInfo`, `MediaSourceManager.GetStaticMediaSources`
//! with the user's track preferences and playback permissions).

use foxden_core::ItemId;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TransportStreamTimestamp;
use foxden_core::VideoType;
use foxden_core::localization;

use crate::media_source::AudioIndexSource;
use crate::media_source::MediaProtocol;
use crate::media_source::MediaSource;
use crate::media_stream_selector;
use crate::media_stream_selector::SubtitleMode;

/// What a media source is built from: the item's stored facts and its
/// stored streams.
#[derive(Debug, Clone, Copy)]
pub struct SourceItem<'a> {
    pub id: ItemId,
    pub path: Option<&'a str>,
    /// The probed container name.
    pub container: Option<&'a str>,
    pub size: Option<i64>,
    pub run_time_ticks: Option<i64>,
    pub total_bitrate: Option<i32>,
    /// The peak bitrate measured at scan time.
    pub peak_bitrate: Option<i32>,
    /// Whether the item is a video (video items are files here).
    pub is_video: bool,
    pub timestamp: Option<TransportStreamTimestamp>,
    pub streams: &'a [MediaStream],
}

/// `GetPathProtocol`: by the path's scheme; local paths are files.
#[must_use]
pub fn path_protocol(path: &str) -> MediaProtocol {
    let starts = |prefix: &str| {
        path.get(..prefix.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
    };
    if starts("rtsp") {
        MediaProtocol::Rtsp
    } else if starts("rtmp") {
        MediaProtocol::Rtmp
    } else if starts("http") {
        MediaProtocol::Http
    } else if starts("rtp") {
        MediaProtocol::Rtp
    } else if starts("ftp") {
        MediaProtocol::Ftp
    } else if starts("udp") {
        MediaProtocol::Udp
    } else if path.contains("://") && !starts("file://") {
        MediaProtocol::Http
    } else {
        MediaProtocol::File
    }
}

/// `GetVersionInfo`: the source with the item's id (`N` form), its streams
/// and file facts. A file without a probed container takes its extension;
/// a remote playlist is not direct streamed; without a stored bitrate the
/// streams' bitrates add up.
#[must_use]
pub fn media_source(item: &SourceItem<'_>) -> MediaSource {
    let protocol = item.path.filter(|path| !path.is_empty()).map(path_protocol);
    let mut source = MediaSource::new(item.id.as_uuid().simple().to_string());
    source.path = item.path.map(str::to_owned);
    source.protocol = protocol.unwrap_or(MediaProtocol::File);
    source.size = item.size;
    source.run_time_ticks = item.run_time_ticks;
    source.streams = item.streams.to_vec();
    source.container = item
        .container
        .filter(|container| !container.is_empty())
        .map(str::to_owned);
    if item.is_video {
        source.video_type = Some(VideoType::VideoFile);
        source.timestamp = item.timestamp;
    }
    if source.container.is_none() && protocol == Some(MediaProtocol::File) {
        source.container = item.path.map(extension);
    }
    if let Some(path) = item.path.filter(|path| !path.is_empty()) {
        source.supports_direct_stream = supports_direct_stream(path, source.protocol);
    }
    source.bitrate = item
        .total_bitrate
        .or_else(|| inferred_bitrate(&source.streams));
    source.peak_bitrate = item.peak_bitrate;
    source
}

/// `Path.GetExtension(path).TrimStart('.')`: empty without one.
fn extension(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_owned())
        .unwrap_or_default()
}

/// `SupportsDirectStream`: files, and HTTP sources that are not playlists.
fn supports_direct_stream(path: &str, protocol: MediaProtocol) -> bool {
    match protocol {
        MediaProtocol::File => true,
        MediaProtocol::Http => !path.to_ascii_lowercase().contains(".m3u"),
        _ => false,
    }
}

/// `InferTotalBitrate`: the embedded streams' bitrates added up, when
/// any is known.
fn inferred_bitrate(streams: &[MediaStream]) -> Option<i32> {
    let total = streams
        .iter()
        .filter(|stream| !stream.is_external)
        .filter_map(|stream| stream.bit_rate)
        .fold(0_i32, i32::saturating_add);
    (total > 0).then_some(total)
}

/// A user's track preferences and remembered choices.
#[derive(Debug, Clone, Copy)]
pub struct TrackPreferences<'a> {
    pub audio_language: Option<&'a str>,
    pub play_default_audio_track: bool,
    pub remember_audio_selections: bool,
    pub subtitle_language: Option<&'a str>,
    pub subtitle_mode: SubtitleMode,
    pub remember_subtitle_selections: bool,
    /// The tracks last picked for this item (user data).
    pub saved_audio_index: Option<i32>,
    pub saved_subtitle_index: Option<i32>,
}

/// What the user may do with a source (playback permissions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackPermissions {
    pub audio_transcoding: bool,
    pub video_transcoding: bool,
    pub remuxing: bool,
}

/// `GetStaticMediaSources` for a user: default tracks from the
/// preferences, transcoding and remuxing from the permissions. `is_video`
/// and `is_audio` are the item's media type.
pub fn apply_user(
    source: &mut MediaSource,
    is_video: bool,
    is_audio: bool,
    preferences: &TrackPreferences<'_>,
    permissions: PlaybackPermissions,
) {
    if is_video {
        set_default_audio(source, preferences);
        set_default_subtitle(source, preferences);
        source.supports_transcoding = permissions.video_transcoding;
        source.supports_direct_stream = permissions.remuxing;
    } else if is_audio {
        source.default_audio_stream_index = source
            .streams
            .iter()
            .find(|stream| stream.kind == MediaStreamType::Audio)
            .map(|stream| stream.index);
        source.supports_transcoding = permissions.audio_transcoding;
    }
}

/// `NormalizeLanguage`: a known language as its three-letter codes (or
/// its name when that is a regional code).
fn languages(preference: Option<&str>) -> Vec<String> {
    let Some(language) = preference.filter(|language| !language.is_empty()) else {
        return Vec::new();
    };
    match localization::find_language(language) {
        Some(culture) if culture.name.contains('-') => vec![culture.name.clone()],
        Some(culture) => culture.three_letter_names.clone(),
        None => vec![language.to_owned()],
    }
}

/// `SetDefaultAudioStreamIndex`.
fn set_default_audio(source: &mut MediaSource, preferences: &TrackPreferences<'_>) {
    let has_audio = |index: i32| {
        source
            .streams
            .iter()
            .any(|stream| stream.kind == MediaStreamType::Audio && stream.index == index)
    };
    if preferences.remember_audio_selections
        && let Some(index) = preferences
            .saved_audio_index
            .filter(|index| has_audio(*index))
    {
        source.default_audio_stream_index = Some(index);
        source.default_audio_index_source = AudioIndexSource {
            user: true,
            ..AudioIndexSource::default()
        };
        return;
    }
    let preferred = languages(preferences.audio_language);
    source.default_audio_stream_index = media_stream_selector::default_audio_stream_index(
        &source.streams,
        &preferred,
        preferences.play_default_audio_track,
    );
    source.default_audio_index_source.default |= preferences.play_default_audio_track;
    source.default_audio_index_source.language |= !preferred.is_empty();
}

/// `SetDefaultSubtitleStreamIndex`: a remembered choice (-1 for none)
/// that still exists, else the selector's pick; also the subtitle scores.
fn set_default_subtitle(source: &mut MediaSource, preferences: &TrackPreferences<'_>) {
    let remembered = preferences.saved_subtitle_index.filter(|index| {
        preferences.remember_subtitle_selections
            && preferences.subtitle_mode != SubtitleMode::None
            && (*index == -1
                || source.streams.iter().any(|stream| {
                    stream.kind == MediaStreamType::Subtitle && stream.index == *index
                }))
    });
    if let Some(index) = remembered {
        source.default_subtitle_stream_index = Some(index);
        return;
    }
    let preferred = languages(preferences.subtitle_language);
    let audio_language = source.default_audio_stream_index.and_then(|index| {
        source
            .stream(MediaStreamType::Audio, index)
            .and_then(|stream| stream.language.clone())
    });
    let mode = preferences.subtitle_mode;
    source.default_subtitle_stream_index = media_stream_selector::default_subtitle_stream_index(
        &source.streams,
        &preferred,
        mode,
        audio_language.as_deref(),
    );
    source.subtitle_scores = media_stream_selector::subtitle_stream_scores(
        &source.streams,
        &preferred,
        mode,
        audio_language.as_deref(),
    );
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;
    use foxden_core::TransportStreamTimestamp;
    use foxden_core::VideoType;

    use super::PlaybackPermissions;
    use super::SourceItem;
    use super::TrackPreferences;
    use crate::media_source::MediaProtocol;
    use crate::media_stream_selector::SubtitleMode;

    fn streams() -> Vec<MediaStream> {
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.bit_rate = Some(4_000_000);
        let mut english = MediaStream::new(1, MediaStreamType::Audio);
        english.language = Some("eng".to_owned());
        english.bit_rate = Some(640_000);
        let mut german = MediaStream::new(2, MediaStreamType::Audio);
        german.language = Some("ger".to_owned());
        german.flags.is_default = true;
        let mut subtitle = MediaStream::new(3, MediaStreamType::Subtitle);
        subtitle.codec = Some("srt".to_owned());
        subtitle.language = Some("eng".to_owned());
        subtitle.is_external = true;
        subtitle.bit_rate = Some(100);
        vec![video, english, german, subtitle]
    }

    fn item<'a>(path: Option<&'a str>, streams: &'a [MediaStream]) -> SourceItem<'a> {
        SourceItem {
            id: ItemId::from_uuid(uuid::Uuid::from_u128(0xab)),
            path,
            container: None,
            size: Some(9),
            run_time_ticks: Some(10),
            total_bitrate: None,
            peak_bitrate: None,
            is_video: true,
            timestamp: Some(TransportStreamTimestamp::Valid),
            streams,
        }
    }

    #[test]
    fn protocols() {
        assert_eq!(super::path_protocol("/movies/a.mkv"), MediaProtocol::File);
        assert_eq!(
            super::path_protocol("HTTPS://host/a.m3u8"),
            MediaProtocol::Http
        );
        assert_eq!(super::path_protocol("rtsp://cam"), MediaProtocol::Rtsp);
        assert_eq!(super::path_protocol("rtmp://cam"), MediaProtocol::Rtmp);
        assert_eq!(super::path_protocol("rtp://cam"), MediaProtocol::Rtp);
        assert_eq!(super::path_protocol("ftp://host/a"), MediaProtocol::Ftp);
        assert_eq!(super::path_protocol("udp://239.0.0.1"), MediaProtocol::Udp);
        assert_eq!(super::path_protocol("smb://host/a"), MediaProtocol::Http);
        assert_eq!(super::path_protocol("file:///a"), MediaProtocol::File);
    }

    #[test]
    fn version_info() {
        let streams = streams();
        let source = super::media_source(&item(Some("/movies/Heat.MKV"), &streams));
        assert_eq!(source.id, "000000000000000000000000000000ab");
        assert_eq!(source.container.as_deref(), Some("MKV"), "the extension");
        assert_eq!(source.bitrate, Some(4_640_000), "embedded streams added up");
        assert_eq!(source.video_type, Some(VideoType::VideoFile));
        assert_eq!(source.timestamp, Some(TransportStreamTimestamp::Valid));
        assert_eq!((source.size, source.run_time_ticks), (Some(9), Some(10)));
        assert!(
            source.supports_direct_play
                && source.supports_direct_stream
                && source.supports_transcoding
        );
        assert_eq!(
            source.default_audio_stream_index, None,
            "set for a user only"
        );
        let mut probed = item(Some("/movies/Heat.mkv"), &streams);
        probed.container = Some("mkv,webm");
        probed.total_bitrate = Some(7);
        probed.is_video = false;
        let source = super::media_source(&probed);
        assert_eq!(source.container.as_deref(), Some("mkv,webm"));
        assert_eq!(source.bitrate, Some(7));
        assert_eq!((source.video_type, source.timestamp), (None, None));
        let playlist = super::media_source(&item(Some("http://host/live.M3U8"), &[]));
        assert_eq!(playlist.protocol, MediaProtocol::Http);
        assert_eq!(playlist.container, None, "no extension for remote paths");
        assert!(!playlist.supports_direct_stream);
        assert_eq!(playlist.bitrate, None);
        let pathless = super::media_source(&item(None, &[]));
        assert_eq!(pathless.protocol, MediaProtocol::File);
        assert_eq!(pathless.container, None);
        let rtsp = super::media_source(&item(Some("rtsp://cam"), &[]));
        assert!(!rtsp.supports_direct_stream);
    }

    fn preferences() -> TrackPreferences<'static> {
        TrackPreferences {
            audio_language: Some("English"),
            play_default_audio_track: false,
            remember_audio_selections: true,
            subtitle_language: Some("en"),
            subtitle_mode: SubtitleMode::Always,
            remember_subtitle_selections: true,
            saved_audio_index: None,
            saved_subtitle_index: None,
        }
    }

    const ALLOWED: PlaybackPermissions = PlaybackPermissions {
        audio_transcoding: true,
        video_transcoding: false,
        remuxing: false,
    };

    #[test]
    fn user_tracks() {
        let streams = streams();
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        super::apply_user(&mut source, true, false, &preferences(), ALLOWED);
        assert_eq!(
            source.default_audio_stream_index,
            Some(1),
            "English by language"
        );
        assert!(source.default_audio_index_source.language);
        assert!(!source.default_audio_index_source.default);
        assert_eq!(source.default_subtitle_stream_index, Some(3));
        assert_eq!(
            source.subtitle_scores.keys().copied().collect::<Vec<_>>(),
            [3]
        );
        assert!(!source.supports_transcoding && !source.supports_direct_stream);
        let mut remembered = preferences();
        remembered.saved_audio_index = Some(2);
        remembered.saved_subtitle_index = Some(-1);
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        super::apply_user(&mut source, true, false, &remembered, ALLOWED);
        assert_eq!(source.default_audio_stream_index, Some(2));
        assert!(source.default_audio_index_source.user);
        assert_eq!(
            source.default_subtitle_stream_index,
            Some(-1),
            "none, as picked"
        );
        assert!(source.subtitle_scores.is_empty());
    }

    #[test]
    fn forgotten_or_stale_choices() {
        let streams = streams();
        let mut forgetful = preferences();
        forgetful.remember_audio_selections = false;
        forgetful.remember_subtitle_selections = false;
        forgetful.saved_audio_index = Some(2);
        forgetful.saved_subtitle_index = Some(-1);
        forgetful.audio_language = None;
        forgetful.play_default_audio_track = true;
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        super::apply_user(&mut source, true, false, &forgetful, ALLOWED);
        assert_eq!(
            source.default_audio_stream_index,
            Some(2),
            "the default track"
        );
        assert!(
            source.default_audio_index_source.default
                && !source.default_audio_index_source.language
        );
        assert_eq!(source.default_subtitle_stream_index, Some(3));
        let mut stale = preferences();
        stale.saved_audio_index = Some(3);
        stale.saved_subtitle_index = Some(1);
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        super::apply_user(&mut source, true, false, &stale, ALLOWED);
        assert_eq!(
            source.default_audio_stream_index,
            Some(1),
            "3 is no audio stream"
        );
        assert_eq!(
            source.default_subtitle_stream_index,
            Some(3),
            "1 is no subtitle stream"
        );
        let mut no_subtitles = preferences();
        no_subtitles.subtitle_mode = SubtitleMode::None;
        no_subtitles.saved_subtitle_index = Some(3);
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        super::apply_user(&mut source, true, false, &no_subtitles, ALLOWED);
        assert_eq!(source.default_subtitle_stream_index, None);
    }

    #[test]
    fn audio_items() {
        let streams = streams();
        let mut source = super::media_source(&item(Some("/a.flac"), &streams));
        super::apply_user(&mut source, false, true, &preferences(), ALLOWED);
        assert_eq!(
            source.default_audio_stream_index,
            Some(1),
            "the first audio stream"
        );
        assert_eq!(source.default_subtitle_stream_index, None);
        assert!(
            source.supports_transcoding && source.supports_direct_stream,
            "remuxing is a video right"
        );
        let mut other = super::media_source(&item(Some("/a.jpg"), &streams));
        super::apply_user(&mut other, false, false, &preferences(), ALLOWED);
        assert_eq!(other.default_audio_stream_index, None);
        assert!(other.supports_transcoding, "untouched");
    }

    #[test]
    fn regional_language_preferences() {
        let mut portuguese = MediaStream::new(1, MediaStreamType::Audio);
        portuguese.language = Some("por".to_owned());
        let mut brazilian = MediaStream::new(2, MediaStreamType::Audio);
        brazilian.language = Some("pt-br".to_owned());
        let streams = [portuguese, brazilian];
        let mut source = super::media_source(&item(Some("/a.mkv"), &streams));
        let mut preferences = preferences();
        preferences.audio_language = Some("pt-br");
        super::apply_user(&mut source, true, false, &preferences, ALLOWED);
        assert_eq!(
            source.default_audio_stream_index,
            Some(2),
            "the regional code itself"
        );
    }
}
