//! `RemoteRelay`: how ffmpeg reads a rustpiped video's DASH manifest
//! and segments (ADR 0010). rustpiped serves them only to the key that
//! opened the stream, on every request; ffmpeg would take the key only
//! on its command line, which is logged and seen in the process list.
//! So ffmpeg reads from this relay, on a loopback port of its own, and
//! the relay adds the key on the way to rustpiped.
//!
//! - Each playback opens a relay of its own, named by a random token in
//!   its addresses; one unused for `IDLE` is forgotten. The requests of
//!   one playback (its playlists, each ffmpeg started for a seek) share
//!   it, by the `reuse` key they give: each new manifest is a new
//!   stream on rustpiped, which can take seconds to open.
//! - ffmpeg gets no DASH manifest: jellyfin-ffmpeg builds without
//!   libxml2 have no DASH demuxer ("Invalid data found when processing
//!   input"). It gets an HLS master playlist (`/{token}/master.m3u8`):
//!   the chosen video representation as its variant, the audio one as
//!   its audio rendition, each a media playlist
//!   (`/{token}/{representation}.m3u8`) of its initialization and
//!   segments (a `BaseURL` is one segment). Each address is named by its
//!   representation and number (`/{token}/{representation}/{number}.mp4`,
//!   `.mkv` for WebM: ffmpeg's HLS reader takes it by that name, and
//!   YouTube may send a video's audio only as Opus in WebM), never
//!   rustpiped's signed address itself.
//! - rustpiped drops a stream left idle for two minutes (a paused
//!   playback), its addresses expire, and a stream that cannot go on
//!   ends (its 502, whose text says why): when a segment is refused
//!   (404, 403, or rustpiped's own 502), the manifest is fetched again
//!   (a new stream; waits of 1, 2 and 4 s before refetches in a row, and
//!   after three the relay is given up) and the request goes, once, to
//!   the address of the same representation that ends in the same
//!   path segment (a segment's SABR sequence number, `init`, or the
//!   plain shape's `videoplayback`): positions in the list may differ
//!   between streams. When there is none (the representation not
//!   described yet, or the plain shape where a list was) the relay is
//!   given up: ffmpeg already read that representation's
//!   initialization, so no other can stand in. A relay given up answers
//!   ffmpeg itself, and its playback is refused for `COOL_DOWN` (an
//!   error, not one more stream for each of the client's retries); after
//!   that the next ffmpeg started opens a new one.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::Instant;

use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_providers::DashAddresses;
use foxden_providers::DashManifest;
use foxden_providers::DashMedia;
use foxden_providers::DashRepresentation;
use foxden_providers::DashTrack;
use foxden_providers::RustpipedClient;
use foxden_providers::RustpipedError;
use reqwest::Response as RelayedResponse;
use reqwest::Url;
use uuid::Uuid;

/// How long a relay nobody reads from is kept.
const IDLE: Duration = Duration::from_secs(60 * 60);

/// The streams opened again in a row before the relay is given up; the
/// n-th waits `REFETCH_WAIT * 2^n` first (rustpiped's advice: 1, 2, 4 s).
const REFETCHES: u32 = 3;
const REFETCH_WAIT: Duration = Duration::from_secs(1);
/// A stream that served segments this long after it was opened is
/// sound: the refetches in a row start again from none.
const SOUND: Duration = Duration::from_secs(30);
/// How long a playback whose relay was given up is refused, rather than
/// opening new streams on rustpiped for each of its client's retries.
const COOL_DOWN: Duration = Duration::from_secs(60);

/// The headers of rustpiped's answers passed on to ffmpeg.
const PASSED_HEADERS: [header::HeaderName; 4] = [
    header::CONTENT_TYPE,
    header::CONTENT_LENGTH,
    header::CONTENT_RANGE,
    header::ACCEPT_RANGES,
];

/// The relays open, and the loopback address they are served at once
/// the first opened.
#[derive(Debug, Default)]
pub struct RemoteRelay {
    address: tokio::sync::OnceCell<SocketAddr>,
    relays: Arc<Mutex<HashMap<String, Arc<Relay>>>>,
    /// The relay opened for each `reuse` key, by its token.
    opened: Mutex<HashMap<String, (String, RelayedManifest)>>,
}

