//! `playback_user_data`: what playback reports do to the data of the
//! session's users (`SessionManager.OnPlaybackStart`,
//! `OnPlaybackProgress`, `OnPlaybackStopped` per user;
//! `UserDataManager.UpdatePlayState`).

use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ResumeSettings;
use jf_core::UserItemData;
use jf_db::UserDetails;
use jf_model::JfGuid;
use jf_model::generated::objects::SessionInfoDto;

use crate::ApiError;
use crate::AppState;
use crate::item_list;
use crate::user_checks;
use crate::user_data_batch;

/// What a report says about the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackReport {
    Start,
    Progress {
        position: Option<i64>,
        audio_stream_index: Option<i32>,
        subtitle_stream_index: Option<i32>,
    },
    Stopped {
        position: Option<i64>,
        failed: bool,
    },
}

/// `GetUsers(session)`: the report changes the data of the session's
/// user and its additional users, for items each may see. Jellyfin takes
/// any item by id; we take only items the user may see.
pub async fn apply_to_users(
    state: &AppState,
    session: &SessionInfoDto,
    item_id: JfGuid,
    report: PlaybackReport,
) -> Result<(), ApiError> {
    if item_id.is_nil() {
        return Ok(());
    }
    let mut users = vec![session.user_id.into_uuid()];
    for additional in session.additional_users.iter().flatten() {
        users.push(additional.user_id.into_uuid());
    }
    let id = ItemId::from_uuid(item_id.into_uuid());
    let settings = resume_settings(state);
    for user_id in users.into_iter().filter(|id| !id.is_nil()) {
        let Some(user) = user_checks::find_user(state, user_id).await? else {
            continue;
        };
        let Some(item) = item_list::visible_item(state, &user, id).await? else {
            continue;
        };
        if report == PlaybackReport::Start {
            // ADR 0026: playing it again brings it back.
            let mut shown = vec![item.id];
            shown.extend(item.links.series_id);
            state
                .database
                .hidden_resume_items()
                .unhide(user.id, &shown)
                .await?;
        }
        let mut data = user_data_batch::stored_user_data(state, &user, &item).await?;
        if update(&mut data, &item, &user, report, settings) {
            state.database.user_data().save(user.id, &data).await?;
            // `UserDataSaveReason.PlaybackProgress` is not announced.
            if !matches!(report, PlaybackReport::Progress { .. }) {
                state
                    .user_data_notifier
                    .saved(user.id, std::slice::from_ref(&item));
            }
        }
    }
    Ok(())
}

/// The resume thresholds from the server configuration.
fn resume_settings(state: &AppState) -> ResumeSettings {
    let config = state.config.server();
    ResumeSettings {
        min_resume_pct: config.min_resume_pct,
        max_resume_pct: config.max_resume_pct,
        min_resume_duration_seconds: config.min_resume_duration_seconds,
        min_audiobook_resume: config.min_audiobook_resume,
        max_audiobook_resume: config.max_audiobook_resume,
    }
}

