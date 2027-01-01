//! `PlaybackInfo`: what the player asks the server before playing
//! (`POST Items/{id}/PlaybackInfo`, as jellyfin-web's `getPlaybackInfo`)
//! and the parts of the answer it reads, then `PlaybackPlan`: what to
//! play, as jellyfin-web's `createStreamInfo` decides it (ADR 0034).

use leptos::serde_json::Value;
use serde::Deserialize;
use serde::Serialize;

use crate::device_profile;
use crate::device_profile::DeviceProfile;

/// The request body (`PlaybackInfoDto`), the fields we send.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the API's PlaybackInfoDto fixes its shape"
)]
#[serde(rename_all = "PascalCase")]
pub struct PlaybackInfoRequest {
    pub device_profile: RequestProfile,
    pub max_streaming_bitrate: u32,
    pub start_time_ticks: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_source_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_stream_index: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle_stream_index: Option<i32>,
    pub is_playback: bool,
    pub auto_open_live_stream: bool,
    pub enable_direct_play: bool,
    pub enable_direct_stream: bool,
    pub enable_transcoding: bool,
    pub allow_video_stream_copy: bool,
    pub allow_audio_stream_copy: bool,
    /// jellyfin-web's `alwaysBurnInSubtitleWhenTranscoding` setting.
    pub always_burn_in_subtitle_when_transcoding: bool,
}

impl PlaybackInfoRequest {
    /// Asks how to play from `start_ticks` with `profile`, allowing every
    /// delivery, with the server's default streams.
    pub fn new(profile: RequestProfile, start_ticks: i64) -> Self {
        Self {
            max_streaming_bitrate: profile.max_streaming_bitrate(),
            device_profile: profile,
            start_time_ticks: start_ticks,
            media_source_id: None,
            audio_stream_index: None,
            subtitle_stream_index: None,
            is_playback: true,
            auto_open_live_stream: true,
            enable_direct_play: true,
            enable_direct_stream: true,
            enable_transcoding: true,
            allow_video_stream_copy: true,
            allow_audio_stream_copy: true,
            always_burn_in_subtitle_when_transcoding: false,
        }
    }
}

/// The device profile sent: ours, built from what the browser plays, or a
/// desktop app's own (its mpv plays far more).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RequestProfile {
    Browser(DeviceProfile),
    Native(Value),
}

impl RequestProfile {
    /// The profile's streaming limit, or the browser profile's.
    fn max_streaming_bitrate(&self) -> u32 {
        match self {
            Self::Browser(profile) => profile.max_streaming_bitrate,
            Self::Native(profile) => profile
                .get("MaxStreamingBitrate")
                .and_then(Value::as_u64)
                .and_then(|bitrate| u32::try_from(bitrate).ok())
                .unwrap_or(device_profile::MAX_STREAMING_BITRATE),
        }
    }
}

/// The answer (`PlaybackInfoResponse`), the fields we read.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PlaybackInfoAnswer {
    pub media_sources: Vec<SourceAnswer>,
    pub play_session_id: Option<String>,
    pub error_code: Option<String>,
}

/// One media source of the answer.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct SourceAnswer {
    pub id: Option<String>,
    pub container: Option<String>,
    /// The file's size in bytes.
    pub size: Option<i64>,
    /// The whole source's bit rate.
    pub bitrate: Option<i32>,
    pub supports_direct_play: bool,
    pub supports_direct_stream: bool,
    pub supports_transcoding: bool,
    pub transcoding_url: Option<String>,
    #[serde(rename = "ETag")]
    pub etag: Option<String>,
    pub default_audio_stream_index: Option<i32>,
    pub default_subtitle_stream_index: Option<i32>,
    pub media_streams: Vec<StreamAnswer>,
    pub media_attachments: Vec<AttachmentAnswer>,
}

/// One attached file of a media source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AttachmentAnswer {
    pub mime_type: Option<String>,
    pub delivery_url: Option<String>,
}

