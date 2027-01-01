//! Playing rustpiped's videos (ADR 0010, P20.9d): an episode whose
//! path is `rustpiped://<owner>/youtube/video/<id>` plays rustpiped's
//! DASH manifest, or its HLS playlist (`/x/hls/<id>.m3u8`), read when
//! playback starts.
//!
//! - A recorded YouTube video whose detail (fetched with its owner's
//!   key) names a DASH manifest plays that: rustpiped fetches it as the
//!   owner, past YouTube's check on guests, and serves it and its
//!   segments to that key alone. Clients cannot send the key, so they
//!   never play it themselves: the server remuxes or transcodes it,
//!   ffmpeg reading through `remote_relay`, which adds the key. The
//!   video and audio are the representations within the client's
//!   limits, H.264 and AAC first (copied to most clients).
//! - Otherwise (live streams, Twitch, a rustpiped without the manifest)
//!   clients get the master playlist as a remote HTTP source (container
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
use foxden_providers::DashRepresentation;
use foxden_providers::DashTrack;
use foxden_providers::HlsMaster;
use foxden_providers::HlsVariant;
use foxden_providers::RemoteService;
use foxden_providers::RemoteSubtitle;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use foxden_providers::RustpipedKey;
use foxden_providers::RustpipedOrigin;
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

/// The master playlists read lately, by owner and video.
#[derive(Debug, Default)]
pub struct RemotePlaylists {
    kept: Mutex<HashMap<String, Kept>>,
}

#[derive(Debug)]
struct Kept {
    read: Instant,
    playlist: Arc<Playlist>,
}

/// What a video plays from, and its subtitles (from its detail).
#[derive(Debug)]
pub struct Playlist {
    form: PlaylistForm,
    subtitles: Vec<RemoteSubtitle>,
    /// A live broadcast: endless.
    is_live: bool,
}

#[derive(Debug)]
enum PlaylistForm {
    /// The master playlist and its address (without `maxHeight`).
    Hls {
        address: Url,
        master: HlsMaster,
        /// Whether the address takes `maxHeight` (YouTube's playlists
        /// do; Twitch's do not).
        takes_max_height: bool,
    },
    Dash(DashSource),
}

/// A DASH manifest only its owner's key may read.
#[derive(Debug)]
struct DashSource {
    /// rustpiped's address of the manifest.
    address: String,
    /// Acting as the item's owner.
    client: RustpipedClient,
    owner: Uuid,
    /// The formats the detail lists (the manifest may hold fewer); what
    /// clients are told before the manifest is read.
    representations: Vec<DashRepresentation>,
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

