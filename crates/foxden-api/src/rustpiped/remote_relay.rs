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
//! - The manifest ffmpeg gets is cut to the representations the
//!   playback chose, and names each address by its representation and
//!   number (`/{token}/{representation}/{number}`), never rustpiped's
//!   signed address itself.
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
use foxden_providers::DashRepresentation;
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
    /// The representations kept.
    kept: Vec<String>,
    /// The manifest ffmpeg reads.
    manifest: String,
    /// The addresses of that manifest, as ffmpeg numbers them.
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
    /// The manifest's address on the relay, for ffmpeg.
    pub address: String,
    /// The representations it keeps, video first.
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
        let mut manifest = client.dash_manifest(manifest_address).await?;
        let kept = choose(&manifest.representations());
        let kept_ids: Vec<&str> = kept.iter().map(String::as_str).collect();
        manifest.keep(&kept_ids);
        let representations = manifest.representations();
        if representations.is_empty() {
            let message = "the manifest has no representation to play".to_owned();
            return Err(RustpipedError::InvalidAnswer(message));
        }
        let token = Uuid::new_v4().simple().to_string();
        let base = format!("http://{address}/{token}");
        let text = manifest.to_xml(&|representation: &str, number: usize| {
            format!("{base}/{}/{number}", path_segment(representation))
        });
        let relay = Relay {
            client,
            manifest_address: manifest_address.to_owned(),
            kept,
            manifest: text,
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
            address: format!("{base}/manifest.mpd"),
            representations,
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
                    .route("/{token}/manifest.mpd", routing::get(manifest))
                    .route("/{token}/{representation}/{number}", routing::get(segment))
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
        let mut manifest = self.client.dash_manifest(&self.manifest_address).await?;
        let kept: Vec<&str> = self.kept.iter().map(String::as_str).collect();
        manifest.keep(&kept);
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

async fn manifest(State(relays): State<Relays>, Path(token): Path<String>) -> Response {
    let Some(relay) = relay_of(&relays, &token) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    relay.state.lock().expect("the relay is not poisoned").used = Instant::now();
    (
        [(header::CONTENT_TYPE, "application/dash+xml")],
        relay.manifest.clone(),
    )
        .into_response()
}

/// Relays a segment (`GET` and `HEAD`, a `Range` passed on).
async fn segment(
    State(relays): State<Relays>,
    Path((token, representation, number)): Path<(String, String, usize)>,
    method: Method,
    headers: HeaderMap,
) -> Response {
    let Some(relay) = relay_of(&relays, &token) else {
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
