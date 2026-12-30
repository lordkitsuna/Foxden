//! `/foxden/AuthProviders` (ADR 0063, our extension): external sign-in
//! providers, for administrators. A provider is a kind (`Ldap` or
//! `Oidc`, fixed at creation), a name, whether it is enabled (off when
//! made), the kind's settings (foxden-core `SignInSettings`) and a secret
//! that is never answered: `HasSecret` says whether one is set.

use schemars::JsonSchema;
use std::fmt;

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_auth::DEFAULT_AUTHENTICATION_PROVIDER;
use foxden_auth::DirectoryError;
use foxden_core::SignInKind;
use foxden_core::SignInSettings;
use foxden_db::Release;
use foxden_db::SignInProvider;
use foxden_db::SignInProviderSettings;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use serde_json::json;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::RequiresElevation;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::users::user_admin_routes;
use crate::users::user_checks;

/// The longest name.
const MAX_NAME: usize = 200;
/// The longest secret.
const MAX_SECRET: usize = 4096;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const SIGN_IN_PROVIDER_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/AuthProviders",
        summary: "The sign-in providers (LDAP, OpenID Connect).",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The providers.",
            foxden_openapi::schema::<Vec<ProviderDto>>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/AuthProviders",
        summary: "Adds a sign-in provider.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<ProviderBody>)),
        answers: &[AnswerDoc::json(
            200,
            "The provider.",
            foxden_openapi::schema::<ProviderDto>,
        )],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/AuthProviders/{providerId}",
        summary: "One sign-in provider.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(200, "The provider.", foxden_openapi::schema::<ProviderDto>),
            AnswerDoc::status(404, "No such provider."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/AuthProviders/{providerId}",
        summary: "Changes a sign-in provider (not its kind); turned off, its users get local passwords.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<ProviderBody>)),
        answers: &[
            AnswerDoc::json(200, "The provider.", foxden_openapi::schema::<ProviderDto>),
            AnswerDoc::status(404, "No such provider."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/AuthProviders/{providerId}",
        summary: "Removes a sign-in provider; its users get local passwords.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "Removed, with the passwords given to users who had none.",
                foxden_openapi::schema::<RemovalDto>,
            ),
            AnswerDoc::status(404, "No such provider."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/AuthProviders/{providerId}/Test",
        summary: "Tries a sign-in provider's settings.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<TestBody>)),
        answers: &[
            AnswerDoc::json(
                200,
                "What each step came to.",
                foxden_openapi::schema::<TestResult>,
            ),
            AnswerDoc::status(404, "No such provider."),
        ],
    },
];

/// The provider routes.
pub const SIGN_IN_PROVIDER_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/AuthProviders",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/AuthProviders",
        endpoint: |filter| routing::on(filter, create),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/AuthProviders/{providerId}",
        endpoint: |filter| routing::on(filter, get),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/AuthProviders/{providerId}",
        endpoint: |filter| routing::on(filter, update),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/AuthProviders/{providerId}",
        endpoint: |filter| routing::on(filter, delete),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/AuthProviders/{providerId}/Test",
        endpoint: |filter| routing::on(filter, test),
    },
];

/// A provider on the wire (never its secret).
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct ProviderDto {
    id: JfGuid,
    kind: String,
    name: String,
    enabled: bool,
    settings: Value,
    has_secret: bool,
    created_at: JfDateTime,
    /// The local passwords this change gave the provider's users who
    /// had none (a provider turned off), shown once; else left out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    given_passwords: Vec<GivenPassword>,
}

impl ProviderDto {
    fn from_provider(provider: SignInProvider) -> Self {
        Self {
            id: JfGuid::from(provider.id),
            kind: provider.kind,
            name: provider.name,
            enabled: provider.enabled,
            settings: provider.settings,
            has_secret: provider.secret.is_some(),
            created_at: JfDateTime::from(provider.created_at),
            given_passwords: Vec::new(),
        }
    }
}

/// A local password given to a user whose provider was turned off or
/// removed; the administrator passes it on (it is not stored in clear).
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct GivenPassword {
    user_id: JfGuid,
    user_name: String,
    password: String,
}