/// One playback's relay.
#[derive(Debug)]
struct Relay {
    /// The user whose key it reads with.
    owner: Uuid,
    /// Acting as the user who opened the stream.
    client: RustpipedClient,
    /// rustpiped's manifest address, fetched again when the stream ends.
    manifest_address: String,
    /// The HLS master playlist.
    master: String,
    /// The HLS media playlist of each representation kept, by id.
    playlists: HashMap<String, String>,
    /// The longest segment of the video kept, in seconds (0 for none,
    /// or a video of one segment).
    longest_video_segment: f64,
    /// The addresses of the manifest the playlists were made from, as
    /// they number them.
    numbered: Vec<DashAddresses>,
    state: Mutex<RelayState>,
    /// Held while the manifest is fetched again.
    refreshing: tokio::sync::Mutex<()>,
    /// Given up: a segment ffmpeg needs is in no stream rustpiped gives,
    /// or the streams kept failing.
    given_up: AtomicBool,
    given_up_at: Mutex<Option<Instant>>,
}

#[derive(Debug)]
struct RelayState {
    /// The addresses of the manifest fetched last.
    addresses: Vec<DashAddresses>,
    /// Bumped with every fetch of the manifest.
    generation: u64,
    used: Instant,
    /// Streams opened again since one was sound.
    refetches: u32,
    /// When the last was.
    refetched_at: Option<Instant>,
}

/// A relay opened for a playback.
#[derive(Debug, Clone)]
pub struct RelayedManifest {
    /// The master playlist's address on the relay, for ffmpeg.
    pub address: String,
    /// The representations it keeps, video first (as ffmpeg numbers
    /// their streams).
    pub representations: Vec<DashRepresentation>,
}

impl RemoteRelay {
    /// The relay opened for `reuse` (the user, the manifest and the
    /// limits of a playback) while it is in use; else fetches the
    /// manifest at `manifest_address` through `client`, keeps the
    /// representations `choose` names (from all of them) and opens a
    /// relay serving it.
    ///
    /// # Errors
    /// rustpiped fails, the manifest is not one, or the relay's port
    /// cannot be opened.
    pub async fn open(
        &self,
        reuse: &str,
        owner: Uuid,
        client: RustpipedClient,
        manifest_address: &str,
        choose: &(dyn Fn(&[DashRepresentation]) -> Vec<String> + Sync),
    ) -> Result<RelayedManifest, RustpipedError> {
        if let Some(open) = self.reused(reuse)? {
            return Ok(open);
        }
        let address = self.address().await?;
        let manifest = client.dash_manifest(manifest_address).await?;
        let mut representations = manifest.representations();
        representations.retain(|representation| manifest.media(&representation.id).is_some());
        let listed: Vec<String> = representations
            .iter()
            .map(|representation| {
                let codec = representation.codec.as_deref().unwrap_or("?");
                format!("{} {:?} {codec}", representation.id, representation.track)
            })
            .collect();
        let token = Uuid::new_v4().simple().to_string();
        let base = format!("http://{address}/{token}");
        let mut kept = Vec::new();
        let mut playlists = HashMap::new();
        let mut longest_video_segment: f64 = 0.0;
        for id in choose(&representations) {
            let (Some(representation), Some(media)) = (
                representations.iter().find(|found| found.id == id),
                manifest.media(&id),
            ) else {
                tracing::warn!(
                    representation = id,
                    "a rustpiped representation cannot be read"
                );
                continue;
            };
            playlists.insert(id.clone(), media_playlist(&base, &id, &media));
            // A plain `BaseURL` is one segment as long as the video:
            // starting that much earlier would read it from the start.
            if representation.track == DashTrack::Video && media.segments.len() > 1 {
                longest_video_segment = longest_segment(&media);
            }
            kept.push(representation.clone());
        }
        kept.sort_by_key(|representation| representation.track != DashTrack::Video);
        let chosen: Vec<&str> = kept
            .iter()
            .map(|representation| representation.id.as_str())
            .collect();
        tracing::info!(?listed, ?chosen, "a rustpiped stream opened");
        if !kept
            .iter()
            .any(|representation| representation.track == DashTrack::Audio)
        {
            // Rather than a video without sound (rustpiped lists the
            // formats YouTube started sending).
            let message = "the stream has no audio to play".to_owned();
            return Err(RustpipedError::InvalidAnswer(message));
        }
        let Some(master) = master_playlist(&kept) else {
            let message = "the manifest has no representation to play".to_owned();
            return Err(RustpipedError::InvalidAnswer(message));
        };
        let relay = Relay {
            owner,
            client,
            manifest_address: manifest_address.to_owned(),
            master,
            playlists,
            longest_video_segment,
            numbered: manifest.addresses(),
            state: Mutex::new(RelayState {
                addresses: manifest.addresses(),
                generation: 0,
                used: Instant::now(),
                refetches: 0,
                refetched_at: None,
            }),
            refreshing: tokio::sync::Mutex::new(()),
            given_up: AtomicBool::new(false),
            given_up_at: Mutex::new(None),
        };
        let opened = RelayedManifest {
            address: format!("{base}/master.m3u8"),
            representations: kept,
        };
        let mut relays = self.relays.lock().expect("the relays are not poisoned");
        relays.retain(|_, relay| relay.used().elapsed() < IDLE);
        relays.insert(token.clone(), Arc::new(relay));
        let mut reusable = self.opened.lock().expect("the relays are not poisoned");
        reusable.retain(|_, (token, _)| relays.contains_key(token));
        reusable.insert(reuse.to_owned(), (token, opened.clone()));
        Ok(opened)
    }

