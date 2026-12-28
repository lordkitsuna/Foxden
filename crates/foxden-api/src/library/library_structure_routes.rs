//! `LibraryStructureController`
//! (`Jellyfin.Api/Controllers/LibraryStructureController.cs`,
//! `FirstTimeSetupOrElevated`): libraries (virtual folders) and their media
//! folders. `refreshLibrary` starts a background scan after a change. A
//! media folder added must lie apart from the server's own folders
//! (`server_folders`, ADR 0070).

use std::path::PathBuf;

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ImageType;
use foxden_core::ItemId;
use foxden_core::Library;
use foxden_core::LibraryOptions;
use foxden_core::LibraryType;
use foxden_core::MediaPathInfo;
use foxden_db::ItemLists;
use foxden_db::RenameOutcome;
use foxden_library::VirtualFolders;
use foxden_library::scan::RefreshState;
use foxden_model::JfGuid;
use foxden_model::generated::objects::VirtualFolderInfo;
use serde::Deserialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::FirstTimeSetupOrElevated;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;

type Wizard = Authorized<FirstTimeSetupOrElevated>;

/// The `/Library/VirtualFolders` routes.
pub const LIBRARY_STRUCTURE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Library/VirtualFolders",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Library/VirtualFolders",
        endpoint: |filter| routing::on(filter, add),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Library/VirtualFolders",
        endpoint: |filter| routing::on(filter, remove),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Library/VirtualFolders/Name",
        endpoint: |filter| routing::on(filter, rename),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Library/VirtualFolders/Paths",
        endpoint: |filter| routing::on(filter, add_path),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Library/VirtualFolders/Paths/Update",
        endpoint: |filter| routing::on(filter, update_path),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Library/VirtualFolders/Paths",
        endpoint: |filter| routing::on(filter, remove_path),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Library/VirtualFolders/LibraryOptions",
        endpoint: |filter| routing::on(filter, update_options),
    },
];

/// `AddVirtualFolderDto`; missing options properties take Jellyfin's
/// defaults (foxden-core `LibraryOptions`).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AddVirtualFolderBody {
    #[serde(rename = "LibraryOptions")]
    library_options: Option<LibraryOptions>,
}

/// `MediaPathDto`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MediaPathBody {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Path")]
    path: Option<String>,
    #[serde(rename = "PathInfo")]
    path_info: Option<MediaPathInfo>,
}

/// `UpdateMediaPathRequestDto`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UpdateMediaPathBody {
    #[serde(rename = "Name")]
    name: String,
}

/// `UpdateLibraryOptionsDto`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct UpdateLibraryOptionsBody {
    #[serde(rename = "Id")]
    id: Option<JfGuid>,
    #[serde(rename = "LibraryOptions")]
    library_options: Option<LibraryOptions>,
}

fn folders(state: &AppState) -> VirtualFolders<'_> {
    VirtualFolders::new(
        &state.database,
        &state.environment.paths.data_dir,
        state.config.item_path_case(),
    )
}

/// The server's folders a media folder must lie apart from, besides the
/// data folder (which `VirtualFolders` always refuses): config, cache,
/// log, the transcode folder and the trickplay folders.
fn server_folders(state: &AppState) -> Vec<PathBuf> {
    let paths = &state.environment.paths;
    let mut folders = vec![
        paths.config_dir.clone(),
        paths.cache_dir.clone(),
        paths.log_dir.clone(),
        state.transcode_folder(),
        paths.trickplay.root().to_path_buf(),
    ];
    folders.extend(paths.trickplay.previous().map(PathBuf::from));
    folders
}