/// A removal's answer.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct RemovalDto {
    /// The local passwords given to the provider's users who had none.
    given_passwords: Vec<GivenPassword>,
}

/// A provider as posted; in an update, an absent field is kept (the
/// secret left out of `Debug`).
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct ProviderBody {
    /// Required for a new provider; an update may only repeat it.
    kind: Option<String>,
    name: Option<String>,
    /// False for a new provider when absent.
    enabled: Option<bool>,
    /// Replaced whole when given (absent fields take their defaults).
    settings: Option<Value>,
    /// Set when given; an empty one removes it.
    secret: Option<String>,
}

impl fmt::Debug for ProviderBody {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProviderBody")
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("enabled", &self.enabled)
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// `GET /foxden/AuthProviders`: every provider, oldest first.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
) -> Result<Response, ApiError> {
    let providers = state.database.sign_in_providers().list().await?;
    let mut dtos = Vec::new();
    for provider in providers {
        dtos.push(ProviderDto::from_provider(provider));
    }
    Ok(Json(dtos).into_response())
}

/// `GET /foxden/AuthProviders/{providerId}`.
async fn get(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("providerId", &provider_id)?;
    let Some(provider) = state.database.sign_in_providers().get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    Ok(Json(ProviderDto::from_provider(provider)).into_response())
}

/// `POST /foxden/AuthProviders`: a new provider, answered as stored.
async fn create(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    body: Result<JsonBody<ProviderBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("provider"))?;
    let kind = body
        .kind
        .as_deref()
        .unwrap_or_default()
        .parse::<SignInKind>();
    let kind = kind.map_err(|unknown| refused(vec![unknown.to_string()]))?;
    let settings = checked(kind, body, None)?;
    let provider = state.database.sign_in_providers().create(&settings).await?;
    Ok(Json(ProviderDto::from_provider(provider)).into_response())
}

/// `POST /foxden/AuthProviders/{providerId}`: changes the fields given.
async fn update(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    body: Result<JsonBody<ProviderBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("providerId", &provider_id)?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("provider"))?;
    let providers = state.database.sign_in_providers();
    let Some(stored) = providers.get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let Ok(kind) = stored.kind.parse::<SignInKind>() else {
        return Err(ApiError::Internal(format!(
            "provider {id} has kind {}",
            stored.kind
        )));
    };
    if body
        .kind
        .as_deref()
        .is_some_and(|asked| asked.parse::<SignInKind>() != Ok(kind))
    {
        return Err(refused(vec![
            "Kind cannot change; add a new provider.".to_owned(),
        ]));
    }
    let was_enabled = stored.enabled;
    let settings = checked(kind, body, Some(stored))?;
    // Turned off: its users sign in with a local password from now on.
    let given = if was_enabled && !settings.enabled {
        release_users(&state, id).await?
    } else {
        Vec::new()
    };
    let Some(provider) = providers.update(id, &settings).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let mut dto = ProviderDto::from_provider(provider);
    dto.given_passwords = given;
    Ok(Json(dto).into_response())
}

