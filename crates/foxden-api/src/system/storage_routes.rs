//! `/foxden/System/Storage`: where the server keeps what it makes beyond
//! Jellyfin's paths (`storage.toml`, ADR 0071): the trickplay folder.
//! Saved settings apply from the server's next start.

use std::path::Component;
use std::path::Path;

use axum::Json;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ServerPaths;
use foxden_library::folder_overlap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::StorageOptions;
use crate::config::named_configuration;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::library::media_folders;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const STORAGE_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/System/Storage",
        summary: "Where the server keeps trickplay sets: the saved setting and the folder in use.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The settings.",
            foxden_openapi::schema::<StorageSettingsDto>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/System/Storage",
        summary: "Sets where the server keeps trickplay sets from its next start; the sets \
                  move there then.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<StorageSettingsDto>)),
        answers: &[
            AnswerDoc::status(204, "Saved."),
            AnswerDoc::status(
                400,
                "The folder is not an absolute path or has . or .. parts; overlaps a library's \
                 folder, the cache, transcode, log, configuration or web folder; or holds \
                 the data folder.",
            ),
        ],
    },
];

/// The routes.
pub const STORAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/System/Storage",
        endpoint: |filter| routing::on(filter, settings),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/System/Storage",
        endpoint: |filter| routing::on(filter, save_settings),
    },
];

/// The settings on the wire.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
pub struct StorageSettingsDto {
    /// The folder trickplay sets are kept in from the next start: an
    /// absolute path outside the libraries' folders, or empty for
    /// `trickplay` in the server's data folder.
    pub trickplay_path: String,
    /// The folder they are kept in now (ignored when posted).
    pub trickplay_path_in_use: String,
}

/// `GET /foxden/System/Storage`.
async fn settings(_: Authorized<RequiresElevation>, State(state): State<AppState>) -> Response {
    Json(StorageSettingsDto {
        trickplay_path: state.config.storage().trickplay_path.clone(),
        trickplay_path_in_use: state
            .environment
            .paths
            .trickplay
            .root()
            .display()
            .to_string(),
    })
    .into_response()
}

/// `POST /foxden/System/Storage` (204), used from the next start.
async fn save_settings(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<StorageSettingsDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(settings) = body.map_err(|rejection| rejection.for_parameter("settings"))?;
    let trickplay_path = settings.trickplay_path.trim().to_owned();
    let locations = media_folders::locations(&state).await?;
    let server = ServerFolders {
        paths: &state.environment.paths,
        transcodes: &state.transcode_folder(),
    };
    let problems = folder_problems(&trickplay_path, &locations, &server);
    if !problems.is_empty() {
        return Err(ApiError::Validation(vec![(
            "TrickplayPath".to_owned(),
            problems,
        )]));
    }
    state
        .config
        .save_storage(StorageOptions { trickplay_path })
        .map_err(named_configuration::save_error)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The server's own folders a trickplay folder is checked against.
struct ServerFolders<'a> {
    paths: &'a ServerPaths,
    /// The transcode folder in use (`AppState::transcode_folder`).
    transcodes: &'a Path,
}

