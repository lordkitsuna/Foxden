//! `MediaSource`: one playable version of an item and its streams, the
//! parts of Jellyfin's `MediaSourceInfo` that playback decisions read.

use std::collections::BTreeMap;

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_core::TransportStreamTimestamp;
use foxden_core::VideoType;

/// `MediaProtocol`: where the source is read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaProtocol {
    File,
    Http,
    Rtmp,
    Rtsp,
    Udp,
    Rtp,
    Ftp,
}

impl MediaProtocol {
    /// Jellyfin's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Http => "Http",
            Self::Rtmp => "Rtmp",
            Self::Rtsp => "Rtsp",
            Self::Udp => "Udp",
            Self::Rtp => "Rtp",
            Self::Ftp => "Ftp",
        }
    }
}

/// `AudioIndexSource`: where the source's default audio stream came
/// from (flags; none set means no preference).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioIndexSource {
    /// The user picked the track.
    pub user: bool,
    /// The user's audio language.
    pub language: bool,
    /// The file's default track.
    pub default: bool,
}

/// A playable source. The `supports_*` switches are on unless the source
/// rules a method out (Jellyfin's defaults).
#[derive(Debug, Clone, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Jellyfin's media source has these switches"
)]
pub struct MediaSource {
    pub id: String,
    pub path: Option<String>,
    pub protocol: MediaProtocol,
    /// Jellyfin's container name, possibly a list ("mov,mp4,m4a").
    pub container: Option<String>,
    pub size: Option<i64>,
    /// Total bit rate in bit/s.
    pub bitrate: Option<i32>,
    /// The highest bitrate over a few seconds, measured at scan time
    /// (ADR 0019).
    pub peak_bitrate: Option<i32>,
    pub run_time_ticks: Option<i64>,
    pub is_remote: bool,
    /// A live stream without an end.
    pub is_infinite_stream: bool,
    pub supports_direct_play: bool,
    pub supports_direct_stream: bool,
    pub supports_transcoding: bool,
    /// Transcode only to MPEG-TS profiles.
    pub use_most_compatible_transcoding_profile: bool,
    pub video_type: Option<VideoType>,
    pub timestamp: Option<TransportStreamTimestamp>,
    /// The source's version tag (`ETag`), for stream URLs.
    pub etag: Option<String>,
    /// The open live stream the source belongs to.
    pub live_stream_id: Option<String>,
    pub streams: Vec<MediaStream>,
    pub default_audio_stream_index: Option<i32>,
    pub default_audio_index_source: AudioIndexSource,
    pub default_subtitle_stream_index: Option<i32>,
    /// Subtitle streams' scores from the user's subtitle preferences
    /// (`MediaStream.Score`), by stream index.
    pub subtitle_scores: BTreeMap<i32, i32>,
}

impl MediaSource {
    /// A local file source with every method allowed and nothing else
    /// known.
    #[must_use]
    pub fn new(id: String) -> Self {
        Self {
            id,
            path: None,
            protocol: MediaProtocol::File,
            container: None,
            size: None,
            bitrate: None,
            peak_bitrate: None,
            run_time_ticks: None,
            is_remote: false,
            is_infinite_stream: false,
            supports_direct_play: true,
            supports_direct_stream: true,
            supports_transcoding: true,
            use_most_compatible_transcoding_profile: false,
            video_type: None,
            timestamp: None,
            etag: None,
            live_stream_id: None,
            streams: Vec::new(),
            default_audio_stream_index: None,
            default_audio_index_source: AudioIndexSource::default(),
            default_subtitle_stream_index: None,
            subtitle_scores: BTreeMap::new(),
        }
    }

    /// `GetDefaultAudioStream`: the audio stream at `index`, else the
    /// default audio stream, else the first (-1, Jellyfin's "none", matches
    /// no stream).
    #[must_use]
    pub fn default_audio_stream(&self, index: Option<i32>) -> Option<&MediaStream> {
        let audio = || {
            self.streams
                .iter()
                .filter(|stream| stream.kind == MediaStreamType::Audio)
        };
        if let Some(wanted) = index
            && let Some(stream) = audio().find(|stream| stream.index == wanted)
        {
            return Some(stream);
        }
        audio()
            .find(|stream| stream.flags.is_default)
            .or_else(|| audio().next())
    }

