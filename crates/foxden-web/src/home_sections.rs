//! `HomeSections`: what the home page's sections show, loaded in parallel
//! with jellyfin-web's queries (`homesections/sections`), only for the
//! sections the user's layout shows (`HomeLayout`): Continue Watching
//! (videos), Continue Listening, Continue Reading, Next Up, and the latest
//! items of each library the user did not exclude.

use chrono::TimeDelta;
use chrono::Utc;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::DisplayPreferencesDto;
use futures_util::future;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::display_choices::DisplayChoices;
use crate::home_layout;
use crate::home_layout::HomeLayout;
use crate::home_layout::HomeSection;
use crate::shell_data::ShellData;

/// Continue Watching, Listening or Reading, by media type.
const RESUME: &str = "/UserItems/Resume?Limit=12&Fields=PrimaryImageAspectRatio,CanDelete,CanDownload&ImageTypeLimit=1\
                      &EnableImageTypes=Primary,Backdrop,Thumb&EnableTotalRecordCount=false&MediaTypes=";
const NEXT_UP: &str = "/Shows/NextUp?Limit=24&Fields=PrimaryImageAspectRatio,CanDelete,CanDownload&ImageTypeLimit=1\
                       &EnableImageTypes=Primary,Backdrop,Banner,Thumb&EnableTotalRecordCount=false\
                       &DisableFirstEpisode=false&EnableResumable=false";

/// Next Up as the user's display settings shape it (jellyfin-web's
/// `NextUpDateCutoff`: series watched within the last `next_up_days`).
fn next_up_path(display: DisplayChoices) -> String {
    let cutoff = Utc::now() - TimeDelta::days(i64::from(display.next_up_days));
    format!(
        "{NEXT_UP}&NextUpDateCutoff={}&EnableRewatching={}",
        cutoff.format("%Y-%m-%dT%H:%M:%S%.3fZ"),
        display.rewatching
    )
}

/// A library's latest items.
#[derive(Debug, Clone)]
pub struct LatestRow {
    pub library: BaseItemDto,
    pub items: Vec<BaseItemDto>,
}

/// The home page's sections and their items.
#[derive(Debug, Clone, Default)]
pub struct HomeSections {
    pub layout: HomeLayout,
    pub resume: Vec<BaseItemDto>,
    pub resume_audio: Vec<BaseItemDto>,
    pub resume_book: Vec<BaseItemDto>,
    pub next_up: Vec<BaseItemDto>,
    pub latest: Vec<LatestRow>,
    /// Whether wide cards show an episode's own still.
    pub episode_images: bool,
}

impl HomeSections {
    /// Loads the user's layout, then every row it shows at once.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        shell: &ShellData,
    ) -> Result<Self, ApiFailure> {
        let preferences: DisplayPreferencesDto =
            api.get(caller, home_layout::PREFERENCES_PATH).await?;
        let layout = HomeLayout::from_prefs(&preferences.custom_prefs);
        let shows_latest = layout.shows(HomeSection::LatestMedia);
        let libraries: Vec<&BaseItemDto> = shell
            .views
            .iter()
            .filter(|view| {
                shows_latest
                    && has_latest_row(view)
                    && !shell.latest_excludes.contains(&view.id.to_string())
            })
            .collect();
        let latest_calls = libraries.iter().map(|library| {
            let path = latest_path(library);
            async move { api.get::<Vec<BaseItemDto>>(caller, &path).await }
        });
        let list = |section: HomeSection, path: String| {
            let shown = layout.shows(section);
            async move {
                if !shown {
                    return Ok(Vec::new());
                }
                api.get::<BaseItemDtoQueryResult>(caller, &path)
                    .await
                    .map(|result| result.items)
            }
        };
        let (resume, resume_audio, resume_book, next_up, latest) = futures_util::join!(
            list(HomeSection::Resume, format!("{RESUME}Video")),
            list(HomeSection::ResumeAudio, format!("{RESUME}Audio")),
            list(HomeSection::ResumeBook, format!("{RESUME}Book")),
            list(HomeSection::NextUp, next_up_path(shell.display)),
            future::join_all(latest_calls),
        );
        let mut rows = Vec::new();
        for (library, items) in libraries.into_iter().zip(latest) {
            let items = items?;
            if !items.is_empty() {
                rows.push(LatestRow {
                    library: library.clone(),
                    items,
                });
            }
        }
        Ok(Self {
            layout,
            resume: resume?,
            resume_audio: resume_audio?,
            resume_book: resume_book?,
            next_up: next_up?,
            latest: rows,
            episode_images: shell.display.episode_images,
        })
    }

    /// Continue Watching and Next Up as one row (ADR 0037): what is under
    /// way first, as Continue Watching orders it, then Next Up's
    /// episodes of other series.
    pub fn merged_resume(&self) -> Vec<BaseItemDto> {
        merged(&self.resume, &self.next_up)
    }
}

fn merged(resume: &[BaseItemDto], next_up: &[BaseItemDto]) -> Vec<BaseItemDto> {
    let mut items = resume.to_vec();
    for item in next_up {
        let started = resume.iter().any(|other| {
            other.id == item.id || (item.series_id.is_some() && other.series_id == item.series_id)
        });
        if !started {
            items.push(item.clone());
        }
    }
    items
}

/// The latest items of `library` (more for music).
fn latest_path(library: &BaseItemDto) -> String {
    let limit = if library.collection_type == Some(CollectionType::Music) {
        30
    } else {
        16
    };
    format!(
        "/Items/Latest?Limit={limit}&Fields=PrimaryImageAspectRatio,CanDelete,CanDownload&ImageTypeLimit=1\
         &EnableImageTypes=Primary,Backdrop,Thumb&ParentId={}",
        library.id
    )
}

/// jellyfin-web leaves these library types out of the Latest rows.
fn has_latest_row(view: &BaseItemDto) -> bool {
    !matches!(
        view.collection_type,
        Some(
            CollectionType::Playlists
                | CollectionType::Livetv
                | CollectionType::Boxsets
                | CollectionType::Folders
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use foxden_model::JfGuid;

    fn episode(id: u128, series: u128) -> BaseItemDto {
        BaseItemDto {
            id: JfGuid::from_uuid(uuid::Uuid::from_u128(id)),
            series_id: Some(JfGuid::from_uuid(uuid::Uuid::from_u128(series))),
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn merged_rows_put_started_items_first_once_per_series() {
        let resume = [episode(1, 10), episode(2, 20)];
        let next_up = [episode(3, 30), episode(4, 10), episode(2, 20)];
        let ids: Vec<u128> = merged(&resume, &next_up)
            .iter()
            .map(|item| item.id.into_uuid().as_u128())
            .collect();
        assert_eq!(ids, [1, 2, 3], "series 10 and 20 are under way already");
    }
}
