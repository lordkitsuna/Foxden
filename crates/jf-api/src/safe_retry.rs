//! ADR 0019's safe retry: a bolder decision (one of our layers that went
//! further than Jellyfin would) is recorded with the media characteristic
//! it acted on. When the device then fails with it, the device learns
//! that limit, and later decisions for media like it on that device stay
//! faithful. Failures are what clients already do on an error: asking
//! PlaybackInfo again with direct play or direct stream off, a stop
//! report with `Failed`, or a stop within seconds of the start.

use std::collections::HashSet;

use chrono::TimeDelta;
use chrono::Utc;
use jf_db::DecisionFilter;
use jf_db::PlaybackDecision;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;

/// How long after a bolder decision a PlaybackInfo retry counts as its
/// failure.
const RETRY_WINDOW: TimeDelta = TimeDelta::minutes(30);
/// A stop before this position (10 s in ticks) ...
const EARLY_STOP_TICKS: i64 = 10 * 10_000_000;
/// ... within this time of the decision counts as a failure.
const EARLY_STOP_WINDOW: TimeDelta = TimeDelta::seconds(60);

/// A bolder layer as recorded: `Layer:characteristic`.
#[must_use]
pub fn bolder_key(layer: &str, characteristic: &str) -> String {
    format!("{layer}:{characteristic}")
}

/// The layer and characteristic of a recorded key.
fn parse_key(key: &str) -> Option<(String, String)> {
    let (layer, characteristic) = key.split_once(':')?;
    Some((layer.to_owned(), characteristic.to_owned()))
}

/// What a device learned it cannot take.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LearnedLimits {
    limits: HashSet<(String, String)>,
}

impl LearnedLimits {
    /// The limits `device_id` learned; none when the safe retry is off or
    /// the device is unknown.
    ///
    /// # Errors
    /// The query fails.
    pub async fn for_device(state: &AppState, device_id: Option<&str>) -> Result<Self, ApiError> {
        let Some(device_id) = device_id.filter(|_| state.config.extensions().safe_retry) else {
            return Ok(Self::default());
        };
        let rows = state
            .database
            .learned_limits()
            .list(Some(device_id))
            .await?;
        let limits = rows
            .into_iter()
            .map(|row| (row.layer, row.characteristic))
            .collect();
        Ok(Self { limits })
    }

    /// Whether the device failed with `layer` on media like this.
    #[must_use]
    pub fn contains(&self, layer: &str, characteristic: &str) -> bool {
        self.limits.iter().any(|(known, known_characteristic)| {
            known == layer && known_characteristic == characteristic
        })
    }
}

/// PlaybackInfo asked again for `item_id` with direct play or direct
/// stream off: the device's latest bolder decision for it, if recent,
/// failed.
///
/// # Errors
/// A query fails.
pub async fn learn_from_retry(
    state: &AppState,
    device_id: Option<&str>,
    item_id: Uuid,
) -> Result<(), ApiError> {
    let Some(device_id) = device_id.filter(|_| state.config.extensions().safe_retry) else {
        return Ok(());
    };
    let filter = DecisionFilter {
        device_id: Some(device_id.to_owned()),
        item_id: Some(item_id),
        ..DecisionFilter::default()
    };
    let latest = state.database.playback_decisions().list(&filter, 1).await?;
    let since = Utc::now() - RETRY_WINDOW;
    let failed = latest.into_iter().find(|row| row.decided_at >= since);
    learn(state, device_id, failed).await
}

/// What a playback stop report says about a decision.
#[derive(Debug, Clone, Copy)]
pub struct StopReport<'a> {
    pub device_id: Option<&'a str>,
    pub item_id: Uuid,
    pub play_session_id: Option<&'a str>,
    pub position_ticks: Option<i64>,
    pub failed: bool,
}

/// A stop with `Failed`, or one within seconds of the start right after
/// the decision: the session's bolder decision failed.
///
/// # Errors
/// A query fails.
pub async fn learn_from_stop(state: &AppState, report: &StopReport<'_>) -> Result<(), ApiError> {
    let Some(device_id) = report
        .device_id
        .filter(|_| state.config.extensions().safe_retry)
    else {
        return Ok(());
    };
    let early = report
        .position_ticks
        .is_some_and(|ticks| ticks < EARLY_STOP_TICKS);
    if !report.failed && !early {
        return Ok(());
    }
    let session = report.play_session_id.filter(|session| !session.is_empty());
    let filter = DecisionFilter {
        device_id: Some(device_id.to_owned()),
        item_id: Some(report.item_id),
        play_session_id: session.map(str::to_owned),
        ..DecisionFilter::default()
    };
    let latest = state.database.playback_decisions().list(&filter, 1).await?;
    let since = Utc::now() - EARLY_STOP_WINDOW;
    let failed = latest
        .into_iter()
        .find(|row| report.failed || row.decided_at >= since);
    learn(state, device_id, failed).await
}

/// Learns the bolder layers of `decision`, if any.
async fn learn(
    state: &AppState,
    device_id: &str,
    decision: Option<PlaybackDecision>,
) -> Result<(), ApiError> {
    let Some(decision) = decision else {
        return Ok(());
    };
    let limits: Vec<(String, String)> = decision
        .decision
        .bolder
        .iter()
        .filter_map(|key| parse_key(key))
        .collect();
    let session = &decision.decision.play_session_id;
    state
        .database
        .learned_limits()
        .learn(device_id, &limits, session)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::bolder_key;
    use super::parse_key;

    #[test]
    fn keys() {
        let key = bolder_key("CompatibleAudioTrack", "mkv:truehd>ac3");
        assert_eq!(key, "CompatibleAudioTrack:mkv:truehd>ac3");
        assert_eq!(
            parse_key(&key),
            Some((
                "CompatibleAudioTrack".to_owned(),
                "mkv:truehd>ac3".to_owned()
            ))
        );
        assert_eq!(parse_key("nothing"), None);
    }
}
