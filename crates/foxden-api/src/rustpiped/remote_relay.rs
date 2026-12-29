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
//!   `.mkv` for WebM, which ffmpeg's HLS reader takes by that name),
//!   never rustpiped's signed address itself.
//! - rustpiped drops a stream left idle for two minutes (a paused
//!   playback) and its addresses expire: when a segment is refused (404
//!   or 403), the manifest is fetched again and the request goes, once,
//!   to the address of the same representation that ends in the same
//!   path segment (a segment's SABR sequence number, `init`, or the
//!   plain shape's `videoplayback`): positions in the list may differ
//!   between streams. When there is none (the representation not
//!   described yet, or the plain shape where a list was) the relay is
//!   given up: ffmpeg already read that representation's
//!   initialization, so no other can stand in, and the next ffmpeg
//!   started (the client's retry, a seek) opens a new one.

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
    /// Acting as the user who opened the stream.
    client: RustpipedClient,
    /// rustpiped's manifest address, fetched again when the stream ends.
    manifest_address: String,
    /// The HLS master playlist.
    master: String,
    /// The HLS media playlist of each representation kept, by id.
    playlists: HashMap<String, String>,
    /// The addresses of the manifest the playlists were made from, as
    /// they number them.
    numbered: Vec<DashAddresses>,
    state: Mutex<RelayState>,
    /// Held while the manifest is fetched again.
    refreshing: tokio::sync::Mutex<()>,
    /// Given up: a segment ffmpeg needs is in no stream rustpiped gives.
    given_up: AtomicBool,
}

#[derive(Debug)]
struct RelayState {
    /// The addresses of the manifest fetched last.
    addresses: Vec<DashAddresses>,
    /// Bumped with every fetch of the manifest.
    generation: u64,
    used: Instant,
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
        client: RustpipedClient,
        manifest_address: &str,
        choose: &(dyn Fn(&[DashRepresentation]) -> Vec<String> + Sync),
    ) -> Result<RelayedManifest, RustpipedError> {
        if let Some(open) = self.reused(reuse) {
            return Ok(open);
        }
        let address = self.address().await?;
        let manifest = client.dash_manifest(manifest_address).await?;
        let representations = manifest.representations();
        let token = Uuid::new_v4().simple().to_string();
        let base = format!("http://{address}/{token}");
        let mut kept = Vec::new();
        let mut playlists = HashMap::new();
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
            kept.push(representation.clone());
        }
        kept.sort_by_key(|representation| representation.track != DashTrack::Video);
        let Some(master) = master_playlist(&kept) else {
            let message = "the manifest has no representation to play".to_owned();
            return Err(RustpipedError::InvalidAnswer(message));
        };
        let relay = Relay {
            client,
            manifest_address: manifest_address.to_owned(),
            master,
            playlists,
            numbered: manifest.addresses(),
            state: Mutex::new(RelayState {
                addresses: manifest.addresses(),
                generation: 0,
                used: Instant::now(),
            }),
            refreshing: tokio::sync::Mutex::new(()),
            given_up: AtomicBool::new(false),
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

    /// The relay opened for `reuse`, when it is still kept.
    fn reused(&self, reuse: &str) -> Option<RelayedManifest> {
        let reusable = self.opened.lock().expect("the relays are not poisoned");
        let (token, opened) = reusable.get(reuse)?;
        let relays = self.relays.lock().expect("the relays are not poisoned");
        let relay = relays.get(token)?;
        let usable = relay.used().elapsed() < IDLE && !relay.given_up.load(Ordering::Relaxed);
        usable.then(|| opened.clone())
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

    /// Fetches the manifest again, unless that happened since
    /// `generation`.
    async fn refresh(&self, generation: u64) -> Result<(), RustpipedError> {
        let _turn = self.refreshing.lock().await;
        if self
            .state
            .lock()
            .expect("the relay is not poisoned")
            .generation
            != generation
        {
            return Ok(());
        }
        let manifest: DashManifest = self.client.dash_manifest(&self.manifest_address).await?;
        let mut state = self.state.lock().expect("the relay is not poisoned");
        state.addresses = manifest.addresses();
        state.generation += 1;
        Ok(())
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

/// The media playlist of `representation`: its initialization as the
/// map, each segment with its length, addresses on the relay at `base`.
fn media_playlist(base: &str, representation: &str, media: &DashMedia) -> String {
    let id = path_segment(representation);
    let extension = if media.is_webm { "mkv" } else { "mp4" };
    let longest = media
        .segments
        .iter()
        .map(|segment| segment.seconds)
        .fold(1.0_f64, f64::max);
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
        let Some((address, generation)) = relay.address(&representation, number) else {
            if refreshed {
                tracing::warn!(
                    representation,
                    number,
                    "a rustpiped stream opened again lacks a segment; given up"
                );
                relay.given_up.store(true, Ordering::Relaxed);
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
        let gone = matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN);
        if gone && !refreshed {
            refreshed = true;
            if let Err(error) = relay.refresh(generation).await {
                tracing::warn!(%error, "a rustpiped stream cannot be opened again");
                relay.given_up.store(true, Ordering::Relaxed);
                return status.into_response();
            }
            continue;
        }
        return passed_on(answer, head);
    }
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
        let text = super::media_playlist("http://127.0.0.1:1/T", "248", &file);
        assert!(
            text.contains("#EXTINF:62.500,\nhttp://127.0.0.1:1/T/248/0.mkv\n"),
            "WebM by a name ffmpeg's HLS reader takes: {text}"
        );
        assert!(!text.contains("EXT-X-MAP"), "{text}");
    }
}
