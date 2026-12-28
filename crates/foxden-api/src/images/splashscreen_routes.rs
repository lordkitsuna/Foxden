//! `ImageController`'s splashscreen: an administrator's upload
//! (`<data>/data/splashscreen-upload.<ext>`, Jellyfin's `DataPath`,
//! which backups hold; recorded in the branding options), else
//! `<data>/splashscreen.png`, drawn from library posters after each full
//! scan (`tasks::splashscreen_task`). Only the upload's file name is
//! taken from the recorded location, so a location written into the file
//! by hand or by a restore names no other file to serve or delete.
//! Uploads made before 2026-12-27 were kept in `<data>`, outside the
//! backups; `move_old_splashscreen_upload` moves such a file at start.

use std::fs;
use std::io;
use std::path::Path;
use std::path::PathBuf;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::Method;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use chrono::DateTime;
use chrono::Utc;
use foxden_core::ServerPaths;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ConfigStore;
use crate::Negotiation;
use crate::QueryParams;
use crate::RequestAuth;
use crate::RequiresElevation;
use crate::images::image_request::ImageRequest;
use crate::images::image_routes;
use crate::images::image_routes::ImageCallRef;
use crate::images::image_routes::LocalCopy;
use crate::images::image_upload;
use crate::users::user_checks;

/// The splashscreen routes.
pub const SPLASHSCREEN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, get_splashscreen),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, upload_splashscreen),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Branding/Splashscreen",
        endpoint: |filter| routing::on(filter, delete_splashscreen),
    },
];

