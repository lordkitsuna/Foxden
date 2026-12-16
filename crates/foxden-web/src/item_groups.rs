//! `ItemGroups`: the items of a person, genre or studio by type, as
//! jellyfin-web's `itemsByName` lists them (artists, movies, shows,
//! episodes, trailers, albums, music videos, each its own query), and a
//! collection's items grouped by type (`renderCollectionItems`).

use foxden_model::generated::enums::BaseItemKind;
use foxden_model::generated::enums::MediaType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use futures_util::future;
use leptos::prelude::*;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::WideCard;

/// How a group is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupLayout {
    /// A scrolling row of posters.
    Row,
    /// A scrolling row of wide cards (episodes, music videos).
    WideRow,
    /// A wrapping grid of posters (a collection's items).
    Grid,
}

/// One titled group of items.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemGroup {
    pub title_key: &'static str,
    pub items: Vec<BaseItemDto>,
    pub layout: GroupLayout,
}

/// One section `itemsByName` asks for.
struct Section {
    title_key: &'static str,
    kind: BaseItemKind,
    query: &'static str,
    layout: GroupLayout,
}

/// `itemsByName`'s sections, in its order, with their sort and limit.
const SECTIONS: &[Section] = &[
    Section {
        title_key: "Movies",
        kind: BaseItemKind::Movie,
        query: "Limit=10&SortBy=PremiereDate,ProductionYear,SortName&SortOrder=Descending,Descending,Ascending",
        layout: GroupLayout::Row,
    },
    Section {
        title_key: "Shows",
        kind: BaseItemKind::Series,
        query: "Limit=10&SortBy=SortName",
        layout: GroupLayout::Row,
    },
    Section {
        title_key: "Episodes",
        kind: BaseItemKind::Episode,
        query: "Limit=6&SortBy=SortName",
        layout: GroupLayout::WideRow,
    },
    Section {
        title_key: "Trailers",
        kind: BaseItemKind::Trailer,
        query: "Limit=10&SortBy=SortName",
        layout: GroupLayout::Row,
    },
    Section {
        title_key: "Albums",
        kind: BaseItemKind::MusicAlbum,
        query: "Limit=100&SortBy=PremiereDate,ProductionYear,SortName&SortOrder=Descending,Descending,Ascending",
        layout: GroupLayout::Row,
    },
    Section {
        title_key: "MusicVideos",
        kind: BaseItemKind::MusicVideo,
        query: "Limit=10&SortBy=SortName",
        layout: GroupLayout::WideRow,
    },
];

/// The groups of `item`'s page: by-name items list theirs, collections
/// group their children; other items have none.
pub async fn load(
    api: &ApiClient,
    caller: &Caller,
    item: &BaseItemDto,
) -> Result<Vec<ItemGroup>, ApiFailure> {
    let id = item.id;
    let filter = match item.r#type {
        BaseItemKind::Person => format!("PersonIds={id}"),
        BaseItemKind::Genre | BaseItemKind::MusicGenre => format!("GenreIds={id}"),
        BaseItemKind::Studio => format!("StudioIds={id}"),
        BaseItemKind::BoxSet => {
            let path = format!(
                "/Items?ParentId={id}&Fields=ItemCounts,PrimaryImageAspectRatio,CanDelete,CanDownload,MediaSourceCount"
            );
            let children = api.get::<BaseItemDtoQueryResult>(caller, &path).await?;
            return Ok(collection_groups(children.items));
        }
        _ => return Ok(Vec::new()),
    };
    let artists = async {
        if item.r#type == BaseItemKind::MusicGenre {
            let path = format!(
                "/Artists/AlbumArtists?{filter}&Limit=8&SortBy=SortName&Fields=PrimaryImageAspectRatio,CanDelete,CanDownload"
            );
            api.get::<BaseItemDtoQueryResult>(caller, &path)
                .await
                .map(|result| result.items)
        } else {
            Ok(Vec::new())
        }
    };
    let calls = SECTIONS.iter().map(|section| {
        let path = format!(
            "/Items?Recursive=true&IncludeItemTypes={}&{filter}&{}&Fields=ParentId,PrimaryImageAspectRatio,CanDelete,CanDownload&CollapseBoxSetItems=false",
            section.kind.as_str(),
            section.query
        );
        async move {
            api.get::<BaseItemDtoQueryResult>(caller, &path)
                .await
                .map(|result| result.items)
        }
    });
    let (artists, sections) = futures_util::join!(artists, future::join_all(calls));
    let mut groups = vec![ItemGroup {
        title_key: "Artists",
        items: artists?,
        layout: GroupLayout::Row,
    }];
    for (section, items) in SECTIONS.iter().zip(sections) {
        groups.push(ItemGroup {
            title_key: section.title_key,
            items: items?,
            layout: section.layout,
        });
    }
    groups.retain(|group| !group.items.is_empty());
    Ok(groups)
}