/// `refreshLibrary`, a bool that must parse when given.
fn refresh_library(query: &QueryParams) -> Result<bool, ApiError> {
    Ok(query.optional_bool("refreshLibrary")?.unwrap_or(false))
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

/// 204 after a change; with `refreshLibrary` a scan starts in the
/// background (Jellyfin's `StartScanInBackground`).
fn changed(state: &AppState, refresh: bool) -> Response {
    // Which libraries exist and hold what decides who may play what.
    state.media.hls_sources.clear();
    if refresh {
        state.scans.request_scan();
    }
    no_content()
}

/// `GET /Library/VirtualFolders`: every library with its refresh state.
async fn list(
    _: Wizard,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let libraries = folders(&state).list().await?;
    let ids: Vec<ItemId> = libraries.iter().map(|library| library.id).collect();
    let mut with_primary: Vec<ItemId> = Vec::new();
    for folder in state
        .database
        .items()
        .get_many_with(&ids, ItemLists::BASIC)
        .await?
    {
        if folder
            .images
            .iter()
            .any(|image| image.kind == ImageType::Primary)
        {
            with_primary.push(folder.id);
        }
    }
    let mut infos = Vec::with_capacity(libraries.len());
    for library in &libraries {
        let mut info = virtual_folder_info(library, state.scans.refresh_state(library.id))?;
        if with_primary.contains(&library.id) {
            // `GetVirtualFolderInfo`: the library's own id when its
            // `CollectionFolder` has a Primary image.
            info.primary_image_item_id = Some(library.id.to_string());
        }
        infos.push(info);
    }
    negotiation.json(&infos)
}

/// `VirtualFolderInfo` for a library, without `PrimaryImageItemId`: the
/// options go through their JSON form (both types use Jellyfin's
/// property names).
fn virtual_folder_info(
    library: &Library,
    refresh: RefreshState,
) -> Result<VirtualFolderInfo, ApiError> {
    let options = serde_json::to_value(&library.options)
        .and_then(serde_json::from_value)
        .map_err(|error| ApiError::Internal(format!("library options: {error}")))?;
    Ok(VirtualFolderInfo {
        name: Some(library.name.clone()),
        locations: Some(library.locations().into_iter().map(str::to_owned).collect()),
        collection_type: library
            .library_type
            .and_then(|library_type| library_type.as_str().parse().ok()),
        item_id: Some(library.id.to_string()),
        library_options: Some(options),
        refresh_status: Some(
            match refresh {
                RefreshState::Idle => "Idle",
                RefreshState::Queued => "Queued",
                RefreshState::Active(_) => "Active",
            }
            .to_owned(),
        ),
        refresh_progress: match refresh {
            RefreshState::Active(share) => Some(share),
            _ => None,
        },
        ..VirtualFolderInfo::default()
    })
}

/// `collectionType`: Jellyfin's enum binding ignores case and takes the
/// numeric value too; anything else is no type.
fn library_type(query: &QueryParams) -> Option<LibraryType> {
    let value = query.get("collectionType")?.trim().to_ascii_lowercase();
    if let Ok(index) = value.parse::<usize>() {
        return LibraryType::ALL.get(index).copied();
    }
    value.parse().ok()
}

/// `POST /Library/VirtualFolders?name=&collectionType=&paths=`: `paths`
/// replaces the body's `PathInfos`. 204.
async fn add(
    _: Wizard,
    State(state): State<AppState>,
    query: QueryParams,
    body: Result<Option<JsonBody<AddVirtualFolderBody>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let body = body.map_err(|rejection| rejection.for_parameter("libraryOptionsDto"))?;
    let name = query.required("name")?;
    let refresh = refresh_library(&query)?;
    let mut options = body
        .and_then(|JsonBody(body)| body.library_options)
        .unwrap_or_default();
    let paths: Vec<String> = query.comma_list("paths");
    if !paths.is_empty() {
        options.path_infos = paths.iter().map(|path| MediaPathInfo::new(path)).collect();
    }
    let own = server_folders(&state);
    folders(&state)
        .with_server_folders(&own)
        .add(name, library_type(&query), options)
        .await?;
    Ok(changed(&state, refresh))
}

/// `DELETE /Library/VirtualFolders?name=`: 204, 404 for an unknown name.
async fn remove(
    _: Wizard,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let name = query.required("name")?;
    let refresh = refresh_library(&query)?;
    folders(&state).remove(name).await?;
    Ok(changed(&state, refresh))
}

/// `POST /Library/VirtualFolders/Name?name=&newName=`: 204; 404 and 409
/// carry Jellyfin's message as a string result.
async fn rename(
    _: Wizard,
    State(state): State<AppState>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let refresh = refresh_library(&query)?;
    let name = query.get("name").unwrap_or_default();
    let new_name = query.get("newName").unwrap_or_default();
    let (status, message) = match folders(&state).rename(name, new_name).await? {
        RenameOutcome::Renamed => return Ok(changed(&state, refresh)),
        RenameOutcome::NotFound => (
            StatusCode::NOT_FOUND,
            "The media collection does not exist.".to_owned(),
        ),
        RenameOutcome::NameTaken => {
            let path = state
                .environment
                .paths
                .data_dir
                .join("root")
                .join("default")
                .join(new_name);
            (
                StatusCode::CONFLICT,
                format!("The media library already exists at {}.", path.display()),
            )
        }
    };
    let mut response = negotiation.string(&message)?;
    *response.status_mut() = status;
    Ok(response)
}

/// `POST /Library/VirtualFolders/Paths`: `PathInfo`, else `Path`. 204.
async fn add_path(
    _: Wizard,
    State(state): State<AppState>,
    query: QueryParams,
    body: Result<JsonBody<MediaPathBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("mediaPathDto"))?;
    let refresh = refresh_library(&query)?;
    let info = match (body.path_info, body.path) {
        (Some(info), _) => info,
        (None, Some(path)) => MediaPathInfo::new(&path),
        (None, None) => return Err(ApiError::Exception(StatusCode::BAD_REQUEST)),
    };
    let own = server_folders(&state);
    folders(&state)
        .with_server_folders(&own)
        .add_path(&body.name, info)
        .await?;
    Ok(changed(&state, refresh))
}

