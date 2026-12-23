//! `scan_library`: one library scan: walk, build, local metadata, probes,
//! keys, batch saves and removals (Jellyfin's `ValidateMediaLibrary` for
//! one library, with `Folder.ValidateChildren`'s child diff).
//!
//! Items found are saved parent first in batches; rows that did not
//! change are not rewritten, so an unchanged rescan writes nothing. Stored
//! items no longer found are deleted, but only when every media folder
//! and every folder below them could be read, and no media folder is
//! empty: an offline drive, or a share not mounted over its empty mount
//! point, must not empty the library (Jellyfin's `IsLibraryFolderAccessible`
//! also takes an empty media folder for an inaccessible one).

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::EmbeddedSubtitleOptions;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::Library;
use foxden_core::LibraryType;
use foxden_core::PathCase;
use foxden_core::TrickplayStore;
use foxden_db::Database;
use foxden_db::ItemAncestors;
use foxden_db::ItemKeyframes;
use foxden_db::ItemMedia;
use foxden_os::thread_priority;

use tokio::runtime::RuntimeFlavor;
use tokio::task::JoinSet;

use crate::IoPermits;
use crate::LibraryError;
use crate::build;
use crate::build::BuildContext;
use crate::build::ChapterSettings;
use crate::build::ContentTypeOverride;
use crate::build::LocalMetadataOptions;
use crate::build::LocalMetadataProvider;
use crate::build::ProbeHook;
use crate::build::ProbeOptions;
use crate::build::RefreshScope;
use crate::build::RefreshTargets;
use crate::build::ScannedItem;
use crate::build::SortSettings;
use crate::metadata::AudioTagOptions;
use crate::metadata::CustomDelimiters;
use crate::metadata::EmbeddedVideoOptions;
use crate::metadata::PersonIds;
use crate::scan::ChangedItem;
use crate::scan::LibraryChanges;
use crate::scan::extracted_data;
use crate::trickplay_placement;
use crate::walk;
use crate::walk::WalkOptions;

/// Items saved per transaction.
const SAVE_BATCH: usize = 2000;

/// Server settings a scan uses.
#[derive(Debug, Clone, Copy)]
pub struct ScanSettings<'a> {
    /// Jellyfin's program data path.
    pub data_dir: &'a std::path::Path,
    /// The cache folder (extracted cover art).
    pub cache_dir: &'a std::path::Path,
    /// The server's trickplay folder (ADR 0071).
    pub trickplay: &'a TrickplayStore,
    /// `EnableCaseSensitiveItemIds`.
    pub item_path_case: PathCase,
    /// `EnableNormalizedItemByNameIds` (people).
    pub person_path_case: PathCase,
    pub sort: &'a SortSettings,
    /// The file operations it may run at once, shared with the libraries
    /// scanned at the same time.
    pub permits: &'a IoPermits,
    pub now: DateTime<Utc>,
    /// The server's `MetadataCountryCode`, whose rating system scores
    /// parental ratings.
    pub metadata_country_code: &'a str,
    /// The server's `PreferredMetadataLanguage`, for libraries that set
    /// none (series grouping keys).
    pub metadata_language: &'a str,
    /// Dummy chapters and chapter names.
    pub chapters: &'a ChapterSettings,
    /// Run on each probed media file.
    pub probe_hook: Option<&'a ProbeHook>,
    /// Folders whose content type was set (`ContentTypes`).
    pub content_types: &'a [ContentTypeOverride],
    /// The local metadata providers (`MetadataProviders::local`), ordered
    /// per library by its `LocalMetadataReaderOrder`.
    pub local_providers: &'a [Arc<dyn LocalMetadataProvider>],
    /// Metadata refreshes of items and the items below them; those not
    /// in this library match nothing (empty for a plain scan).
    pub refresh: &'a [RefreshScope],
    /// Disc folders number the discs of badly tagged albums (P23.8q).
    pub disc_folders: bool,
}

