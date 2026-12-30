//! `scan_library`: one library scan: walk, build, local metadata, probes,
//! keys, batch saves and removals (Jellyfin's `ValidateMediaLibrary` for
//! one library, with `Folder.ValidateChildren`'s child diff).
//!
//! Items found are saved parent first in batches; only items new or
//! different from their stored copy are sent, so an unchanged rescan
//! writes and locks no item rows (ancestor rows already right are left
//! alone by the database). Stored items no longer found are deleted,
//! but only when every media folder and every folder below them could
//! be read, and no media folder is empty: an offline drive, or a share
//! not mounted over its empty mount point, must not empty the library
//! (Jellyfin's `IsLibraryFolderAccessible` also takes an empty media
//! folder for an inaccessible one).

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::path::PathBuf;

use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryType;
use foxden_db::Database;
use foxden_db::ItemAncestors;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use tokio::task::JoinSet;

use crate::LibraryError;
use crate::build;
use crate::build::BuildContext;
use crate::build::ImageFetchers;
use crate::build::LocalMetadataOptions;
use crate::build::ProbeOptions;
use crate::build::RefreshTargets;
use crate::build::ScannedItem;
use crate::cpu_work;
use crate::metadata::AudioTagOptions;
use crate::metadata::CustomDelimiters;
use crate::metadata::EmbeddedVideoOptions;
use crate::metadata::PersonIds;
use crate::scan::ChangedItem;
use crate::scan::LibraryChanges;
use crate::scan::ScanReport;
use crate::scan::ScanSettings;
use crate::scan::extracted_data;
use crate::scan::item_carry_over;
use crate::walk;
use crate::walk::FolderTree;
use crate::walk::WalkOptions;

/// Items saved per transaction.
const SAVE_BATCH: usize = 2000;

/// Scans `library`; `progress` gets the share done, 0 to 100.
///
/// # Errors
/// The database fails.
pub async fn scan_library(
    database: &Database,
    library: &Library,
    settings: &ScanSettings<'_>,
    progress: &(dyn Fn(f64) + Sync),
) -> Result<ScanReport, LibraryError> {
    let mut report = ScanReport::default();
    let walk = WalkOptions {
        permits: settings.permits.clone(),
        only: None,
    };
    let scope = scoped_folders(library, settings.folders);
    let trees = walk_media_folders(library, &walk, scope.as_deref(), &mut report).await;
    progress(10.0);
    let context = BuildContext {
        data_dir: settings.data_dir,
        path_case: settings.item_path_case,
        sort: settings.sort,
        library,
        now: settings.now,
        content_types: settings.content_types,
        metadata_language: settings.metadata_language,
    };
    let mut items = cpu_work::cpu_bound(|| build::library_items(&context, &trees));
    let refresh = RefreshTargets::of(
        settings.refresh,
        &items,
        library.options.automatic_refresh_interval_days,
    );
    let stored = stored_items(database, library.id, scope.as_deref(), &items).await?;
    item_carry_over::from_stored(&mut items, &stored, &refresh);
    progress(20.0);
    read_local_metadata(&mut items, &stored, library, settings, &refresh, &trees).await;
    progress(40.0);
    let metadata_dir = settings.data_dir.join("metadata");
    let mut probe = probe_options(settings, &metadata_dir, tag_options(library));
    probe.refresh = Some(&refresh);
    probe.embedded_subtitles = library.options.allow_embedded_subtitles;
    probe.embedded_video = embedded_video_options(library);
    probe.image_fetchers.library = Some(&library.options);
    probe.walked = &trees;
    probe.database = Some(database);
    build::probe_media(&mut items, &stored, &probe).await;
    drop_hidden_images(&mut items);
    build::read_image_facts(&mut items, settings.permits).await;
    cpu_work::cpu_bound(|| {
        if settings.disc_folders {
            build::fix_disc_folders(&mut items);
        }
        build::update_from_children(&mut items);
        build::primary_from_children(&mut items);
        build::assign_parental_ratings(&mut items, settings.metadata_country_code);
        build::assign_keys(&mut items, &context);
    });
    progress(80.0);
    report.items = items.len();
    report.files = items
        .iter()
        .filter(|scanned| !scanned.item.is_folder && scanned.item.path.is_some())
        .count();
    report.probed = items
        .iter()
        .filter(|scanned| scanned.media.is_some())
        .count();
    report.unmatched = unmatched(&items);
    report.changes = changes(&stored, &items);
    report.rows_written = save(database, &stored, &items).await?;
    extracted_data::prune_changed(database, settings.data_dir, settings.trickplay, &items).await?;
    if report.unreadable_folders.is_empty() {
        report.removed = remove_gone(database, &stored, &items, &mut report.changes).await?;
        let gone: Vec<ItemId> = report.changes.removed.iter().map(|item| item.id).collect();
        extracted_data::remove_gone(settings.data_dir, settings.trickplay, &gone).await;
    }
    progress(100.0);
    Ok(report)
}