    /// How far before a position ffmpeg should be sent to start reading
    /// the relay at `address` (a master playlist it served) so that the
    /// video starts at or before that position: the longest video
    /// segment, as a segment starts on a keyframe. Without it ffmpeg's
    /// HLS reader starts at the first keyframe after the position, the
    /// audio at the position itself, and a player asked to start there
    /// waits at a gap (2026-12-29: a resumed video stuck until a seek).
    /// `None` for another address or a relay no longer kept.
    #[must_use]
    pub fn seek_margin(&self, address: &str) -> Option<Duration> {
        let token = address.strip_suffix("/master.m3u8")?.rsplit('/').next()?;
        let relays = self.relays.lock().expect("the relays are not poisoned");
        let relay = relays.get(token)?;
        Duration::try_from_secs_f64(relay.longest_video_segment).ok()
    }

    /// Drops the relays reading with `owner`'s key (everyone's for
    /// `None`): the key is gone, so their playbacks end.
    pub fn forget(&self, owner: Option<Uuid>) {
        // `relays` before `opened`, as `open` takes them.
        let mut relays = self.relays.lock().expect("the relays are not poisoned");
        relays.retain(|_, relay| owner.is_some_and(|owner| relay.owner != owner));
        let mut opened = self.opened.lock().expect("the relays are not poisoned");
        opened.retain(|_, (token, _)| relays.contains_key(token));
    }

    /// The relay opened for `reuse`, when it is still kept.
    ///
    /// # Errors
    /// It was given up less than `COOL_DOWN` ago.
    fn reused(&self, reuse: &str) -> Result<Option<RelayedManifest>, RustpipedError> {
        // `open` takes `relays` before `opened`: never both the other way.
        let Some((token, opened)) = self
            .opened
            .lock()
            .expect("the relays are not poisoned")
            .get(reuse)
            .cloned()
        else {
            return Ok(None);
        };
        let Some(relay) = relay_of(&self.relays, &token) else {
            return Ok(None);
        };
        if let Some(at) = *relay.given_up_at.lock().expect("the relay is not poisoned") {
            if at.elapsed() < COOL_DOWN {
                let message = "the stream failed again and again; try later".to_owned();
                return Err(RustpipedError::UpstreamFailed { message });
            }
            return Ok(None);
        }
        Ok((relay.used().elapsed() < IDLE).then_some(opened))
    }

    /// The loopback address, the listener started the first time.
    async fn address(&self) -> Result<SocketAddr, RustpipedError> {
        let relays = Arc::clone(&self.relays);
        let address = self
            .address
            .get_or_try_init(|| async move {
                let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                let address = listener.local_addr()?;
                let router = Router::new()
                    .route("/{token}/{playlist}", routing::get(playlist))
                    .route("/{token}/{representation}/{file}", routing::get(segment))
                    .with_state(relays);
                tokio::spawn(async move {
                    if let Err(error) = axum::serve(listener, router).await {
                        tracing::error!(%error, "the rustpiped relay stopped");
                    }
                });
                Ok::<SocketAddr, std::io::Error>(address)
            })
            .await
            .map_err(|error| RustpipedError::Network(format!("the relay's port: {error}")))?;
        Ok(*address)
    }
}

type Relays = Arc<Mutex<HashMap<String, Arc<Relay>>>>;

impl Relay {
    fn used(&self) -> Instant {
        self.state.lock().expect("the relay is not poisoned").used
    }

