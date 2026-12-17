//! `/foxden/Users/{userId}/LibraryTrackDefaults` (our extension, PLAN
//! P23.8n): a user's audio language, subtitle language and subtitle mode
//! per library, taken before the user's own settings when the server
//! picks an item's default tracks (`MediaBatch`), so every client gets
//! them through `DefaultAudioStreamIndex` and
//! `DefaultSubtitleStreamIndex`; tracks the user chose and the server
//! remembers still win. The user themselves or an administrator may
//! change them; with the extension switched off every route is 404 and
//! the tracks are chosen as in Jellyfin.

use axum::Json;
use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_db::LibraryTrackDefaults;
use foxden_db::UserDetails;
use foxden_media::media_stream_selector::SubtitleMode;
use foxden_model::JfGuid;
use schemars::JsonSchema;
use serde::Deserialize;
use serde::Serialize;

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
use crate::item_list;
use crate::user_checks;

/// The longest language code kept (ISO 639 codes and tags like "pt-br").
const MAX_LANGUAGE_LENGTH: usize = 16;

/// The descriptions of these routes (`docs/foxden-openapi.json`).
pub const LIBRARY_TRACK_DEFAULTS_DOCS: &[FoxdenDoc] = &[
    FoxdenDoc {
        method: Method::GET,
        path: "/foxden/Users/{userId}/LibraryTrackDefaults",
        summary: "The user's audio and subtitle defaults, per library.",
        access: Access::User,
        query: &[],
        body: None,
        answers: &[
            AnswerDoc::json(
                200,
                "The libraries with defaults set.",
                foxden_openapi::schema::<Vec<LibraryTrackDefaultsDto>>,
            ),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(404, "No such user, or the extension is switched off."),
        ],
    },
    FoxdenDoc {
        method: Method::POST,
        path: "/foxden/Users/{userId}/LibraryTrackDefaults/{libraryId}",
        summary: "Sets the user's audio and subtitle defaults for a library; \
                  those left out follow the user's settings.",
        access: Access::User,
        query: &[],
        body: Some(BodyDoc::Json(foxden_openapi::schema::<TrackDefaultsBody>)),
        answers: &[
            AnswerDoc::status(204, "Set."),
            AnswerDoc::status(
                400,
                "Not a library, or an unknown subtitle mode or language.",
            ),
            AnswerDoc::status(403, "Another user's, and not an administrator."),
            AnswerDoc::status(
                404,
                "No such user or library, or the extension is switched off.",
            ),
        ],
    },
];

/// The routes.
pub const LIBRARY_TRACK_DEFAULTS_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/foxden/Users/{userId}/LibraryTrackDefaults",
        endpoint: |filter| routing::on(filter, list_defaults),
    },
    ApiRoute {
        method: Method::POST,
        path: "/foxden/Users/{userId}/LibraryTrackDefaults/{libraryId}",
        endpoint: |filter| routing::on(filter, set_defaults),
    },
];

/// One library's defaults on the wire.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "PascalCase")]
struct LibraryTrackDefaultsDto {
    library_id: JfGuid,
    /// An ISO 639-2 code, as `AudioLanguagePreference`; absent: the
    /// user's.
    #[serde(skip_serializing_if = "Option::is_none")]
    audio_language: Option<String>,
    /// As `SubtitleLanguagePreference`; absent: the user's.
    #[serde(skip_serializing_if = "Option::is_none")]
    subtitle_language: Option<String>,
    /// A `SubtitlePlaybackMode`; absent: the user's.
    #[serde(skip_serializing_if = "Option::is_none")]
    subtitle_mode: Option<String>,
}

/// A library's defaults to set; one left out or empty follows the user's
/// settings.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(default, rename_all = "PascalCase")]
struct TrackDefaultsBody {
    /// An ISO 639-2 code, as `AudioLanguagePreference`.
    audio_language: Option<String>,
    /// As `SubtitleLanguagePreference`.
    subtitle_language: Option<String>,
    /// A `SubtitlePlaybackMode`: Default, Always, OnlyForced, None or
    /// Smart.
    subtitle_mode: Option<String>,
}

/// `GET /foxden/Users/{userId}/LibraryTrackDefaults`.
async fn list_defaults(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    negotiation: Negotiation,
    Path(user_id): Path<String>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let stored = state
        .database
        .library_track_defaults()
        .of_user(user.id)
        .await?;
    let list: Vec<LibraryTrackDefaultsDto> = stored
        .into_iter()
        .map(|defaults| LibraryTrackDefaultsDto {
            library_id: JfGuid::from(defaults.library_id.as_uuid()),
            audio_language: defaults.audio_language,
            subtitle_language: defaults.subtitle_language,
            subtitle_mode: defaults.subtitle_mode,
        })
        .collect();
    negotiation.json(&list)
}

/// `POST /foxden/Users/{userId}/LibraryTrackDefaults/{libraryId}` (204).
async fn set_defaults(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path((user_id, library_id)): Path<(String, String)>,
    Json(body): Json<TrackDefaultsBody>,
) -> Result<Response, ApiError> {
    let user = allowed_user(&state, &authorized, &user_id).await?;
    let id = ItemId::from_uuid(user_checks::route_guid("libraryId", &library_id)?);
    let library = item_list::visible_item(&state, &user, id)
        .await?
        .ok_or(ApiError::Status(StatusCode::NOT_FOUND))?;
    if library.kind != ItemKind::CollectionFolder {
        return Err(ApiError::Status(StatusCode::BAD_REQUEST));
    }
    let subtitle_mode = match present(body.subtitle_mode) {
        Some(name) => Some(
            SubtitleMode::from_name(&name)
                .map(|_| name)
                .ok_or(ApiError::Status(StatusCode::BAD_REQUEST))?,
        ),
        None => None,
    };
    let defaults = LibraryTrackDefaults {
        library_id: id,
        audio_language: language(body.audio_language)?,
        subtitle_language: language(body.subtitle_language)?,
        subtitle_mode,
    };
    state
        .database
        .library_track_defaults()
        .set(user.id, &defaults)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `value` trimmed, `None` when empty.
fn present(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

/// A language code: letters and dashes, not too long (400 otherwise).
fn language(value: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(code) = present(value) else {
        return Ok(None);
    };
    let valid = code.len() <= MAX_LANGUAGE_LENGTH
        && code
            .chars()
            .all(|character| character.is_ascii_alphabetic() || character == '-');
    if valid {
        Ok(Some(code))
    } else {
        Err(ApiError::Status(StatusCode::BAD_REQUEST))
    }
}

/// The route's user, when the extension is on (404 otherwise or for an
/// unknown user) and the caller is that user or an administrator (403).
async fn allowed_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    raw: &str,
) -> Result<UserDetails, ApiError> {
    if !state.config.extensions().library_track_defaults {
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
