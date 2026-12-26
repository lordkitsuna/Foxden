//! Playing rustpiped's videos (ADR 0010, P20.9d): an episode whose
//! path is `rustpiped://<owner>/youtube/video/<id>` plays rustpiped's
//! HLS playlist (`/x/hls/<id>.m3u8`), read when playback starts.
//!
//! - Clients get the master playlist as a remote HTTP source (container
//!   `hls`), capped with `maxHeight` to the tallest variant within their
//!   bitrate limit; those that take HLS play it directly, and the static
//!   stream route redirects to it.
//! - The transcoder reads one variant's playlist, with the audio
//!   rendition as a second input, never the master: ffmpeg would open
//!   every variant and number their streams in its own order.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use axum::http::StatusCode;
use foxden_core::Item;
use foxden_core::MediaStream;
use foxden_core::MediaStreamType;
use foxden_media::EncodingRequest;
use foxden_media::MediaProtocol;
use foxden_media::MediaSource;
use foxden_model::generated::enums::PlaybackErrorCode;
use foxden_providers::HlsMaster;
use foxden_providers::HlsVariant;
use foxden_providers::RemoteService;
use foxden_providers::RemoteSubtitle;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use foxden_providers::RustpipedKey;
use foxden_providers::TwitchLogin;
use foxden_providers::VideoId;
use reqwest::Url;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::ConfigError;
use crate::rustpiped::remote_detail;
use crate::rustpiped::rustpiped_routes;

/// How long a fetched master playlist is used again (stream requests of
/// one playback each read the source).
const KEEP: Duration = Duration::from_secs(5 * 60);
/// Master playlists kept at most.
const MAX_KEPT: usize = 256;

