//! `refresh`: a video without a primary image gets one of its own frames,
//! as Jellyfin's `VideoImageProvider` ("Screen Grabber"): the picture a
//! tenth of the way in (ten seconds in without a run time), at the
//! video's own size, stored as `frame.jpg` in the item's metadata folder.
//! Taken by the picture queue after scans and refreshes, where the
//! fetcher runs (`ImageFetchers`: the library's type options list it,
//! Jellyfin's default for new libraries; without them, the server's
//! metadata options for the type do not turn it off). The picture is taken as
//! chapter pictures are (ADR 0062): the first keyframe of the ten seconds
//! after that time, else the picture shown then.
//!
//! The image has the source `Embedded`: a scan keeps it while the file is
//! unchanged and no artwork file of the kind turns up, and drops it when
//! the file changes, after which it is taken again. A deleted one is
//! hidden and not taken again.

use std::path::PathBuf;

use chrono::SubsecRound;
use chrono::Utc;
use foxden_core::ImageSource;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemImage;
use foxden_core::LibraryOptions;
use foxden_core::MediaStreamType;
use foxden_core::ServerPaths;
use foxden_images::ImageFacts;
use foxden_library::build::DisabledImageFetchers;
use foxden_library::build::ImageFetchers;
use foxden_media::chapter_pictures;
use foxden_media::chapter_pictures::ChapterPictureRequest;
use foxden_media::file_position;
use foxden_os::background;

use crate::AppState;
use crate::events::server_events;
use crate::images::chapter_image_refresh;
use crate::images::trickplay_refresh;
use crate::rustpiped::remote_playback;
use crate::state::app_state;

/// The fetcher's name in library options (`VideoImageProvider.Name`).
pub const SCREEN_GRABBER: &str = "Screen Grabber";

/// The picture's JPEG quality.
const JPEG_QUALITY: u8 = 90;

/// Ten seconds, where the run time is unknown.
const FALLBACK_TICKS: i64 = 100_000_000;

/// Takes `item`'s frame as its primary image when it has none and
/// `options` allow it; whether one was taken.
///
/// # Errors
/// The database fails.
pub async fn refresh(
    state: &AppState,
    item: &Item,
    options: &LibraryOptions,
) -> Result<bool, foxden_db::Error> {
    let Some(path) = item.path.as_deref() else {
        return Ok(false);
    };
    let folder = ServerPaths::item_metadata_dir(&state.environment.paths.metadata_dir(), item.id);
    let file = folder.join("frame.jpg");
    let file_name = file.to_string_lossy().into_owned();
    let disabled = app_state::disabled_image_fetchers(&state.config.server());
    let wanted = grabber_enabled(options, &disabled, item)
        && !item.is_virtual
        && !item.is_folder
        && !chapter_image_refresh::is_shortcut(path)
        && remote_playback::video_of(item).is_none()
        && !item
            .images
            .iter()
            .any(|image| image.kind == ImageType::Primary)
        && !item
            .hidden_images
            .iter()
            .any(|hidden| hidden.hides(ImageType::Primary, &file_name));
    if !wanted {
        return Ok(false);
    }
    let items = state.database.items();
    let Some(media) = items.media_of(&[item.id]).await?.remove(&item.id) else {
        return Ok(false);
    };
    // The video stream's position in the file (the stored numbering
    // counts sidecar streams first).
    let Some(stream) = media
        .streams
        .iter()
        .find(|stream| stream.kind == MediaStreamType::Video)
        .and_then(|stream| file_position::file_position(&media.streams, stream.index))
    else {
        tracing::info!(path, "Skipping image extraction: no video stream found");
        return Ok(false);
    };
    let Some(picture) = take(state, path, stream, offset(item.run_time_ticks)).await else {
        return Ok(false);
    };
    if let Err(error) = chapter_image_refresh::write(&file, &picture).await {
        tracing::error!(file = %file.display(), %error, "cannot store a video's frame");
        return Ok(false);
    }
    // The item may have changed while the picture was taken.
    let Some(mut current) = items.get(item.id).await? else {
        return Ok(false);
    };
    if current
        .images
        .iter()
        .any(|image| image.kind == ImageType::Primary)
    {
        return Ok(false);
    }
    current.images.push(frame_image(file).await);
    items.save_images(&current).await?;
    server_events::item_updated(state, &current);
    Ok(true)
}

