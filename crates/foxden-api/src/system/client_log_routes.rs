//! `ClientLogController` (`Jellyfin.Api/Controllers/ClientLogController.cs`):
//! clients upload a log document, stored in the log folder
//! (`ClientEventLogger.WriteDocumentAsync`).

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::time::SystemTime;

use axum::body::Body;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::Utc;
use foxden_model::generated::objects::ClientLogDocumentResponseDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;

/// `[RequestSizeLimit]`: the largest document, in bytes.
const MAX_DOCUMENT_SIZE: usize = 1_000_000;

/// How much uploaded logs may take together: past it the oldest are
/// deleted (Jellyfin keeps every upload until the log cleanup task, so a
/// client could fill the disk between runs).
const MAX_STORED_BYTES: u64 = 100 * 1024 * 1024;

/// The ClientLog routes.
pub const CLIENT_LOG_ROUTES: &[ApiRoute] = &[ApiRoute {
    method: Method::POST,
    path: "/ClientLog/Document",
    endpoint: |filter| routing::on(filter, log_file),
}];

/// `POST /ClientLog/Document`: the body (any content type) saved as
/// `upload_<client>_<version>_<yyyyMMddHHmmss>_<guid>.log` in the log
/// folder; 403 when `AllowClientLogUpload` is off, 413 for a body over
/// 1 000 000 bytes. API keys' version is `apikey`.
async fn log_file(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    headers: HeaderMap,
    negotiation: Negotiation,
    body: Body,
) -> Result<Response, ApiError> {
    if !state.config.server().allow_client_log_upload {
        return Err(ApiError::Bare(StatusCode::FORBIDDEN));
    }
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok());
    let too_large = || -> Result<Response, ApiError> {
        let mut response = negotiation.string(&format!(
            "Payload must be less than {MAX_DOCUMENT_SIZE} bytes"
        ))?;
        *response.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
        Ok(response)
    };
    if declared.is_some_and(|length| length > MAX_DOCUMENT_SIZE) {
        return too_large();
    }
    let Ok(document) = axum::body::to_bytes(body, MAX_DOCUMENT_SIZE).await else {
        return too_large();
    };
    let info = &authorized.auth.info;
    let client = info.client.as_deref().unwrap_or("unknown-client");
    let version = if info.is_api_key {
        "apikey"
    } else {
        info.version.as_deref().unwrap_or("unknown-version")
    };
    let file_name = format!(
        "upload_{}_{}_{}_{}.log",
        safe_leaf_name(client).unwrap_or("unknown-client"),
        safe_leaf_name(version).unwrap_or("unknown-version"),
        Utc::now().format("%Y%m%d%H%M%S"),
        Uuid::new_v4().simple()
    );
    let folder = state.environment.paths.log_dir.clone();
    let path = folder.join(&file_name);
    let write = move || -> std::io::Result<()> {
        // `FileMode.CreateNew`: never over an existing file.
        let mut file = File::create_new(&path)?;
        file.write_all(&document)?;
        drop(file);
        keep_uploads_within(&folder, MAX_STORED_BYTES);
        Ok(())
    };
    tokio::task::spawn_blocking(write)
        .await
        .map_err(|error| ApiError::Internal(error.to_string()))?
        .map_err(|error| ApiError::Internal(format!("writing {file_name}: {error}")))?;
    let response = negotiation.json(&ClientLogDocumentResponseDto { file_name })?;
    Ok(response.into_response())
}

/// Deletes the oldest uploaded logs in `folder` until they take at most
/// `limit` bytes together. Failures are logged and left.
fn keep_uploads_within(folder: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut uploads = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("upload_") || !name.ends_with(".log") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_file() {
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            uploads.push((modified, metadata.len(), entry.path()));
        }
    }
    let mut total: u64 = uploads.iter().map(|(_, size, _)| size).sum();
    uploads.sort();
    for (_, size, path) in uploads {
        if total <= limit {
            break;
        }
        match std::fs::remove_file(&path) {
            Ok(()) => total = total.saturating_sub(size),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot delete an uploaded log")
            }
        }
    }
}

/// `PathHelper.GetSafeLeafFileName`: the part after the last `/`, unless
/// that is empty, `.` or `..`.
fn safe_leaf_name(name: &str) -> Option<&str> {
    let leaf = name.rsplit('/').next()?;
    (!leaf.is_empty() && leaf != "." && leaf != "..").then_some(leaf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_uploads_go_past_the_limit() {
        let folder = tempfile::tempdir().expect("folder");
        let write = |name: &str, age: u64| {
            let path = folder.path().join(name);
            std::fs::write(&path, [0_u8; 100]).expect("written");
            let when = SystemTime::now() - std::time::Duration::from_secs(age);
            File::options()
                .write(true)
                .open(&path)
                .and_then(|file| file.set_modified(when))
                .expect("dated");
        };
        write("upload_a_1_old.log", 300);
        write("upload_a_1_mid.log", 200);
        write("upload_a_1_new.log", 100);
        write("server.log", 400);
        keep_uploads_within(folder.path(), 200);
        let mut left: Vec<String> = std::fs::read_dir(folder.path())
            .expect("listed")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            ["server.log", "upload_a_1_mid.log", "upload_a_1_new.log"]
        );
    }

    #[test]
    fn names_stay_inside_the_log_folder() {
        assert_eq!(safe_leaf_name("../../../../etc/passwd"), Some("passwd"));
        assert_eq!(safe_leaf_name("/absolute/path"), Some("path"));
        assert_eq!(
            safe_leaf_name(r"..\..\windows\system32"),
            Some(r"..\..\windows\system32")
        );
        assert_eq!(safe_leaf_name("Jellyfin Web"), Some("Jellyfin Web"));
        assert_eq!(safe_leaf_name(".."), None);
        assert_eq!(safe_leaf_name("a/.."), None);
        assert_eq!(safe_leaf_name("a/"), None);
        assert_eq!(safe_leaf_name(""), None);
    }
}
