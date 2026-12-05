//! `UserItemDataDto` for an item and a user (`UserDataManager.GetUserDataDto`
//! with `FillUserDataDtoValues`).

use jf_core::Item;
use jf_core::ItemKind;
use jf_core::UserItemData;
use jf_core::UserRating;
use jf_db::ContentRestrictions;
use jf_db::ItemQuery;
use jf_db::ParentFilter;
use jf_db::UserDetails;
use jf_model::JfDateTime;
use jf_model::JfGuid;
use jf_model::generated::objects::UserItemDataDto;

use crate::ApiError;
use crate::AppState;

/// `user`'s data for `item`: what is stored under the item's user data
/// key (nothing recorded reads as unplayed), with the played share of a
/// video or the unplayed count of a folder.
///
/// # Errors
/// A query fails.
pub async fn user_data_dto(
    state: &AppState,
    user: &UserDetails,
    item: &Item,
) -> Result<UserItemDataDto, ApiError> {
    let data = stored_user_data(state, user, item).await?;
    let mut dto = from_user_data(item, &data);
    if item.is_folder {
        if counts_children(item.kind) {
            let unplayed = unplayed_count(state, user, item).await?;
            dto.unplayed_item_count = Some(i32::try_from(unplayed).unwrap_or(i32::MAX));
            dto.played = unplayed == 0;
        }
    } else {
        dto.played_percentage = played_percentage(item, &data);
    }
    Ok(dto)
}

/// What `user` has stored for `item`, or a blank record under its key.
///
/// # Errors
/// The query fails.
pub async fn stored_user_data(
    state: &AppState,
    user: &UserDetails,
    item: &Item,
) -> Result<UserItemData, ApiError> {
    let stored = state
        .database
        .user_data()
        .get(user.id, &item.user_data_key)
        .await?;
    Ok(stored.unwrap_or_else(|| UserItemData::new(item.user_data_key.clone())))
}

/// The stored values as sent (`GetUserItemDataDto`).
fn from_user_data(item: &Item, data: &UserItemData) -> UserItemDataDto {
    UserItemDataDto {
        is_favorite: data.is_favorite,
        item_id: JfGuid::from(item.id.as_uuid()),
        key: data.key.clone(),
        last_played_date: data.last_played_date.map(JfDateTime::from),
        likes: data.likes(),
        play_count: data.play_count,
        playback_position_ticks: data.playback_position_ticks,
        played: data.played,
        played_percentage: None,
        rating: data.rating.map(UserRating::value),
        unplayed_item_count: None,
    }
}

/// `BaseItem.FillUserDataDtoValues`: the resume position as a share of
/// the runtime, when both are known.
fn played_percentage(item: &Item, data: &UserItemData) -> Option<f64> {
    let runtime = item.run_time_ticks.filter(|ticks| *ticks > 0)?;
    #[expect(
        clippy::cast_precision_loss,
        reason = "Jellyfin divides the ticks as doubles"
    )]
    let share = data.playback_position_ticks as f64 / runtime as f64;
    (share > 0.0).then_some(100.0 * share)
}

/// Folders whose played state comes from their items (`Folder`
/// `SupportsUserDataFromChildren` and `SupportsPlayedStatus`). Libraries,
/// views and the roots are too slow in Jellyfin; albums, artists and photo
/// albums have no played state. Collections and playlists hold linked
/// items, which come with P8.7.
const fn counts_children(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Folder | ItemKind::Series | ItemKind::Season)
}

/// The items under `folder` that `user` may see and has not played
/// (folders and missing episodes left out).
async fn unplayed_count(
    state: &AppState,
    user: &UserDetails,
    folder: &Item,
) -> Result<i64, ApiError> {
    let query = ItemQuery {
        user_id: Some(user.id),
        restrictions: Some(ContentRestrictions::for_user(user)),
        parent: Some(ParentFilter::Descendants(folder.id)),
        is_folder: Some(false),
        is_virtual: Some(false),
        is_played: Some(false),
        limit: Some(0),
        ..ItemQuery::default()
    };
    let page = state.database.items().query(&query).await?;
    Ok(page.total_record_count.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use jf_core::ItemId;
    use jf_core::PathCase;

    use super::*;

    #[test]
    fn played_percentage_needs_a_runtime_and_a_position() {
        let id = ItemId::from_key(ItemKind::Movie, "/m/Heat.mkv", "/c", PathCase::Sensitive)
            .expect("movie");
        let mut movie = Item::new(id, ItemKind::Movie, "Heat");
        let mut data = UserItemData::new("key".to_owned());
        data.playback_position_ticks = 250;
        assert_eq!(played_percentage(&movie, &data), None, "no runtime");
        movie.run_time_ticks = Some(0);
        assert_eq!(played_percentage(&movie, &data), None, "zero runtime");
        movie.run_time_ticks = Some(1000);
        assert_eq!(played_percentage(&movie, &data), Some(25.0));
        data.playback_position_ticks = 0;
        assert_eq!(played_percentage(&movie, &data), None, "not started");
    }

    #[test]
    fn the_dto_carries_the_stored_values() {
        let id = ItemId::from_key(ItemKind::Movie, "/m/Heat.mkv", "/c", PathCase::Sensitive)
            .expect("movie");
        let movie = Item::new(id, ItemKind::Movie, "Heat");
        let mut data = UserItemData::new("tt0113277".to_owned());
        data.set_likes(Some(true));
        data.play_count = 3;
        let json = serde_json::to_value(from_user_data(&movie, &data)).expect("json");
        assert_eq!(json["Key"], "tt0113277");
        assert_eq!(json["Rating"], 10.0);
        assert_eq!(json["Likes"], true);
        assert_eq!(json["PlayCount"], 3);
        assert_eq!(json["ItemId"], id.as_uuid().simple().to_string());
        assert!(json.get("LastPlayedDate").is_none(), "never played");
        assert!(json.get("PlayedPercentage").is_none(), "not computed here");
    }
}
