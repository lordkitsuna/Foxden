//! The cap on one user's concurrent server-made streams (our own; Jellyfin
//! has none): ffmpeg jobs and natively made HLS playbacks count by play
//! session (or device when a request names none). A new one past
//! `/foxden/Streaming/Settings`' limit is refused; one already running goes
//! on, whatever the limit.

use std::collections::BTreeSet;

use axum::http::StatusCode;
use foxden_media::EncodingRequest;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::playback::stream_limit_routes;

/// What tells one stream from another: its play session, else its
/// device, ignoring case.
#[must_use]
pub fn stream_key(play_session_id: Option<&str>, device_id: Option<&str>) -> String {
    play_session_id
        .filter(|id| !id.trim().is_empty())
        .or(device_id)
        .unwrap_or_default()
        .to_lowercase()
}

/// Whether `request` may start a stream: it is not a user's, or it
/// continues one of theirs, or they are under the limit.
///
/// # Errors
/// The user already has the limit's number of streams (429).
pub fn check(state: &AppState, request: &EncodingRequest) -> Result<(), ApiError> {
    let Some(user_id) = request.user_id else {
        return Ok(());
    };
    let wanted = stream_key(
        request.play_session_id.as_deref(),
        request.device_id.as_deref(),
    );
    let running = streams_of(state, user_id);
    if running.contains(&wanted) {
        return Ok(());
    }
    let limit = stream_limit_routes::load(&state.config).max_streams_per_user;
    if limit == 0 || running.len() < usize::try_from(limit).unwrap_or(usize::MAX) {
        return Ok(());
    }
    tracing::info!(%user_id, limit, "refused a stream past the user's limit");
    Err(ApiError::Exception(StatusCode::TOO_MANY_REQUESTS))
}

/// Whether the user is at their limit, for a new play session
/// (`PlaybackInfo` answers `RateLimitExceeded` then).
#[must_use]
pub fn is_at_limit(state: &AppState, user_id: Uuid, play_session_id: &str) -> bool {
    let running = streams_of(state, user_id);
    let limit = stream_limit_routes::load(&state.config).max_streams_per_user;
    limit != 0
        && !running.contains(&stream_key(Some(play_session_id), None))
        && running.len() >= usize::try_from(limit).unwrap_or(usize::MAX)
}

/// The user's running streams, by `stream_key`: jobs whose ffmpeg has
/// ended stay listed until their files are cleaned up, and count no more.
fn streams_of(state: &AppState, user_id: Uuid) -> BTreeSet<String> {
    let mut running = BTreeSet::new();
    for job in state.media.transcodes.active_jobs() {
        let identity = &job.identity;
        if identity.user_id == Some(user_id) && !job.has_exited() {
            running.insert(stream_key(
                identity.play_session_id.as_deref(),
                identity.device_id.as_deref(),
            ));
        }
    }
    for key in state.media.hls_jobs.streams_of(user_id) {
        running.insert(key);
    }
    running
}