/// `POST /Library/VirtualFolders/Paths/Update`: Jellyfin ignores the new
/// path information. 204.
async fn update_path(
    _: Wizard,
    State(state): State<AppState>,
    body: Result<JsonBody<UpdateMediaPathBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) =
        body.map_err(|rejection| rejection.for_parameter("mediaPathRequestDto"))?;
    folders(&state).update_path(&body.name).await?;
    state.media.hls_sources.clear();
    Ok(no_content())
}

/// `DELETE /Library/VirtualFolders/Paths?name=&path=`. 204.
async fn remove_path(
    _: Wizard,
    State(state): State<AppState>,
    query: QueryParams,
) -> Result<Response, ApiError> {
    let name = query.required("name")?;
    let path = query.required("path")?;
    let refresh = refresh_library(&query)?;
    folders(&state).remove_path(name, path).await?;
    Ok(changed(&state, refresh))
}

/// `POST /Library/VirtualFolders/LibraryOptions`: 204, 404 for an unknown
/// library id.
async fn update_options(
    _: Wizard,
    State(state): State<AppState>,
    body: Result<JsonBody<UpdateLibraryOptionsBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let id = ItemId::from_uuid(body.id.unwrap_or(JfGuid::NIL).into_uuid());
    let own = server_folders(&state);
    let folders = folders(&state).with_server_folders(&own);
    let Some(options) = body.library_options else {
        // Jellyfin dereferences the missing options after finding the
        // library: a NullReferenceException (500) for a known id.
        let known = folders.list().await?.iter().any(|library| library.id == id);
        return Err(if known {
            ApiError::Internal("LibraryOptions is required".to_owned())
        } else {
            ApiError::Status(StatusCode::NOT_FOUND)
        });
    };
    if folders.update_options(id, options).await? {
        state.media.hls_sources.clear();
        Ok(no_content())
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}

#[cfg(test)]
mod tests {
    use foxden_core::TypeOptions;

    use super::*;

    /// foxden-core's options and the wire DTO name the same properties, so the
    /// JSON hand-over loses nothing.
    #[test]
    fn options_survive_the_wire_type() {
        let mut options = LibraryOptions {
            preferred_metadata_language: Some("de".to_owned()),
            metadata_country_code: Some("DE".to_owned()),
            metadata_savers: Some(vec!["Nfo".to_owned()]),
            local_metadata_reader_order: Some(vec!["Nfo".to_owned()]),
            subtitle_download_languages: Some(vec!["ger".to_owned()]),
            ..LibraryOptions::default()
        };
        options.path_infos.push(MediaPathInfo::new("/media"));
        options.type_options.push(TypeOptions {
            item_type: "Movie".to_owned(),
            image_options: vec![foxden_core::ImageOption::default()],
            ..TypeOptions::default()
        });
        let core = serde_json::to_value(&options).unwrap();
        let wire: foxden_model::generated::objects::LibraryOptions =
            serde_json::from_value(core.clone()).unwrap();
        assert_eq!(serde_json::to_value(&wire).unwrap(), core, "same JSON");
    }
}
