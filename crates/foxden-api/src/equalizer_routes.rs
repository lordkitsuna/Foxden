//! `/foxden/Users/{userId}/EqualizerProfiles` (our extension, PLAN
//! P23.8p): each user's parametric equalizer profiles, kept on the server
//! so headphones' corrections follow them between devices and clients.
//! Which profile is active is each device's own choice, kept by the
//! client. A profile can be imported from AutoEQ's `ParametricEq.txt`
//! (EqualizerAPO's format), read here so every client reads it alike.
//! The user themselves or an administrator may change them; with the
//! extension switched off every route is 404.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::EqualizerFilter;
use foxden_core::EqualizerSettings;
use foxden_core::FilterKind;
use foxden_db::EqualizerProfile;
use foxden_db::UserDetails;
use foxden_model::JfGuid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::Negotiation;
use crate::foxden_openapi;
use crate::foxden_openapi::Access;
use crate::foxden_openapi::AnswerDoc;
use crate::foxden_openapi::BodyDoc;
use crate::foxden_openapi::FoxdenDoc;
use crate::user_checks;

/// The longest profile name kept, in characters.
const MAX_NAME_LENGTH: usize = 100;

const LIST: &str = "/foxden/Users/{userId}/EqualizerProfiles";
const IMPORT: &str = "/foxden/Users/{userId}/EqualizerProfiles/Import";
const ONE: &str = "/foxden/Users/{userId}/EqualizerProfiles/{profileId}";

const FORBIDDEN: AnswerDoc = AnswerDoc::status(403, "Another user's, and not an administrator.");

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const EQUALIZER_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: LIST,
        summary: "The user's equalizer profiles, by name.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "The profiles.",
                foxden_openapi::schema::<Vec<EqualizerProfileDto>>,
            ),
            FORBIDDEN,
            AnswerDoc::status(404, "No such user, or the extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: LIST,
        summary: "Adds an equalizer profile.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<ProfileBody>)),
        answers: &[
            AnswerDoc::json(
                200,
                "The profile added.",
                foxden_openapi::schema::<EqualizerProfileDto>,
            ),
            AnswerDoc::status(400, "No name, or a value out of range (with the reason)."),
            FORBIDDEN,
            AnswerDoc::status(404, "No such user, or the extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: IMPORT,
        summary: "Adds an equalizer profile read from AutoEQ's ParametricEq.txt \
                  (EqualizerAPO's format: a Preamp line, then PK, LS/LSC, HS/HSC, \
                  LP and HP filters with Fc, Gain and Q; OFF filters skipped).",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<ImportBody>)),
        answers: &[
            AnswerDoc::json(
                200,
                "The profile added.",
                foxden_openapi::schema::<EqualizerProfileDto>,
            ),
            AnswerDoc::status(
                400,
                "No name, or the text not understood (with the line and reason).",
            ),
            FORBIDDEN,
            AnswerDoc::status(404, "No such user, or the extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: ONE,
        summary: "Replaces an equalizer profile's name and settings.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<ProfileBody>)),
        answers: &[
            AnswerDoc::status(204, "Replaced."),
            AnswerDoc::status(400, "No name, or a value out of range (with the reason)."),
            FORBIDDEN,
            AnswerDoc::status(
                404,
                "No such user or profile, or the extension is switched off.",
            ),
        ],
    },
    FoxdenDoc {
        method: Method::DELETE,
        path: ONE,
        summary: "Deletes an equalizer profile.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::status(204, "Deleted."),
            FORBIDDEN,
            AnswerDoc::status(
                404,
                "No such user or profile, or the extension is switched off.",
            ),
        ],
    },
];

/// The routes.
pub const EQUALIZER_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: LIST,
        endpoint: |filter| routing::on(filter, list_profiles),
    },
    ApiRoute {
        method: Method::POST,
        path: LIST,
        endpoint: |filter| routing::on(filter, add_profile),
    },
    ApiRoute {
        method: Method::POST,
        path: IMPORT,
        endpoint: |filter| routing::on(filter, import_profile),
    },
    ApiRoute {
        method: Method::POST,
        path: ONE,
        endpoint: |filter| routing::on(filter, replace_profile),
    },
    ApiRoute {
        method: Method::DELETE,
        path: ONE,
        endpoint: |filter| routing::on(filter, delete_profile),
    },
];

/// A band's kind on the wire.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
enum FilterType {
    /// A peaking band (EqualizerAPO's PK).
    Peak,
    /// A low shelf with a Q (LSC).
    LowShelf,
    /// A high shelf with a Q (HSC).
    HighShelf,
    /// A second-order low pass (LP); its gain is ignored.
    LowPass,
    /// A second-order high pass (HP); its gain is ignored.
    HighPass,
}

impl FilterType {
    const fn from_kind(kind: FilterKind) -> Self {
        match kind {
            FilterKind::Peak => Self::Peak,
            FilterKind::LowShelf => Self::LowShelf,
            FilterKind::HighShelf => Self::HighShelf,
            FilterKind::LowPass => Self::LowPass,
            FilterKind::HighPass => Self::HighPass,
        }
    }

    const fn to_kind(self) -> FilterKind {
        match self {
            Self::Peak => FilterKind::Peak,
            Self::LowShelf => FilterKind::LowShelf,
            Self::HighShelf => FilterKind::HighShelf,
            Self::LowPass => FilterKind::LowPass,
            Self::HighPass => FilterKind::HighPass,
        }
    }
}

/// One band on the wire, as the RBJ audio EQ cookbook defines them.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct FilterDto {
    r#type: FilterType,
    /// The centre or corner frequency, 10 to 22000 Hz.
    frequency: f64,
    /// In decibels, -30 to 30; 0 for passes.
    #[serde(default)]
    gain: f64,
    /// 0.025 to 40.
    q: f64,
}

