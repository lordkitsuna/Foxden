//! `/foxden/Users/{userId}/Identities` (ADR 0063, our extension): an
//! administrator links a user to an identity at a sign-in provider, or
//! unlinks it. Linking makes the provider the user's
//! `AuthenticationProviderId`; unlinking gives them their local password
//! back (which they then need).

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
use foxden_db::SignInProvider;
use foxden_db::Unlinking;
use foxden_db::UserIdentity;
use foxden_db::UserLinking;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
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
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::users::user_admin_routes;
use crate::users::user_checks;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const USER_IDENTITY_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Identities",
        summary: "A user's linked sign-in accounts.",
        access: Access::Administrator,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "The accounts.",
                foxden_openapi::schema::<Vec<IdentityDto>>,
            ),
            AnswerDoc::status(404, "No such user."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Identities",
        summary: "Links a user to an account of a sign-in provider.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<LinkBody>)),
        answers: &[
            AnswerDoc::json(200, "The link.", foxden_openapi::schema::<IdentityDto>),
            AnswerDoc::status(
                400,
                "No such provider, or no one person named: give Username (LDAP) or Subject (with the reason).",
            ),
            AnswerDoc::status(404, "No such user."),
            AnswerDoc::status(
                409,
                "The account is linked to another user, or the user to another account there.",
            ),
            AnswerDoc::status(502, "The provider cannot be reached."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Identities/{providerId}",
        summary: "Unlinks a user from a sign-in provider.",
        access: Access::Administrator,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<UnlinkBody>)),
        answers: &[
            AnswerDoc::status(204, "Unlinked."),
            AnswerDoc::status(400, "No NewPw (with the reason)."),
            AnswerDoc::status(404, "Not linked."),
        ],
    },
];

/// The identity routes.
pub const USER_IDENTITY_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Users/{userId}/Identities",
        endpoint: |filter| routing::on(filter, list),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/Identities",
        endpoint: |filter| routing::on(filter, link),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/Users/{userId}/Identities/{providerId}",
        endpoint: |filter| routing::on(filter, unlink),
    },
];

/// A linked identity on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct IdentityDto {
    provider_id: JfGuid,
    provider_name: String,
    /// The provider's permanent id for the person.
    subject: String,
    linked_at: JfDateTime,
}

/// A link to make: the person by their name at the directory (LDAP), or
/// by their subject (any provider).
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LinkBody {
    provider_id: JfGuid,
    username: Option<String>,
    subject: Option<String>,
}

/// `GET /foxden/Users/{userId}/Identities`: the user's identities, in the
/// providers' order.
async fn list(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    if user_checks::find_user(&state, user_id).await?.is_none() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let providers = state.database.sign_in_providers();
    let mut dtos = Vec::new();
    for identity in providers.identities_of(user_id).await? {
        dtos.push(identity_dto(identity));
    }
    Ok(Json(dtos).into_response())
}

/// `POST /foxden/Users/{userId}/Identities`: links the identity (a directory
/// name is looked up as the provider's search account sees it). 400 for
/// a provider or person not found, 409 when the identity or the user is
/// linked already, 502 when the directory cannot be asked.
async fn link(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path(user_id): Path<String>,
    body: Result<JsonBody<LinkBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("identity"))?;
    if user_checks::find_user(&state, user_id).await?.is_none() {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let providers = state.database.sign_in_providers();
    let Some(provider) = providers.get(body.provider_id.into_uuid()).await? else {
        return Err(refused("No such provider."));
    };
    let subject = subject(&provider, &body).await?;
    let reference = foxden_auth::authentication_provider_id(provider.id);
    match providers
        .link_user(provider.id, &subject, user_id, &reference)
        .await?
    {
        UserLinking::Linked => {}
        UserLinking::SubjectLinked | UserLinking::UserLinked => {
            return Err(ApiError::Status(StatusCode::CONFLICT));
        }
    }
    tracing::info!(provider = %provider.name, %user_id, %subject, "an administrator linked a user");
    let identity = providers
        .identities_of(user_id)
        .await?
        .into_iter()
        .find(|identity| identity.provider_id == provider.id)
        .ok_or_else(|| ApiError::Internal(format!("the link of {user_id} is gone")))?;
    Ok(Json(identity_dto(identity)).into_response())
}

/// `DELETE /foxden/Users/{userId}/Identities/{providerId}`, body `{NewPw}`:
/// unlinks, and a user who signed in through the provider (linked or not:
/// a deleted provider's users too) gets `NewPw` as their local password,
/// never none. 204, 400 for a blank password, 404 when neither applies.
async fn unlink(
    _: Authorized<RequiresElevation>,
    State(state): State<AppState>,
    Path((user_id, provider_id)): Path<(String, String)>,
    body: Result<JsonBody<UnlinkBody>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id = user_checks::route_guid("userId", &user_id)?;
    let provider_id = user_checks::route_guid("providerId", &provider_id)?;
    let JsonBody(body) = body.map_err(|rejection| rejection.for_parameter("unlink"))?;
    let password = body.new_pw.unwrap_or_default();
    if password.trim().is_empty() {
        return Err(refused("NewPw: the user's local password from now on."));
    }
    let password_hash = foxden_auth::hash_password(&password)
        .await
        .map_err(user_admin_routes::password_error)?;
    let unlinking = Unlinking {
        provider_id,
        user_id,
        default_provider: DEFAULT_AUTHENTICATION_PROVIDER,
        password_hash: &password_hash,
    };
    if !state
        .database
        .sign_in_providers()
        .unlink_user(&unlinking)
        .await?
    {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    tracing::info!(%provider_id, %user_id, "an administrator unlinked a user");
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// An unlink's body.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct UnlinkBody {
    new_pw: Option<String>,
}

/// The subject `body` names at `provider`: given, or the directory's
/// for the name.
async fn subject(provider: &SignInProvider, body: &LinkBody) -> Result<String, ApiError> {
    let subject = body.subject.as_deref().map(str::trim).unwrap_or_default();
    let username = body.username.as_deref().map(str::trim).unwrap_or_default();
    match (subject.is_empty(), username.is_empty()) {
        (false, true) => return Ok(subject.to_owned()),
        (true, false) => {}
        _ => return Err(refused("Give either Username or Subject.")),
    }
    if provider.kind.parse::<SignInKind>() != Ok(SignInKind::Ldap) {
        return Err(refused(
            "Only an LDAP provider looks names up; give Subject.",
        ));
    }
    match foxden_auth::look_up_entry(provider, username).await {
        Ok(entry) => Ok(entry.subject),
        Err(DirectoryError::Refused) => {
            Err(refused("The directory has no one entry of that name."))
        }
        Err(DirectoryError::Unavailable(reason)) => {
            tracing::error!(provider = %provider.name, %reason, "looking a name up");
            Err(ApiError::Exception(StatusCode::BAD_GATEWAY))
        }
    }
}

fn identity_dto(identity: UserIdentity) -> IdentityDto {
    IdentityDto {
        provider_id: JfGuid::from(identity.provider_id),
        provider_name: identity.provider_name,
        subject: identity.subject,
        linked_at: JfDateTime::from(identity.linked_at),
    }
}

fn refused(problem: &str) -> ApiError {
    ApiError::Validation(vec![("identity".to_owned(), vec![problem.to_owned()])])
}
