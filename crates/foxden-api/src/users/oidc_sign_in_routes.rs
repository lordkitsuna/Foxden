//! `/foxden/SignIn` (ADR 0063, our extension): signing in through OpenID
//! Connect providers, for web clients, all anonymous.
//!
//! 1. `GET /foxden/SignIn/Providers`: the enabled OIDC providers (buttons).
//! 2. `POST /foxden/SignIn/Oidc/{providerId}/Start` with `ReturnTo` (given
//!    back at the end, for the client to check before following): the
//!    provider's address `Url`, and `Binding`, a secret the client keeps
//!    for the browser (an `HttpOnly` cookie) so the sign-in ends only
//!    there. The provider comes back to the provider's configured
//!    `RedirectUri` (never an address from the request).
//! 3. `POST /foxden/SignIn/Oidc/Finish` with the callback's `State`, `Code`
//!    and `Iss`, and the `Binding`: the session, as `AuthenticateByName`
//!    answers it (the authorization header names the client), with
//!    `ReturnTo`.

use schemars::JsonSchema;
use schemars::Schema;
use schemars::SchemaGenerator;
use std::net::IpAddr;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing;
use chrono::Local;
use chrono::Utc;
use foxden_auth::LoginContext;
use foxden_auth::LoginError;
use foxden_auth::OidcCallback;
use foxden_auth::OidcError;
use foxden_auth::OidcOutcome;
use foxden_auth::OidcPurpose;
use foxden_auth::OidcSignInError;
use foxden_core::SignInKind;
use foxden_db::OwnUnlinking;
use foxden_db::UserDetails;
use foxden_model::JfDateTime;
use foxden_model::JfGuid;
use foxden_model::generated::objects::AuthenticationResult;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::ClientOrigin;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::RequestAuth;
use crate::events::activity_entries::UserChange;
use crate::events::activity_log;
use crate::http::foxden_openapi;
use crate::http::foxden_openapi::Access;
use crate::http::foxden_openapi::AnswerDoc;
use crate::http::foxden_openapi::BodyDoc;
use crate::http::foxden_openapi::FoxdenDoc;
use crate::users::client_fields;
use crate::users::client_fields::ClientFields;
use crate::users::user_checks;
use crate::users::user_checks::FailedLogin;

/// The longest `ReturnTo` kept for a sign-in.
const MAX_RETURN_TO: usize = 2048;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const OIDC_SIGN_IN_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/SignIn/Providers",
        summary: "The OpenID Connect providers to offer on the sign-in page.",
        access: Access::Anonymous,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The providers.",
            foxden_openapi::schema::<Vec<ProviderButton>>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/{providerId}/Start",
        summary: "Starts signing in with an OpenID Connect provider.",
        access: Access::Anonymous,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<StartRequest>)),
        answers: &[
            AnswerDoc::json(
                200,
                "Where to send the browser.",
                foxden_openapi::schema::<StartAnswer>,
            ),
            AnswerDoc::status(404, "No such provider, or it is switched off."),
            AnswerDoc::status(502, "The provider cannot be reached."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/{providerId}/Link",
        summary: "Starts linking the signed-in user to an OpenID Connect account.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<LinkRequest>)),
        answers: &[
            AnswerDoc::json(
                200,
                "Where to send the browser.",
                foxden_openapi::schema::<StartAnswer>,
            ),
            AnswerDoc::status(
                403,
                "The password is wrong, or the user has none of their own to give.",
            ),
            AnswerDoc::status(404, "No such provider, or it is switched off."),
            AnswerDoc::status(502, "The provider cannot be reached."),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: "/foxden/SignIn/Oidc/{providerId}/Link",
        summary: "Unlinks the signed-in user from an OpenID Connect account.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Unlinked."),
            AnswerDoc::status(404, "Not linked."),
            AnswerDoc::status(409, "The only way to sign in: set a password first."),
        ],
    },
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/SignIn/Identities",
        summary: "The signed-in user's linked accounts.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[AnswerDoc::json(
            200,
            "The accounts.",
            foxden_openapi::schema::<Vec<OwnIdentity>>,
        )],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/Finish",
        summary: "Finishes an OpenID Connect sign-in or link, with what the provider sent back.",
        access: Access::Anonymous,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<FinishRequest>)),
        answers: &[
            AnswerDoc::json(
                200,
                "Signed in (Jellyfin's AuthenticationResult and more), or linked.",
                finish_answer_schema,
            ),
            AnswerDoc::status(
                401,
                "The provider refused, or no user is linked to the account and none was made.",
            ),
            AnswerDoc::status(
                403,
                "A link started by another user, or the user may not sign in (disabled, remote access, access schedule).",
            ),
            AnswerDoc::status(404, "No such provider, or it is switched off."),
            AnswerDoc::status(
                409,
                "A link refused: the account is linked to another user, or the user to another account there.",
            ),
            AnswerDoc::status(502, "The provider cannot be reached."),
        ],
    },
];