/// `DELETE /foxden/AuthProviders/{providerId}`; 200 with the local
/// passwords given. Its linked identities go with it; the users who
/// signed in through it sign in with a local password from now on, a
/// generated one for those who had none (the administrator passes it
/// on).
async fn delete(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("providerId", &provider_id)?;
    let providers = state.database.sign_in_providers();
    if providers.get(id).await?.is_none() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let given_passwords = release_users(&state, id).await?;
    if !providers.delete(id).await? {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    Ok(Json(RemovalDto { given_passwords }).into_response())
}

/// Gives the users whose password provider `id` keeps the local
/// password instead, generating one for those with none stored (an
/// empty local password would let anyone in); the passwords given.
async fn release_users(state: &AppState, id: Uuid) -> Result<Vec<GivenPassword>, ApiError> {
    let providers = state.database.sign_in_providers();
    let users = providers.password_users(id).await?;
    let mut given = Vec::new();
    let mut hashes = Vec::new();
    for user in &users {
        if user.has_local_password {
            hashes.push(None);
            continue;
        }
        let password = new_password();
        let hash = foxden_auth::hash_password(&password)
            .await
            .map_err(user_admin_routes::password_error)?;
        hashes.push(Some(hash));
        given.push(GivenPassword {
            user_id: JfGuid::from(user.id),
            user_name: user.username.clone(),
            password,
        });
    }
    let releases: Vec<Release<'_>> = users
        .iter()
        .zip(&hashes)
        .map(|(user, hash)| Release {
            user_id: user.id,
            password_hash: hash.as_deref(),
        })
        .collect();
    providers
        .release_users(id, DEFAULT_AUTHENTICATION_PROVIDER, &releases)
        .await?;
    if !users.is_empty() {
        tracing::info!(
            provider = %id,
            users = users.len(),
            generated = given.len(),
            "a sign-in provider's users sign in with local passwords now"
        );
    }
    Ok(given)
}

/// Letters and digits that cannot be mistaken for one another.
const PASSWORD_ALPHABET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";

/// A new password: four groups of five characters of
/// `PASSWORD_ALPHABET`, about 98 bits.
fn new_password() -> String {
    let mut bytes = [0_u8; 20];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    let mut password = String::new();
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && index % 5 == 0 {
            password.push('-');
        }
        // 256 is not a multiple of 31: the bias is under 1 in 8 per
        // character, harmless for a password the user changes.
        let at = usize::from(*byte) % PASSWORD_ALPHABET.len();
        password.push(char::from(PASSWORD_ALPHABET[at]));
    }
    password
}

/// A test's body: a name to look up, or none to check the connection.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TestBody {
    username: Option<String>,
}

/// A test's outcome.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TestResult {
    success: bool,
    /// What failed, for the administrator (empty on success).
    message: String,
    /// The entry a looked-up name found.
    entry: Option<TestEntry>,
    /// What an OpenID Connect provider publishes.
    provider: Option<TestProvider>,
}

/// An OpenID Connect provider as a test found it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TestProvider {
    issuer: String,
    key_count: usize,
    has_userinfo: bool,
}

/// A directory entry as a test found it.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct TestEntry {
    dn: String,
    subject: String,
    username: String,
    groups: Vec<String>,
}

/// `POST /foxden/AuthProviders/{providerId}/Test` (`{Username}` optional):
/// an LDAP provider, enabled or not, connects, binds its search account
/// and reads its base DN, or looks the name up. Answered 200 either way
/// (`Success`, `Message`); 404 for an unknown provider.
async fn test(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    body: Result<JsonBody<TestBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let id = user_checks::route_guid("providerId", &provider_id)?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("test"))?;
    let Some(provider) = state.database.sign_in_providers().get(id).await? else {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    };
    let result = match provider.kind.parse::<SignInKind>() {
        Ok(SignInKind::Ldap) => test_ldap(&provider, body.username.as_deref()).await,
        Ok(SignInKind::Oidc) => {
            match foxden_auth::check_oidc_provider(&state.sign_in.oidc, &provider).await {
                Ok(check) => TestResult {
                    provider: Some(TestProvider {
                        issuer: check.issuer,
                        key_count: check.key_count,
                        has_userinfo: check.has_userinfo,
                    }),
                    ..TestResult::passed()
                },
                Err(error) => TestResult::failed(error.to_string()),
            }
        }
        Err(_) => TestResult::failed("The provider's kind is unknown.".to_owned()),
    };
    Ok(Json(result).into_response())
}

/// An LDAP provider's test: the connection, or (`username`) a name
/// looked up.
async fn test_ldap(provider: &SignInProvider, username: Option<&str>) -> TestResult {
    let username = username.map(str::trim).unwrap_or_default();
    let checked = if username.is_empty() {
        foxden_auth::check_connection(provider).await.map(|()| None)
    } else {
        foxden_auth::look_up_entry(provider, username)
            .await
            .map(Some)
    };
    match checked {
        Ok(entry) => TestResult {
            entry: entry.map(|entry| TestEntry {
                dn: entry.dn,
                subject: entry.subject,
                username: entry.username,
                groups: entry.groups,
            }),
            ..TestResult::passed()
        },
        Err(DirectoryError::Refused) => {
            TestResult::failed("The directory has no one entry of that name.".to_owned())
        }
        Err(DirectoryError::Unavailable(reason)) => TestResult::failed(reason),
    }
}

