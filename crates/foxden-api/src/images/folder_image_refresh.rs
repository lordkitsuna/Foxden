//! `queue`: after a playlist's or collection's items change, its
//! generated image (`foxden_library::scan::refresh_dynamic_image`) is brought
//! up to date in the background, as Jellyfin queues a refresh of the
//! folder; the request does not wait for the collage.

use foxden_core::ItemId;

use crate::AppState;
use crate::events::server_events;

/// Remakes `id`'s collage or member picture when its items' pictures
/// changed, then tells clients when it did.
pub fn queue(state: &AppState, id: ItemId) {
    let state = state.clone();
    tokio::spawn(async move {
        let data_dir = &state.environment.paths.data_dir;
        match foxden_library::scan::refresh_dynamic_image(&state.database, data_dir, id).await {
            Ok(true) => {
                if let Ok(Some(item)) = state.database.items().get(id).await {
                    server_events::item_updated(&state, &item);
                }
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(id = %id.as_uuid(), %error, "cannot refresh a folder image")
            }
        }
    });
}
