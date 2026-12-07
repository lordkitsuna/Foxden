//! `BackupController` (`Jellyfin.Api/Controllers/BackupController.cs`,
//! administrators only): create, list and read backups (ADR 0029).

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use jf_model::generated::objects::BackupManifestDto;
use jf_model::generated::objects::BackupOptionsDto;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::backup_archive;
use crate::backup_archive::BackupArchive;
use crate::backup_archive::BackupOptions;
use crate::backup_archive::NewBackup;

/// The Backup routes (restore comes with P14.4d2).
pub const BACKUP_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Backup",
        endpoint: |filter| routing::on(filter, list_backups),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Backup/Create",
        endpoint: |filter| routing::on(filter, create_backup),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Backup/Manifest",
        endpoint: |filter| routing::on(filter, manifest),
    },
];

/// `GET /Backup`: the archives in the backup folder with a manifest.
async fn list_backups(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let archive = BackupArchive::of(&state.environment.paths);
    let backups = tokio::task::spawn_blocking(move || archive.list())
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    let dtos: Vec<BackupManifestDto> = backups
        .iter()
        .map(|(path, manifest)| manifest.to_dto(path))
        .collect();
    negotiation.json(&dtos)
}

/// `POST /Backup/Create` (`BackupOptionsDto`, optional): a new archive and
/// its manifest. Too little free space (5 GiB) is Jellyfin's
/// `InvalidOperationException` (500).
async fn create_backup(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    body: Result<Option<JsonBody<BackupOptionsDto>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let body = body.map_err(|rejection| rejection.for_parameter("backupOptions"))?;
    let options = body.map(|JsonBody(options)| options).unwrap_or_default();
    let archive = BackupArchive::of(&state.environment.paths);
    let request = NewBackup {
        database: &state.database,
        paths: &state.environment.paths,
        server_version: &state.identity.version,
        options: BackupOptions::from_dto(&options),
    };
    let (path, manifest) = archive
        .create(request)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    negotiation.json(&manifest.to_dto(&path))
}

/// `GET /Backup/Manifest?path=`: the manifest of the archive with that
/// file name in the backup folder; 404 for no such file, 204 when it has
/// no readable manifest.
async fn manifest(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    query: QueryParams,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let requested = query.required("path")?;
    let path = BackupArchive::of(&state.environment.paths).path_of(requested);
    if !path.is_file() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let read_path = path.clone();
    let manifest = tokio::task::spawn_blocking(move || backup_archive::read_manifest(&read_path))
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    match manifest {
        Ok(Some(manifest)) => negotiation.json(&manifest.to_dto(&path)),
        Ok(None) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "Tried to load manifest from archive but failed");
            Ok(StatusCode::NO_CONTENT.into_response())
        }
    }
}