/// `IsImageFetcherEnabled` for the screen grabber.
fn grabber_enabled(
    options: &LibraryOptions,
    server: &[DisabledImageFetchers],
    item: &Item,
) -> bool {
    let fetchers = ImageFetchers {
        library: Some(options),
        server,
    };
    fetchers.is_enabled(item.kind.as_str(), SCREEN_GRABBER)
}

/// A tenth of the run time, else ten seconds.
fn offset(run_time_ticks: Option<i64>) -> i64 {
    run_time_ticks
        .filter(|ticks| *ticks > 0)
        .map_or(FALLBACK_TICKS, |ticks| ticks / 10)
}

/// The picture at `time` as a JPEG, if one could be taken.
async fn take(state: &AppState, path: &str, stream: usize, time: i64) -> Option<Vec<u8>> {
    tracing::info!(path, time, "Extracting a video frame as its primary image");
    let request = ChapterPictureRequest {
        path: PathBuf::from(path),
        stream,
        times: vec![time],
        jpeg_quality: JPEG_QUALITY,
        max_size: None,
    };
    let backends = trickplay_refresh::backends(state);
    // One sampling job at a time.
    let _one_at_a_time = state.pictures.lock().await;
    match chapter_pictures::extract(&request, &backends).await {
        Ok(pictures) => pictures.into_iter().next().flatten(),
        Err(error) => {
            tracing::error!(path, %error, "Error extracting a video frame");
            None
        }
    }
}

/// The stored frame as an item image, with its size and blurhash.
async fn frame_image(file: PathBuf) -> ItemImage {
    let read = file.clone();
    let facts = background::spawn_blocking(move || ImageFacts::read(&read).ok())
        .await
        .ok()
        .flatten();
    let mut image = ItemImage {
        source: ImageSource::Embedded,
        ..ItemImage::new(
            ImageType::Primary,
            file.to_string_lossy().into_owned(),
            Some(Utc::now().trunc_subsecs(6)),
        )
    };
    if let Some(facts) = facts {
        image.width = i32::try_from(facts.width).unwrap_or(0);
        image.height = i32::try_from(facts.height).unwrap_or(0);
        image.blurhash = Some(facts.blurhash);
    }
    image
}

#[cfg(test)]
mod tests {
    use foxden_core::ItemId;
    use foxden_core::ItemKind;
    use foxden_core::TypeOptions;
    use uuid::Uuid;

    use super::*;

    #[test]
    fn the_frame_is_a_tenth_of_the_way_in() {
        assert_eq!(offset(Some(6_000_000_000)), 600_000_000);
        assert_eq!(offset(None), FALLBACK_TICKS);
        assert_eq!(offset(Some(0)), FALLBACK_TICKS);
    }

    #[test]
    fn the_grabber_follows_the_librarys_and_the_servers_options() {
        let movie = Item::new(ItemId::from_uuid(Uuid::nil()), ItemKind::Movie, "Heat");
        let mut options = LibraryOptions::default();
        assert!(
            grabber_enabled(&options, &[], &movie),
            "on without type options"
        );
        let server = [DisabledImageFetchers {
            item_type: "Movie".to_owned(),
            fetchers: vec!["Screen Grabber".to_owned()],
        }];
        assert!(
            !grabber_enabled(&options, &server, &movie),
            "the server turns it off"
        );
        options.type_options.push(TypeOptions {
            item_type: "Movie".to_owned(),
            ..TypeOptions::default()
        });
        assert!(
            !grabber_enabled(&options, &[], &movie),
            "off when not listed"
        );
        options.type_options[0].image_fetchers = vec!["screen grabber".to_owned()];
        assert!(
            grabber_enabled(&options, &server, &movie),
            "the library's type options win, case ignored"
        );
    }
}
