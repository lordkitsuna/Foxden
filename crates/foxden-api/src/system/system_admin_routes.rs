//! `SystemController`: storage, logs, restart and shutdown
//! (`Jellyfin.Api/Controllers/SystemController.cs`, `SystemManager`).

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderValue;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_model::JfGuid;
use foxden_model::generated::objects::LibraryStorageDto;
use foxden_model::generated::objects::SystemStorageDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::folder_storage;
use crate::http::file_response;
use crate::system::log_files;
use crate::system::log_files::LogSource;

/// The System administration routes.
pub const SYSTEM_ADMIN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/System/Info/Storage",
        endpoint: |filter| routing::on(filter, storage),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Logs",
        endpoint: |filter| routing::on(filter, logs),
    },
    ApiRoute {
        method: Method::GET,
        path: "/System/Logs/Log",
        endpoint: |filter| routing::on(filter, log_file),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Restart",
        endpoint: |filter| routing::on(filter, restart),
    },
    ApiRoute {
        method: Method::POST,
        path: "/System/Shutdown",
        endpoint: |filter| routing::on(filter, shutdown),
    },
];

/// `GET /System/Info/Storage` (`RequiresElevation`): the folders in use
/// (the transcode folder created first, as `GetTranscodePath` does; the
/// metadata folder `<data>/metadata`, ADR 0070) and each library's media
/// folders (`GetVirtualFolders`).
async fn storage(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let paths = &state.environment.paths;
    let transcodes = state.transcode_folder();
    if let Err(error) = std::fs::create_dir_all(&transcodes) {
        tracing::warn!(%error, path = %transcodes.display(), "cannot create the transcode folder");
    }
    let metadata = paths.metadata_dir();
    let full =
        |path: &std::path::Path| std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut libraries = Vec::new();
    for library in state.database.libraries().shared().await? {
        let mut folders = Vec::new();
        for location in library.locations() {
            folders.push(folder_storage(std::path::Path::new(location)));
        }
        libraries.push(LibraryStorageDto {
            folders,
            id: JfGuid::from(library.id.as_uuid()),
            name: library.name,
        });
    }
    negotiation.json(&SystemStorageDto {
        cache_folder: folder_storage(&full(&paths.cache_dir)),
        image_cache_folder: folder_storage(&full(&paths.cache_dir.join("images"))),
        internal_metadata_folder: folder_storage(&full(&metadata)),
        libraries,
        log_folder: folder_storage(&full(&paths.log_dir)),
        program_data_folder: folder_storage(&full(&paths.data_dir)),
        transcoding_temp_folder: folder_storage(&full(&transcodes)),
        web_folder: folder_storage(&full(&paths.web_dir)),
    })
}

/// `GET /System/Logs` (`RequiresElevation`).
async fn logs(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&log_files::list_log_files(&state.environment.paths.log_dir))
}

/// `GET /System/Logs/Log?name=` (`RequiresElevation`): the file as
/// `text/plain; charset=utf-8` (no range support, as `File(stream, ...)`),
/// or 404 with the negotiated string "Log file not found.".
async fn log_file(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let name = query.required("name")?;
    let Some(source) = log_files::find_log_file(&state.environment.paths.log_dir, name) else {
        let mut response = negotiation.string("Log file not found.")?;
        *response.status_mut() = StatusCode::NOT_FOUND;
        return Ok(response);
    };
    let (body, length) = match source {
        LogSource::File(path) => {
            let file = tokio::fs::File::open(&path).await.map_err(|error| {
                ApiError::Internal(format!("opening {}: {error}", path.display()))
            })?;
            let length = file.metadata().await.map(|metadata| metadata.len()).ok();
            (file_response::body_from_reader(file), length)
        }
        // Archived logs are decompressed whole: a day's log is small.
        LogSource::Archived { archive, entry } => {
            let text = tokio::task::spawn_blocking(move || archive.read(&entry))
                .await
                .map_err(|error| ApiError::Internal(error.to_string()))?
                .map_err(|error| ApiError::Internal(format!("reading the log archive: {error}")))?;
            let length = u64::try_from(text.len()).ok();
            (Body::from(text), length)
        }
    };
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    if let Some(length) = length {
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
    // Client logs are uploaded by any signed-in device: never let a
    // browser sniff one into a page of the server's origin.
    file_response::make_inert(headers);
    Ok(response)
}

/// `POST /System/Restart`: 204, then the server stops after 100 ms and
/// starts again. Administrators only; Jellyfin's
/// `LocalAccessOrRequiresElevation` also lets anonymous LAN clients restart
/// it, which no client needs (M1 review, B).
async fn restart(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> StatusCode {
    state.environment.stop(true);
    StatusCode::NO_CONTENT
}

/// `POST /System/Shutdown` (`RequiresElevation`): 204, then the server stops
/// after 100 ms.
async fn shutdown(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> StatusCode {
    state.environment.stop(false);
    StatusCode::NO_CONTENT
}