/// The OpenID Connect sign-in routes.
pub const OIDC_SIGN_IN_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/SignIn/Providers",
        endpoint: |filter| routing::on(filter, providers),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/{providerId}/Start",
        endpoint: |filter| routing::on(filter, start),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/{providerId}/Link",
        endpoint: |filter| routing::on(filter, start_link),
    },
    ApiRoute {
        method: Method::DELETE,
        path: "/foxden/SignIn/Oidc/{providerId}/Link",
        endpoint: |filter| routing::on(filter, unlink),
    },
    ApiRoute {
        method: Method::GET,
        path: "/foxden/SignIn/Identities",
        endpoint: |filter| routing::on(filter, identities),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/SignIn/Oidc/Finish",
        endpoint: |filter| routing::on(filter, finish),
    },
];

/// A provider to offer a button for.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct ProviderButton {
    id: JfGuid,
    name: String,
}

/// `GET /foxden/SignIn/Providers`: the enabled OpenID Connect providers,
/// oldest first.
async fn providers(
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let mut buttons = Vec::new();
    for provider in state.database.sign_in_providers().list().await? {
        if provider.enabled && provider.kind.parse::<SignInKind>() == Ok(SignInKind::Oidc) {
            buttons.push(ProviderButton {
                id: JfGuid::from(provider.id),
                name: provider.name,
            });
        }
    }
    negotiation.json(&buttons)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct StartRequest {
    #[serde(default)]
    return_to: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LinkRequest {
    #[serde(default)]
    return_to: String,
    /// The caller's current password: a session token alone must not
    /// add a lasting way into the account.
    #[serde(default)]
    password: String,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct StartAnswer {
    url: String,
    binding: String,
}

/// `POST /foxden/SignIn/Oidc/{providerId}/Start`: 404 for no enabled OIDC
/// provider of that id, 400 for a `ReturnTo` too long, 429 for an
/// address the login throttle holds back, 502 when the provider cannot
/// be reached.
async fn start(
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<StartRequest>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let begin = Begin {
        provider_id: &provider_id,
        origin: &origin,
        purpose: OidcPurpose::SignIn,
        return_to: &request.return_to,
    };
    negotiation.json(&begin_sign_in(&state, begin).await?)
}

/// `POST /foxden/SignIn/Oidc/{providerId}/Link` (signed in): as `Start`, for
/// linking the caller's account to the person they sign in as there.
/// `Password` must be the caller's current password (checked as a
/// sign-in is, throttled and logged): 403 otherwise. A user who signs in
/// through an OpenID Connect provider has no password of their own to
/// give: 403 with [`NO_PASSWORD_TO_GIVE`] before any password check, not
/// counted as a failed sign-in (an administrator links those).
async fn start_link(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<LinkRequest>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let user_id =
        signed_in_user(&authorized.auth).ok_or(ApiError::Status(StatusCode::UNAUTHORIZED))?;
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let Some(user) = state.database.users().details(&[user_id]).await?.pop() else {
        return Err(ApiError::Status(StatusCode::UNAUTHORIZED));
    };
    if foxden_auth::signs_in_through_oidc(&state.database, &user).await? {
        return user_checks::status_text(&negotiation, StatusCode::FORBIDDEN, NO_PASSWORD_TO_GIVE);
    }
    check_own_password(&state, &origin, &user, &request.password).await?;
    let begin = Begin {
        provider_id: &provider_id,
        origin: &origin,
        purpose: OidcPurpose::Link(user_id),
        return_to: &request.return_to,
    };
    negotiation.json(&begin_sign_in(&state, begin).await?)
}

/// The link route's answer for a user who signs in through an OpenID
/// Connect provider.
const NO_PASSWORD_TO_GIVE: &str = "This user signs in through an OpenID Connect provider and has no password to confirm a link with. An administrator can link another provider.";

/// Whether `password` is `user`'s current password, counted as a
/// sign-in by the login throttle and logged when wrong.
async fn check_own_password(
    state: &AppState,
    origin: &ClientOrigin,
    user: &UserDetails,
    password: &str,
) -> Result<(), ApiError> {
    let address = origin.remote_ip.to_canonical();
    let attempt = user_checks::begin_login_attempt(state, address, Some(&user.username))?;
    let context = LoginContext {
        is_local: state.is_in_local_network(address),
        now: Utc::now(),
        local_now: Local::now().naive_local(),
        new_session: false,
    };
    let result =
        foxden_auth::authenticate_by_name(&state.database, &user.username, password, context).await;
    user_checks::record_login_result(attempt, &result);
    match result {
        Ok(_) => Ok(()),
        Err(error @ (LoginError::InvalidCredentials | LoginError::LockedOut { .. })) => {
            user_checks::log_failed_login(state, &error, FailedLogin::PasswordCheck).await;
            Err(ApiError::Status(StatusCode::FORBIDDEN))
        }
        Err(error) => Err(user_checks::login_error(error)),
    }
}

/// A sign-in to begin, from a route.
struct Begin<'a> {
    provider_id: &'a str,
    origin: &'a ClientOrigin,
    purpose: OidcPurpose,
    return_to: &'a str,
}

async fn begin_sign_in(state: &AppState, begin: Begin<'_>) -> Result<StartAnswer, ApiError> {
    let provider_id = user_checks::route_guid("providerId", begin.provider_id)?;
    let remote_ip = begin.origin.remote_ip.to_canonical();
    user_checks::check_login_throttle(state, remote_ip)?;
    if begin.return_to.len() > MAX_RETURN_TO {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    }
    let started = foxden_auth::start_oidc_sign_in(
        &state.database,
        &state.sign_in.oidc,
        provider_id,
        remote_ip,
        begin.purpose,
        begin.return_to,
    )
    .await
    .map_err(sign_in_error)?;
    Ok(StartAnswer {
        url: started.url,
        binding: started.binding,
    })
}

/// `DELETE /foxden/SignIn/Oidc/{providerId}/Link` (signed in): the caller's
/// link to that provider removed. 404 when there is none, 409 when the
/// provider keeps their password (an administrator unlinks those).
async fn unlink(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(provider_id): Path<String>,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;

    let user_id =
        signed_in_user(&authorized.auth).ok_or(ApiError::Status(StatusCode::UNAUTHORIZED))?;
    let provider_id = user_checks::route_guid("providerId", &provider_id)?;
    let status = match state
        .database
        .sign_in_providers()
        .unlink_own(provider_id, user_id)
        .await?
    {
        OwnUnlinking::Unlinked => StatusCode::NO_CONTENT,
        OwnUnlinking::NotLinked => StatusCode::NOT_FOUND,
        OwnUnlinking::KeepsPassword => StatusCode::CONFLICT,
    };
    Ok(status.into_response())
}

/// One of the caller's links.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct OwnIdentity {
    provider_id: JfGuid,
    provider_name: String,
    /// The provider's permanent id for the person, so a user can tell
    /// whom they are linked to.
    subject: String,
    linked_at: JfDateTime,
    /// Whether the provider keeps the caller's password (then only an
    /// administrator unlinks it).
    keeps_password: bool,
}

/// `GET /foxden/SignIn/Identities` (signed in): the caller's links, enabled
/// providers or not.
async fn identities(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let user_id =
        signed_in_user(&authorized.auth).ok_or(ApiError::Status(StatusCode::UNAUTHORIZED))?;
    let Some(user) = state.database.users().details(&[user_id]).await?.pop() else {
        return Err(ApiError::Status(StatusCode::UNAUTHORIZED));
    };
    let mut own = Vec::new();
    for identity in state
        .database
        .sign_in_providers()
        .identities_of(user_id)
        .await?
    {
        own.push(OwnIdentity {
            provider_id: JfGuid::from(identity.provider_id),
            provider_name: identity.provider_name,
            subject: identity.subject,
            linked_at: JfDateTime::from(identity.linked_at),
            keeps_password: foxden_auth::is_named_by(
                identity.provider_id,
                &user.authentication_provider_id,
            ),
        });
    }
    negotiation.json(&own)
}

/// The user a request is signed in as.
fn signed_in_user(auth: &RequestAuth) -> Option<Uuid> {
    auth.info.user_id.filter(|_| auth.succeeded)
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct FinishRequest {
    state: String,
    code: String,
    #[serde(default)]
    iss: Option<String>,
    binding: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct FinishAnswer {
    #[serde(flatten)]
    authentication: AuthenticationResult,
    return_to: String,
}

/// The finish route's two answers: a sign-in (Jellyfin's
/// `AuthenticationResult`, described in Jellyfin's own spec, and
/// `ReturnTo`), or a link.
fn finish_answer_schema(generator: &mut SchemaGenerator) -> Schema {
    let linked = generator.subschema_for::<LinkedAnswer>();
    schemars::json_schema!({
        "oneOf": [
            {
                "type": "object",
                "description": "Signed in: Jellyfin's AuthenticationResult, and where to go next.",
                "properties": {
                    "User": {"type": "object", "description": "Jellyfin's UserDto."},
                    "SessionInfo": {"type": "object", "description": "Jellyfin's SessionInfoDto."},
                    "AccessToken": {"type": "string"},
                    "ServerId": {"type": "string"},
                    "ReturnTo": {"type": "string"}
                }
            },
            linked
        ]
    })
}

/// A finished link's answer.
#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LinkedAnswer {
    linked: bool,
    return_to: String,
}

/// `POST /foxden/SignIn/Oidc/Finish`: 401 when the sign-in is unknown,
/// refused or matches no user, 502 when the provider cannot be reached,
/// else as `AuthenticateByName` (disabled, remote access, schedules).
/// A link (begun with `Link`) answers `{Linked: true, ReturnTo}`, when
/// the request is signed in as the user who began it (403 when signed
/// in as another, 401 when not signed in, 409 when the person or the
/// user is linked otherwise).
async fn finish(
    State(state): State<AppState>,
    auth: RequestAuth,
    origin: ClientOrigin,
    negotiation: Negotiation,
    body: Result<JsonBody<FinishRequest>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(request) = body.map_err(|rejection| rejection.for_parameter("request"))?;
    let client = ClientFields::of(&auth.info)?;
    let remote_ip = origin.remote_ip.to_canonical();
    user_checks::check_login_throttle(&state, remote_ip)?;
    let context = LoginContext {
        is_local: state.is_in_local_network(remote_ip),
        now: Utc::now(),
        local_now: Local::now().naive_local(),
        new_session: true,
    };
    let callback = OidcCallback {
        state: &request.state,
        code: &request.code,
        issuer: request.iss.as_deref(),
        binding: &request.binding,
    };
    let signed_in_as = signed_in_user(&auth);
    let result = foxden_auth::finish_oidc_sign_in(
        &state.database,
        &state.sign_in.oidc,
        callback,
        signed_in_as,
        context,
    )
    .await;
    let signed_in = match result {
        Ok(OidcOutcome::SignedIn(signed_in)) => *signed_in,
        Ok(OidcOutcome::Linked(linked)) => {
            let answer = LinkedAnswer {
                linked: true,
                return_to: linked.return_to,
            };
            return negotiation.json(&answer);
        }
        // Signed in, as someone else: forbidden, not unauthorized.
        Err(OidcSignInError::OtherUser) if signed_in_as.is_some() => {
            return Err(ApiError::Status(StatusCode::FORBIDDEN));
        }
        Err(error) => {
            record_refusal(&state, &error, remote_ip).await;
            return Err(sign_in_error(error));
        }
    };
    let user = signed_in.signed_in.user;
    if signed_in.signed_in.created {
        activity_log::log_user_change(&state, UserChange::Created, user.id, &user.username).await;
    }
    let authentication =
        client_fields::start_session(&state, &user, &client, Some(remote_ip)).await?;
    let answer = FinishAnswer {
        authentication,
        return_to: signed_in.return_to,
    };
    negotiation.json(&answer)
}

/// A refused sign-in counted by the login throttle and logged as a
/// failed login (`AuthenticationFailed`, with the person as the provider
/// names them).
async fn record_refusal(state: &AppState, error: &OidcSignInError, remote_ip: IpAddr) {
    let person = match error {
        OidcSignInError::Oidc(OidcError::Refused(_)) => "",
        OidcSignInError::NotAllowed(person) | OidcSignInError::NoUser(person) => person.as_str(),
        _ => return,
    };
    state
        .sign_in
        .login_throttle
        .record_refusal(remote_ip, Utc::now());
    let attempt = FailedLogin::Session {
        username: person,
        remote: &remote_ip.to_string(),
    };
    user_checks::log_failed_login(state, &LoginError::InvalidCredentials, attempt).await;
}

/// The status for a failed sign-in (the reason is logged by foxden-auth).
fn sign_in_error(error: OidcSignInError) -> ApiError {
    tracing::info!(%error, "OpenID Connect sign-in failed");
    match error {
        OidcSignInError::NoProvider => ApiError::Status(StatusCode::NOT_FOUND),
        OidcSignInError::AlreadyLinked => ApiError::Status(StatusCode::CONFLICT),
        OidcSignInError::Oidc(OidcError::Unavailable(_)) => {
            ApiError::Status(StatusCode::BAD_GATEWAY)
        }
        OidcSignInError::Oidc(OidcError::UnknownState | OidcError::Refused(_))
        | OidcSignInError::OtherUser
        | OidcSignInError::NotAllowed(_)
        | OidcSignInError::NoUser(_) => ApiError::Exception(StatusCode::UNAUTHORIZED),
        OidcSignInError::Login(error) => user_checks::login_error(error),
    }
}