/// The library's local metadata providers, in its order, over `items`.
async fn read_local_metadata(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    library: &Library,
    settings: &ScanSettings<'_>,
    refresh: &RefreshTargets,
    walked: &[FolderTree],
) {
    let providers = build::ordered(
        settings.local_providers,
        library.options.local_metadata_reader_order.as_deref(),
    );
    let local = LocalMetadataOptions {
        person_ids: PersonIds {
            data_dir: settings.data_dir,
            path_case: settings.person_path_case,
        },
        providers: &providers,
        permits: settings.permits,
        now: settings.now,
        refresh,
        walked,
    };
    build::apply_local_metadata(items, stored, &local).await;
}

/// The folders a scan is limited to (`ScanSettings::folders`): those
/// directly in one of the library's media folders. None, the whole
/// library, without a limit or for a library type whose items a
/// top-level folder may not hold whole (only a movie, series or artist
/// folder is known to hold its items, and nothing outside them refers
/// to them).
fn scoped_folders(library: &Library, folders: Option<&[PathBuf]>) -> Option<Vec<PathBuf>> {
    let folders = folders?;
    let held_whole = matches!(
        library.library_type,
        Some(
            LibraryType::Movies
                | LibraryType::MusicVideos
                | LibraryType::TvShows
                | LibraryType::Music
        )
    );
    if !held_whole {
        return None;
    }
    let mut kept = Vec::new();
    for folder in folders {
        let in_media_folder = folder.parent().is_some_and(|parent| {
            library
                .options
                .path_infos
                .iter()
                .any(|info| Path::new(&info.path) == parent)
        });
        if in_media_folder && !kept.contains(folder) {
            kept.push(folder.clone());
        }
    }
    Some(kept)
}

/// Walks every media folder, side by side within the scan's budget, or
/// with `scope` only the folders of it, below the media folders holding
/// them; unreadable and empty ones, and the unreadable folders below
/// them, go into the report. The trees keep the folders' order.
async fn walk_media_folders(
    library: &Library,
    options: &WalkOptions,
    scope: Option<&[PathBuf]>,
    report: &mut ScanReport,
) -> Vec<FolderTree> {
    if library.library_type == Some(LibraryType::BoxSets) {
        // Its folder holds no files here (ADR 0016).
        return Vec::new();
    }
    let mut walks = JoinSet::new();
    let mut started: Vec<(usize, PathBuf)> = Vec::new();
    for (index, info) in library.options.path_infos.iter().enumerate() {
        let folder = PathBuf::from(&info.path);
        let mut options = options.clone();
        if let Some(scope) = scope {
            let inside: Vec<PathBuf> = scope
                .iter()
                .filter(|path| path.parent() == Some(folder.as_path()))
                .cloned()
                .collect();
            if inside.is_empty() {
                continue;
            }
            options.only = Some(inside);
        }
        started.push((index, folder.clone()));
        walks.spawn(async move {
            let walked = walk::walk(&folder, options).await;
            (index, folder, walked)
        });
    }
    let mut walked = Vec::new();
    while let Some(joined) = walks.join_next().await {
        match joined {
            Ok(done) => walked.push(done),
            Err(error) => tracing::error!(%error, "a folder walk failed"),
        }
    }
    // A walk that failed as a task (a panic) gave no tree: its folder's
    // items must not count as gone.
    for (index, folder) in started {
        if !walked.iter().any(|(done, _, _)| *done == index) {
            report.unreadable_folders.push(folder);
        }
    }
    walked.sort_by_key(|(index, _, _)| *index);
    let mut trees = Vec::new();
    for (_, folder, result) in walked {
        match result {
            Ok(tree) if tree.root_was_empty() => {
                tracing::warn!(
                    folder = %folder.display(),
                    "media folder is empty (not mounted?); nothing is removed from the library"
                );
                report.unreadable_folders.push(folder);
            }
            Ok(tree) => {
                report
                    .unreadable_folders
                    .extend(tree.unreadable().iter().cloned());
                trees.push(tree);
            }
            Err(error) => {
                tracing::warn!(folder = %folder.display(), %error, "cannot read media folder");
                report.unreadable_folders.push(folder);
            }
        }
    }
    trees
}