/// A profile on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct EqualizerProfileDto {
    id: JfGuid,
    name: String,
    /// In decibels, applied before the filters.
    preamp: f64,
    /// Applied in order.
    filters: Vec<FilterDto>,
}

/// A profile to store.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct ProfileBody {
    name: String,
    /// In decibels, -30 to 30.
    #[serde(default)]
    preamp: f64,
    /// At most 64.
    #[serde(default)]
    filters: Vec<FilterDto>,
}

/// A profile to read from AutoEQ's `ParametricEq.txt`.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct ImportBody {
    name: String,
    /// The file's text.
    text: String,
}

fn profile_dto(profile: EqualizerProfile) -> EqualizerProfileDto {
    let filters = profile
        .settings
        .filters
        .iter()
        .map(|filter| FilterDto {
            r#type: FilterType::from_kind(filter.kind),
            frequency: filter.frequency,
            gain: filter.gain,
            q: filter.q,
        })
        .collect();
    EqualizerProfileDto {
        id: JfGuid::from(profile.id),
        name: profile.name,
        preamp: profile.settings.preamp,
        filters,
    }
}

/// `GET /foxden/Users/{userId}/EqualizerProfiles`.
async fn list_profiles(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let profiles = state.database.equalizer_profiles().of_user(user.id).await?;
    let list: Vec<EqualizerProfileDto> = profiles.into_iter().map(profile_dto).collect();
    negotiation.json(&list)
}

/// `POST /foxden/Users/{userId}/EqualizerProfiles`.
async fn add_profile(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(user_id): Path<String>,
    Json(body): Json<ProfileBody>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let profile = checked_profile(Uuid::new_v4(), body)?;
    add(&state, &negotiation, &user, profile).await
}

/// `POST /foxden/Users/{userId}/EqualizerProfiles/Import`.
async fn import_profile(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(user_id): Path<String>,
    Json(body): Json<ImportBody>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let name = checked_name(&body.name)?;
    let settings = EqualizerSettings::from_parametric_eq(&body.text)
        .map_err(|error| refused("Text", &error))?;
    let profile = EqualizerProfile {
        id: Uuid::new_v4(),
        name,
        settings,
    };
    add(&state, &negotiation, &user, profile).await
}

async fn add(
    state: &AppState,
    negotiation: &Negotiation,
    user: &UserDetails,
    profile: EqualizerProfile,
) -> Result<Response, ApiError> {
    state
        .database
        .equalizer_profiles()
        .insert(user.id, &profile)
        .await?;
    negotiation.json(&profile_dto(profile))
}

/// `POST /foxden/Users/{userId}/EqualizerProfiles/{profileId}` (204).
async fn replace_profile(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, profile_id)): Path<(String, String)>,
    Json(body): Json<ProfileBody>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let id = user_checks::route_guid("profileId", &profile_id)?;
    let profile = checked_profile(id, body)?;
    let replaced = state
        .database
        .equalizer_profiles()
        .update(user.id, &profile)
        .await?;
    done_or_missing(replaced)
}

/// `DELETE /foxden/Users/{userId}/EqualizerProfiles/{profileId}` (204).
async fn delete_profile(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, profile_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let id = user_checks::route_guid("profileId", &profile_id)?;
    let deleted = state
        .database
        .equalizer_profiles()
        .delete(user.id, id)
        .await?;
    done_or_missing(deleted)
}

fn done_or_missing(done: bool) -> Result<Response, ApiError> {
    if done {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Err(ApiError::Status(StatusCode::NOT_FOUND))
    }
}

/// The body as a profile `id`, within the limits (400 otherwise).
fn checked_profile(id: Uuid, body: ProfileBody) -> Result<EqualizerProfile, ApiError> {
    let name = checked_name(&body.name)?;
    let filters = body
        .filters
        .iter()
        .map(|filter| {
            let kind = filter.r#type.to_kind();
            EqualizerFilter {
                kind,
                frequency: filter.frequency,
                gain: if kind.has_gain() { filter.gain } else { 0.0 },
                q: filter.q,
            }
        })
        .collect();
    let settings = EqualizerSettings {
        preamp: body.preamp,
        filters,
    };
    settings
        .check()
        .map_err(|error| refused("Filters", &error))?;
    Ok(EqualizerProfile { id, name, settings })
}

/// The name trimmed, neither empty nor too long (400 otherwise).
fn checked_name(name: &str) -> Result<String, ApiError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LENGTH {
        return Err(ApiError::Validation(vec![(
            "Name".to_owned(),
            vec![format!("A name of 1 to {MAX_NAME_LENGTH} characters.")],
        )]));
    }
    Ok(name.to_owned())
}

/// A 400 naming `field` and why.
fn refused(field: &str, error: &foxden_core::EqualizerError) -> ApiError {
    ApiError::Validation(vec![(field.to_owned(), vec![error.to_string()])])
}

/// The route's user, when the extension is on (404 otherwise or for an
/// unknown user) and the caller is that user or an administrator (403).
async fn allowed_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    raw: &str,
) -> Result<UserDetails, ApiError> {
    if !state.config.extensions().equalizer {
        return Err(ApiError::Status(StatusCode::NOT_FOUND));
    }
    let id = user_checks::route_guid("userId", raw)?;
    let user = user_checks::find_user(state, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    let info = &authorized.auth.info;
    if user_checks::principal_user_id(info) != user.id && !user_checks::is_admin(info) {
        return Err(ApiError::Status(StatusCode::FORBIDDEN));
    }
    Ok(user)
}
