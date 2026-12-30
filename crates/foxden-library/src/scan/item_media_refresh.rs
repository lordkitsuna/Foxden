//! `refresh_item_media`: one video's file and sidecars probed again at
//! once, as a scan would (`build::probe_media`), and its rows saved, after
//! a subtitle upload or delete (Jellyfin queues a metadata refresh; ADR
//! 0023).

use foxden_core::ItemId;
use foxden_db::Database;

use crate::LibraryError;
use crate::build;
use crate::build::ScannedItem;
use crate::metadata::AudioTagOptions;
use crate::scan::ScanSettings;
use crate::scan::library_scan;

/// Probes the item `id` again and saves its file facts, streams and
/// keyframes; `false` when it is not a stored item with a file.
///
/// # Errors
/// A query fails.
pub async fn refresh_item_media(
    database: &Database,
    id: ItemId,
    settings: &ScanSettings<'_>,
) -> Result<bool, LibraryError> {
    let Some(mut item) = database.items().get(id).await? else {
        return Ok(false);
    };
    let Some(path) = item.path.clone() else {
        return Ok(false);
    };
    let metadata = tokio::fs::metadata(&path).await.ok();
    // What a failed probe leaves stored (it records nothing).
    let stored_file = item.file.clone();
    let Some(file) = &mut item.file else {
        return Ok(false);
    };
    // The file as it is now, as a walk would see it.
    file.size = metadata
        .as_ref()
        .and_then(|metadata| i64::try_from(metadata.len()).ok());
    file.file_modified = metadata
        .and_then(|metadata| metadata.modified().ok())
        .map(chrono::DateTime::from);
    let scanned_library = match item.links.top_parent_id {
        Some(library) => database.libraries().get(library).await?,
        None => None,
    };
    let mut items = [ScannedItem::new(item, Vec::new())];
    let metadata_dir = settings.data_dir.join("metadata");
    let mut options =
        library_scan::probe_options(settings, &metadata_dir, AudioTagOptions::default());
    // The embedded title and numbers stay as the last scan set them: this
    // probe does not know whether an NFO gave them.
    if let Some(library) = &scanned_library {
        options.embedded_subtitles = library.options.allow_embedded_subtitles;
        options.image_fetchers.library = Some(&library.options);
    }
    // No stored copy: the item is probed whatever its file times say.
    build::probe_media(&mut items, &std::collections::HashMap::new(), &options).await;
    // As a scan does after its probes: embedded pictures an administrator
    // deleted stay out, and new ones get their size and blurhash.
    library_scan::drop_hidden_images(&mut items);
    build::read_image_facts(&mut items, settings.permits).await;
    let [mut scanned] = items;
    if scanned.media.is_none() {
        scanned.item.file = stored_file;
    }
    let items = database.items();
    items.save_many(std::slice::from_ref(&scanned.item)).await?;
    if let Some(media) = &scanned.media {
        items.save_media(&[media]).await?;
    }
    if let Some(keyframes) = &scanned.keyframes {
        items.save_keyframes(&[keyframes]).await?;
    }
    Ok(true)
}