/// Why a rustpiped video cannot be played.
#[derive(Debug, thiserror::Error)]
pub enum RemotePlaybackError {
    /// No rustpiped address is set.
    #[error("no rustpiped address is set")]
    NoAddress,
    /// `rustpiped.toml` cannot be read.
    #[error("rustpiped settings: {0}")]
    Settings(#[from] ConfigError),
    /// rustpiped refused, or answered with something else than a
    /// playlist; its message.
    #[error(transparent)]
    Rustpiped(#[from] RustpipedError),
    /// The database failed (the owner's link, the item's chapters).
    #[error("database: {0}")]
    Database(#[from] foxden_db::Error),
}

impl RemotePlaybackError {
    /// The `PlaybackInfo` error clients show.
    #[must_use]
    pub fn error_code(&self) -> PlaybackErrorCode {
        match self {
            Self::Rustpiped(RustpipedError::RateLimited { .. }) => {
                PlaybackErrorCode::RateLimitExceeded
            }
            // Refused for everyone (age-restricted), or for this server
            // (members-only, private, another country).
            Self::Rustpiped(RustpipedError::Unplayable {
                reason: Some(reason),
                ..
            }) if matches!(
                reason.as_str(),
                "age_restricted" | "members_only" | "private" | "geo_blocked"
            ) =>
            {
                PlaybackErrorCode::NotAllowed
            }
            _ => PlaybackErrorCode::NoCompatibleStream,
        }
    }
}

impl From<RemotePlaybackError> for ApiError {
    fn from(error: RemotePlaybackError) -> Self {
        let status = match &error {
            RemotePlaybackError::Rustpiped(RustpipedError::NotFound { .. }) => {
                StatusCode::NOT_FOUND
            }
            RemotePlaybackError::Rustpiped(RustpipedError::RateLimited { .. }) => {
                StatusCode::TOO_MANY_REQUESTS
            }
            RemotePlaybackError::Rustpiped(_) => StatusCode::BAD_GATEWAY,
            RemotePlaybackError::NoAddress | RemotePlaybackError::Settings(_) => {
                StatusCode::SERVICE_UNAVAILABLE
            }
            RemotePlaybackError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        tracing::warn!(%error, "a rustpiped video cannot be played");
        Self::Exception(status)
    }
}

/// The master playlists read lately, by video id.
#[derive(Debug, Default)]
pub struct RemotePlaylists {
    kept: Mutex<HashMap<String, Kept>>,
}

#[derive(Debug)]
struct Kept {
    read: Instant,
    playlist: Arc<Playlist>,
}

/// A video's master playlist and its address (without `maxHeight`),
/// and its subtitles (from its detail).
#[derive(Debug)]
pub struct Playlist {
    address: Url,
    master: HlsMaster,
    subtitles: Vec<RemoteSubtitle>,
    /// A live broadcast: endless.
    is_live: bool,
    /// Whether the address takes `maxHeight` (YouTube's playlists do;
    /// Twitch's do not).
    takes_max_height: bool,
}

impl RemotePlaylists {
    fn get(&self, key: &str) -> Option<Arc<Playlist>> {
        let kept = self
            .kept
            .lock()
            .expect("the playlist cache is not poisoned");
        kept.get(key)
            .filter(|kept| kept.read.elapsed() < KEEP)
            .map(|kept| Arc::clone(&kept.playlist))
    }

    fn put(&self, key: &str, playlist: Arc<Playlist>) {
        let mut kept = self
            .kept
            .lock()
            .expect("the playlist cache is not poisoned");
        if kept.len() >= MAX_KEPT {
            kept.retain(|_, kept| kept.read.elapsed() < KEEP);
        }
        if kept.len() < MAX_KEPT {
            let read = Instant::now();
            kept.insert(key.to_owned(), Kept { read, playlist });
        }
    }
}

/// Limits a variant is chosen within.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VariantLimits {
    pub max_bitrate: Option<i64>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
}

impl VariantLimits {
    /// The limits of a transcoding request.
    #[must_use]
    pub fn of_request(request: &EncodingRequest) -> Self {
        let positive = |value: Option<i32>| {
            value
                .and_then(|value| u32::try_from(value).ok())
                .filter(|value| *value > 0)
        };
        Self {
            max_bitrate: request
                .video_bit_rate
                .map(i64::from)
                .filter(|bitrate| *bitrate > 0),
            max_width: positive(request.max_width.or(request.width)),
            max_height: positive(request.max_height.or(request.height)),
        }
    }

    fn allows(self, variant: &HlsVariant) -> bool {
        let within = |value: Option<u32>, limit: Option<u32>| match (value, limit) {
            (Some(value), Some(limit)) => value <= limit,
            _ => true,
        };
        let bitrate_within = match (variant.bandwidth, self.max_bitrate) {
            (Some(bandwidth), Some(limit)) => {
                i64::try_from(bandwidth).is_ok_and(|bandwidth| bandwidth <= limit)
            }
            _ => true,
        };
        bitrate_within
            && within(variant.width, self.max_width)
            && within(variant.height, self.max_height)
    }
}

/// The YouTube video `item` plays, when it is one of rustpiped's.
#[must_use]
pub fn video_of(item: &Item) -> Option<VideoId> {
    let rest = item.path.as_deref()?.strip_prefix("rustpiped://")?;
    let (_owner, rest) = rest.split_once('/')?;
    let id = rest.strip_prefix("youtube/video/")?;
    (!id.is_empty() && !id.contains('/')).then(|| VideoId::new(id.to_owned()))
}

/// The user whose rustpiped library `item` is in.
#[must_use]
pub fn owner_of(item: &Item) -> Option<Uuid> {
    let rest = item.path.as_deref()?.strip_prefix("rustpiped://")?;
    let (owner, _) = rest.split_once('/')?;
    Uuid::parse_str(owner).ok()
}

/// `item`'s master playlist, read lately or now; None when `item` is
/// not rustpiped's.
///
/// # Errors
/// No address is set, or rustpiped fails.
pub async fn playlist(
    state: &AppState,
    item: &Item,
) -> Result<Option<Arc<Playlist>>, RemotePlaybackError> {
    let video = video_of(item);
    let twitch_channel = twitch_live_of(item);
    let twitch_vod = twitch_vod_of(item);
    // A YouTube video without a run time is a stream live now (its
    // recording gets one when the sync hears that it ended).
    let is_live = twitch_channel.is_some() || (video.is_some() && item.run_time_ticks.is_none());
    let key = match (&video, &twitch_channel, &twitch_vod) {
        // The recording is not the stream's playlist kept a while.
        (Some(video), _, _) if is_live => format!("youtube-live:{}", video.as_str()),
        (Some(video), _, _) => format!("youtube:{}", video.as_str()),
        (None, Some(channel), _) => format!("twitch:{channel}"),
        (None, None, Some(vod)) => format!("twitch-vod:{vod}"),
        (None, None, None) => return Ok(None),
    };
    if let Some(playlist) = state.rustpiped.playlists.get(&key) {
        return Ok(Some(playlist));
    }
    let address = rustpiped_routes::load_settings(state)?.address;
    if address.is_empty() {
        return Err(RemotePlaybackError::NoAddress);
    }
    let client = RustpipedClient::without_key(&state.rustpiped.http, &address)?;
    let url = match (&video, twitch_channel, twitch_vod) {
        (Some(video), _, _) => client.video_playlist(video, None)?,
        (None, Some(channel), _) => twitch_live_playlist(state, &address, item, &channel).await?,
        (None, None, Some(vod)) => client.twitch_vod_playlist(&vod)?,
        (None, None, None) => return Ok(None),
    };
    let master = client.master_playlist(url.clone()).await?;
    if master.variants.is_empty() {
        let message = "the playlist has no variant".to_owned();
        return Err(RustpipedError::InvalidAnswer(message).into());
    }
    // Subtitles are a bonus: playback goes on without them. Only those
    // on rustpiped's own address: the subtitle routes fetch them, and
    // would read a path as a file.
    let origin = client.origin();
    let subtitles = match remote_detail::detail(state, item).await {
        Ok(detail) => detail
            .map(|detail| {
                let mut own = detail.subtitles.clone();
                own.retain(|subtitle| origin.holds(&subtitle.url));
                own
            })
            .unwrap_or_default(),
        Err(error) => {
            tracing::warn!(%error, "no subtitles for a rustpiped video");
            Vec::new()
        }
    };
    let playlist = Arc::new(Playlist {
        address: url,
        master,
        subtitles,
        is_live,
        takes_max_height: video.is_some(),
    });
    state.rustpiped.playlists.put(&key, Arc::clone(&playlist));
    Ok(Some(playlist))
}

/// The Twitch channel whose live broadcast `item` is
/// (`rustpiped://<owner>/twitch/live/<channel>/<broadcast>`).
#[must_use]
pub fn twitch_live_of(item: &Item) -> Option<String> {
    let rest = item.path.as_deref()?.strip_prefix("rustpiped://")?;
    let (_owner, rest) = rest.split_once('/')?;
    let (channel, _broadcast) = rest.strip_prefix("twitch/live/")?.split_once('/')?;
    (!channel.is_empty()).then(|| channel.to_owned())
}

/// The saved Twitch broadcast `item` is
/// (`rustpiped://<owner>/twitch/vod/<channel>/<vod>`).
#[must_use]
pub fn twitch_vod_of(item: &Item) -> Option<String> {
    let rest = item.path.as_deref()?.strip_prefix("rustpiped://")?;
    let (_owner, rest) = rest.split_once('/')?;
    let (_channel, vod) = rest.strip_prefix("twitch/vod/")?.split_once('/')?;
    (!vod.is_empty() && !vod.contains('/')).then(|| vod.to_owned())
}

/// The live playlist of `channel`, by the login it has now (logins
/// change; ids do not), from the owner's live list.
async fn twitch_live_playlist(
    state: &AppState,
    address: &str,
    item: &Item,
    channel: &str,
) -> Result<Url, RemotePlaybackError> {
    let offline = || {
        RemotePlaybackError::Rustpiped(RustpipedError::Unavailable {
            message: "the channel is not live".to_owned(),
            reason: Some("offline".to_owned()),
        })
    };
    let Some(owner) = owner_of(item) else {
        return Err(offline());
    };
    let Some(account) = state.database.rustpiped_accounts().get(owner).await? else {
        return Err(offline());
    };
    let key = RustpipedKey::new(account.api_key);
    let client = RustpipedClient::try_new(&state.rustpiped.http, address, &key)?;
    let login = client
        .live()
        .await?
        .into_iter()
        .find(|live| live.service == RemoteService::Twitch && live.id == channel)
        .and_then(|live| live.login)
        .ok_or_else(offline)?;
    Ok(client.twitch_live_playlist(&TwitchLogin::new(login))?)
}

impl Playlist {
    /// Makes `source` the master playlist for a client: a remote HTTP
    /// source capped to the tallest variant within `limits`, with that
    /// variant's video and the audio as its streams.
    pub fn play_directly(&self, source: &mut MediaSource, limits: VariantLimits) {
        let variant = self.variant(limits);
        let mut address = self.address.clone();
        if let Some(height) = variant.height.filter(|_| self.takes_max_height) {
            address
                .query_pairs_mut()
                .append_pair("maxHeight", &height.to_string());
        }
        source.path = Some(address.to_string());
        source.container = Some("hls".to_owned());
        self.describe(source, variant, false);
        // External WebVTT tracks, which the subtitle routes fetch; the
        // transcoder gets none (it cannot burn in an address).
        for (index, subtitle) in (2..).zip(&self.subtitles) {
            let mut stream = MediaStream::new(index, MediaStreamType::Subtitle);
            stream.codec = Some("webvtt".to_owned());
            stream.is_external = true;
            stream.path = Some(subtitle.url.clone());
            stream.language.clone_from(&subtitle.code);
            stream.title = subtitle.name.clone().map(|name| {
                if subtitle.auto_generated {
                    format!("{name} (auto-generated)")
                } else {
                    name
                }
            });
            source.streams.push(stream);
        }
        // Clients send the playlist to their own player; it changes
        // variant as it goes.
        source.supports_direct_stream = false;
    }

    /// Makes `source` what the transcoder reads: the variant within
    /// `limits`, with the audio rendition as a second input.
    pub fn transcode(&self, source: &mut MediaSource, limits: VariantLimits) {
        let variant = self.variant(limits);
        source.path = Some(variant.playlist.to_string());
        source.container = Some("hls".to_owned());
        self.describe(source, variant, true);
    }

    /// The tallest video variant within `limits`, else the smallest one
    /// (a source that plays beats none); variants without pictures only
    /// when there is nothing else.
    fn variant(&self, limits: VariantLimits) -> &HlsVariant {
        let size = |variant: &&HlsVariant| (variant.height, variant.bandwidth);
        let videos: Vec<&HlsVariant> = self
            .master
            .variants
            .iter()
            .filter(|variant| variant.has_video())
            .collect();
        let candidates = if videos.is_empty() {
            self.master.variants.iter().collect()
        } else {
            videos
        };
        candidates
            .iter()
            .copied()
            .filter(|variant| limits.allows(variant))
            .max_by_key(size)
            .or_else(|| candidates.iter().copied().min_by_key(size))
            .expect("a fetched playlist has a variant")
    }

    /// The source's fields and streams for `variant`: its video at 0,
    /// its audio at 1 (the group's rendition, a second input to the
    /// transcoder when `separate_audio`).
    fn describe(&self, source: &mut MediaSource, variant: &HlsVariant, separate_audio: bool) {
        source.protocol = MediaProtocol::Http;
        source.is_remote = true;
        if self.is_live {
            source.is_infinite_stream = true;
            source.run_time_ticks = None;
        }
        source.size = None;
        source.etag = None;
        source.timestamp = None;
        source.peak_bitrate = None;
        source.bitrate = variant
            .bandwidth
            .and_then(|bandwidth| i32::try_from(bandwidth).ok());
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec = variant.video_codec().map(str::to_owned);
        video.video.width = variant.width.and_then(|width| i32::try_from(width).ok());
        video.video.height = variant.height.and_then(|height| i32::try_from(height).ok());
        video.video.average_frame_rate = variant.frame_rate;
        video.video.real_frame_rate = variant.frame_rate;
        video.flags.is_default = true;
        let mut audio = MediaStream::new(1, MediaStreamType::Audio);
        audio.flags.is_default = true;
        audio.audio.channels = Some(2);
        match variant
            .audio_group
            .as_deref()
            .and_then(|group| self.master.audio_of(group))
        {
            Some(rendition) => {
                audio.codec = variant.audio_codec().map(str::to_owned);
                audio.audio.channels = rendition
                    .channels
                    .and_then(|channels| i32::try_from(channels).ok())
                    .or(audio.audio.channels);
                audio.language.clone_from(&rendition.language);
                audio.title.clone_from(&rendition.name);
                if separate_audio {
                    audio.is_external = true;
                    audio.path = Some(rendition.playlist.to_string());
                }
            }
            None => audio.codec = variant.audio_codec().map(str::to_owned),
        }
        source.streams = vec![video, audio];
        source.default_audio_stream_index = Some(1);
        source.default_subtitle_stream_index = None;
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::Item;
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_media::MediaProtocol;
    use foxden_media::MediaSource;
    use foxden_providers::HlsMaster;
    use foxden_providers::RustpipedOrigin;
    use reqwest::Url;

    use super::Playlist;
    use super::RemotePlaybackError;
    use super::VariantLimits;

    #[test]
    fn refused_videos_are_not_allowed() {
        use foxden_model::generated::enums::PlaybackErrorCode;
        use foxden_providers::RustpipedError;

        let refused = |reason: Option<&str>| {
            RemotePlaybackError::Rustpiped(RustpipedError::Unplayable {
                message: "no".to_owned(),
                reason: reason.map(str::to_owned),
            })
            .error_code()
        };
        assert_eq!(
            refused(Some("age_restricted")),
            PlaybackErrorCode::NotAllowed
        );
        assert_eq!(refused(Some("members_only")), PlaybackErrorCode::NotAllowed);
        assert_eq!(
            refused(Some("unavailable")),
            PlaybackErrorCode::NoCompatibleStream
        );
        assert_eq!(refused(None), PlaybackErrorCode::NoCompatibleStream);
    }

    fn playlist() -> Playlist {
        let address = Url::parse("https://tube.example/x/hls/abc.m3u8").expect("url");
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Original\",DEFAULT=YES,CHANNELS=\"2\",URI=\"a.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\",AUDIO=\"a\"\n\
            360.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080,CODECS=\"avc1.640028,mp4a.40.2\",AUDIO=\"a\"\n\
            1080.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\",AUDIO=\"a\"\n\
            720.m3u8\n";
        let origin = RustpipedOrigin::from_address("https://tube.example").expect("an address");
        let master = HlsMaster::parse(text, &address, &origin).expect("parses");
        Playlist {
            address,
            master,
            subtitles: Vec::new(),
            is_live: false,
            takes_max_height: true,
        }
    }

    #[test]
    fn videos_of_rustpiped_paths() {
        let item = |path: &str| {
            let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::nil()), ItemKind::Episode, "x");
            item.path = Some(path.to_owned());
            item
        };
        let video =
            |path: &str| super::video_of(&item(path)).map(|video| video.as_str().to_owned());
        assert_eq!(
            video("rustpiped://u/youtube/video/dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ"),
            "a video"
        );
        assert_eq!(
            video("rustpiped://u/youtube/channel/UC1"),
            None,
            "a channel"
        );
        assert_eq!(video("/media/a.mkv"), None, "a file");
        assert_eq!(video("rustpiped://u/youtube/video/"), None, "no id");
    }

    #[test]
    fn clients_get_the_master_capped_to_their_limit() {
        let mut source = MediaSource::new("id".to_owned());
        let limits = VariantLimits {
            max_bitrate: Some(3_000_000),
            ..VariantLimits::default()
        };
        playlist().play_directly(&mut source, limits);
        assert_eq!(
            source.path.as_deref(),
            Some("https://tube.example/x/hls/abc.m3u8?maxHeight=720"),
            "the tallest variant within 3 Mbit/s"
        );
        assert_eq!(source.protocol, MediaProtocol::Http, "over HTTP");
        assert!(source.is_remote, "remote");
        assert_eq!(source.container.as_deref(), Some("hls"), "an HLS container");
        assert_eq!(source.bitrate, Some(2_500_000), "its bandwidth");
        let video = source.video_stream().expect("video");
        assert_eq!(
            (video.codec.as_deref(), video.video.height),
            (Some("h264"), Some(720)),
            "720p H.264"
        );
        let audio = &source.streams[1];
        assert_eq!(audio.codec.as_deref(), Some("aac"), "AAC");
        assert!(!audio.is_external, "within the master");
        let mut unlimited = MediaSource::new("id".to_owned());
        playlist().play_directly(&mut unlimited, VariantLimits::default());
        assert_eq!(
            unlimited.path.as_deref(),
            Some("https://tube.example/x/hls/abc.m3u8?maxHeight=1080"),
            "the tallest without a limit"
        );
    }

    #[test]
    fn the_transcoder_reads_one_variant_and_the_audio() {
        let mut source = MediaSource::new("id".to_owned());
        let limits = VariantLimits {
            max_height: Some(400),
            ..VariantLimits::default()
        };
        playlist().transcode(&mut source, limits);
        assert_eq!(
            source.path.as_deref(),
            Some("https://tube.example/x/hls/360.m3u8"),
            "the variant"
        );
        let audio = &source.streams[1];
        assert!(audio.is_external, "a second input");
        assert_eq!(
            audio.path.as_deref(),
            Some("https://tube.example/x/hls/a.m3u8"),
            "the rendition"
        );
        let mut smallest = MediaSource::new("id".to_owned());
        let tiny = VariantLimits {
            max_height: Some(100),
            ..VariantLimits::default()
        };
        playlist().transcode(&mut smallest, tiny);
        assert_eq!(
            smallest.path.as_deref(),
            Some("https://tube.example/x/hls/360.m3u8"),
            "none fits: the smallest"
        );
    }
}
