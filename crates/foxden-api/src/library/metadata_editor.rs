//! `GetMetadataEditorInfo` and `UpdateItemContentType`: what the metadata
//! editor offers for an item, and the per-folder content type override
//! (`ServerConfiguration.ContentTypes`, keyed by the item's containing
//! folder). Scans apply the overrides (`build::content_type_override`,
//! docs/pitfalls.md).

use foxden_core::Item;
use foxden_core::ItemKind;
use foxden_core::localization;
use foxden_model::generated::enums::CollectionType;
use foxden_model::generated::enums::ExternalIdMediaType;
use foxden_model::generated::objects::CountryInfo;
use foxden_model::generated::objects::CultureDto;
use foxden_model::generated::objects::ExternalIdInfo;
use foxden_model::generated::objects::MetadataEditorInfo;
use foxden_model::generated::objects::NameValuePair;
use foxden_model::generated::objects::ServerConfiguration;

use crate::ApiError;
use crate::AppState;
use crate::items::item_list;
use crate::system::localization_routes;

/// The editor's options for `item`.
///
/// # Errors
/// A query fails or `countries.json` does not parse.
pub async fn editor_info(state: &AppState, item: &Item) -> Result<MetadataEditorInfo, ApiError> {
    let server = state.config.server();
    let countries: Vec<CountryInfo> = serde_json::from_str(localization::COUNTRIES_JSON)
        .map_err(|error| ApiError::Internal(format!("countries.json: {error}")))?;
    let mut info = MetadataEditorInfo {
        parental_rating_options: localization_routes::parental_rating_list(
            &server.metadata_country_code,
        ),
        external_id_infos: external_id_infos(state, item.kind),
        countries,
        cultures: editor_cultures(),
        content_type: None,
        content_type_options: Vec::new(),
    };
    if offers_content_type(item) {
        let inherited = inherited_content_type(state, item, &server).await?;
        let configured = configured_content_type(&server, item);
        if inherited.is_none() || configured.is_some() {
            let mut options = content_type_options(&server.ui_culture);
            if inherited.is_none_or(|inherited| inherited == CollectionType::Tvshows) {
                options.retain(|option| {
                    let value = option.value.as_deref().unwrap_or_default();
                    value.trim().is_empty() || value.eq_ignore_ascii_case("TvShows")
                });
            }
            info.content_type_options = options;
            info.content_type = configured;
        }
    }
    Ok(info)
}

/// `UpdateItemContentType`: the override for the item's containing folder
/// is replaced by `content_type` (removed when blank); overrides without
/// a path are dropped.
pub fn set_content_type(config: &mut ServerConfiguration, item: &Item, content_type: Option<&str>) {
    let path = containing_folder_path(item);
    config.content_types.retain(|pair| {
        let name = pair.name.as_deref().unwrap_or_default();
        !name.trim().is_empty() && !path.is_some_and(|path| name.eq_ignore_ascii_case(path))
    });
    if let Some(content_type) = content_type.filter(|value| !value.trim().is_empty()) {
        config.content_types.push(NameValuePair {
            name: path.map(str::to_owned),
            value: Some(content_type.to_owned()),
        });
    }
}

pub(crate) fn external_id_infos(state: &AppState, kind: ItemKind) -> Vec<ExternalIdInfo> {
    let mut infos = Vec::new();
    for external in state.metadata_providers.external_ids(kind) {
        infos.push(ExternalIdInfo {
            key: external.key.to_owned(),
            name: external.provider_name.to_owned(),
            r#type: external
                .media_type
                .and_then(|name| name.parse::<ExternalIdMediaType>().ok()),
        });
    }
    infos
}

/// The cultures once per display name (ignoring case), by display name.
fn editor_cultures() -> Vec<CultureDto> {
    let mut cultures: Vec<CultureDto> = Vec::new();
    for culture in localization_routes::culture_list() {
        let seen = cultures.iter().any(|kept| {
            kept.display_name
                .eq_ignore_ascii_case(&culture.display_name)
        });
        if !seen {
            cultures.push(culture);
        }
    }
    cultures.sort_by_cached_key(|culture| culture.display_name.to_lowercase());
    cultures
}

/// Items the content type applies to: not virtual, libraries, views, the
/// root or by-name items.
fn offers_content_type(item: &Item) -> bool {
    !item.is_virtual
        && !matches!(
            item.kind,
            ItemKind::CollectionFolder
                | ItemKind::UserView
                | ItemKind::AggregateFolder
                | ItemKind::Person
                | ItemKind::Genre
                | ItemKind::MusicGenre
                | ItemKind::Studio
                | ItemKind::MusicArtist
                | ItemKind::Year
        )
}

/// `GetInheritedContentType`: the item's library's type, else the
/// override of its topmost ancestor folder that has one.
async fn inherited_content_type(
    state: &AppState,
    item: &Item,
    server: &ServerConfiguration,
) -> Result<Option<CollectionType>, ApiError> {
    let types = item_list::collection_types(state).await?;
    if let Some(library) = item.links.top_parent_id
        && let Some(library_type) = types.get(&library)
    {
        return Ok(Some(*library_type));
    }
    let items = state.database.items();
    let ancestors = items.get_many(&items.ancestors(item.id).await?).await?;
    let mut inherited = None;
    for ancestor in &ancestors {
        let configured = if ancestor.kind == ItemKind::CollectionFolder {
            types.get(&ancestor.id).copied()
        } else {
            configured_content_type(server, ancestor)
        };
        inherited = configured.or(inherited);
    }
    Ok(inherited)
}

/// `GetConfiguredContentType`: the override set for exactly the item's
/// containing folder (a value that is not a collection type is none).
fn configured_content_type(server: &ServerConfiguration, item: &Item) -> Option<CollectionType> {
    let path = trim_separator(containing_folder_path(item)?);
    if path.trim().is_empty() {
        return None;
    }
    let pair = server.content_types.iter().find(|pair| {
        pair.name
            .as_deref()
            .is_some_and(|name| !name.trim().is_empty() && trim_separator(name) == path)
    })?;
    let value = pair.value.as_deref()?;
    let mut found = None;
    for collection_type in CollectionType::ALL {
        if collection_type.as_str() == value {
            found = Some(*collection_type);
        }
    }
    found
}

/// `ContainingFolderPath`: a folder's path, else its file's directory.
fn containing_folder_path(item: &Item) -> Option<&str> {
    let path = item.path.as_deref()?;
    if item.is_folder {
        return Some(path);
    }
    Some(path.rsplit_once('/').map_or("", |(folder, _)| folder))
}

fn trim_separator(path: &str) -> &str {
    if path.len() > 1 {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    }
}

/// `GetContentTypeOptions(true)`, named in the server's UI culture.
fn content_type_options(culture: &str) -> Vec<NameValuePair> {
    let mut options = Vec::new();
    for (phrase, value) in [
        ("Inherit", ""),
        ("Movies", "movies"),
        ("Music", "music"),
        ("Shows", "tvshows"),
        ("HomeVideos", "homevideos"),
        ("MusicVideos", "musicvideos"),
        ("Photos", "photos"),
    ] {
        options.push(NameValuePair {
            name: Some(localization::localized_string(phrase, culture)),
            value: Some(value.to_owned()),
        });
    }
    options
}