impl TestResult {
    fn passed() -> Self {
        Self {
            success: true,
            message: String::new(),
            entry: None,
            provider: None,
        }
    }

    fn failed(message: String) -> Self {
        Self {
            success: false,
            message,
            entry: None,
            provider: None,
        }
    }
}

/// The provider `body` asks for (with `stored`'s values where it has
/// none), or a 400 naming what is wrong. A stored secret is kept when the
/// body gives none, unless the settings now send it elsewhere
/// ([`sends_secret_elsewhere`]): then the body must give it again (or
/// `""` to remove it), so an administrator's token cannot point a
/// provider at another host and have the server hand it the secret
/// (audit, 2026-12-25).
fn checked(
    kind: SignInKind,
    body: ProviderBody,
    stored: Option<SignInProvider>,
) -> Result<SignInProviderSettings, ApiError> {
    let mut problems = Vec::new();
    let stored_name = stored.as_ref().map(|provider| provider.name.clone());
    let name = body
        .name
        .or(stored_name)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        problems.push(format!("Name must hold 1 to {MAX_NAME} characters."));
    }
    let given = body
        .settings
        .or_else(|| stored.as_ref().map(|provider| provider.settings.clone()));
    let parsed = match SignInSettings::parse(kind, &given.unwrap_or_else(|| json!({}))) {
        Ok(settings) => Some(settings),
        Err(settings_problems) => {
            problems.extend(settings_problems);
            None
        }
    };
    let secret = match body.secret {
        Some(secret) if secret.is_empty() => None,
        Some(secret) if secret.len() > MAX_SECRET => {
            problems.push(format!("Secret is longer than {MAX_SECRET} bytes."));
            None
        }
        Some(secret) => Some(secret),
        None => {
            let kept = stored.as_ref().and_then(|provider| provider.secret.clone());
            if kept.is_some()
                && let (Some(new), Some(provider)) = (&parsed, &stored)
                && sends_secret_elsewhere(new, &provider.settings)
            {
                problems.push(secret_again(kind));
            }
            kept
        }
    };
    let settings = parsed.map_or(Value::Null, |settings| settings.to_value());
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let stored_enabled = stored.as_ref().is_some_and(|provider| provider.enabled);
    Ok(SignInProviderSettings {
        kind: kind.as_str().to_owned(),
        name,
        enabled: body.enabled.unwrap_or(stored_enabled),
        settings,
        secret,
    })
}

/// Whether `new` settings would send the provider's secret somewhere the
/// `stored` ones do not: for LDAP (the search account's password, sent
/// when binding) another `Url` (scheme, host, port) or TLS mode
/// (`StartTls`, `AllowPlaintext`); for OpenID Connect (the client secret,
/// sent to the token endpoint its discovery names) another `Issuer`.
/// Stored settings that no longer read count as elsewhere.
fn sends_secret_elsewhere(new: &SignInSettings, stored: &Value) -> bool {
    let Ok(old) = SignInSettings::parse(new.kind(), stored) else {
        return true;
    };
    match (new, &old) {
        (SignInSettings::Ldap(new), SignInSettings::Ldap(old)) => {
            // A server only (no path, user or query): case and a trailing
            // `/` do not matter.
            !new.url
                .trim_end_matches('/')
                .eq_ignore_ascii_case(old.url.trim_end_matches('/'))
                || new.start_tls != old.start_tls
                || new.allow_plaintext != old.allow_plaintext
        }
        (SignInSettings::Oidc(new), SignInSettings::Oidc(old)) => {
            new.issuer.trim_end_matches('/') != old.issuer.trim_end_matches('/')
        }
        _ => true,
    }
}

/// The problem of a save that moves a stored secret without giving it.
fn secret_again(kind: SignInKind) -> String {
    let fields = match kind {
        SignInKind::Ldap => "Url, StartTls or AllowPlaintext",
        SignInKind::Oidc => "Issuer",
    };
    format!(
        "{fields} changed: enter the secret again (it is not sent to a new address unasked), or remove it."
    )
}

/// A 400 listing `problems` under `provider`.
fn refused(problems: Vec<String>) -> ApiError {
    ApiError::Validation(vec![("provider".to_owned(), problems)])
}