/// `GET /Branding/Splashscreen` (`GetSplashscreen`): only when enabled,
/// or for administrators; `tag` and `format` count, at quality 90.
async fn get_splashscreen(
    State(state): State<AppState>,
    auth: RequestAuth,
    headers: HeaderMap,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let branding = state.config.branding();
    let is_admin = auth.principal().is_some_and(user_checks::is_admin);
    if !branding.splashscreen_enabled && !is_admin {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let uploaded = uploaded_splashscreen(
        &upload_folder(&state.environment.paths),
        branding.splashscreen_location.as_deref(),
    );
    let path = match uploaded {
        Some(path) => path,
        None => {
            let drawn = state.environment.paths.data_dir.join("splashscreen.png");
            if !drawn.is_file() {
                return Err(ApiError::Status(StatusCode::NOT_FOUND));
            }
            drawn
        }
    };
    let request = ImageRequest {
        tag: params.get("tag").map(str::to_owned),
        format: params.optional_enum("format"),
        quality: Some(90),
        ..ImageRequest::default()
    };
    let call = ImageCallRef {
        headers: &headers,
        params: &params,
        request: &request,
        dlna_headers: false,
    };
    // Jellyfin gives the file no date (so a tagged request always got
    // 304); its write time is used instead (ADR 0012).
    let modified = fs::metadata(&path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .map(DateTime::<Utc>::from);
    let copy = LocalCopy { path, size: None };
    image_routes::send_image(&state, &call, copy, modified).await
}

/// `POST /Branding/Splashscreen` (`UploadCustomSplashscreen`).
async fn upload_splashscreen(
    _authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let text = "Incorrect ContentType.";
    if image_upload::image_extension(content_type).is_none() {
        return user_checks::status_text(&negotiation, StatusCode::BAD_REQUEST, text);
    }
    let bytes = image_upload::decode_base64(&body)?;
    // The extension follows the bytes, which must be a raster image (the
    // GET serves it to anyone).
    let Some(extension) = image_upload::raster_extension(&bytes) else {
        return user_checks::status_text(&negotiation, StatusCode::BAD_REQUEST, text);
    };
    let folder = upload_folder(&state.environment.paths);
    let path = folder.join(format!("{UPLOAD_STEM}{extension}"));
    image_upload::write_image(&folder, &path, bytes).await?;
    let mut branding = (*state.config.branding()).clone();
    let earlier = uploaded_splashscreen(&folder, branding.splashscreen_location.as_deref());
    if let Some(earlier) = earlier.filter(|earlier| *earlier != path) {
        // An upload of another type.
        let _ = tokio::fs::remove_file(&earlier).await;
    }
    branding.splashscreen_location = Some(path.to_string_lossy().into_owned());
    state
        .config
        .save_branding(branding)
        .map_err(|error| ApiError::Internal(error.to_string()))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Branding/Splashscreen` (`DeleteCustomSplashscreen`): the
/// upload's file goes and the setting is cleared.
async fn delete_splashscreen(
    _authorized: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let mut branding = (*state.config.branding()).clone();
    let uploaded = uploaded_splashscreen(
        &upload_folder(&state.environment.paths),
        branding.splashscreen_location.as_deref(),
    );
    if let Some(path) = uploaded {
        if let Err(error) = tokio::fs::remove_file(&path).await {
            tracing::warn!(file = %path.display(), %error, "cannot delete the splashscreen");
        }
        branding.splashscreen_location = None;
        state
            .config
            .save_branding(branding)
            .map_err(|error| ApiError::Internal(error.to_string()))?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The upload's file name, without its extension.
const UPLOAD_STEM: &str = "splashscreen-upload";

/// Where uploads are kept: the internal data folder, which backups hold
/// (`Data/`), as Jellyfin keeps them in its `DataPath`.
fn upload_folder(paths: &ServerPaths) -> PathBuf {
    paths.internal_data_dir()
}

/// At start, before anything serves: moves an upload kept in the
/// program data folder (where uploads went before 2026-12-27, outside
/// what a backup holds) into the internal data folder, and records its
/// new place. An upload already there wins and the old file is left
/// alone; a failure is logged and leaves the old file where it is.
pub fn move_old_splashscreen_upload(paths: &ServerPaths, config: &ConfigStore) {
    let mut branding = (*config.branding()).clone();
    let location = branding.splashscreen_location.as_deref();
    let folder = upload_folder(paths);
    let Some(old) = uploaded_splashscreen(&paths.data_dir, location) else {
        return;
    };
    if uploaded_splashscreen(&folder, location).is_some() {
        return;
    }
    let new = match move_file(&old, &folder) {
        Ok(new) => new,
        Err(error) => {
            tracing::warn!(file = %old.display(), %error, "cannot move the uploaded splash screen into the data folder; backups leave it out");
            return;
        }
    };
    tracing::info!(from = %old.display(), to = %new.display(), "moved the uploaded splash screen");
    branding.splashscreen_location = Some(new.to_string_lossy().into_owned());
    // Only the file name counts, so the upload is found even unrecorded.
    if let Err(error) = config.save_branding(branding) {
        tracing::warn!(%error, "cannot record the splash screen's new place");
    }
}

/// Moves `file` into `folder` under its own name: a rename, else (another
/// file system) a copy through a temporary file, then the old one goes.
fn move_file(file: &Path, folder: &Path) -> io::Result<PathBuf> {
    let name = file
        .file_name()
        .ok_or_else(|| io::Error::other("the file has no name"))?;
    let target = folder.join(name);
    fs::create_dir_all(folder)?;
    if fs::rename(file, &target).is_err() {
        let temporary = foxden_core::temporary_file::beside(&target);
        fs::copy(file, &temporary)?;
        fs::rename(&temporary, &target)?;
        fs::remove_file(file)?;
    }
    Ok(target)
}

/// The administrator's upload that `location` records:
/// `<folder>/splashscreen-upload.<ext>`, a plain file (no link). Only the
/// file name is taken from `location`, so a location pointing elsewhere
/// (set by hand or restored) never names another file (audit 2026-12-25).
fn uploaded_splashscreen(folder: &Path, location: Option<&str>) -> Option<PathBuf> {
    let name = Path::new(location?.trim()).file_name()?;
    if Path::new(name).file_stem()? != UPLOAD_STEM {
        return None;
    }
    let path = folder.join(name);
    fs::symlink_metadata(&path)
        .is_ok_and(|metadata| metadata.is_file())
        .then_some(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_the_upload_in_the_data_folder_counts() {
        let data = tempfile::tempdir().expect("a folder");
        let elsewhere = tempfile::tempdir().expect("a folder");
        let upload = data.path().join("splashscreen-upload.png");
        std::fs::write(&upload, b"png").expect("writes");
        std::fs::write(data.path().join("secret.png"), b"png").expect("writes");
        let other = elsewhere.path().join("splashscreen-upload.png");
        std::fs::write(&other, b"png").expect("writes");
        let found = |location: &str| super::uploaded_splashscreen(data.path(), Some(location));
        assert_eq!(found(&upload.to_string_lossy()), Some(upload.clone()));
        assert_eq!(
            found(&other.to_string_lossy()),
            Some(upload.clone()),
            "only the file name is taken: the data folder's upload"
        );
        assert_eq!(
            found(&data.path().join("secret.png").to_string_lossy()),
            None
        );
        assert_eq!(found("/etc/passwd"), None);
        assert_eq!(found(""), None);
        assert_eq!(super::uploaded_splashscreen(data.path(), None), None);
        #[cfg(unix)]
        {
            std::fs::remove_file(&upload).expect("removes");
            std::os::unix::fs::symlink(&other, &upload).expect("links");
            assert_eq!(found(&upload.to_string_lossy()), None, "no link");
        }
    }

    #[test]
    fn an_upload_in_the_old_place_moves_into_the_backed_up_folder_once() {
        use std::fs;

        use foxden_core::ServerPaths;

        use crate::ConfigStore;

        let root = tempfile::tempdir().expect("a folder");
        let paths = ServerPaths::new(root.path(), None, None, None, root.path());
        paths.create_dirs().expect("folders");
        let config = ConfigStore::open(&paths.config_dir).expect("a configuration");
        let old = paths.data_dir.join("splashscreen-upload.png");
        fs::write(&old, b"png").expect("writes");
        let mut branding = (*config.branding()).clone();
        branding.splashscreen_location = Some(old.to_string_lossy().into_owned());
        config.save_branding(branding).expect("saves");

        super::move_old_splashscreen_upload(&paths, &config);
        let new = paths.internal_data_dir().join("splashscreen-upload.png");
        assert!(!old.exists(), "moved away");
        assert_eq!(fs::read(&new).expect("moved here"), b"png");
        assert_eq!(
            config.branding().splashscreen_location.as_deref(),
            Some(&*new.to_string_lossy()),
            "the new place is recorded"
        );

        super::move_old_splashscreen_upload(&paths, &config);
        assert!(new.is_file(), "nothing to move the second time");
        fs::write(&old, b"older").expect("writes");
        super::move_old_splashscreen_upload(&paths, &config);
        assert_eq!(fs::read(&new).expect("kept"), b"png", "the new place wins");
        assert!(old.is_file(), "the old file is left alone");

        let drawn_only = tempfile::tempdir().expect("a folder");
        let paths = ServerPaths::new(drawn_only.path(), None, None, None, drawn_only.path());
        paths.create_dirs().expect("folders");
        let config = ConfigStore::open(&paths.config_dir).expect("a configuration");
        super::move_old_splashscreen_upload(&paths, &config);
        assert_eq!(
            config.branding().splashscreen_location,
            None,
            "no upload, nothing recorded"
        );
    }
}
