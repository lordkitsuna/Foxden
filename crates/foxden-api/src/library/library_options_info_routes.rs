//! `GET /Libraries/AvailableOptions` (`GetLibraryOptionsInfo`): what the
//! library dialog offers for a content type. Jellyfin lists its provider
//! plugins; this server lists its own: the NFO reader, the embedded
//! picture extractors, the screen grabber and the media segment
//! providers. There are no
//! remote fetchers (ADR 0060), savers or subtitle fetchers; LRCLIB is the
//! one lyric fetcher, off by default (ADR 0067).

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_library::build;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::ImageType;
use foxden_model::generated::objects::ImageOption;
use foxden_model::generated::objects::LibraryOptionInfoDto;
use foxden_model::generated::objects::LibraryOptionsResultDto;
use foxden_model::generated::objects::LibraryTypeOptionsDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::FirstTimeSetupOrDefault;
use crate::Negotiation;
use crate::QueryParams;
use crate::images::frame_image_refresh::SCREEN_GRABBER;
use crate::items::media_segments_routes::CHAPTER_PROVIDER_NAME;
use crate::library::segment_detection::AUDIO_PROVIDER_NAME;

/// The route.
pub const LIBRARY_OPTIONS_INFO_ROUTES: &[ApiRoute] = &[ApiRoute::new(
    Method::GET,
    "/Libraries/AvailableOptions",
    |filter| routing::on(filter, available_options),
)];

/// The NFO reader (`NfoProvider::NAME`).
const NFO: &str = "Nfo";
/// Pictures embedded in video files (Jellyfin's `EmbeddedImageProvider`).
const EMBEDDED_IMAGES: &str = build::EMBEDDED_IMAGE_EXTRACTOR;
/// Cover art embedded in audio files (Jellyfin's `AudioImageProvider`).
const AUDIO_IMAGES: &str = build::AUDIO_IMAGE_EXTRACTOR;

/// `GET /Libraries/AvailableOptions?libraryContentType=&isNewLibrary=`.
async fn available_options(
    _: Authorized<FirstTimeSetupOrDefault>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let content_type = params.optional::<CollectionType>("libraryContentType")?;
    let is_new_library = params.optional_bool("isNewLibrary")?.unwrap_or(false);
    let types = representative_types(content_type);
    let config = state.config.server();
    let disabled_image_fetchers = |item_type: &str| -> Vec<String> {
        config
            .metadata_options
            .iter()
            .find(|options| {
                options
                    .item_type
                    .as_deref()
                    .is_some_and(|known| known.eq_ignore_ascii_case(item_type))
            })
            .and_then(|options| options.disabled_image_fetchers.clone())
            .unwrap_or_default()
    };
    let enabled = |name: &str| LibraryOptionInfoDto {
        name: Some(name.to_owned()),
        default_enabled: true,
    };
    let mut segment_providers = Vec::new();
    if types.iter().any(|item_type| is_video(item_type)) {
        segment_providers.push(enabled(CHAPTER_PROVIDER_NAME));
    }
    if types.contains(&"Episode") {
        segment_providers.push(enabled(AUDIO_PROVIDER_NAME));
    }
    let mut type_options = Vec::new();
    for &item_type in types {
        let mut image_fetchers = Vec::new();
        let mut supported_image_types = Vec::new();
        for (name, images) in image_fetchers_of(item_type) {
            // Jellyfin's `IsImageFetcherEnabledByDefault`.
            let default_enabled = if is_new_library {
                name == AUDIO_IMAGES || name == SCREEN_GRABBER
            } else {
                !disabled_image_fetchers(item_type)
                    .iter()
                    .any(|disabled| disabled.eq_ignore_ascii_case(name))
            };
            image_fetchers.push(LibraryOptionInfoDto {
                name: Some(name.to_owned()),
                default_enabled,
            });
            for image in images {
                if !supported_image_types.contains(image) {
                    supported_image_types.push(*image);
                }
            }
        }
        type_options.push(LibraryTypeOptionsDto {
            r#type: Some(item_type.to_owned()),
            metadata_fetchers: Vec::new(),
            image_fetchers,
            supported_image_types,
            default_image_options: default_image_options(item_type),
        });
    }
    // LRCLIB, off unless chosen (ADR 0067).
    let lyric_fetchers = if types.contains(&"Audio") {
        vec![LibraryOptionInfoDto {
            name: Some(foxden_core::LRCLIB_LYRICS.to_owned()),
            default_enabled: false,
        }]
    } else {
        Vec::new()
    };
    let metadata_readers = if types.contains(&"Playlist") {
        Vec::new()
    } else {
        vec![enabled(NFO)]
    };
    negotiation.json(&LibraryOptionsResultDto {
        metadata_savers: Vec::new(),
        metadata_readers,
        subtitle_fetchers: Vec::new(),
        lyric_fetchers,
        media_segment_providers: segment_providers,
        type_options,
    })
}