    /// The address in the manifest fetched last of what ffmpeg's
    /// manifest numbers `number` of `representation` (the one ending in
    /// the same path segment), and that manifest's generation.
    fn address(&self, representation: &str, number: usize) -> Option<(String, u64)> {
        let numbered = self
            .numbered
            .iter()
            .find(|listed| listed.representation == representation)?
            .addresses
            .get(number)?;
        let name = last_segment(numbered)?;
        let mut state = self.state.lock().expect("the relay is not poisoned");
        state.used = Instant::now();
        let address = state
            .addresses
            .iter()
            .find(|listed| listed.representation == representation)?
            .addresses
            .iter()
            .find(|address| last_segment(address).as_deref() == Some(name.as_str()))?
            .clone();
        Some((address, state.generation))
    }

    /// Fetches the manifest again (a new stream on rustpiped), unless
    /// that happened since `generation`: after a wait growing with each
    /// refetch in a row (failed ones included), and not after
    /// `REFETCHES` of them, when the relay is given up.
    async fn refresh(&self, generation: u64) -> Result<(), RustpipedError> {
        let _turn = self.refreshing.lock().await;
        let refetches = {
            let state = self.state.lock().expect("the relay is not poisoned");
            if state.generation != generation {
                return Ok(());
            }
            state.refetches
        };
        if refetches >= REFETCHES || self.given_up.load(Ordering::Relaxed) {
            self.give_up();
            let message = format!("{refetches} streams opened in a row failed");
            return Err(RustpipedError::UpstreamFailed { message });
        }
        tokio::time::sleep(REFETCH_WAIT * 2_u32.pow(refetches)).await;
        let manifest: DashManifest = match self.client.dash_manifest(&self.manifest_address).await {
            Ok(manifest) => manifest,
            Err(error) => {
                // A failed refetch (rustpiped restarting, a 429) counts
                // as one of those in a row: the next refused segment
                // tries again, after a longer wait.
                let mut state = self.state.lock().expect("the relay is not poisoned");
                state.refetches += 1;
                state.refetched_at = Some(Instant::now());
                return Err(error);
            }
        };
        let mut state = self.state.lock().expect("the relay is not poisoned");
        state.addresses = manifest.addresses();
        state.generation += 1;
        state.refetches += 1;
        state.refetched_at = Some(Instant::now());
        Ok(())
    }

    /// Gives the relay up: ffmpeg's requests are answered here, and the
    /// playback is refused for `COOL_DOWN`.
    fn give_up(&self) {
        if !self.given_up.swap(true, Ordering::Relaxed) {
            tracing::warn!("a rustpiped stream is given up");
            *self.given_up_at.lock().expect("the relay is not poisoned") = Some(Instant::now());
        }
    }

    /// A segment was served: a stream serving for `SOUND` after it was
    /// opened clears the refetches in a row.
    fn served(&self) {
        let mut state = self.state.lock().expect("the relay is not poisoned");
        if state
            .refetched_at
            .is_some_and(|opened| opened.elapsed() >= SOUND)
        {
            state.refetches = 0;
            state.refetched_at = None;
        }
    }
}

fn relay_of(relays: &Relays, token: &str) -> Option<Arc<Relay>> {
    relays
        .lock()
        .expect("the relays are not poisoned")
        .get(token)
        .cloned()
}