/// The font types jellyfin-web loads for its ASS renderer.
const FONT_TYPES: [&str; 6] = [
    "application/vnd.ms-opentype",
    "application/x-truetype-font",
    "font/otf",
    "font/ttf",
    "font/woff",
    "font/woff2",
];

/// One stream of a media source, the fields the track menus, subtitles
/// and the stats overlay read.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct StreamAnswer {
    pub index: i32,
    /// `Video`, `Audio`, `Subtitle`, ...
    pub r#type: String,
    pub display_title: Option<String>,
    pub language: Option<String>,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub bit_rate: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub real_frame_rate: Option<f32>,
    /// `SDR`, `HDR10`, `DOVI`, ...
    pub video_range_type: Option<String>,
    pub channels: Option<i32>,
    pub sample_rate: Option<i32>,
    /// `External`, `Encode`, `Embed`, `Hls`.
    pub delivery_method: Option<String>,
    pub delivery_url: Option<String>,
}

impl StreamAnswer {
    /// The address of an external subtitle track, relative to
    /// `<base href>`.
    pub fn external_url(&self) -> Option<String> {
        if self.delivery_method.as_deref() != Some("External") {
            return None;
        }
        let url = self.delivery_url.as_deref()?;
        Some(url.trim_start_matches('/').to_owned())
    }
}

/// How the player plays (`PlayMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayMethod {
    DirectPlay,
    DirectStream,
    Transcode,
}

impl PlayMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DirectPlay => "DirectPlay",
            Self::DirectStream => "DirectStream",
            Self::Transcode => "Transcode",
        }
    }
}

/// The source as a whole, for the stats overlay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceFacts {
    pub container: Option<String>,
    pub size: Option<i64>,
    pub bitrate: Option<i32>,
}

/// What the player plays.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackPlan {
    /// Relative to `<base href>`.
    pub url: String,
    pub play_method: PlayMethod,
    /// HLS (a transcode or remux) rather than a file.
    pub is_hls: bool,
    pub media_source_id: String,
    pub play_session_id: String,
    pub audio_stream_index: Option<i32>,
    pub subtitle_stream_index: Option<i32>,
    /// The source's streams (for the track menus).
    pub streams: Vec<StreamAnswer>,
    /// The source's fonts (for ASS subtitles), relative to `<base href>`.
    pub fonts: Vec<String>,
    pub source: SourceFacts,
}

/// Who asks, for the stream addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamCaller<'a> {
    /// `Videos` or `Audio`: where the item's streams are served.
    pub media_path: &'a str,
    pub item_id: &'a str,
    pub device_id: &'a str,
    pub api_key: &'a str,
}

