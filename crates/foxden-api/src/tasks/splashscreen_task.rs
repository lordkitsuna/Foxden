//! `SplashscreenTask`: Jellyfin's `SplashscreenPostScanTask`, run after
//! each full library scan: a tilted wall of 30 random movie and series
//! posters and 30 thumbs (backdrops when no item has a thumb), drawn to
//! `<data>/splashscreen.png` for `GET /Branding/Splashscreen`. Jellyfin
//! runs it as a post-scan step rather than a scheduled task; here it is a
//! hidden one.

use std::path::PathBuf;

use foxden_core::ImageType;
use foxden_core::ItemKind;
use foxden_core::localization::RatingScore;
use foxden_db::ContentRestrictions;
use foxden_db::ItemQuery;
use foxden_db::ItemSortField;
use foxden_db::SortDirection;
use foxden_db::SortSpec;
use foxden_images::SPLASHSCREEN_ROWS;
use foxden_images::SplashscreenBuilder;
use foxden_images::SplashscreenError;
use foxden_model::generated::objects::TaskTriggerInfo;
use foxden_os::background;

use crate::AppState;
use crate::tasks::scheduled_task::ScheduledTask;
use crate::tasks::scheduled_task::TaskContext;
use crate::tasks::scheduled_task::TaskFailure;
use crate::tasks::scheduled_task::TaskRun;

/// Items whose images make up the wall, per image type.
const IMAGES_PER_TYPE: u32 = 30;
/// The highest parental rating score shown.
const MAX_PARENTAL_RATING: i32 = 10;

/// The splashscreen task.
#[derive(Debug, Default)]
pub struct SplashscreenTask;

impl ScheduledTask for SplashscreenTask {
    fn type_name(&self) -> &'static str {
        "Emby.Server.Implementations.Library.SplashscreenPostScanTask"
    }

    fn key(&self) -> &'static str {
        "Splashscreen"
    }

    // Jellyfin has no phrases for it; unknown phrases read as themselves.
    fn name_phrase(&self) -> &'static str {
        "Splashscreen"
    }

    fn description_phrase(&self) -> &'static str {
        "Draws the splashscreen from library posters and thumbs."
    }

    fn category_phrase(&self) -> &'static str {
        "TasksLibraryCategory"
    }

    fn is_hidden(&self) -> bool {
        true
    }

    fn runs_after_library_scans(&self) -> bool {
        true
    }

    fn default_triggers(&self) -> Vec<TaskTriggerInfo> {
        Vec::new()
    }

    fn execute<'a>(&'a self, context: TaskContext<'a>) -> TaskRun<'a> {
        Box::pin(async move {
            let state = context.state;
            let posters = image_paths(state, ImageType::Primary).await?;
            let mut backdrops = image_paths(state, ImageType::Thumb).await?;
            if backdrops.is_empty() {
                tracing::debug!("No thumb images found. Using backdrops to generate splashscreen");
                backdrops = image_paths(state, ImageType::Backdrop).await?;
            }
            (context.progress)(50.0);
            if context.cancel.is_cancelled() {
                return Err(TaskFailure::Cancelled);
            }
            let output = state.environment.paths.data_dir.join("splashscreen.png");
            let mut row_starts = [0_u8; SPLASHSCREEN_ROWS];
            getrandom::fill(&mut row_starts).expect("the OS random source works");
            let drawn = background::spawn_blocking(move || {
                SplashscreenBuilder::new(&posters, &backdrops).write(row_starts, &output)
            })
            .await
            .map_err(|error| TaskFailure::Failed(error.to_string()))?;
            match drawn {
                Ok(()) => Ok(()),
                // An empty library is no failure worth an activity entry;
                // the last splashscreen stays.
                Err(SplashscreenError::NotEnoughImages) => {
                    tracing::info!("Not enough images to draw the splashscreen");
                    Ok(())
                }
                Err(error) => Err(TaskFailure::Failed(error.to_string())),
            }
        })
    }
}

/// The first image of `kind` of up to 30 random movies and series rated
/// at most 10 (Jellyfin's `GetItemsWithImageType`).
async fn image_paths(state: &AppState, kind: ImageType) -> Result<Vec<PathBuf>, TaskFailure> {
    let query = ItemQuery {
        restrictions: Some(ContentRestrictions {
            max_parental_rating: Some(RatingScore {
                score: MAX_PARENTAL_RATING,
                sub_score: None,
            }),
            ..ContentRestrictions::default()
        }),
        image_types: vec![kind],
        include_kinds: vec![ItemKind::Movie, ItemKind::Series],
        sort: vec![SortSpec {
            field: ItemSortField::Random,
            direction: SortDirection::Ascending,
        }],
        limit: Some(IMAGES_PER_TYPE),
        ..ItemQuery::default()
    };
    let page = state
        .database
        .items()
        .query(&query)
        .await
        .map_err(|error| TaskFailure::Failed(error.to_string()))?;
    let mut paths = Vec::new();
    for item in page.items {
        let first = item.images.into_iter().find(|image| image.kind == kind);
        if let Some(image) = first.filter(|image| !image.path.is_empty()) {
            paths.push(PathBuf::from(image.path));
        }
    }
    Ok(paths)
}
