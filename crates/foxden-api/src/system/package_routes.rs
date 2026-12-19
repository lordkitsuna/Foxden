//! `/Packages` and `/Repositories` (Jellyfin's `PackageController`, ADR
//! 0061). Nothing installs from repositories here: the packages are the
//! plugins that registered themselves (`/foxden/Plugins`), one version
//! each, and installing one that is registered is a no-op (any other a
//! 404). The repository list is kept in the server configuration and
//! returned, but never fetched. For administrators.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ordinal_ignore_case;
use foxden_db::Plugin;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::objects::PackageInfo;
use foxden_model::generated::objects::RepositoryInfo;
use foxden_model::generated::objects::VersionInfo;
use serde::Deserialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::QueryParams;
use crate::RequiresElevation;
use crate::system::plugin_routes;
use crate::users::user_checks;

/// A repository as posted: `Enabled` true when absent, as C#'s
/// `RepositoryInfo` initializes it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PostedRepository {
    name: Option<String>,
    url: Option<String>,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

const fn enabled_by_default() -> bool {
    true
}

/// The repository the registered plugins are listed under.
const REPOSITORY_NAME: &str = "Registered plugins";

/// The `/Packages` and `/Repositories` routes.
pub const PACKAGE_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Packages",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Packages/{name}",
        endpoint: |filter| routing::on(filter, get),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Packages/Installed/{name}",
        endpoint: |filter| routing::on(filter, install),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/Packages/Installing/{packageId}",
        endpoint: |filter| routing::on(filter, cancel),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Repositories",
        endpoint: |filter| routing::on(filter, repositories),
    },
    ApiRoute {
        method: Method::POST,
        path: "/Repositories",
        endpoint: |filter| routing::on(filter, set_repositories),
    },
];

/// `plugin` as a package with its one version.
fn package(plugin: Plugin) -> PackageInfo {
    let version = VersionInfo {
        version_number: plugin.version.clone(),
        changelog: Some(plugin.changelog).filter(|changelog| !changelog.is_empty()),
        checksum: None,
        repository_name: REPOSITORY_NAME.to_owned(),
        repository_url: String::new(),
        source_url: None,
        target_abi: Some(plugin_routes::TARGET_ABI.to_owned()),
        // When it registered: enabling or saving settings is no new build.
        timestamp: Some(JfDateTime::from(plugin.registered_at).to_string()),
        version: plugin.version,
    };
    PackageInfo {
        category: plugin.category,
        description: plugin.description,
        guid: JfGuid::from(plugin.id),
        image_url: None,
        name: plugin.name,
        overview: plugin.overview,
        owner: plugin.owner,
        versions: vec![version],
    }
}

/// The packages `name` or `assembly_guid` names (the GUID wins, as
/// Jellyfin's `FilterPackages`), at `version` when given.
async fn matching(
    state: &AppState,
    name: &str,
    assembly_guid: Option<Uuid>,
    version: Option<&[u32]>,
) -> Result<Vec<PackageInfo>, ApiError> {
    let plugins = state.database.plugins().list().await?;
    let mut packages = Vec::new();
    for plugin in plugins {
        let named = match assembly_guid.filter(|guid| !guid.is_nil()) {
            Some(guid) => plugin.id == guid,
            None => ordinal_ignore_case::eq(&plugin.name, name),
        };
        let versioned = version.is_none_or(|wanted| {
            plugin_routes::version_parts(&plugin.version).is_some_and(|parts| parts == wanted)
        });
        if named && versioned {
            packages.push(package(plugin));
        }
    }
    Ok(packages)
}

/// `assemblyGuid`, if given (a 400 when malformed).
fn assembly_guid(params: &QueryParams) -> Result<Option<Uuid>, ApiError> {
    let guid: Option<JfGuid> = params.optional("assemblyGuid")?;
    Ok(guid.map(JfGuid::into_uuid))
}

/// `GET /Packages`: every registered plugin as a package, by name.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let plugins = state.database.plugins().list().await?;
    let mut packages = Vec::new();
    for plugin in plugins {
        packages.push(package(plugin));
    }
    Ok(Json(packages).into_response())
}

/// `GET /Packages/{name}` (`assemblyGuid`): the package, or a 404.
async fn get(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let guid = assembly_guid(&params)?;
    let packages = matching(&state, &name, guid, None).await?;
    let Some(found) = packages.into_iter().next() else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    Ok(Json(found).into_response())
}

/// `POST /Packages/Installed/{name}` (`assemblyGuid`, `version`,
/// `repositoryUrl`): 204 when that plugin is registered (nothing to
/// install), a 404 otherwise; a malformed version is a 400 (Jellyfin:
/// 400 or 500 by how it is malformed).
async fn install(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(name): Path<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let guid = assembly_guid(&params)?;
    let version = match params.get("version").filter(|version| !version.is_empty()) {
        Some(text) => match plugin_routes::version_parts(text) {
            Some(parts) => Some(parts),
            None => return Err(ApiError::Exception(StatusCode::BAD_REQUEST)),
        },
        None => None,
    };
    let from_elsewhere = params
        .get("repositoryUrl")
        .is_some_and(|url| !url.is_empty());
    let packages = matching(&state, &name, guid, version.as_deref()).await?;
    if from_elsewhere || packages.is_empty() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `DELETE /Packages/Installing/{packageId}`: nothing is ever being
/// installed; 204 (a 400 for a malformed id).
async fn cancel(
    _: Authorized<RequiresElevation>,
    Path(package_id): Path<String>,
) -> Result<Response, ApiError> {
    user_checks::route_guid("packageId", &package_id)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /Repositories`: the configured list, as stored.
async fn repositories(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    Ok(Json(state.config.server().plugin_repositories.clone()).into_response())
}

/// `POST /Repositories`: replaces the list (kept, never fetched); 204.
async fn set_repositories(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<Option<Vec<PostedRepository>>>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(repositories) =
        body.map_err(|rejection| rejection.for_parameter("repositoryInfos"))?;
    // `[Required]`: a `null` body is refused, not an empty list.
    let Some(repositories) = repositories else {
        let problem = "The repositoryInfos field is required.".to_owned();
        return Err(ApiError::Validation(vec![(
            "repositoryInfos".to_owned(),
            vec![problem],
        )]));
    };
    let mut config = (*state.config.server()).clone();
    let mut kept = Vec::new();
    for repository in repositories {
        kept.push(RepositoryInfo {
            enabled: repository.enabled,
            name: repository.name,
            url: repository.url,
        });
    }
    config.plugin_repositories = kept;
    state
        .config
        .save_server(config)
        .map_err(|error| ApiError::Internal(format!("saving the configuration: {error}")))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}
