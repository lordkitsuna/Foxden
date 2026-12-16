//! `ClientLogController` (`Jellyfin.Api/Controllers/ClientLogController.cs`):
//! clients upload a log document, stored in the log folder
//! (`ClientEventLogger.WriteDocumentAsync`).

use std::fs::File;
use std::io::Write;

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
    let path = state.environment.paths.log_dir.join(&file_name);
    let write = || -> std::io::Result<()> {
        // `FileMode.CreateNew`: never over an existing file.
        let mut file = File::create_new(&path)?;
        file.write_all(&document)
    };
    write().map_err(|error| ApiError::Internal(format!("writing {}: {error}", path.display())))?;
    let response = negotiation.json(&ClientLogDocumentResponseDto { file_name })?;
    Ok(response.into_response())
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