impl PlaybackPlan {
    /// Where the chosen audio stream is among the file's audio tracks,
    /// when the file itself plays (the browser switches tracks then).
    pub fn audio_track_position(&self) -> Option<usize> {
        if self.is_hls {
            return None;
        }
        let chosen = self.audio_stream_index?;
        self.streams
            .iter()
            .filter(|stream| stream.r#type == "Audio" && stream.delivery_method.is_none())
            .position(|stream| stream.index == chosen)
    }

    /// Where the chosen subtitle stream is among the file's embedded
    /// subtitle tracks, when it is played from the file (mpv selects it).
    pub fn subtitle_track_position(&self) -> Option<usize> {
        let chosen = self.subtitle_stream_index?;
        self.streams
            .iter()
            .filter(|stream| {
                stream.r#type == "Subtitle" && stream.delivery_method.as_deref() == Some("Embed")
            })
            .position(|stream| stream.index == chosen)
    }

    /// The selected subtitle stream, when it is delivered apart.
    pub fn external_subtitle(&self) -> Option<&StreamAnswer> {
        let index = self.subtitle_stream_index?;
        self.streams
            .iter()
            .find(|stream| stream.index == index && stream.external_url().is_some())
    }

    /// This plan's sound alone (the audio-only mode, P37.2): the item's
    /// audio HLS (AAC, stereo) of the same source, play session and
    /// audio stream, without subtitles; fMP4 segments for our loader
    /// (`fmp4`), MPEG-TS for the browser's own HLS. The position is
    /// sought once loaded: HLS segments take no start time.
    #[must_use]
    pub fn sound_alone(&self, caller: StreamCaller<'_>, fmp4: bool) -> Self {
        let container = if fmp4 { "mp4" } else { "ts" };
        let mut url = format!(
            "Audio/{}/master.m3u8?mediaSourceId={}&deviceId={}&playSessionId={}\
             &audioCodec=aac&maxAudioChannels=2&transcodingMaxAudioChannels=2\
             &segmentContainer={container}&ApiKey={}",
            caller.item_id,
            self.media_source_id,
            caller.device_id,
            self.play_session_id,
            caller.api_key
        );
        if let Some(index) = self.audio_stream_index {
            url.push_str(&format!("&audioStreamIndex={index}"));
        }
        Self {
            url,
            play_method: PlayMethod::Transcode,
            is_hls: true,
            subtitle_stream_index: None,
            ..self.clone()
        }
    }

    /// The first source's plan: its file when the browser can play or
    /// direct-stream it (`stream.{container}?Static=true`), else its
    /// transcoding URL; none when the server offers neither.
    pub fn choose(answer: &PlaybackInfoAnswer, caller: StreamCaller<'_>) -> Option<Self> {
        let source = answer.media_sources.first()?;
        let media_source_id = source
            .id
            .clone()
            .unwrap_or_else(|| caller.item_id.to_owned());
        let (url, play_method, is_hls) = if source.supports_direct_play
            || source.supports_direct_stream
        {
            let container = source.container.as_deref().unwrap_or_default();
            let container = container
                .split(',')
                .next()
                .unwrap_or_default()
                .to_lowercase();
            let mut url = format!(
                "{}/{}/stream.{container}?Static=true&mediaSourceId={media_source_id}&deviceId={}&ApiKey={}",
                caller.media_path, caller.item_id, caller.device_id, caller.api_key
            );
            if let Some(tag) = &source.etag {
                url.push_str(&format!("&Tag={tag}"));
            }
            let method = if source.supports_direct_play {
                PlayMethod::DirectPlay
            } else {
                PlayMethod::DirectStream
            };
            (url, method, false)
        } else if source.supports_transcoding
            && let Some(url) = &source.transcoding_url
        {
            let is_hls = url.to_lowercase().contains(".m3u8");
            (
                url.trim_start_matches('/').to_owned(),
                PlayMethod::Transcode,
                is_hls,
            )
        } else {
            return None;
        };
        Some(Self {
            url,
            play_method,
            is_hls,
            media_source_id,
            play_session_id: answer.play_session_id.clone().unwrap_or_default(),
            audio_stream_index: source.default_audio_stream_index,
            subtitle_stream_index: source
                .default_subtitle_stream_index
                .filter(|index| *index >= 0),
            streams: source.media_streams.clone(),
            fonts: fonts(source, caller.api_key),
            source: SourceFacts {
                container: source.container.clone(),
                size: source.size,
                bitrate: source.bitrate,
            },
        })
    }
}

/// The addresses of `source`'s font attachments, with the API key (the
/// browser fetches them without our headers).
fn fonts(source: &SourceAnswer, api_key: &str) -> Vec<String> {
    let mut fonts = Vec::new();
    for attachment in &source.media_attachments {
        let is_font = attachment
            .mime_type
            .as_deref()
            .is_some_and(|mime| FONT_TYPES.contains(&mime));
        if let Some(url) = attachment.delivery_url.as_deref().filter(|_| is_font) {
            let url = url.trim_start_matches('/');
            let separator = if url.contains('?') { '&' } else { '?' };
            fonts.push(format!("{url}{separator}ApiKey={api_key}"));
        }
    }
    fonts
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALLER: StreamCaller<'static> = StreamCaller {
        media_path: "Videos",
        item_id: "abc",
        device_id: "dev",
        api_key: "key",
    };

    fn answer(json: &str) -> PlaybackInfoAnswer {
        serde_json::from_str(json).expect("an answer")
    }

