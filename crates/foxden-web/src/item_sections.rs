//! `ItemSections`: what an item's page lists below its details, loaded in
//! parallel with jellyfin-web's queries: special features
//! (`renderSpecials`, only when the item has some), more like this
//! (`renderSimilarItems`, for the kinds it shows them for), and for TV a
//! series' next up and seasons, a season's episodes, an episode's
//! season (`renderChildren`, `renderNextUp`, `renderMoreFromSeason`).
//! Series and season pages also gather their episodes' directors and
//! writers and each season's years (`EpisodeCredits`).

use foxden_model::JfGuid;
use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::episode_credits::EpisodeCredits;
use crate::item_groups;
use crate::item_groups::ItemGroup;
use crate::music_rows::MusicLists;
use crate::tv_rows::TvLists;

/// The number of similar items jellyfin-web asks for.
const SIMILAR_LIMIT: u32 = 12;

/// How many top tracks an artist's page lists.
const TOP_TRACKS: u32 = 5;
/// The fields jellyfin-web asks for with an item's children.
const CHILD_FIELDS: &str =
    "ItemCounts,PrimaryImageAspectRatio,CanDelete,CanDownload,MediaSourceCount";

/// The lists below one item's details.
#[derive(Debug, Clone, Default)]
pub struct ItemSections {
    pub special_features: Vec<BaseItemDto>,
    pub similar: Vec<BaseItemDto>,
    pub tv: TvLists,
    pub music: MusicLists,
    /// A person's, genre's or studio's items by type, or a collection's.
    pub groups: Vec<ItemGroup>,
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
                let mut path = format!(
                    "/Items/{id}/Similar?limit={SIMILAR_LIMIT}&fields=PrimaryImageAspectRatio,CanDelete"
                );
                // An album's like: by other artists.
                if item.r#type == BaseItemKind::MusicAlbum
                    && let Some(artist) = item.album_artists.iter().flatten().next()
                {
                    path.push_str(&format!("&ExcludeArtistIds={}", artist.id));
                }
                list(api, caller, &path).await
            } else {
                Ok(Vec::new())
            }
        };
        let (special_features, similar, tv, music, groups) = futures_util::join!(
            specials,
            similar,
            load_tv(api, caller, item),
            load_music(api, caller, item),
            item_groups::load(api, caller, item),
        );
        Ok(Self {
            special_features: special_features?,
            similar: similar?,
            tv: tv?,
            music: music?,
            groups: groups?,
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
            let next_up = format!(
                "/Shows/NextUp?SeriesId={id}&Fields=MediaSourceCount,CanDelete,CanDownload"
            );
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

/// The music lists of an album, track or artist page.
async fn load_music(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
) -> Result<MusicLists, ApiFailure> {
    let id = item.id;
    let album_artists: Vec<JfGuid> = item
        .album_artists
        .iter()
        .flatten()
        .map(|artist| artist.id)
        .collect();
    let artist_ids: Vec<String> = album_artists.iter().map(ToString::to_string).collect();
    let mut lists = MusicLists {
        kind: item.r#type,
        first_artist: item
            .album_artists
            .iter()
            .flatten()
            .next()
            .and_then(|artist| artist.name.clone()),
        album_artists,
        ..MusicLists::default()
    };
    let more_from_artists = format!(
        "/Items?IncludeItemTypes=MusicAlbum&Recursive=true&ExcludeItemIds={id}\
         &SortBy=PremiereDate,ProductionYear,SortName&SortOrder=Descending\
         &Fields=PrimaryImageAspectRatio,CanDelete,CanDownload&AlbumArtistIds={}",
        artist_ids.join(",")
    );
    match item.r#type {
        BaseItemKind::MusicAlbum => {
            let tracks = format!(
                "/Items?ParentId={id}&IncludeItemTypes=Audio&Fields={CHILD_FIELDS}\
                 &SortBy=ParentIndexNumber,IndexNumber,SortName"
            );
            let (tracks, more) = futures_util::join!(list(api, caller, &tracks), async {
                if artist_ids.is_empty() {
                    Ok(Vec::new())
                } else {
                    list(api, caller, &more_from_artists).await
                }
            });
            lists.tracks = tracks?;
            lists.more_albums = more?;
        }
        BaseItemKind::Audio if !artist_ids.is_empty() => {
            lists.more_albums = list(api, caller, &more_from_artists).await?;
        }
        BaseItemKind::MusicArtist => {
            let ((albums, appears_on), top_tracks) = futures_util::try_join!(
                artist_albums(api, caller, id),
                top_tracks(api, caller, id)
            )?;
            lists.albums = albums;
            lists.more_albums = appears_on;
            lists.top_tracks = top_tracks;
        }
        _ => {}
    }
    Ok(lists)
}

/// An artist's own albums and the albums it appears on (by date, newest
/// first).
async fn artist_albums(
    api: &ApiClient,
    caller: &Caller,
    id: JfGuid,
) -> Result<(Vec<BaseItemDto>, Vec<BaseItemDto>), ApiFailure> {
    let albums = format!(
        "/Items?IncludeItemTypes=MusicAlbum&Recursive=true&AlbumArtistIds={id}\
         &SortBy=PremiereDate,ProductionYear,SortName&SortOrder=Descending,Descending,Ascending\
         &Fields=ParentId,PrimaryImageAspectRatio,ChildCount,CanDelete,CanDownload&Limit=100"
    );
    let appears_on = format!(
        "/Items?IncludeItemTypes=MusicAlbum&Recursive=true&ContributingArtistIds={id}\
         &ExcludeItemIds={id}&SortBy=PremiereDate,ProductionYear,SortName&SortOrder=Descending\
         &Fields=PrimaryImageAspectRatio,CanDelete,CanDownload"
    );
    let (albums, appears_on) =
        futures_util::join!(list(api, caller, &albums), list(api, caller, &appears_on));
    Ok((albums?, appears_on?))
}

/// An artist's top tracks: the user's most played, else the first of
/// their songs by album (jellyfin-web has no such list).
async fn top_tracks(
    api: &ApiClient,
    caller: &Caller,
    id: JfGuid,
) -> Result<Vec<BaseItemDto>, ApiFailure> {
    let songs = format!(
        "/Items?IncludeItemTypes=Audio&Recursive=true&ArtistIds={id}&Fields=DateCreated&Limit={TOP_TRACKS}"
    );
    let played = list(
        api,
        caller,
        &format!("{songs}&SortBy=PlayCount,SortName&SortOrder=Descending,Ascending"),
    )
    .await?;
    let any_played = played.iter().any(|song| {
        song.user_data
            .as_ref()
            .is_some_and(|data| data.play_count > 0)
    });
    if any_played {
        return Ok(played);
    }
    list(
        api,
        caller,
        &format!("{songs}&SortBy=ProductionYear,Album,ParentIndexNumber,IndexNumber,SortName"),
    )
    .await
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