/// Changes `data` as the session manager does for `user`; `false` when
/// there is nothing to save (a failed playback).
fn update(
    data: &mut UserItemData,
    item: &Item,
    user: &UserDetails,
    report: PlaybackReport,
    settings: ResumeSettings,
) -> bool {
    match report {
        PlaybackReport::Start => {
            data.play_count += 1;
            data.last_played_date = Some(Utc::now());
            data.played = item.supports_played_status() && !item.supports_position_resume();
        }
        PlaybackReport::Progress {
            position,
            audio_stream_index,
            subtitle_stream_index,
        } => {
            if let Some(position) = position {
                let _completed = settings.update_play_state(item, data, position);
            }
            data.audio_stream_index = audio_stream_index.filter(|_| user.remember_audio_selections);
            data.subtitle_stream_index =
                subtitle_stream_index.filter(|_| user.remember_subtitle_selections);
        }
        PlaybackReport::Stopped { failed: true, .. } => return false,
        PlaybackReport::Stopped {
            position: Some(position),
            ..
        } => {
            let _completed = settings.update_play_state(item, data, position);
        }
        PlaybackReport::Stopped { position: None, .. } => {
            // No position: assume it was played to the end.
            data.play_count += 1;
            data.played = item.supports_played_status();
            data.playback_position_ticks = 0;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use jf_core::ItemKind;

    use super::*;

    const SETTINGS: ResumeSettings = ResumeSettings {
        min_resume_pct: 5,
        max_resume_pct: 90,
        min_resume_duration_seconds: 300,
        min_audiobook_resume: 5,
        max_audiobook_resume: 5,
    };

    fn item(kind: ItemKind) -> Item {
        let mut item = Item::new(ItemId::from_uuid(uuid::Uuid::nil()), kind, "x");
        item.run_time_ticks = Some(60_000_000_000);
        item
    }

    #[test]
    fn a_start_counts_a_play_and_marks_only_unresumable_items() {
        let user = UserDetails::default();
        let mut data = UserItemData::new("key".to_owned());
        data.played = true;
        assert!(update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            PlaybackReport::Start,
            SETTINGS
        ));
        assert_eq!(
            (data.play_count, data.played),
            (1, false),
            "a video starts unplayed"
        );
        assert!(data.last_played_date.is_some());
        update(
            &mut data,
            &item(ItemKind::Audio),
            &user,
            PlaybackReport::Start,
            SETTINGS,
        );
        assert_eq!(
            (data.play_count, data.played),
            (2, true),
            "a song is played on start"
        );
        update(
            &mut data,
            &item(ItemKind::Photo),
            &user,
            PlaybackReport::Start,
            SETTINGS,
        );
        assert!(!data.played, "no played state");
    }

    #[test]
    fn progress_keeps_streams_the_user_remembers() {
        let mut user = UserDetails {
            remember_audio_selections: true,
            ..UserDetails::default()
        };
        let mut data = UserItemData::new("key".to_owned());
        data.subtitle_stream_index = Some(4);
        let report = PlaybackReport::Progress {
            position: Some(30_000_000_000),
            audio_stream_index: Some(2),
            subtitle_stream_index: Some(3),
        };
        update(&mut data, &item(ItemKind::Movie), &user, report, SETTINGS);
        assert_eq!(data.playback_position_ticks, 30_000_000_000);
        assert_eq!(data.audio_stream_index, Some(2));
        assert_eq!(data.subtitle_stream_index, None, "forgotten");
        user.remember_subtitle_selections = true;
        user.remember_audio_selections = false;
        let report = PlaybackReport::Progress {
            position: None,
            audio_stream_index: Some(1),
            subtitle_stream_index: Some(3),
        };
        update(&mut data, &item(ItemKind::Movie), &user, report, SETTINGS);
        assert_eq!(
            data.playback_position_ticks, 30_000_000_000,
            "no position, kept"
        );
        assert_eq!(
            (data.audio_stream_index, data.subtitle_stream_index),
            (None, Some(3))
        );
    }

    #[test]
    fn a_stop_without_a_position_is_a_full_play() {
        let user = UserDetails::default();
        let mut data = UserItemData::new("key".to_owned());
        data.playback_position_ticks = 9;
        let stopped = PlaybackReport::Stopped {
            position: None,
            failed: false,
        };
        assert!(update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            stopped,
            SETTINGS
        ));
        assert_eq!(
            (data.play_count, data.played, data.playback_position_ticks),
            (1, true, 0)
        );
        let failed = PlaybackReport::Stopped {
            position: Some(5),
            failed: true,
        };
        assert!(!update(
            &mut data,
            &item(ItemKind::Movie),
            &user,
            failed,
            SETTINGS
        ));
        let near_end = PlaybackReport::Stopped {
            position: Some(59_000_000_000),
            failed: false,
        };
        data.played = false;
        update(&mut data, &item(ItemKind::Movie), &user, near_end, SETTINGS);
        assert_eq!((data.play_count, data.played), (1, true), "no extra play");
    }
}