/// A collection's items by type, in `renderCollectionItems`' order
/// (movies, shows, episodes, other videos, albums, books, collections),
/// the rest last.
pub fn collection_groups(items: Vec<BaseItemDto>) -> Vec<ItemGroup> {
    type Matcher = fn(&BaseItemDto) -> bool;
    let kinds: [(&'static str, Matcher); 7] = [
        ("Movies", |item| item.r#type == BaseItemKind::Movie),
        ("Series", |item| item.r#type == BaseItemKind::Series),
        ("Episodes", |item| item.r#type == BaseItemKind::Episode),
        ("HeaderVideos", |item| item.media_type == MediaType::Video),
        ("Albums", |item| item.r#type == BaseItemKind::MusicAlbum),
        ("Books", |item| item.r#type == BaseItemKind::Book),
        ("Collections", |item| item.r#type == BaseItemKind::BoxSet),
    ];
    let mut rest = items;
    let mut groups = Vec::new();
    for (title_key, matches) in kinds {
        let (found, others): (Vec<BaseItemDto>, Vec<BaseItemDto>) =
            rest.into_iter().partition(matches);
        rest = others;
        if !found.is_empty() {
            groups.push(ItemGroup {
                title_key,
                items: found,
                layout: GroupLayout::Grid,
            });
        }
    }
    if !rest.is_empty() {
        groups.push(ItemGroup {
            title_key: "HeaderOtherItems",
            items: rest,
            layout: GroupLayout::Grid,
        });
    }
    groups
}

/// The groups, each under its title.
#[component]
pub fn ItemGroups(groups: Vec<ItemGroup>) -> impl IntoView {
    let text = expect_context::<Translations>();
    groups
        .into_iter()
        .map(|group| {
            let title = text.get(group.title_key).to_owned();
            match group.layout {
                GroupLayout::Row => view! {
                    <ItemRow title=title>
                        {group.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                    </ItemRow>
                }
                .into_any(),
                GroupLayout::WideRow => view! {
                    <ItemRow title=title>
                        {group.items.into_iter().map(|item| view! { <WideCard item=item/> }).collect_view()}
                    </ItemRow>
                }
                .into_any(),
                GroupLayout::Grid => view! {
                    <section class="row">
                        <h2 class="section-title">{title}</h2>
                        <div class="poster-grid">
                            {group.items.into_iter().map(|item| view! { <PosterCard item=item/> }).collect_view()}
                        </div>
                    </section>
                }
                .into_any(),
            }
        })
        .collect_view()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: BaseItemKind, media_type: MediaType) -> BaseItemDto {
        BaseItemDto {
            r#type: kind,
            media_type,
            ..BaseItemDto::default()
        }
    }

    #[test]
    fn collections_group_by_type_in_order() {
        let groups = collection_groups(vec![
            item(BaseItemKind::Video, MediaType::Video),
            item(BaseItemKind::Series, MediaType::Unknown),
            item(BaseItemKind::Movie, MediaType::Video),
            item(BaseItemKind::Photo, MediaType::Photo),
        ]);
        let titles: Vec<&str> = groups.iter().map(|group| group.title_key).collect();
        assert_eq!(
            titles,
            ["Movies", "Series", "HeaderVideos", "HeaderOtherItems"]
        );
    }
}