/// Jellyfin's `GetRepresentativeItemTypes`.
fn representative_types(content_type: Option<CollectionType>) -> &'static [&'static str] {
    match content_type {
        Some(CollectionType::Boxsets) => &["BoxSet"],
        Some(CollectionType::Playlists) => &["Playlist"],
        Some(CollectionType::Movies) => &["Movie"],
        Some(CollectionType::Tvshows) => &["Series", "Season", "Episode"],
        Some(CollectionType::Books) => &["Book"],
        Some(CollectionType::Music) => &["MusicArtist", "MusicAlbum", "Audio", "MusicVideo"],
        Some(CollectionType::Homevideos | CollectionType::Photos) => &["Video", "Photo"],
        Some(CollectionType::Musicvideos) => &["MusicVideo"],
        _ => &["Series", "Season", "Episode", "Movie"],
    }
}

/// Kinds whose files are videos.
fn is_video(item_type: &str) -> bool {
    matches!(item_type, "Movie" | "Episode" | "MusicVideo" | "Video")
}

/// The picture extractors for `item_type`, with the image types each
/// supplies.
fn image_fetchers_of(item_type: &str) -> Vec<(&'static str, &'static [ImageType])> {
    if is_video(item_type) {
        vec![
            (
                EMBEDDED_IMAGES,
                &[ImageType::Primary, ImageType::Backdrop, ImageType::Logo],
            ),
            (SCREEN_GRABBER, &[ImageType::Primary]),
        ]
    } else if item_type == "Audio" {
        vec![(AUDIO_IMAGES, &[ImageType::Primary])]
    } else {
        Vec::new()
    }
}

/// Jellyfin's `TypeOptions.DefaultImageOptions` for `item_type` (empty
/// for the other types).
fn default_image_options(item_type: &str) -> Vec<ImageOption> {
    use ImageType::Art;
    use ImageType::Backdrop;
    use ImageType::Banner;
    use ImageType::Disc;
    use ImageType::Logo;
    use ImageType::Primary;
    use ImageType::Thumb;

    // (type, limit); the backdrop comes first, at a minimum width of 1280.
    let rest: &[(ImageType, i32)] = match item_type {
        "Movie" | "MusicVideo" => &[
            (Backdrop, 1),
            (Art, 0),
            (Disc, 0),
            (Primary, 1),
            (Banner, 0),
            (Thumb, 1),
            (Logo, 1),
        ],
        "Series" => &[
            (Backdrop, 1),
            (Art, 0),
            (Primary, 1),
            (Banner, 1),
            (Thumb, 1),
            (Logo, 1),
        ],
        "MusicAlbum" => &[(Backdrop, 0), (Disc, 0)],
        "MusicArtist" => &[(Backdrop, 1), (Banner, 0), (Art, 0), (Logo, 1)],
        "BoxSet" => &[
            (Backdrop, 1),
            (Primary, 1),
            (Thumb, 1),
            (Logo, 1),
            (Art, 0),
            (Disc, 0),
            (Banner, 0),
        ],
        "Season" => &[(Backdrop, 0), (Primary, 1), (Banner, 0), (Thumb, 0)],
        "Episode" => &[(Backdrop, 0), (Primary, 1)],
        _ => &[],
    };
    let mut options = Vec::new();
    for (index, (image_type, limit)) in rest.iter().enumerate() {
        options.push(ImageOption {
            r#type: *image_type,
            limit: *limit,
            min_width: if index == 0 { 1280 } else { 0 },
        });
    }
    options
}

#[cfg(test)]
mod tests {
    use foxden_model::generated::enums::CollectionType;
    use foxden_model::generated::enums::ImageType;

    use super::default_image_options;
    use super::representative_types;

    #[test]
    fn content_types_map_to_item_types() {
        assert_eq!(
            representative_types(Some(CollectionType::Tvshows)),
            ["Series", "Season", "Episode"]
        );
        assert_eq!(
            representative_types(None),
            ["Series", "Season", "Episode", "Movie"],
            "mixed"
        );
    }

    #[test]
    fn backdrops_come_first_at_1280() {
        let episode = default_image_options("Episode");
        assert_eq!(episode.len(), 2, "{episode:?}");
        assert_eq!(
            (episode[0].r#type, episode[0].limit, episode[0].min_width),
            (ImageType::Backdrop, 0, 1280)
        );
        assert_eq!(
            (episode[1].r#type, episode[1].limit, episode[1].min_width),
            (ImageType::Primary, 1, 0)
        );
        assert!(default_image_options("Photo").is_empty(), "none");
    }
}
