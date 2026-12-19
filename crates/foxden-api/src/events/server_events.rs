//! Publishing server events (ADR 0061) from the places that see them:
//! the payloads built from what those places hold.

use foxden_core::Item;
use foxden_library::scan::ChangedItem;
use foxden_library::scan::LibraryChanges;
use foxden_model::JfGuid;
use foxden_model::generated::objects::SessionInfoDto;
use uuid::Uuid;

use crate::AppState;
use crate::dto::item_dto;
use crate::events::event_hub::EventHub;
use crate::events::server_event::ItemEvent;
use crate::events::server_event::PlaybackEvent;
use crate::events::server_event::ServerEvent;
use crate::events::server_event::SessionDetails;
use crate::events::server_event::UserDataEvent;
use crate::events::server_event::UserDataReason;

/// Publishes `event`.
pub fn publish(state: &AppState, event: ServerEvent) {
    state.events.publish(event);
}

/// A scan's changes, one event per item.
pub fn library_changed(events: &EventHub, changes: &LibraryChanges) {
    for item in &changes.added {
        events.publish(ServerEvent::ItemAdded(item_event(item)));
    }
    for item in &changes.updated {
        events.publish(ServerEvent::ItemUpdated(item_event(item)));
    }
    for item in &changes.removed {
        events.publish(ServerEvent::ItemDeleted(item_event(item)));
    }
}

fn item_event(item: &ChangedItem) -> ItemEvent {
    ItemEvent {
        id: JfGuid::from(item.id.as_uuid()),
        name: item.name.clone(),
        kind: item_dto::base_item_kind(item.kind),
        parent_id: item.parent_id.map(|parent| JfGuid::from(parent.as_uuid())),
    }
}

/// An edit changed `item`: `LibraryChanged` for its users and
/// `ItemUpdated`.
pub fn item_updated(state: &AppState, item: &Item) {
    state.feeds.library_changes.updated(&state.config, item);
    let changed = ChangedItem::from_item(item);
    publish(state, ServerEvent::ItemUpdated(item_event(&changed)));
}

/// The user's data for `items` was saved: `UserDataChanged` for their
/// sessions (not for playback progress, as in Jellyfin) and an event per
/// item.
pub fn user_data_saved(state: &AppState, user_id: Uuid, items: &[Item], reason: UserDataReason) {
    if reason != UserDataReason::PlaybackProgress {
        state.feeds.user_data.saved(user_id, items);
    }
    for item in items {
        publish(
            state,
            ServerEvent::UserDataSaved(UserDataEvent {
                user_id: JfGuid::from(user_id),
                item_id: JfGuid::from(item.id.as_uuid()),
                save_reason: reason,
            }),
        );
    }
}

/// A session as events show it.
#[must_use]
pub fn session_details(session: &SessionInfoDto) -> SessionDetails {
    SessionDetails {
        session_id: session.id.clone().unwrap_or_default(),
        user_id: user_of(session),
        user_name: session.user_name.clone(),
        device_id: session.device_id.clone(),
        device_name: session.device_name.clone(),
        client: session.client.clone(),
        remote_end_point: session.remote_end_point.clone(),
    }
}

/// What a playback report says.
#[derive(Debug, Clone, Copy)]
pub struct ReportedPlayback<'a> {
    pub item_id: JfGuid,
    pub item_name: Option<&'a str>,
    pub play_session_id: Option<&'a str>,
    pub position_ticks: Option<i64>,
    pub is_paused: bool,
}

/// A playback report on `session`.
#[must_use]
pub fn playback(session: &SessionInfoDto, report: ReportedPlayback<'_>) -> PlaybackEvent {
    PlaybackEvent {
        session_id: session.id.clone().unwrap_or_default(),
        user_id: user_of(session),
        user_name: session.user_name.clone(),
        device_id: session.device_id.clone(),
        device_name: session.device_name.clone(),
        client: session.client.clone(),
        item_id: report.item_id,
        item_name: report.item_name.map(str::to_owned),
        play_session_id: report.play_session_id.map(str::to_owned),
        position_ticks: report.position_ticks,
        is_paused: report.is_paused,
    }
}

fn user_of(session: &SessionInfoDto) -> Option<JfGuid> {
    Some(session.user_id).filter(|id| !id.is_nil())
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::ItemKind;

    use super::*;

    fn changed(number: u128, name: &str) -> ChangedItem {
        ChangedItem {
            id: ItemId::from_uuid(Uuid::from_u128(number)),
            kind: ItemKind::Movie,
            name: name.to_owned(),
            is_folder: false,
            has_path: true,
            parent_id: Some(ItemId::from_uuid(Uuid::from_u128(9))),
        }
    }

    #[test]
    fn each_changed_item_is_an_event() {
        let events = EventHub::new();
        let changes = LibraryChanges {
            added: vec![changed(1, "Heat"), changed(2, "Sintel")],
            updated: vec![changed(3, "Up")],
            removed: vec![changed(4, "Gone")],
        };
        library_changed(&events, &changes);
        let mut found = Vec::new();
        for record in events.subscribe(Some(0)).backlog {
            let json = serde_json::to_value(record.as_ref()).expect("serializes");
            found.push(format!("{} {}", json["Type"], json["Data"]["Name"]));
        }
        assert_eq!(
            found,
            [
                r#""ItemAdded" "Heat""#,
                r#""ItemAdded" "Sintel""#,
                r#""ItemUpdated" "Up""#,
                r#""ItemDeleted" "Gone""#
            ]
        );
        let first = &events.subscribe(Some(0)).backlog[0];
        let json = serde_json::to_value(first.as_ref()).expect("serializes");
        assert_eq!(json["Data"]["Type"], "Movie");
        assert_eq!(json["Data"]["ParentId"], "00000000000000000000000000000009");
    }
}
