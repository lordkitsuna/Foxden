//! The cap on one user's concurrent server-made streams (our own; Jellyfin
//! has none): ffmpeg jobs and natively made HLS playbacks count one each,
//! a stream being a play session, device and item together. A new stream
//! past `/foxden/Streaming/Settings`' limit is refused; one already
//! running goes on, whatever the limit (its requests replace or reuse its
//! job, never add one: see `progressive_transcode::replace_earlier`).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::MutexGuard;

use axum::http::StatusCode;
use foxden_core::ItemId;
use foxden_media::EncodingRequest;
use foxden_media::transcoding_job::JobIdentity;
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

    /// The stream `request` asks for.
    #[must_use]
    pub(crate) fn of_request(request: &EncodingRequest) -> Self {
        Self::new(
            request.play_session_id.as_deref(),
            request.device_id.as_deref(),
            request.item_id,
        )
    }

    /// The stream an ffmpeg job serves.
    #[must_use]
    pub(crate) fn of_identity(identity: &JobIdentity) -> Self {
        Self::new(
            identity.play_session_id.as_deref(),
            identity.device_id.as_deref(),
            identity.item_id,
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
    // Read before the reservations are locked: every segment request
    // comes here.
    let limit = stream_limit_routes::load(state).max_streams_per_user;
    let reservations = &state.media.stream_reservations;
    let mut held = reservations.lock();
    let running = streams_of(state, user_id, &held);
    if !running.contains(&wanted) && !has_room(running.len(), limit) {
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
    let limit = stream_limit_routes::load(state).max_streams_per_user;
    let running = streams_of(state, user_id, &state.media.stream_reservations.lock());
    let continues = running
        .iter()
        .any(|key| key.play_session.eq_ignore_ascii_case(play_session_id));
    !continues && !has_room(running.len(), limit)
}

/// Whether `running` streams leave room for another under `limit` (0: no
/// limit).
fn has_room(running: usize, limit: u32) -> bool {
    limit == 0 || running < usize::try_from(limit).unwrap_or(usize::MAX)
}

/// The user's streams, one per running job or open playback (a stream
/// whose requests started two jobs counts twice), and one per stream
/// reserved without a job yet. Jobs whose ffmpeg has ended stay listed
/// until their files are cleaned up, and count no more.
fn streams_of(state: &AppState, user_id: Uuid, reserved: &[Reserved]) -> Vec<StreamKey> {
    let mut running = Vec::new();
    for job in state.media.transcodes.active_jobs() {
        if job.identity.user_id == Some(user_id) && !job.has_exited() {
            running.push(StreamKey::of_identity(&job.identity));
        }
    }
    running.extend(state.media.hls_jobs.streams_of(user_id));
    for reservation in reserved {
        if reservation.user_id == user_id && !running.contains(&reservation.key) {
            running.push(reservation.key.clone());
        }
    }
    running
}

#[cfg(test)]
mod tests {
    #[test]
    fn room_is_counted_against_the_limit() {
        assert!(super::has_room(0, 1), "none running");
        assert!(!super::has_room(1, 1), "one of one");
        assert!(!super::has_room(3, 2), "past it");
        assert!(super::has_room(100, 0), "no limit");
    }
}