    /// Forgets what `owner` read (everyone's for `None`): their key is
    /// gone.
    pub fn forget(&self, owner: Option<uuid::Uuid>) {
        let mut kept = self
            .kept
            .lock()
            .expect("the playlist cache is not poisoned");
        match owner {
            Some(owner) => {
                let prefix = format!("{owner} ");
                kept.retain(|key, _| !key.starts_with(&prefix));
            }
            None => kept.clear(),
        }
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
    /// An audio request (`/Audio/...`, the web player's audio-only mode):
    /// no video is read (P37.1).
    pub audio_only: bool,
}

impl VariantLimits {
    /// The limits of a transcoding request; `is_video_request` as the
    /// encoding job's (a `/Videos/` route).
    #[must_use]
    pub fn of_request(request: &EncodingRequest, is_video_request: bool) -> Self {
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
            audio_only: !is_video_request,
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
    let kind = match (&video, &twitch_channel, &twitch_vod) {
        // The recording is not the stream's playlist kept a while.
        (Some(video), _, _) if is_live => format!("youtube-live:{}", video.as_str()),
        (Some(video), _, _) => format!("youtube:{}", video.as_str()),
        (None, Some(channel), _) => format!("twitch:{channel}"),
        (None, None, Some(vod)) => format!("twitch-vod:{vod}"),
        (None, None, None) => return Ok(None),
    };
    // By owner too: a DASH source reads as its owner's key, and a Twitch
    // channel's login comes from its owner's live list.
    let owner = owner_of(item)
        .map(|owner| owner.to_string())
        .unwrap_or_default();
    let key = format!("{owner} {kind}");
    if let Some(playlist) = state.rustpiped.playlists.get(&key) {
        return Ok(Some(playlist));
    }
    let address = rustpiped_routes::load_settings(state)?.address;
    if address.is_empty() {
        return Err(RemotePlaybackError::NoAddress);
    }
    let client = RustpipedClient::without_key(&state.rustpiped.http, &address)?;
    if let Some(video) = video.as_ref().filter(|_| !is_live)
        && let Some(playlist) = dash_playlist(state, &address, item, video).await
    {
        let playlist = Arc::new(playlist);
        state.rustpiped.playlists.put(&key, Arc::clone(&playlist));
        return Ok(Some(playlist));
    }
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
            .map(|detail| own_subtitles(&detail.subtitles, &origin))
            .unwrap_or_default(),
        Err(error) => {
            tracing::warn!(%error, "no subtitles for a rustpiped video");
            Vec::new()
        }
    };
    let playlist = Arc::new(Playlist {
        form: PlaylistForm::Hls {
            address: url,
            master,
            takes_max_height: video.is_some(),
        },
        subtitles,
        is_live,
    });
    state.rustpiped.playlists.put(&key, Arc::clone(&playlist));
    Ok(Some(playlist))
}

/// The DASH source of a recorded YouTube video, when its detail (with
/// its owner's key) names a manifest on rustpiped's origin; None
/// otherwise, the HLS playlist then played (a failed detail is logged).
async fn dash_playlist(
    state: &AppState,
    address: &str,
    item: &Item,
    video: &VideoId,
) -> Option<Playlist> {
    let detail = match remote_detail::detail(state, item).await {
        Ok(detail) => detail?,
        Err(error) => {
            tracing::warn!(%error, video = video.as_str(), "no detail for a rustpiped video");
            return None;
        }
    };
    let manifest = detail.dash.as_deref()?;
    let owner = owner_of(item)?;
    let account = match state.database.rustpiped_accounts().get(owner).await {
        Ok(account) => account?,
        Err(error) => {
            tracing::warn!(%error, "the owner of a rustpiped video cannot be read");
            return None;
        }
    };
    let key = RustpipedKey::new(account.api_key);
    let client = RustpipedClient::try_new(&state.rustpiped.http, address, &key).ok()?;
    let origin = client.origin();
    if !origin.holds(manifest) {
        tracing::warn!("a rustpiped manifest is not on rustpiped's address");
        return None;
    }
    let representations = detail.representations();
    Some(Playlist {
        form: PlaylistForm::Dash(DashSource {
            address: manifest.to_owned(),
            client,
            owner,
            representations,
        }),
        subtitles: own_subtitles(&detail.subtitles, &origin),
        is_live: false,
    })
}

/// The subtitles on rustpiped's own address: the subtitle routes fetch
/// them, and would read a path as a file.
fn own_subtitles(subtitles: &[RemoteSubtitle], origin: &RustpipedOrigin) -> Vec<RemoteSubtitle> {
    let mut own = subtitles.to_vec();
    own.retain(|subtitle| origin.holds(&subtitle.url));
    own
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
    /// Makes `source` what a client is offered: for HLS, the master
    /// playlist as a remote HTTP source capped to the tallest variant
    /// within `limits`, with that variant's video and the audio as its
    /// streams; for DASH, the representations within `limits`, for the
    /// server to remux or transcode (the client could not read it).
    pub fn play_directly(&self, source: &mut MediaSource, limits: VariantLimits) {
        match &self.form {
            PlaylistForm::Hls {
                address,
                master,
                takes_max_height,
            } => {
                let variant = variant(master, limits);
                let mut address = address.clone();
                if let Some(height) = variant.height.filter(|_| *takes_max_height) {
                    address
                        .query_pairs_mut()
                        .append_pair("maxHeight", &height.to_string());
                }
                source.path = Some(address.to_string());
                source.container = Some("hls".to_owned());
                self.describe(source, master, variant, false);
                // Clients send the playlist to their own player; it
                // changes variant as it goes.
                source.supports_direct_stream = false;
            }
            PlaylistForm::Dash(dash) => {
                let chosen = choose_representations(&dash.representations, limits);
                let chosen: Vec<&DashRepresentation> = dash
                    .representations
                    .iter()
                    .filter(|found| chosen.contains(&found.id))
                    .collect();
                source.path = Some(dash.address.clone());
                describe_dash(source, &chosen);
                source.supports_direct_play = false;
            }
        }
        // External WebVTT tracks, which the subtitle routes fetch; the
        // transcoder gets none (it cannot burn in an address). Numbered
        // on from the video and audio (audio alone is stream 0).
        let first = i32::try_from(source.streams.len()).unwrap_or(2);
        for (index, subtitle) in (first..).zip(&self.subtitles) {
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
    }

    /// Makes `source` what the transcoder reads: for HLS, the variant
    /// within `limits`, with the audio rendition as a second input; for
    /// DASH, the manifest cut to the representations within `limits`,
    /// read through a relay opened for it.
    ///
    /// # Errors
    /// rustpiped fails to give the manifest.
    pub async fn transcode(
        &self,
        state: &AppState,
        source: &mut MediaSource,
        limits: VariantLimits,
    ) -> Result<(), RemotePlaybackError> {
        match &self.form {
            PlaylistForm::Hls { .. } => self.transcode_hls(source, limits),
            PlaylistForm::Dash(dash) => {
                let choose = |found: &[DashRepresentation]| choose_representations(found, limits);
                let reuse = format!("{} {} {limits:?}", dash.owner, dash.address);
                let relayed = state
                    .rustpiped
                    .relay
                    .open(
                        &reuse,
                        dash.owner,
                        dash.client.clone(),
                        &dash.address,
                        &choose,
                    )
                    .await?;
                source.path = Some(relayed.address);
                let chosen: Vec<&DashRepresentation> = relayed.representations.iter().collect();
                describe_dash(source, &chosen);
            }
        }
        Ok(())
    }

    /// `transcode` for an HLS playlist: one variant, the audio a second
    /// input (nothing for DASH).
    fn transcode_hls(&self, source: &mut MediaSource, limits: VariantLimits) {
        if let PlaylistForm::Hls { master, .. } = &self.form {
            let variant = variant(master, limits);
            source.container = Some("hls".to_owned());
            if limits.audio_only && self.describe_sound(source, master, variant) {
                return;
            }
            source.path = Some(variant.playlist.to_string());
            self.describe(source, master, variant, true);
        }
    }

    /// For an audio request: the sound's own playlist as the only input,
    /// the audio at 0, as Renard's players read it in audio-only mode
    /// (YouTube live's rendition, Twitch's `audio_only` variant); false
    /// when the sound comes only with pictures.
    fn describe_sound(
        &self,
        source: &mut MediaSource,
        master: &HlsMaster,
        variant: &HlsVariant,
    ) -> bool {
        let rendition = variant
            .audio_group
            .as_deref()
            .and_then(|group| master.audio_of(group));
        let playlist = match rendition {
            Some(rendition) => &rendition.playlist,
            None if !variant.has_video() => &variant.playlist,
            None => return false,
        };
        self.describe(source, master, variant, false);
        source.path = Some(playlist.to_string());
        let mut audio = source.streams.pop().expect("described with its audio");
        audio.index = 0;
        audio.is_external = false;
        audio.path = None;
        source.streams = vec![audio];
        source.default_audio_stream_index = Some(0);
        true
    }

    /// The source's fields and streams for `variant`: its video at 0,
    /// its audio at 1 (the group's rendition, a second input to the
    /// transcoder when `separate_audio`).
    fn describe(
        &self,
        source: &mut MediaSource,
        master: &HlsMaster,
        variant: &HlsVariant,
        separate_audio: bool,
    ) {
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
            .and_then(|group| master.audio_of(group))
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

/// The tallest video variant within `limits`, else the smallest one (a
/// source that plays beats none); variants without pictures only when
/// there is nothing else.
fn variant(master: &HlsMaster, limits: VariantLimits) -> &HlsVariant {
    let size = |variant: &&HlsVariant| (variant.height, variant.bandwidth);
    let videos: Vec<&HlsVariant> = master
        .variants
        .iter()
        .filter(|variant| variant.has_video())
        .collect();
    let candidates = if videos.is_empty() {
        master.variants.iter().collect()
    } else {
        videos
    };
    if limits.audio_only {
        // A variant without pictures (Twitch's `audio_only`, which
        // Renard's own players take in audio-only mode), else the
        // smallest: the sound is the same in each.
        return master
            .variants
            .iter()
            .filter(|variant| !variant.has_video())
            .min_by_key(|variant| variant.bandwidth)
            .or_else(|| {
                candidates
                    .iter()
                    .copied()
                    .min_by_key(|variant| variant.bandwidth)
            })
            .expect("a fetched playlist has a variant");
    }
    candidates
        .iter()
        .copied()
        .filter(|variant| limits.allows(variant))
        .max_by_key(size)
        .or_else(|| candidates.iter().copied().min_by_key(size))
        .expect("a fetched playlist has a variant")
}

/// The ids of the representations a playback within `limits` uses: the
/// audio with the most bits (AAC first), and the tallest video that fits
/// beside it (H.264 first, which most clients take as it is), else the
/// smallest one; no video for an audio request that has audio.
fn choose_representations(found: &[DashRepresentation], limits: VariantLimits) -> Vec<String> {
    let is = |found: &DashRepresentation, codec: &str| found.codec.as_deref() == Some(codec);
    let audio = found
        .iter()
        .filter(|found| found.track == DashTrack::Audio && found.codec.is_some())
        .max_by_key(|found| (is(found, "aac"), found.bandwidth));
    if limits.audio_only
        && let Some(audio) = audio
    {
        return vec![audio.id.clone()];
    }
    let audio_bitrate = audio.and_then(|audio| audio.bandwidth).unwrap_or(0);
    let videos: Vec<&DashRepresentation> = found
        .iter()
        .filter(|found| found.track == DashTrack::Video && found.codec.is_some())
        .collect();
    let fits = |video: &&&DashRepresentation| {
        let within = |value: Option<u32>, limit: Option<u32>| match (value, limit) {
            (Some(value), Some(limit)) => value <= limit,
            _ => true,
        };
        let bitrate_within = match (video.bandwidth, limits.max_bitrate) {
            (Some(bandwidth), Some(limit)) => {
                i64::try_from(bandwidth + audio_bitrate).is_ok_and(|bitrate| bitrate <= limit)
            }
            _ => true,
        };
        bitrate_within
            && within(video.width, limits.max_width)
            && within(video.height, limits.max_height)
    };
    let video = videos
        .iter()
        .filter(fits)
        .max_by_key(|video| (is(video, "h264"), video.height, video.bandwidth))
        .or_else(|| {
            videos
                .iter()
                .min_by_key(|video| (!is(video, "h264"), video.height, video.bandwidth))
        });
    video
        .into_iter()
        .copied()
        .chain(audio)
        .map(|found| found.id.clone())
        .collect()
}

/// The source's fields and streams for DASH representations: the
/// video at 0, the audio at 1 (as the relay's manifest orders them).
fn describe_dash(source: &mut MediaSource, chosen: &[&DashRepresentation]) {
    source.protocol = MediaProtocol::Http;
    source.is_remote = true;
    source.container = Some("mp4".to_owned());
    source.size = None;
    source.etag = None;
    source.timestamp = None;
    source.peak_bitrate = None;
    let bitrate: u64 = chosen.iter().filter_map(|found| found.bandwidth).sum();
    source.bitrate = i32::try_from(bitrate).ok().filter(|bitrate| *bitrate > 0);
    let video_of = chosen.iter().find(|found| found.track == DashTrack::Video);
    let audio_of = chosen.iter().find(|found| found.track == DashTrack::Audio);
    let mut streams = Vec::new();
    if let Some(found) = video_of {
        let mut video = MediaStream::new(0, MediaStreamType::Video);
        video.codec.clone_from(&found.codec);
        video.video.width = found.width.and_then(|width| i32::try_from(width).ok());
        video.video.height = found.height.and_then(|height| i32::try_from(height).ok());
        video.video.average_frame_rate = found.frame_rate;
        video.video.real_frame_rate = found.frame_rate;
        // Probing would find these; a copy's playlist names its codec by
        // them (no level: no video codec, and players drop the video).
        video.profile.clone_from(&found.details.profile);
        video.level = found.details.level;
        video.bit_depth = found.details.bit_depth;
        // Without it no request's bit rate limit lets the video be copied.
        video.bit_rate = found
            .bandwidth
            .and_then(|bandwidth| i32::try_from(bandwidth).ok());
        video.flags.is_default = true;
        streams.push(video);
    }
    let index = i32::try_from(streams.len()).unwrap_or(1);
    let mut audio = MediaStream::new(index, MediaStreamType::Audio);
    audio.flags.is_default = true;
    audio.audio.channels = Some(2);
    if let Some(found) = audio_of {
        audio.codec.clone_from(&found.codec);
        audio.audio.channels = found
            .channels
            .and_then(|channels| i32::try_from(channels).ok())
            .or(audio.audio.channels);
        audio.language.clone_from(&found.language);
        audio.bit_rate = found
            .bandwidth
            .and_then(|bandwidth| i32::try_from(bandwidth).ok());
    }
    streams.push(audio);
    source.streams = streams;
    source.default_audio_stream_index = Some(index);
    source.default_subtitle_stream_index = None;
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
    use super::PlaylistForm;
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
            form: PlaylistForm::Hls {
                address,
                master,
                takes_max_height: true,
            },
            subtitles: Vec::new(),
            is_live: false,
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
    fn an_audio_request_reads_the_sound_alone() {
        let audio_only = VariantLimits {
            audio_only: true,
            ..VariantLimits::default()
        };
        let mut source = MediaSource::new("id".to_owned());
        playlist().transcode_hls(&mut source, audio_only);
        assert_eq!(
            source.path.as_deref(),
            Some("https://tube.example/x/hls/a.m3u8"),
            "the rendition alone"
        );
        assert_eq!(source.streams.len(), 1);
        assert_eq!(source.streams[0].index, 0);
        assert_eq!(source.streams[0].kind, foxden_core::MediaStreamType::Audio);
        assert_eq!(source.default_audio_stream_index, Some(0));

        let address = Url::parse("https://tube.example/x/hls/twitch/c.m3u8").expect("url");
        let text = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=3000000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"\n\
            720.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"\n\
            audio_only.m3u8\n";
        let origin = RustpipedOrigin::from_address("https://tube.example").expect("an address");
        let muxed = Playlist {
            form: PlaylistForm::Hls {
                address: address.clone(),
                master: HlsMaster::parse(text, &address, &origin).expect("parses"),
                takes_max_height: false,
            },
            subtitles: Vec::new(),
            is_live: true,
        };
        let mut source = MediaSource::new("id".to_owned());
        muxed.transcode_hls(&mut source, audio_only);
        assert_eq!(
            source.path.as_deref(),
            Some("https://tube.example/x/hls/twitch/audio_only.m3u8"),
            "the variant without pictures"
        );
        assert_eq!(source.streams.len(), 1, "{:?}", source.streams);
    }

    #[test]
    fn the_transcoder_reads_one_variant_and_the_audio() {
        let mut source = MediaSource::new("id".to_owned());
        let limits = VariantLimits {
            max_height: Some(400),
            ..VariantLimits::default()
        };
        playlist().transcode_hls(&mut source, limits);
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
        playlist().transcode_hls(&mut smallest, tiny);
        assert_eq!(
            smallest.path.as_deref(),
            Some("https://tube.example/x/hls/360.m3u8"),
            "none fits: the smallest"
        );
    }

    fn representation(
        id: &str,
        track: foxden_providers::DashTrack,
        codec: &str,
        bandwidth: u64,
        height: Option<u32>,
    ) -> foxden_providers::DashRepresentation {
        foxden_providers::DashRepresentation {
            id: id.to_owned(),
            track,
            codec: Some(codec.to_owned()),
            bandwidth: Some(bandwidth),
            width: height.map(|height| height * 16 / 9),
            height,
            frame_rate: None,
            channels: None,
            language: None,
            details: foxden_providers::CodecDetails::default(),
        }
    }

    #[test]
    fn dash_plays_h264_and_aac_within_the_limits() {
        use foxden_providers::DashTrack::Audio;
        use foxden_providers::DashTrack::Video;

        let found = [
            representation("251", Audio, "opus", 160_000, None),
            representation("140", Audio, "aac", 130_000, None),
            representation("136", Video, "h264", 1_500_000, Some(720)),
            representation("137", Video, "h264", 4_000_000, Some(1080)),
            representation("271", Video, "vp9", 9_000_000, Some(1440)),
        ];
        let choose = |limits| super::choose_representations(&found, limits);
        assert_eq!(
            choose(VariantLimits::default()),
            ["137", "140"],
            "H.264 before a taller VP9, AAC before Opus"
        );
        let three_megabits = VariantLimits {
            max_bitrate: Some(3_000_000),
            ..VariantLimits::default()
        };
        assert_eq!(choose(three_megabits), ["136", "140"], "within the bitrate");
        let tiny = VariantLimits {
            max_height: Some(100),
            ..VariantLimits::default()
        };
        assert_eq!(
            choose(tiny),
            ["136", "140"],
            "none fits: the smallest H.264"
        );
        let vp9_only = [representation("271", Video, "vp9", 9_000_000, Some(1440))];
        assert_eq!(
            super::choose_representations(&vp9_only, VariantLimits::default()),
            ["271"],
            "what there is"
        );
    }

    #[test]
    fn audio_requests_take_no_video() {
        use foxden_providers::DashTrack::Audio;
        use foxden_providers::DashTrack::Video;
        let found = [
            representation("136", Video, "h264", 1_000_000, Some(720)),
            representation("140", Audio, "aac", 128_000, None),
        ];
        let audio_only = VariantLimits {
            audio_only: true,
            ..VariantLimits::default()
        };
        assert_eq!(super::choose_representations(&found, audio_only), ["140"]);
        let video_alone = [representation("136", Video, "h264", 1_000_000, Some(720))];
        assert_eq!(
            super::choose_representations(&video_alone, audio_only),
            ["136"],
            "a source without audio still plays"
        );
    }

    #[test]
    fn subtitles_follow_an_audio_only_stream() {
        use foxden_providers::DashTrack::Audio;

        let http = foxden_providers::RustpipedClient::http_client("test").expect("http");
        let client = foxden_providers::RustpipedClient::without_key(&http, "https://tube.example")
            .expect("a client");
        let subtitle: foxden_providers::RemoteSubtitle =
            serde_json::from_value(serde_json::json!({
                "url": "https://tube.example/subs/a.vtt", "code": "en"
            }))
            .expect("a subtitle");
        let playlist = Playlist {
            form: PlaylistForm::Dash(super::DashSource {
                address: "https://tube.example/x/dash/abc.mpd".to_owned(),
                client,
                owner: uuid::Uuid::nil(),
                representations: vec![representation("140", Audio, "aac", 130_000, None)],
            }),
            subtitles: vec![subtitle],
            is_live: false,
        };
        let mut source = MediaSource::new("id".to_owned());
        playlist.play_directly(&mut source, VariantLimits::default());
        let indexes: Vec<i32> = source.streams.iter().map(|stream| stream.index).collect();
        assert_eq!(
            indexes,
            [0, 1],
            "audio, then the subtitles: {:?}",
            source.streams
        );
    }

    #[test]
    fn dash_is_offered_for_the_server_to_play() {
        use foxden_providers::DashTrack::Audio;
        use foxden_providers::DashTrack::Video;

        let http = foxden_providers::RustpipedClient::http_client("test").expect("http");
        let client = foxden_providers::RustpipedClient::without_key(&http, "https://tube.example")
            .expect("a client");
        let playlist = Playlist {
            form: PlaylistForm::Dash(super::DashSource {
                address: "https://tube.example/x/dash/abc.mpd".to_owned(),
                client,
                owner: uuid::Uuid::nil(),
                representations: vec![
                    representation("140", Audio, "aac", 130_000, None),
                    representation("137", Video, "h264", 4_000_000, Some(1080)),
                ],
            }),
            subtitles: Vec::new(),
            is_live: false,
        };
        let mut source = MediaSource::new("id".to_owned());
        playlist.play_directly(&mut source, VariantLimits::default());
        assert!(!source.supports_direct_play, "the client cannot read it");
        assert!(source.supports_direct_stream, "remuxed by the server");
        assert_eq!(source.protocol, MediaProtocol::Http);
        assert_eq!(source.bitrate, Some(4_130_000), "video and audio");
        let video = source.video_stream().expect("video");
        assert_eq!(video.index, 0);
        assert_eq!(
            (video.codec.as_deref(), video.video.height),
            (Some("h264"), Some(1080))
        );
        assert_eq!(source.streams[1].codec.as_deref(), Some("aac"));
        assert_eq!(source.default_audio_stream_index, Some(1));
        assert_eq!(
            (video.bit_rate, source.streams[1].bit_rate),
            (Some(4_000_000), Some(130_000)),
            "the formats' bit rates"
        );

        // Clients always send a bit rate limit; a video within it is
        // copied, not encoded again.
        let mut request = foxden_media::encoding_request::EncodingRequest::new(
            foxden_core::ItemId::from_uuid(uuid::Uuid::from_u128(1)),
        );
        request.video_bit_rate = Some(8_000_000);
        let codecs = vec!["h264".to_owned()];
        let context = foxden_media::stream_copy::VideoCopyContext {
            supported_codecs: &codecs,
            subtitle_method: foxden_media::device_profile::SubtitleDeliveryMethod::External,
            input_container: source.container.as_deref(),
            bitstream_options: foxden_media::bitstream_options::BitstreamOptions::default(),
        };
        assert!(
            foxden_media::stream_copy::can_copy_video(&request, video, context),
            "copied within the client's bit rate"
        );
    }
}
