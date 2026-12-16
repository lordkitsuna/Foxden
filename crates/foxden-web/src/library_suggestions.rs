//! `LibrarySuggestions`: a library's Suggestions tab, the rows of
//! jellyfin-web's `moviesrecommended`, `tvrecommended` and
//! `musicrecommended`, loaded in parallel with their queries: Continue
//! Watching, the latest movies and the movie recommendations; Continue
//! Watching, the latest episodes and Next Up; the latest music and the
//! songs played last and most.

use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::RecommendationType;
use foxden_model::generated::objects::BaseItemDto;
use foxden_model::generated::objects::BaseItemDtoQueryResult;
use foxden_model::generated::objects::RecommendationDto;
use leptos::prelude::*;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::caller::Caller;
use crate::item_row::ItemRow;
use crate::poster_card::PosterCard;
use crate::translations::Translations;
use crate::wide_card::WideCard;

const IMAGES: &str = "ImageTypeLimit=1&EnableImageTypes=Primary,Backdrop,Banner,Thumb";

/// One row of the tab.
#[derive(Debug, Clone)]
pub struct SuggestionRow {
    /// The string naming it, with `{0}` replaced by `title_value`.
    title_key: &'static str,
    title_value: Option<String>,
    items: Vec<BaseItemDto>,
    /// Wide cards (what is under way, episodes), else posters.
    wide: bool,
}

impl SuggestionRow {
    fn new(title_key: &'static str, items: Vec<BaseItemDto>, wide: bool) -> Self {
        Self {
            title_key,
            title_value: None,
            items,
            wide,
        }
    }
}

/// The rows of a library's Suggestions tab.
#[derive(Debug, Clone, Default)]
pub struct Suggestions {
    rows: Vec<SuggestionRow>,
}

impl Suggestions {
    /// Loads the rows of library `library`, of type `collection_type`
    /// (movies, shows or music; nothing for other kinds).
    pub async fn load(
        api: &ApiClient,
        caller: &Caller,
        library: &str,
        collection_type: Option<CollectionType>,
    ) -> Result<Self, ApiFailure> {
        let items = |path: String| async move {
            api.get::<BaseItemDtoQueryResult>(caller, &path)
                .await
                .map(|result| result.items)
        };
        let latest = |item_type: &str, limit: u32| {
            let path = format!(
                "/Items/Latest?IncludeItemTypes={item_type}&Limit={limit}\
                 &Fields=PrimaryImageAspectRatio,MediaSourceCount&ParentId={library}&{IMAGES}"
            );
            async move { api.get::<Vec<BaseItemDto>>(caller, &path).await }
        };
        let rows = match collection_type {
            Some(CollectionType::Movies) => {
                let recommendations = format!(
                    "/Movies/Recommendations?ParentId={library}&categoryLimit=6&ItemLimit=8\
                     &Fields=PrimaryImageAspectRatio,MediaSourceCount&{IMAGES}"
                );
                let (resume, latest, recommended) = futures_util::join!(
                    items(resume_path(library, "Movie")),
                    latest("Movie", 18),
                    api.get::<Vec<RecommendationDto>>(caller, &recommendations),
                );
                let mut rows = vec![
                    SuggestionRow::new("HeaderContinueWatching", resume?, true),
                    SuggestionRow::new("HeaderLatestMovies", latest?, false),
                ];
                for recommendation in recommended? {
                    rows.push(SuggestionRow {
                        title_key: recommendation_title(recommendation.recommendation_type),
                        title_value: recommendation.baseline_item_name,
                        items: recommendation.items.unwrap_or_default(),
                        wide: false,
                    });
                }
                rows
            }
            Some(CollectionType::Tvshows) => {
                let next_up = format!(
                    "/Shows/NextUp?Limit=24&Fields=PrimaryImageAspectRatio,DateCreated,MediaSourceCount\
                     &ParentId={library}&ImageTypeLimit=1&EnableImageTypes=Primary,Backdrop,Thumb\
                     &EnableTotalRecordCount=false"
                );
                let (resume, latest, next_up) = futures_util::join!(
                    items(resume_path(library, "Episode")),
                    latest("Episode", 30),
                    items(next_up),
                );
                vec![
                    SuggestionRow::new("HeaderContinueWatching", resume?, true),
                    SuggestionRow::new("HeaderLatestEpisodes", latest?, true),
                    SuggestionRow::new("NextUp", next_up?, true),
                ]
            }
            Some(CollectionType::Music) => {
                let (latest, recent, frequent) = futures_util::join!(
                    latest("Audio", 24),
                    items(played_path(library, "DatePlayed")),
                    items(played_path(library, "PlayCount")),
                );
                vec![
                    SuggestionRow::new("HeaderLatestMusic", latest?, false),
                    SuggestionRow::new("HeaderRecentlyPlayed", recent?, false),
                    SuggestionRow::new("HeaderFrequentlyPlayed", frequent?, false),
                ]
            }
            _ => Vec::new(),
        };
        Ok(Self { rows })
    }
}