/// Why `path` cannot be the trickplay folder (none for empty, the
/// default): it must be absolute and plain, and apart from every media
/// folder in `locations`, which belong to the *arr manager (ADR 0070),
/// also with links resolved (`folder_overlap::overlaps`). It must also
/// be apart from the server's folders that are cleaned or swept (cache,
/// transcodes, logs: their cleanups would delete the sets), the
/// configuration and web folders, and hold none of the data folders (a
/// backup would take them in as trickplay sets); a folder of its own
/// inside the program data folder, like the default, is fine.
fn folder_problems(path: &str, locations: &[String], server: &ServerFolders<'_>) -> Vec<String> {
    if path.is_empty() {
        return Vec::new();
    }
    let folder = Path::new(path);
    if !folder.is_absolute() {
        return vec!["The folder must be an absolute path.".to_owned()];
    }
    if folder
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return vec!["The folder must not contain . or .. parts.".to_owned()];
    }
    let mut problems = Vec::new();
    for location in locations {
        if folder_overlap::overlaps(folder, Path::new(location)) {
            problems.push(format!(
                "The folder overlaps the library folder {location}, which the server only reads."
            ));
        }
    }
    let paths = server.paths;
    let apart = [
        paths.cache_dir.as_path(),
        server.transcodes,
        paths.log_dir.as_path(),
        paths.config_dir.as_path(),
        paths.web_dir.as_path(),
    ];
    for server_folder in apart {
        if folder_overlap::overlaps(folder, server_folder) {
            problems.push(format!(
                "The folder overlaps the server folder {}, which is cleaned or kept for other files.",
                server_folder.display()
            ));
        }
    }
    let internal_data = paths.internal_data_dir();
    for data_folder in [paths.data_dir.as_path(), internal_data.as_path()] {
        if folder_overlap::is_within(data_folder, folder) {
            problems.push(format!(
                "The folder holds the server folder {}.",
                data_folder.display()
            ));
        }
    }
    problems
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn server_paths() -> ServerPaths {
        ServerPaths::new(
            Path::new("/var/lib/foxden"),
            None,
            None,
            None,
            Path::new("/usr/share/foxden/web"),
        )
    }

    #[test]
    fn folders_must_be_absolute_plain_and_apart_from_the_media() {
        let paths = server_paths();
        let transcodes = paths.transcode_dir();
        let server = ServerFolders {
            paths: &paths,
            transcodes: &transcodes,
        };
        let media = ["/srv/media/movies".to_owned()];
        assert!(
            folder_problems("", &media, &server).is_empty(),
            "the default"
        );
        assert!(
            folder_problems("/srv/trickplay", &media, &server).is_empty(),
            "a folder of its own"
        );
        assert!(
            folder_problems("/srv/media/movies-trickplay", &media, &server).is_empty(),
            "a neighbour is apart"
        );
        for refused in [
            "trickplay",
            "/srv/../etc",
            "/srv/media/movies/.trickplay",
            "/srv/media",
        ] {
            assert_eq!(
                folder_problems(refused, &media, &server).len(),
                1,
                "{refused} is refused"
            );
        }
    }

    #[test]
    fn folders_the_server_cleans_or_backs_up_are_refused() {
        let paths = server_paths();
        let transcodes = PathBuf::from("/srv/transcodes");
        let server = ServerFolders {
            paths: &paths,
            transcodes: &transcodes,
        };
        for allowed in ["/var/lib/foxden/trickplay", "/var/lib/foxden/data/sets"] {
            assert!(
                folder_problems(allowed, &[], &server).is_empty(),
                "{allowed} is a folder of its own"
            );
        }
        for refused in [
            "/var/lib/foxden/cache/trickplay",
            "/var/lib/foxden/log/trickplay",
            "/var/lib/foxden/config/trickplay",
            "/srv/transcodes/trickplay",
            "/usr/share/foxden/web/trickplay",
            "/var/lib/foxden/data",
            "/var/lib/foxden",
            "/var/lib",
        ] {
            assert!(
                !folder_problems(refused, &[], &server).is_empty(),
                "{refused} is refused"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_into_the_media_are_refused() {
        let root = tempfile::tempdir().expect("temp dir");
        let media = root.path().join("media");
        std::fs::create_dir_all(media.join("Show")).expect("folders");
        let link = root.path().join("link");
        std::os::unix::fs::symlink(media.join("Show"), &link).expect("a link");
        let locations = [media.to_string_lossy().into_owned()];
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let paths = server_paths();
        let transcodes = paths.transcode_dir();
        let server = ServerFolders {
            paths: &paths,
            transcodes: &transcodes,
        };
        assert_eq!(
            folder_problems(&text(&link.join("trickplay")), &locations, &server).len(),
            1,
            "a folder below a link into a library"
        );
        assert!(
            folder_problems(&text(&root.path().join("trickplay")), &locations, &server).is_empty(),
            "a folder of its own"
        );
    }
}
