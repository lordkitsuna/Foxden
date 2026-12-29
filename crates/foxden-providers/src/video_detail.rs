//! `VideoDetail`: what `/x/streams/youtube/{id}` adds to a feed item.

use std::time::Duration;

use serde::Deserialize;

use crate::CodecDetails;
use crate::DashRepresentation;
use crate::DashTrack;
use crate::hls_master;
use crate::wire_values;

/// The detail of one YouTube video, fetched fresh when a user opens it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDetail {
    /// HTML.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub chapters: Vec<RemoteChapter>,
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub subtitles: Vec<RemoteSubtitle>,
    /// The DASH manifest (`/x/dash/{id}.mpd`), given when the detail was
    /// fetched with a key (rustpiped then plays it as the key's user);
    /// every request for it and its segments needs that key.
    #[serde(default)]
    pub dash: Option<String>,
    /// The formats YouTube offers, video-only ones and muxed ones.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub video_streams: Vec<RemoteFormat>,
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub audio_streams: Vec<RemoteFormat>,
}

impl VideoDetail {
    /// The formats as DASH representations (their ids the itags, as in
    /// rustpiped's manifest), the ones of a known kind only.
    #[must_use]
    pub fn representations(&self) -> Vec<DashRepresentation> {
        self.video_streams
            .iter()
            .chain(&self.audio_streams)
            .filter_map(RemoteFormat::representation)
            .collect()
    }
}

/// One of a video's formats (Piped's stream entry).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFormat {
    #[serde(default, deserialize_with = "wire_values::whole_unless_negative")]
    pub itag: Option<u64>,
    /// RFC 6381 (`avc1.640028`).
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    /// Bits per second; 0 when unknown.
    #[serde(default, deserialize_with = "wire_values::whole_unless_negative")]
    pub bitrate: Option<u64>,
    #[serde(default, deserialize_with = "wire_values::whole_unless_negative")]
    pub width: Option<u64>,
    #[serde(default, deserialize_with = "wire_values::whole_unless_negative")]
    pub height: Option<u64>,
    #[serde(default, deserialize_with = "wire_values::whole_unless_negative")]
    pub fps: Option<u64>,
    #[serde(default)]
    pub audio_track_locale: Option<String>,
}

impl RemoteFormat {
    fn representation(&self) -> Option<DashRepresentation> {
        let track = match self.mime_type.as_deref()?.split('/').next()? {
            "video" => DashTrack::Video,
            "audio" => DashTrack::Audio,
            _ => return None,
        };
        let known = |value: Option<u64>| value.filter(|value| *value > 0);
        let size = |value: Option<u64>| known(value).and_then(|value| u32::try_from(value).ok());
        Some(DashRepresentation {
            id: self.itag?.to_string(),
            track,
            codec: self.codec.as_deref().and_then(hls_master::codec_name),
            bandwidth: known(self.bitrate),
            width: size(self.width),
            height: size(self.height),
            #[expect(clippy::cast_precision_loss, reason = "frame rates are small")]
            frame_rate: known(self.fps).map(|fps| fps as f32),
            channels: None,
            language: self.audio_track_locale.clone(),
            details: self
                .codec
                .as_deref()
                .map(CodecDetails::from_codecs)
                .unwrap_or_default(),
        })
    }
}

/// A chapter marker.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteChapter {
    pub title: String,
    /// A proxied thumbnail.
    #[serde(default)]
    pub image: Option<String>,
    /// Where it starts; `None` when rustpiped sends none.
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    pub start: Option<Duration>,
}

/// A WebVTT subtitle track, offered as an external track.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubtitle {
    /// A proxied address serving WebVTT.
    pub url: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    /// The track's name, for people.
    #[serde(default)]
    pub name: Option<String>,
    /// The language code.
    #[serde(default)]
    pub code: Option<String>,
    /// Made by YouTube's speech recognition.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub auto_generated: bool,
}