/// The stored items of the library, or with `scope` those at and below
/// its folders, and those with the ids just built.
async fn stored_items(
    database: &Database,
    library: ItemId,
    scope: Option<&[PathBuf]>,
    items: &[ScannedItem],
) -> Result<HashMap<ItemId, Item>, LibraryError> {
    let mut ids = match scope {
        None => database.items().library_item_ids(library).await?,
        Some(folders) => {
            let mut ids = Vec::new();
            for folder in folders {
                let below = database
                    .items()
                    .ids_under_path(&folder.to_string_lossy())
                    .await?;
                ids.extend(below);
            }
            ids
        }
    };
    let built: HashSet<ItemId> = items.iter().map(|scanned| scanned.item.id).collect();
    let known: HashSet<ItemId> = ids.iter().copied().collect();
    for scanned in items {
        if !known.contains(&scanned.item.id) {
            ids.push(scanned.item.id);
        }
    }
    let stored = database.items().get_many(&ids).await?;
    let mut by_id = HashMap::with_capacity(stored.len());
    for item in stored {
        // A path can hold another library's items (two libraries over one
        // folder): only this library's are the scan's to keep or remove.
        let ours = scope.is_none()
            || built.contains(&item.id)
            || item.links.top_parent_id == Some(library);
        if ours {
            by_id.insert(item.id, item);
        }
    }
    Ok(by_id)
}

/// Deletes the stored items the scan no longer found (into
/// `changes.removed`); their number.
async fn remove_gone(
    database: &Database,
    stored: &HashMap<ItemId, Item>,
    items: &[ScannedItem],
    changes: &mut LibraryChanges,
) -> Result<u64, LibraryError> {
    let found: HashSet<ItemId> = items.iter().map(|scanned| scanned.item.id).collect();
    let mut gone = Vec::new();
    for item in stored.values() {
        // Collections are kept as rows, never found on disk (ADR 0016).
        if !found.contains(&item.id) && item.kind != ItemKind::BoxSet {
            gone.push(item.id);
            changes.removed.push(ChangedItem::from_item(item));
        }
    }
    Ok(database.items().delete_many(&gone).await?)
}

/// The items new to the database and those whose row or media changed
/// (Jellyfin's `ItemAdded` and `ItemUpdated`).
fn changes(stored: &HashMap<ItemId, Item>, items: &[ScannedItem]) -> LibraryChanges {
    let mut changes = LibraryChanges::default();
    for scanned in items {
        match stored.get(&scanned.item.id) {
            None => changes.added.push(ChangedItem::from_item(&scanned.item)),
            Some(previous) if *previous != scanned.item || scanned.media.is_some() => {
                changes.updated.push(ChangedItem::from_item(&scanned.item));
            }
            Some(_) => {}
        }
    }
    changes
}

/// Leaves out the library artwork administrators deleted (ADR 0018),
/// whichever step found it.
pub(crate) fn drop_hidden_images(items: &mut [ScannedItem]) {
    for scanned in items {
        let item = &mut scanned.item;
        let hidden = &item.hidden_images;
        item.images.retain(|image| {
            !hidden
                .iter()
                .any(|hidden| hidden.hides(image.kind, &image.path))
        });
    }
}

