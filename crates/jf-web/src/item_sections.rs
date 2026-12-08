//! `ItemSections`: what an item's page lists below its details, loaded in
//! parallel with jellyfin-web's queries: special features
//! (`renderSpecials`, only when the item has some), more like this
//! (`renderSimilarItems`, for the kinds it shows them for), and for TV a
//! series' next up and seasons, a season's episodes, an episode's
//! season (`renderChildren`, `renderNextUp`, `renderMoreFromSeason`).
//! Series and season pages also gather their episodes' directors and
//! writers and each season's years (`EpisodeCredits`).

use jf_model::generated::enums::BaseItemKind;
use jf_model::generated::objects::BaseItemDto;
use jf_model::generated::objects::BaseItemDtoQueryResult;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::episode_credits::EpisodeCredits;
use crate::tv_rows::TvLists;

/// The number of similar items jellyfin-web asks for.
const SIMILAR_LIMIT: u32 = 12;
/// The fields jellyfin-web asks for with an item's children.
const CHILD_FIELDS: &str = "ItemCounts,PrimaryImageAspectRatio,CanDelete,MediaSourceCount";

/// The lists below one item's details.
#[derive(Debug, Clone, Default)]
pub struct ItemSections {
    pub special_features: Vec<BaseItemDto>,
    pub similar: Vec<BaseItemDto>,
    pub tv: TvLists,
}

impl ItemSections {
    /// Loads the lists `item` has.
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        item: &BaseItemDto,
    ) -> Result<Self, ApiFailure> {
        let id = item.id;
        let specials = async {
            if item.special_feature_count.unwrap_or(0) > 0 {
                api.get::<Vec<BaseItemDto>>(caller, &format!("/Items/{id}/SpecialFeatures"))
                    .await
            } else {
                Ok(Vec::new())
            }
        };
        let similar = async {
            if shows_similar(item.r#type) {
                let path = format!(
                    "/Items/{id}/Similar?limit={SIMILAR_LIMIT}&fields=PrimaryImageAspectRatio,CanDelete"
                );
                list(api, caller, &path).await
            } else {
                Ok(Vec::new())
            }
        };
        let (special_features, similar, tv) =
            futures_util::join!(specials, similar, load_tv(api, caller, item));
        Ok(Self {
            special_features: special_features?,
            similar: similar?,
            tv: tv?,
        })
    }
}

/// The TV lists of a series, season or episode page.
async fn load_tv(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
) -> Result<TvLists, ApiFailure> {
    let empty = TvLists {
        kind: item.r#type,
        item_id: item.id,
        season_name: item.season_name.clone(),
        ..TvLists::default()
    };
    let id = item.id;
    match item.r#type {
        BaseItemKind::Series => {
            let next_up = format!("/Shows/NextUp?SeriesId={id}&Fields=MediaSourceCount");
            let seasons = format!("/Shows/{id}/Seasons?Fields={CHILD_FIELDS}");
            // Only what the credits need: no images or user data.
            let episodes = format!(
                "/Shows/{id}/Episodes?Fields=People&EnableImages=false&EnableUserData=false"
            );
            let (next_up, seasons, episodes) = futures_util::join!(
                list(api, caller, &next_up),
                list(api, caller, &seasons),
                list(api, caller, &episodes),
            );
            Ok(TvLists {
                next_up: next_up?,
                seasons: seasons?,
                credits: Some(EpisodeCredits::from_episodes(&episodes?)),
                ..empty
            })
        }
        BaseItemKind::Season => {
            let Some(series) = item.series_id else {
                return Ok(empty);
            };
            let path = format!(
                "/Shows/{series}/Episodes?seasonId={id}&Fields={CHILD_FIELDS},Overview,People"
            );
            let episodes = list(api, caller, &path).await?;
            Ok(TvLists {
                credits: Some(EpisodeCredits::from_episodes(&episodes)),
                episodes,
                ..empty
            })
        }
        BaseItemKind::Episode => {
            let (Some(series), Some(season)) = (item.series_id, item.season_id) else {
                return Ok(empty);
            };
            let path = format!("/Shows/{series}/Episodes?seasonId={season}&Fields={CHILD_FIELDS}");
            let episodes = list(api, caller, &path).await?;
            // jellyfin-web shows the season only beside other episodes.
            let episodes = if episodes.len() < 2 {
                Vec::new()
            } else {
                episodes
            };
            Ok(TvLists { episodes, ..empty })
        }
        _ => Ok(empty),
    }
}

async fn list(
    api: &ApiClient,
    caller: &Caller,
    path: &str,
) -> Result<Vec<BaseItemDto>, ApiFailure> {
    api.get::<BaseItemDtoQueryResult>(caller, path)
        .await
        .map(|result| result.items)
}

/// The kinds jellyfin-web lists similar items for.
fn shows_similar(kind: BaseItemKind) -> bool {
    matches!(
        kind,
        BaseItemKind::Movie
            | BaseItemKind::Trailer
            | BaseItemKind::Series
            | BaseItemKind::Program
            | BaseItemKind::Recording
            | BaseItemKind::MusicAlbum
            | BaseItemKind::MusicArtist
            | BaseItemKind::Playlist
            | BaseItemKind::Audio
    )
}