/// What a scan did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Items found (root folders included).
    pub items: usize,
    /// Of those, the ones with a file (not folders).
    pub files: usize,
    /// Files probed in this scan (new or changed ones).
    pub probed: usize,
    /// Rows written (0 for an unchanged rescan).
    pub rows_written: u64,
    /// Stored items deleted because they are gone.
    pub removed: u64,
    /// Movies and series without any provider id.
    pub unmatched: usize,
    /// Media folders that could not be read or are empty, and folders
    /// below them that could not be read (removals were skipped).
    pub unreadable_folders: Vec<PathBuf>,
    /// The items added, changed and removed.
    pub changes: LibraryChanges,
}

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
    };
    let trees = walk_media_folders(library, &walk, &mut report).await;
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
    let mut items = cpu_bound(|| build::library_items(&context, &trees));
    let refresh = RefreshTargets::of(
        settings.refresh,
        &items,
        library.options.automatic_refresh_interval_days,
    );
    let stored = stored_items(database, library.id, &items).await?;
    carry_over_all(&mut items, &stored, &refresh);
    progress(20.0);
    read_local_metadata(&mut items, &stored, library, settings, &refresh).await;
    progress(40.0);
    let metadata_dir = settings.data_dir.join("metadata");
    let mut probe = probe_options(settings, &metadata_dir, tag_options(library));
    probe.refresh = Some(&refresh);
    probe.embedded_subtitles = library.options.allow_embedded_subtitles;
    probe.embedded_video = embedded_video_options(library);
    probe.walked = &trees;
    build::probe_media(&mut items, &stored, &probe).await;
    drop_hidden_images(&mut items);
    build::read_image_facts(&mut items, settings.permits).await;
    cpu_bound(|| {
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
    report.rows_written = save(database, &items).await?;
    let location = trickplay_placement::location(&library.options);
    extracted_data::prune_changed(
        database,
        settings.data_dir,
        settings.trickplay,
        location,
        &items,
    )
    .await?;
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
    };
    build::apply_local_metadata(items, stored, &local).await;
}

/// Runs CPU-bound `work` at background priority (a thread of its own,
/// `thread_priority::run_lowered`) without holding up the other tasks
/// of an async worker thread (`block_in_place` on a multi-threaded
/// runtime; directly on a current-thread one, where that is not
/// allowed).
fn cpu_bound<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    let multi_threaded = tokio::runtime::Handle::try_current()
        .is_ok_and(|handle| handle.runtime_flavor() == RuntimeFlavor::MultiThread);
    if multi_threaded {
        tokio::task::block_in_place(|| thread_priority::run_lowered(work))
    } else {
        thread_priority::run_lowered(work)
    }
}