/// How a scan (or a one-item refresh) probes, `metadata_dir` being
/// `<data>/metadata`.
pub(crate) fn probe_options<'a>(
    settings: &ScanSettings<'a>,
    metadata_dir: &'a std::path::Path,
    tag_options: AudioTagOptions,
) -> ProbeOptions<'a> {
    ProbeOptions {
        cache_dir: settings.cache_dir,
        metadata_dir,
        permits: settings.permits,
        tag_options,
        person_ids: PersonIds {
            data_dir: settings.data_dir,
            path_case: settings.person_path_case,
        },
        hook: settings.probe_hook,
        fallback: settings.fallback_probe,
        refresh: None,
        chapters: settings.chapters,
        embedded_subtitles: EmbeddedSubtitleOptions::AllowAll,
        embedded_video: EmbeddedVideoOptions::default(),
        image_fetchers: ImageFetchers {
            library: None,
            server: settings.disabled_image_fetchers,
        },
        walked: &[],
        database: None,
    }
}

/// The library's `EnableEmbedded*` switches.
fn embedded_video_options(library: &Library) -> EmbeddedVideoOptions {
    let options = &library.options;
    EmbeddedVideoOptions {
        titles: options.enable_embedded_titles,
        extras_titles: options.enable_embedded_extras_titles,
        episode_infos: options.enable_embedded_episode_infos,
    }
}

fn tag_options(library: &Library) -> AudioTagOptions {
    let options = &library.options;
    AudioTagOptions {
        prefer_nonstandard_artists: options.prefer_nonstandard_artists_tag,
        custom_delimiters: options.use_custom_tag_delimiters.then(|| {
            CustomDelimiters::new(
                &options.custom_tag_delimiters,
                options.delimiter_whitelist.clone(),
            )
        }),
    }
}

/// Movies and series with no provider id.
fn unmatched(items: &[ScannedItem]) -> usize {
    items
        .iter()
        .filter(|scanned| matches!(scanned.item.kind, ItemKind::Movie | ItemKind::Series))
        .filter(|scanned| scanned.item.provider_ids.iter().next().is_none())
        .count()
}

/// Saves the items that are new or differ from their stored copy, the
/// media and keyframes of those probed, and every item's ancestors,
/// parent first, in batches. An item equal to its stored copy is not
/// sent: `ON CONFLICT DO UPDATE ... WHERE` would still lock its rows
/// (docs/pitfalls.md). Ancestor rows already right are left alone by
/// the database.
async fn save(
    database: &Database,
    stored: &HashMap<ItemId, Item>,
    items: &[ScannedItem],
) -> Result<u64, LibraryError> {
    let to_save: Vec<&ScannedItem> = items
        .iter()
        .filter(|scanned| {
            is_new_or_changed(stored, &scanned.item)
                || scanned.media.is_some()
                || scanned.keyframes.is_some()
        })
        .collect();
    let mut written = 0;
    for batch in to_save.chunks(SAVE_BATCH) {
        let built: Vec<Item> = batch
            .iter()
            .filter(|scanned| is_new_or_changed(stored, &scanned.item))
            .map(|scanned| scanned.item.clone())
            .collect();
        if !built.is_empty() {
            written += database.items().save_many(&built).await?;
        }
        let probed: Vec<&ItemMedia> = batch
            .iter()
            .filter_map(|scanned| scanned.media.as_ref())
            .collect();
        if !probed.is_empty() {
            written += database.items().save_media(&probed).await?;
        }
        let keyframes: Vec<&ItemKeyframes> = batch
            .iter()
            .filter_map(|scanned| scanned.keyframes.as_ref())
            .collect();
        if !keyframes.is_empty() {
            written += database.items().save_keyframes(&keyframes).await?;
        }
    }
    for batch in items.chunks(SAVE_BATCH) {
        let ancestors: Vec<ItemAncestors> = batch
            .iter()
            .map(|scanned| ItemAncestors {
                item: scanned.item.id,
                ancestors: scanned.ancestors.clone(),
            })
            .collect();
        written += database.items().save_ancestors(&ancestors).await?;
    }
    Ok(written)
}

/// Whether `item` is not stored or differs from its stored copy (the
/// whole item as `get_many` reads it: columns, side rows, provider ids,
/// values, people and images).
fn is_new_or_changed(stored: &HashMap<ItemId, Item>, item: &Item) -> bool {
    stored.get(&item.id) != Some(item)
}