/// What is under way among `item_type` (Continue Watching).
fn resume_path(library: &str, item_type: &str) -> String {
    format!(
        "/Items?SortBy=DatePlayed&SortOrder=Descending&IncludeItemTypes={item_type}&Filters=IsResumable\
         &Limit=5&Recursive=true&Fields=PrimaryImageAspectRatio,MediaSourceCount&CollapseBoxSetItems=false\
         &ParentId={library}&{IMAGES}&EnableTotalRecordCount=false"
    )
}

/// The songs played, by `sort` (last or most played).
fn played_path(library: &str, sort: &str) -> String {
    format!(
        "/Items?SortBy={sort}&SortOrder=Descending&IncludeItemTypes=Audio&Limit=12&Recursive=true\
         &Fields=PrimaryImageAspectRatio&Filters=IsPlayed&ParentId={library}&{IMAGES}\
         &EnableTotalRecordCount=false"
    )
}

/// A recommendation's heading (jellyfin-web's `getRecommendationHtml`).
fn recommendation_title(kind: RecommendationType) -> &'static str {
    match kind {
        RecommendationType::SimilarToRecentlyPlayed => "RecommendationBecauseYouWatched",
        RecommendationType::SimilarToLikedItem => "RecommendationBecauseYouLike",
        RecommendationType::HasDirectorFromRecentlyPlayed
        | RecommendationType::HasLikedDirector => "RecommendationDirectedBy",
        RecommendationType::HasActorFromRecentlyPlayed | RecommendationType::HasLikedActor => {
            "RecommendationStarring"
        }
    }
}

/// The rows that have items, or a note that none has.
#[component]
pub fn LibrarySuggestions(suggestions: Suggestions) -> impl IntoView {
    let text = expect_context::<Translations>();
    let rows: Vec<SuggestionRow> = suggestions
        .rows
        .into_iter()
        .filter(|row| !row.items.is_empty())
        .collect();
    if rows.is_empty() {
        return view! { <p class="search-empty">{text.get("MessageNothingHere")}</p> }.into_any();
    }
    let rows = rows
        .into_iter()
        .map(|row| {
            let title = match &row.title_value {
                Some(value) => text.format(row.title_key, value),
                None => text.get(row.title_key).to_owned(),
            };
            let wide = row.wide;
            let cards = row
                .items
                .into_iter()
                .map(|item| {
                    if wide {
                        view! { <WideCard item=item/> }.into_any()
                    } else {
                        view! { <PosterCard item=item/> }.into_any()
                    }
                })
                .collect_view();
            view! { <ItemRow title=title>{cards}</ItemRow> }
        })
        .collect_view();
    view! { <div class="suggestions">{rows}</div> }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_without_items_are_left_out() {
        let movie = BaseItemDto {
            name: Some("Heat".to_owned()),
            ..BaseItemDto::default()
        };
        let suggestions = Suggestions {
            rows: vec![
                SuggestionRow::new("HeaderContinueWatching", Vec::new(), true),
                SuggestionRow {
                    title_key: "RecommendationBecauseYouWatched",
                    title_value: Some("Ronin".to_owned()),
                    items: vec![movie],
                    wide: false,
                },
            ],
        };
        let html = Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            view! { <LibrarySuggestions suggestions/> }.to_html()
        });
        assert!(html.contains("Because you watched Ronin"), "{html}");
        assert!(!html.contains("Continue Watching"), "{html}");
        let none = Owner::new().with(|| {
            provide_context(Translations::choose(None, None));
            view! { <LibrarySuggestions suggestions=Suggestions::default()/> }.to_html()
        });
        assert!(none.contains("search-empty"), "{none}");
    }
}
