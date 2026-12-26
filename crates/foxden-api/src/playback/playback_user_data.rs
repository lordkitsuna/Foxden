//! `playback_user_data`: what playback reports do to the data of the
//! session's users (`SessionManager.OnPlaybackStart`,
//! `OnPlaybackProgress`, `OnPlaybackStopped` per user;
//! `UserDataManager.UpdatePlayState`).

use chrono::Utc;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::MediaType;
use foxden_core::ResumeSettings;
use foxden_core::UserItemData;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use foxden_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

use crate::ApiError;
use crate::AppState;
use crate::dto::user_data_batch;
use crate::events::server_event::UserDataReason;
use crate::events::server_events;
use crate::items::item_list;
use crate::rustpiped::rustpiped_history;
use crate::users::user_checks;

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

/// A user and the report's item as the caller already loaded them (the
/// item `None` when the user may not see it).
#[derive(Debug, Clone, Copy)]
pub struct KnownUserItem<'a> {
    pub user: &'a UserDetails,
    pub item: Option<&'a Item>,
}

/// `GetUsers(session)`: the report changes the data of the session's
/// user and its additional users, for items each may see. Jellyfin takes
/// any item by id; we take only items the user may see.
/// `media_source_id` names the source played, which may be another
/// version of the item (ADR 0080). `known` is a user and the item
/// already loaded for `item_id`, which are not loaded again.
pub async fn apply_to_users(
    state: &AppState,
    session: &SessionInfoDto,
    item_id: JfGuid,
    report: PlaybackReport,
    media_source_id: Option<&str>,
    known: Option<KnownUserItem<'_>>,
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
        let loaded_user;
        let loaded_item;
        let (user, item) = match known.filter(|known| known.user.id == user_id) {
            Some(known) => (known.user, known.item),
            None => {
                let Some(user) = user_checks::find_user(state, user_id).await? else {
                    continue;
                };
                loaded_user = user;
                loaded_item = item_list::visible_item(state, &loaded_user, id).await?;
                (&loaded_user, loaded_item.as_ref())
            }
        };
        let Some(item) = item else {
            continue;
        };
        if report == PlaybackReport::Start {
            show_again(state, user, item).await?;
        }
        let credits = credits_start(state, item, report, media_source_id).await?;
        let _turn = state.user_data_changes.turn(user.id).await;
        let mut data = user_data_batch::stored_user_data(state, user, item).await?;
        if update(&mut data, item, user, report, settings) {
            played_by_credits(&mut data, report, credits);
            state.database.user_data().save(user.id, &data).await?;
            // A start says nothing new, and would overwrite rustpiped's
            // resume point with the start.
            if report != PlaybackReport::Start {
                let stopped = matches!(report, PlaybackReport::Stopped { .. });
                rustpiped_history::after_playback(state, user.id, item, &data, stopped);
            }
            let reason = match report {
                PlaybackReport::Start => UserDataReason::PlaybackStart,
                PlaybackReport::Progress { .. } => UserDataReason::PlaybackProgress,
                PlaybackReport::Stopped { .. } => UserDataReason::PlaybackFinished,
            };
            server_events::user_data_saved(state, user.id, std::slice::from_ref(item), reason);
        }
    }
    Ok(())
}

/// ADR 0026: playing an item or an episode of a series brings it back
/// to Continue Watching and Next Up.
async fn show_again(state: &AppState, user: &UserDetails, item: &Item) -> Result<(), ApiError> {
    let mut shown = vec![item.id];
    shown.extend(item.links.series_id);
    state
        .database
        .hidden_resume_items()
        .unhide(user.id, &shown)
        .await?;
    Ok(())
}

/// ADR 0027: where a video's end credits begin, for a stop at a position
/// with the extension on.
async fn credits_start(
    state: &AppState,
    item: &Item,
    report: PlaybackReport,
    media_source_id: Option<&str>,
) -> Result<Option<i64>, ApiError> {
    let stop_at_position = matches!(
        report,
        PlaybackReport::Stopped {
            position: Some(_),
            failed: false
        }
    );
    if !stop_at_position
        || item.media_type != Some(MediaType::Video)
        || !state.config.extensions().played_by_end_credits
    {
        return Ok(None);
    }
    // The chapters of the version played, which may be cut otherwise.
    let played = match media_source_id.and_then(|id| Uuid::parse_str(id).ok()) {
        Some(id) if id != item.id.as_uuid() => state
            .database
            .items()
            .get(ItemId::from_uuid(id))
            .await?
            .filter(|version| version.is_version() && version.links.owner_id == Some(item.id)),
        _ => None,
    };
    let file = played.as_ref().unwrap_or(item);
    let media = state.database.items().media_of(&[file.id]).await?;
    Ok(media
        .get(&file.id)
        .and_then(|media| foxden_core::ending_start(&media.chapters, file.run_time_ticks)))
}

/// ADR 0027: a stop at or past the start of the end credits is a full
/// play, as past `MaxResumePct`.
fn played_by_credits(data: &mut UserItemData, report: PlaybackReport, credits: Option<i64>) {
    if let PlaybackReport::Stopped {
        position: Some(position),
        failed: false,
    } = report
        && credits.is_some_and(|start| position >= start)
    {
        data.played = true;
        data.playback_position_ticks = 0;
    }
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
    use foxden_core::ItemKind;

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

    #[test]
    fn a_stop_in_the_credits_is_a_full_play() {
        let user = UserDetails::default();
        let mut data = UserItemData::new("key".to_owned());
        let at = |position: i64| PlaybackReport::Stopped {
            position: Some(position),
            failed: false,
        };
        // 80% of an hour: a resume point under the 90% limit.
        let early = at(48 * 600_000_000);
        update(&mut data, &item(ItemKind::Episode), &user, early, SETTINGS);
        played_by_credits(&mut data, early, Some(50 * 600_000_000));
        assert_eq!(
            (data.played, data.playback_position_ticks),
            (false, 48 * 600_000_000),
            "before them"
        );
        let late = at(51 * 600_000_000);
        update(&mut data, &item(ItemKind::Episode), &user, late, SETTINGS);
        played_by_credits(&mut data, late, Some(50 * 600_000_000));
        assert_eq!(
            (data.played, data.playback_position_ticks),
            (true, 0),
            "in them"
        );
        let failed = PlaybackReport::Stopped {
            position: Some(51 * 600_000_000),
            failed: true,
        };
        data.played = false;
        played_by_credits(&mut data, failed, Some(50 * 600_000_000));
        assert!(!data.played, "a failed playback changes nothing");
    }
}