/// The master playlist (`master.m3u8`) or a representation's media
/// playlist (`{representation}.m3u8`).
async fn playlist(
    State(relays): State<Relays>,
    Path((token, playlist)): Path<(String, String)>,
) -> Response {
    let Some(relay) = relay_of(&relays, &token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let text = match playlist.strip_suffix(".m3u8") {
        Some("master") => &relay.master,
        Some(id) => match relay.playlists.get(id) {
            Some(text) => text,
            None => return StatusCode::NOT_FOUND.into_response(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    relay.state.lock().expect("the relay is not poisoned").used = Instant::now();
    (
        [(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")],
        text.clone(),
    )
        .into_response()
}

/// The master playlist of `kept` (video first): the video as its one
/// variant, the audio as that variant's audio rendition; with no video,
/// the audio is the variant. None when nothing is kept.
fn master_playlist(kept: &[DashRepresentation]) -> Option<String> {
    let audio = kept
        .iter()
        .find(|representation| representation.track == DashTrack::Audio);
    let variant = kept
        .iter()
        .find(|representation| representation.track == DashTrack::Video)
        .or(audio)?;
    let mut text = String::from("#EXTM3U\n#EXT-X-VERSION:7\n");
    let bandwidth: u64 = kept
        .iter()
        .map(|representation| representation.bandwidth.unwrap_or(0))
        .sum();
    let rendition = audio.filter(|audio| audio.id != variant.id);
    let group = if rendition.is_some() {
        ",AUDIO=\"audio\""
    } else {
        ""
    };
    text.push_str(&format!(
        "#EXT-X-STREAM-INF:BANDWIDTH={}{group}\n{}.m3u8\n",
        bandwidth.max(1),
        path_segment(&variant.id)
    ));
    if let Some(audio) = rendition {
        text.push_str(&format!(
            "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"audio\",DEFAULT=YES,\
             AUTOSELECT=YES,URI=\"{}.m3u8\"\n",
            path_segment(&audio.id)
        ));
    }
    Some(text)
}

/// The longest of `media`'s segments, in seconds (1 at least).
fn longest_segment(media: &DashMedia) -> f64 {
    media
        .segments
        .iter()
        .map(|segment| segment.seconds)
        .fold(1.0_f64, f64::max)
}

/// The media playlist of `representation`: its initialization as the
/// map, each segment with its length, addresses on the relay at `base`.
fn media_playlist(base: &str, representation: &str, media: &DashMedia) -> String {
    let id = path_segment(representation);
    let extension = if media.is_webm { "mkv" } else { "mp4" };
    let longest = longest_segment(media);
    let mut text = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{}\n\
         #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n",
        longest.ceil()
    );
    if let Some(number) = media.initialization {
        text.push_str(&format!(
            "#EXT-X-MAP:URI=\"{base}/{id}/{number}.{extension}\"\n"
        ));
    }
    for segment in &media.segments {
        text.push_str(&format!(
            "#EXTINF:{:.3},\n{base}/{id}/{}.{extension}\n",
            segment.seconds, segment.number
        ));
    }
    text.push_str("#EXT-X-ENDLIST\n");
    text
}

/// Relays a segment (`GET` and `HEAD`, a `Range` passed on).
async fn segment(
    State(relays): State<Relays>,
    Path((token, representation, file)): Path<(String, String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let (Some(relay), Some(number)) = (
        relay_of(&relays, &token),
        file.split_once('.')
            .and_then(|(number, _)| number.parse::<usize>().ok()),
    ) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let head = method == Method::HEAD;
    let range = headers.get(header::RANGE);
    let mut refreshed = false;
    loop {
        if relay.given_up.load(Ordering::Relaxed) {
            // Answered here: ffmpeg skips on through the playlist, and
            // none of that reaches rustpiped.
            return StatusCode::BAD_GATEWAY.into_response();
        }
        let Some((address, generation)) = relay.address(&representation, number) else {
            if refreshed {
                tracing::warn!(
                    representation,
                    number,
                    "a rustpiped stream opened again lacks a segment; given up"
                );
                relay.give_up();
            }
            return StatusCode::NOT_FOUND.into_response();
        };
        let answer = match relay.client.relay(&address, range, head).await {
            Ok(answer) => answer.response,
            Err(error) => {
                tracing::warn!(%error, "a rustpiped segment cannot be read");
                return StatusCode::BAD_GATEWAY.into_response();
            }
        };
        let status = answer.status();
        let ended = status == StatusCode::BAD_GATEWAY && !is_html(&answer);
        if ended {
            // rustpiped's own 502 (nginx's is HTML): the stream ended; its
            // text names why, last, in brackets ("(session:stalled)").
            let reason = answer.text().await.unwrap_or_default();
            tracing::warn!(
                representation,
                number,
                reason = reason.trim(),
                "a rustpiped stream ended"
            );
            if refreshed {
                return (StatusCode::BAD_GATEWAY, reason).into_response();
            }
            refreshed = true;
            // Given up only by `refresh` itself, after `REFETCHES`.
            if let Err(error) = relay.refresh(generation).await {
                tracing::warn!(%error, "a rustpiped stream cannot be opened again");
                return StatusCode::BAD_GATEWAY.into_response();
            }
            continue;
        }
        let gone = matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN);
        if gone && !refreshed {
            refreshed = true;
            // Given up only by `refresh` itself, after `REFETCHES`.
            if let Err(error) = relay.refresh(generation).await {
                tracing::warn!(%error, "a rustpiped stream cannot be opened again");
                return status.into_response();
            }
            continue;
        }
        if status.is_success() {
            relay.served();
        }
        return passed_on(answer, head);
    }
}

/// Whether `answer` is an HTML page (a proxy's error, not rustpiped's).
fn is_html(answer: &RelayedResponse) -> bool {
    answer
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/html"))
}

/// rustpiped's answer as ffmpeg gets it: its status, the headers a
/// player needs, and its body as it comes.
fn passed_on(answer: RelayedResponse, head: bool) -> Response {
    let status = StatusCode::from_u16(answer.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::builder().status(status);
    for name in PASSED_HEADERS {
        if let Some(value) = answer.headers().get(&name) {
            response = response.header(name, value.clone());
        }
    }
    let body = if head {
        Body::empty()
    } else {
        Body::from_stream(futures_util::stream::unfold(answer, |mut answer| async {
            match answer.chunk().await {
                Ok(Some(chunk)) => Some((Ok(chunk), answer)),
                Ok(None) => None,
                Err(error) => Some((Err(error), answer)),
            }
        }))
    };
    response
        .body(body)
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// The last segment of `address`'s path: a SABR segment's sequence
/// number, `init`, or `videoplayback`.
fn last_segment(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    url.path_segments()?.next_back().map(str::to_owned)
}

/// `value` as one path segment (representation ids are short, mostly
/// digits).
fn path_segment(value: &str) -> String {
    let mut segment = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            segment.push(char::from(byte));
        } else {
            segment.push_str(&format!("%{byte:02X}"));
        }
    }
    segment
}

#[cfg(test)]
mod tests {
    use foxden_providers::DashMedia;
    use foxden_providers::DashRepresentation;
    use foxden_providers::DashSegment;
    use foxden_providers::DashTrack;

    fn representation(id: &str, track: DashTrack, bandwidth: u64) -> DashRepresentation {
        DashRepresentation {
            id: id.to_owned(),
            track,
            codec: None,
            bandwidth: Some(bandwidth),
            width: None,
            height: None,
            frame_rate: None,
            channels: None,
            language: None,
            details: foxden_providers::CodecDetails::default(),
        }
    }

    #[test]
    fn ffmpeg_gets_hls_with_the_video_as_variant_and_the_audio_as_rendition() {
        let kept = [
            representation("136", DashTrack::Video, 1_000_000),
            representation("140", DashTrack::Audio, 130_000),
        ];
        assert_eq!(
            super::master_playlist(&kept).as_deref(),
            Some(
                "#EXTM3U\n#EXT-X-VERSION:7\n\
                 #EXT-X-STREAM-INF:BANDWIDTH=1130000,AUDIO=\"audio\"\n136.m3u8\n\
                 #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio\",NAME=\"audio\",DEFAULT=YES,\
                 AUTOSELECT=YES,URI=\"140.m3u8\"\n"
            ),
            "the variant first, so ffmpeg numbers the video 0"
        );
        let alone = [representation("18", DashTrack::Video, 500_000)];
        assert_eq!(
            super::master_playlist(&alone).as_deref(),
            Some("#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-STREAM-INF:BANDWIDTH=500000\n18.m3u8\n")
        );
        assert_eq!(super::master_playlist(&[]), None);
    }

    #[test]
    fn a_media_playlist_lists_the_initialization_and_each_segment_on_the_relay() {
        let media = DashMedia {
            initialization: Some(0),
            segments: vec![
                DashSegment {
                    number: 1,
                    seconds: 5.005,
                },
                DashSegment {
                    number: 2,
                    seconds: 2.5,
                },
            ],
            is_webm: false,
        };
        assert_eq!(
            super::media_playlist("http://127.0.0.1:1/T", "136", &media),
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n\
             #EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXT-X-MAP:URI=\"http://127.0.0.1:1/T/136/0.mp4\"\n\
             #EXTINF:5.005,\nhttp://127.0.0.1:1/T/136/1.mp4\n\
             #EXTINF:2.500,\nhttp://127.0.0.1:1/T/136/2.mp4\n#EXT-X-ENDLIST\n"
        );
        let file = DashMedia {
            initialization: None,
            segments: vec![DashSegment {
                number: 0,
                seconds: 62.5,
            }],
            is_webm: true,
        };
        let text = super::media_playlist("http://127.0.0.1:1/T", "251", &file);
        assert!(
            text.contains("#EXTINF:62.500,\nhttp://127.0.0.1:1/T/251/0.mkv\n"),
            "WebM by a name ffmpeg's HLS reader takes: {text}"
        );
        assert!(!text.contains("EXT-X-MAP"), "{text}");
    }
}
