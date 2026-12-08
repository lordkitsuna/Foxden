//! `HomeSections`: what the home page shows below the libraries, loaded
//! in parallel with jellyfin-web's queries (`homesections/sections`):
//! Continue Watching (videos), Next Up, and the latest items of each
//! library the user did not exclude.

use futures_util::future;
use jf_model::generated::enums::CollectionType;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::shell_data::ShellData;

const RESUME: &str = "/UserItems/Resume?Limit=12&Fields=PrimaryImageAspectRatio&ImageTypeLimit=1\
                      &EnableImageTypes=Primary,Backdrop,Thumb&EnableTotalRecordCount=false&MediaTypes=Video";
const NEXT_UP: &str = "/Shows/NextUp?Limit=24&Fields=PrimaryImageAspectRatio&ImageTypeLimit=1\
                       &EnableImageTypes=Primary,Backdrop,Banner,Thumb&EnableTotalRecordCount=false\
                       &DisableFirstEpisode=false&EnableResumable=false";

/// A library's latest items.
#[derive(Debug, Clone)]
pub struct LatestRow {
    pub library: BaseItemDto,
    pub items: Vec<BaseItemDto>,
}

/// The home page's rows.
#[derive(Debug, Clone, Default)]
pub struct HomeSections {
    pub resume: Vec<BaseItemDto>,
    pub next_up: Vec<BaseItemDto>,
    pub latest: Vec<LatestRow>,
}

impl HomeSections {
    /// Loads every row at once.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        shell: &ShellData,
    ) -> Result<Self, ApiFailure> {
        let libraries: Vec<&BaseItemDto> = shell
            .views
            .iter()
            .filter(|view| {
                has_latest_row(view) && !shell.latest_excludes.contains(&view.id.to_string())
            })
            .collect();
        let latest_calls = libraries.iter().map(|library| {
            let limit = if library.collection_type == Some(CollectionType::Music) {
                30
            } else {
                16
            };
            let path = format!(
                "/Items/Latest?Limit={limit}&Fields=PrimaryImageAspectRatio&ImageTypeLimit=1\
                 &EnableImageTypes=Primary,Backdrop,Thumb&ParentId={}",
                library.id
            );
            async move { api.get::<Vec<BaseItemDto>>(caller, &path).await }
        });
        let (resume, next_up, latest) = futures_util::join!(
            api.get::<BaseItemDtoQueryResult>(caller, RESUME),
            api.get::<BaseItemDtoQueryResult>(caller, NEXT_UP),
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
            resume: resume?.items,
            next_up: next_up?.items,
            latest: rows,
        })
    }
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
