//! The cap on one user's concurrent server-made streams (our own; Jellyfin
//! has none): ffmpeg jobs and natively made HLS playbacks count by play
//! session, device and item together. A new one past
//! `/foxden/Streaming/Settings`' limit is refused; one already running goes
//! on, whatever the limit.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use axum::http::StatusCode;
use foxden_core::ItemId;
use foxden_media::EncodingRequest;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::playback::stream_limit_routes;

/// One stream: its play session, device (both ignoring case) and item. A
/// client reusing a play session for another device or item starts
/// another stream.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct StreamKey {
    play_session: String,
    device: String,
    item: Uuid,
}

impl StreamKey {
    #[must_use]
    pub fn new(play_session_id: Option<&str>, device_id: Option<&str>, item: ItemId) -> Self {
        Self {
            play_session: play_session_id.unwrap_or_default().trim().to_lowercase(),
            device: device_id.unwrap_or_default().trim().to_lowercase(),
            item: item.as_uuid(),
        }
    }

    fn of_request(request: &EncodingRequest) -> Self {
        Self::new(
            request.play_session_id.as_deref(),
            request.device_id.as_deref(),
            request.item_id,
        )
    }
}

/// Streams let through whose jobs are not registered yet: the check and
/// the job's start are apart by awaits, so two requests at once would
/// both see room for one.
#[derive(Debug, Default)]
pub struct StreamReservations {
    held: Mutex<Vec<Reserved>>,
}

#[derive(Debug)]
struct Reserved {
    number: u64,
    user_id: Uuid,
    key: StreamKey,
}

impl StreamReservations {
    fn lock(&self) -> MutexGuard<'_, Vec<Reserved>> {
        self.held
            .lock()
            .expect("no code panics while holding the stream reservations")
    }
}

/// A stream counted for its user until dropped: keep it until the job is
/// registered.
#[derive(Debug)]
#[must_use = "the stream counts only while the reservation is held"]
pub struct StreamReservation {
    reservations: Arc<StreamReservations>,
    number: u64,
}

impl Drop for StreamReservation {
    fn drop(&mut self) {
        self.reservations
            .lock()
            .retain(|reserved| reserved.number != self.number);
    }
}

/// Whether `request` may start a stream: it is not a user's, or it
/// continues one of theirs, or they are under the limit. The stream is
/// reserved while the answer is held.
///
/// # Errors
/// The user already has the limit's number of streams (429).
pub fn check(
    state: &AppState,
    request: &EncodingRequest,
) -> Result<Option<StreamReservation>, ApiError> {
    let Some(user_id) = request.user_id else {
        return Ok(None);
    };
    let wanted = StreamKey::of_request(request);
    let reservations = &state.media.stream_reservations;
    let mut held = reservations.lock();
    let running = streams_of(state, user_id, &held);
    let limit = stream_limit_routes::load(&state.config).max_streams_per_user;
    let room = limit == 0 || running.len() < usize::try_from(limit).unwrap_or(usize::MAX);
    if !running.contains(&wanted) && !room {
        tracing::info!(%user_id, limit, "refused a stream past the user's limit");
        return Err(ApiError::Exception(StatusCode::TOO_MANY_REQUESTS));
    }
    let number = held
        .iter()
        .map(|reserved| reserved.number)
        .max()
        .unwrap_or(0)
        + 1;
    held.push(Reserved {
        number,
        user_id,
        key: wanted,
    });
    Ok(Some(StreamReservation {
        reservations: Arc::clone(reservations),
        number,
    }))
}

/// Whether the user is at their limit, for a new play session
/// (`PlaybackInfo` answers `RateLimitExceeded` then).
#[must_use]
pub fn is_at_limit(state: &AppState, user_id: Uuid, play_session_id: &str) -> bool {
    let limit = stream_limit_routes::load(&state.config).max_streams_per_user;
    let running = streams_of(state, user_id, &state.media.stream_reservations.lock());
    let continues = running
        .iter()
        .any(|key| key.play_session.eq_ignore_ascii_case(play_session_id));
    limit != 0 && !continues && running.len() >= usize::try_from(limit).unwrap_or(usize::MAX)
}

/// The user's running and reserved streams: jobs whose ffmpeg has ended
/// stay listed until their files are cleaned up, and count no more.
fn streams_of(state: &AppState, user_id: Uuid, reserved: &[Reserved]) -> BTreeSet<StreamKey> {
    let mut running = BTreeSet::new();
    for job in state.media.transcodes.active_jobs() {
        let identity = &job.identity;
        if identity.user_id == Some(user_id) && !job.has_exited() {
            running.insert(StreamKey::new(
                identity.play_session_id.as_deref(),
                identity.device_id.as_deref(),
                identity.item_id,
            ));
        }
    }
    running.extend(state.media.hls_jobs.streams_of(user_id));
    for reservation in reserved {
        if reservation.user_id == user_id {
            running.insert(reservation.key.clone());
        }
    }
    running
}