    /// `VideoStream`: the first video stream.
    #[must_use]
    pub fn video_stream(&self) -> Option<&MediaStream> {
        self.streams
            .iter()
            .find(|stream| stream.kind == MediaStreamType::Video)
    }

    /// `GetMediaStream`: the stream of `kind` at `index`.
    #[must_use]
    pub fn stream(&self, kind: MediaStreamType, index: i32) -> Option<&MediaStream> {
        self.streams
            .iter()
            .find(|stream| stream.kind == kind && stream.index == index)
    }

    /// `GetStreamCount`: how many streams are of `kind`; `None` when the
    /// source has no streams at all.
    #[must_use]
    pub fn stream_count(&self, kind: MediaStreamType) -> Option<i32> {
        if self.streams.is_empty() {
            return None;
        }
        let count = self
            .streams
            .iter()
            .filter(|stream| stream.kind == kind)
            .count();
        Some(i32::try_from(count).unwrap_or(i32::MAX))
    }

    /// `IsSecondaryAudio`: whether `stream` is not the first embedded
    /// audio stream (external streams never are); `None` without embedded
    /// audio.
    #[must_use]
    pub fn is_secondary_audio(&self, stream: &MediaStream) -> Option<bool> {
        if stream.is_external {
            return Some(false);
        }
        self.streams
            .iter()
            .find(|candidate| candidate.kind == MediaStreamType::Audio && !candidate.is_external)
            .map(|first| first.index != stream.index)
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::MediaSource;

    fn source() -> MediaSource {
        let mut source = MediaSource::new("a".to_owned());
        source.streams = vec![
            MediaStream::new(0, MediaStreamType::Video),
            MediaStream::new(1, MediaStreamType::Audio),
            MediaStream::new(2, MediaStreamType::Audio),
            MediaStream::new(3, MediaStreamType::Subtitle),
        ];
        source
    }

    #[test]
    fn default_audio() {
        let mut source = source();
        let index = |stream: Option<&MediaStream>| stream.map(|stream| stream.index);
        assert_eq!(index(source.default_audio_stream(Some(2))), Some(2));
        assert_eq!(
            index(source.default_audio_stream(Some(3))),
            Some(1),
            "not audio"
        );
        assert_eq!(index(source.default_audio_stream(None)), Some(1));
        source.streams[2].flags.is_default = true;
        assert_eq!(index(source.default_audio_stream(Some(-1))), Some(2));
        assert_eq!(index(source.default_audio_stream(Some(1))), Some(1));
        source
            .streams
            .retain(|stream| stream.kind != MediaStreamType::Audio);
        assert_eq!(index(source.default_audio_stream(None)), None);
    }

    #[test]
    fn lookups() {
        let mut source = source();
        assert_eq!(source.video_stream().map(|stream| stream.index), Some(0));
        assert!(source.stream(MediaStreamType::Subtitle, 3).is_some());
        assert!(source.stream(MediaStreamType::Audio, 3).is_none());
        assert_eq!(source.stream_count(MediaStreamType::Audio), Some(2));
        assert_eq!(source.stream_count(MediaStreamType::Data), Some(0));
        let second = source.streams[2].clone();
        assert_eq!(source.is_secondary_audio(&second), Some(true));
        assert_eq!(source.is_secondary_audio(&source.streams[1]), Some(false));
        source.streams[1].is_external = true;
        assert_eq!(
            source.is_secondary_audio(&second),
            Some(false),
            "first embedded"
        );
        assert_eq!(source.is_secondary_audio(&source.streams[1]), Some(false));
        source.streams.clear();
        assert_eq!(source.is_secondary_audio(&second), None);
        assert_eq!(source.stream_count(MediaStreamType::Audio), None);
    }
}