    #[test]
    fn the_sound_alone_is_the_items_audio_hls() {
        let answer = answer(
            r#"{"MediaSources":[{"Id":"abc","Container":"mkv","SupportsDirectPlay":true,
                "DefaultAudioStreamIndex":2,"DefaultSubtitleStreamIndex":3}],
                "PlaySessionId":"s1"}"#,
        );
        let plan = PlaybackPlan::choose(&answer, CALLER).expect("a plan");
        let sound = plan.sound_alone(CALLER, true);
        assert_eq!(
            sound.url,
            "Audio/abc/master.m3u8?mediaSourceId=abc&deviceId=dev&playSessionId=s1\
             &audioCodec=aac&maxAudioChannels=2&transcodingMaxAudioChannels=2\
             &segmentContainer=mp4&ApiKey=key&audioStreamIndex=2"
        );
        assert_eq!(sound.play_method, PlayMethod::Transcode);
        assert!(sound.is_hls);
        assert_eq!(
            (sound.audio_stream_index, sound.subtitle_stream_index),
            (Some(2), None)
        );
        assert!(
            plan.sound_alone(CALLER, false)
                .url
                .contains("segmentContainer=ts")
        );
    }

    #[test]
    fn playable_files_stream_as_they_are() {
        let answer = answer(
            r#"{"MediaSources":[{"Id":"abc","Container":"mkv,webm","SupportsDirectPlay":true,
                "ETag":"t1","DefaultAudioStreamIndex":1,"DefaultSubtitleStreamIndex":-1}],
                "PlaySessionId":"s1"}"#,
        );
        let plan = PlaybackPlan::choose(&answer, CALLER).expect("a plan");
        assert_eq!(
            plan.url,
            "Videos/abc/stream.mkv?Static=true&mediaSourceId=abc&deviceId=dev&ApiKey=key&Tag=t1"
        );
        assert_eq!(plan.play_method, PlayMethod::DirectPlay);
        assert_eq!(
            (plan.audio_stream_index, plan.subtitle_stream_index),
            (Some(1), None)
        );
        assert_eq!(plan.play_session_id, "s1");
        assert!(plan.fonts.is_empty());
    }

    #[test]
    fn font_attachments_are_listed() {
        let answer = answer(
            r#"{"MediaSources":[{"Id":"abc","Container":"mkv","SupportsDirectPlay":true,
                "MediaAttachments":[
                    {"MimeType":"font/ttf","DeliveryUrl":"/Videos/abc/abc/Attachments/3"},
                    {"MimeType":"image/jpeg","DeliveryUrl":"/Videos/abc/abc/Attachments/4"},
                    {"MimeType":"application/vnd.ms-opentype","DeliveryUrl":"/Videos/abc/abc/Attachments/5"}]}]}"#,
        );
        let plan = PlaybackPlan::choose(&answer, CALLER).expect("a plan");
        assert_eq!(
            plan.fonts,
            [
                "Videos/abc/abc/Attachments/3?ApiKey=key",
                "Videos/abc/abc/Attachments/5?ApiKey=key"
            ]
        );
    }

    #[test]
    fn others_take_the_transcoding_url() {
        let answer = answer(
            r#"{"MediaSources":[{"Id":"abc","Container":"avi","SupportsTranscoding":true,
                "TranscodingUrl":"/videos/abc/master.m3u8?PlaySessionId=s2"}]}"#,
        );
        let plan = PlaybackPlan::choose(&answer, CALLER).expect("a plan");
        assert_eq!(
            plan.url, "videos/abc/master.m3u8?PlaySessionId=s2",
            "relative to the base"
        );
        assert!(plan.is_hls);
        assert_eq!(plan.play_method, PlayMethod::Transcode);
        let nothing = answer_none();
        assert_eq!(PlaybackPlan::choose(&nothing, CALLER), None);
    }

    fn answer_none() -> PlaybackInfoAnswer {
        answer(r#"{"MediaSources":[{"Id":"abc"}],"ErrorCode":"NoCompatibleStream"}"#)
    }
}