/// Walks every media folder, side by side within the scan's budget;
/// unreadable and empty ones, and the unreadable folders below them, go
/// into the report. The trees keep the folders' order.
async fn walk_media_folders(
    library: &Library,
    options: &WalkOptions,
    report: &mut ScanReport,
) -> Vec<walk::FolderTree> {
    if library.library_type == Some(LibraryType::BoxSets) {
        // Its folder holds no files here (ADR 0016).
        return Vec::new();
    }
    let mut walks = JoinSet::new();
    for (index, info) in library.options.path_infos.iter().enumerate() {
        let folder = PathBuf::from(&info.path);
        let options = options.clone();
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
    walked.sort_by_key(|(index, _, _)| *index);
    let mut trees = Vec::new();
    for (_, folder, result) in walked {
        match result {
            Ok(tree) if tree.entries(tree.root()).is_empty() => {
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

/// The stored items of the library and those with the ids just built.
async fn stored_items(
    database: &Database,
    library: ItemId,
    items: &[ScannedItem],
) -> Result<HashMap<ItemId, Item>, LibraryError> {
    let mut ids = database.items().library_item_ids(library).await?;
    let known: HashSet<ItemId> = ids.iter().copied().collect();
    for scanned in items {
        if !known.contains(&scanned.item.id) {
            ids.push(scanned.item.id);
        }
    }
    let stored = database.items().get_many(&ids).await?;
    Ok(stored.into_iter().map(|item| (item.id, item)).collect())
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

/// `carry_over` for every item already stored.
fn carry_over_all(
    items: &mut [ScannedItem],
    stored: &HashMap<ItemId, Item>,
    refresh: &RefreshTargets,
) {
    for scanned in items {
        if let Some(previous) = stored.get(&scanned.item.id) {
            let images = if refresh.replaces_images(scanned.item.id) {
                Images::Replace
            } else {
                Images::Keep
            };
            carry_over(&mut scanned.item, previous, images);
        }
    }
}

/// What happens to the images the build did not find.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Images {
    /// Kept until their source is read again.
    Keep,
    /// `ReplaceAllImages`: NFO and embedded ones are dropped (read again
    /// by this refresh); uploads stay.
    Replace,
}

/// Keeps what the scan does not decide: when the item was added (Jellyfin
/// sets `DateCreated` once, when it first stores an item), root folder
/// dates (no file time) and fields other parts of the server set.
fn carry_over(item: &mut Item, previous: &Item, images: Images) {
    item.dates.date_created = previous.dates.date_created;
    if matches!(
        item.kind,
        ItemKind::AggregateFolder | ItemKind::UserRootFolder | ItemKind::CollectionFolder
    ) {
        item.dates.date_modified = previous.dates.date_modified;
    }
    item.data.clone_from(&previous.data);
    // What was read from an image file holds while it is unchanged.
    for image in &mut item.images {
        if let Some(known) = previous
            .images
            .iter()
            .find(|known| known.is_same_file(image))
        {
            image.width = known.width;
            image.height = known.height;
            image.blurhash.clone_from(&known.blurhash);
        }
    }
    keep_images(item, previous, images);
    item.hidden_images.clone_from(&previous.hidden_images);
    if let (Some(file), Some(known)) = (&mut item.file, &previous.file) {
        file.hidden_sidecars.clone_from(&known.hidden_sidecars);
    }
    item.dates.date_last_saved = previous.dates.date_last_saved;
    item.dates.date_last_media_added = previous.dates.date_last_media_added;
}

/// Uploaded images stay, and a singular upload wins over the folder's
/// image of its kind (ADR 0018). Images from other sources stay until
/// their source is read again (NFO, probe), unless folder artwork or an
/// upload now covers their kind. The build found only folder artwork.
fn keep_images(item: &mut Item, previous: &Item, images: Images) {
    let uploaded: Vec<ImageType> = previous
        .images
        .iter()
        .filter(|image| image.source == ImageSource::Uploaded && !image.kind.allows_multiple())
        .map(|image| image.kind)
        .collect();
    item.images.retain(|image| !uploaded.contains(&image.kind));
    let mut covered: Vec<ImageType> = item.images.iter().map(|image| image.kind).collect();
    covered.extend(uploaded);
    for image in &previous.images {
        let keep = match image.source {
            // Collages are the post-scan pass's to keep or replace.
            ImageSource::Uploaded | ImageSource::Collage => true,
            // Remote pictures belong to libraries scans never reach; a
            // child's picture is chosen again after the build.
            ImageSource::Folder | ImageSource::Remote | ImageSource::Child => false,
            ImageSource::Embedded | ImageSource::Nfo => {
                images == Images::Keep && !covered.contains(&image.kind)
            }
        };
        if keep {
            item.images.push(image.clone());
        }
    }
}

/// Leaves out the library artwork administrators deleted (ADR 0018),
/// whichever step found it.
fn drop_hidden_images(items: &mut [ScannedItem]) {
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
        refresh: None,
        chapters: settings.chapters,
        embedded_subtitles: EmbeddedSubtitleOptions::AllowAll,
        embedded_video: EmbeddedVideoOptions::default(),
        walked: &[],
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

/// Saves items and their ancestors parent first, in batches.
async fn save(database: &Database, items: &[ScannedItem]) -> Result<u64, LibraryError> {
    let mut written = 0;
    for batch in items.chunks(SAVE_BATCH) {
        let built: Vec<Item> = batch.iter().map(|scanned| scanned.item.clone()).collect();
        written += database.items().save_many(&built).await?;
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

#[cfg(test)]
mod tests {

    #[test]
    fn cpu_bound_work_runs_on_either_runtime() {
        let multi = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .build()
            .expect("runtime");
        let on_multi =
            multi.block_on(async { tokio::spawn(async { super::cpu_bound(|| 6 * 7) }).await });
        assert_eq!(on_multi.expect("the task ends"), 42, "multi-threaded");
        let single = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        assert_eq!(
            single.block_on(async { super::cpu_bound(|| 6 * 7) }),
            42,
            "current-thread"
        );
        assert_eq!(super::cpu_bound(|| 6 * 7), 42, "no runtime");
    }
}
