//! `DisplayPreferencesController`: per user, view and client display
//! settings, with the web client's custom preferences.

use std::collections::BTreeMap;

use axum::extract::Path;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use foxden_core::ChromecastVersion;
use foxden_core::CustomPreference;
use foxden_core::DisplayPreferences;
use foxden_core::HomeSection;
use foxden_core::HomeSectionType;
use foxden_core::IndexingKind;
use foxden_core::ScrollDirection;
use foxden_core::SortOrder;
use foxden_core::ViewType;
use foxden_core::dotnet_text;
use foxden_db::DisplayPreferencesKey;
use foxden_model::JfGuid;
use foxden_model::generated::enums;
use foxden_model::generated::objects::DisplayPreferencesDto;
use uuid::Uuid;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::DefaultPolicy;
use crate::JsonBody;
use crate::JsonBodyRejection;
use crate::Negotiation;
use crate::QueryParams;
use crate::items::items_request;
use crate::users::user_checks;

/// The display preferences routes.
pub const DISPLAY_PREFERENCES_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/DisplayPreferences/{displayPreferencesId}",
        endpoint: |filter| routing::on(filter, get_preferences),
    },
    ApiRoute {
        method: Method::POST,
        path: "/DisplayPreferences/{displayPreferencesId}",
        endpoint: |filter| routing::on(filter, update_preferences),
    },
];

/// The home sections `homesection0` to `homesection7` fall back to when
/// their value names no section.
const DEFAULT_HOME_SECTIONS: [HomeSectionType; 8] = [
    HomeSectionType::SmallLibraryTiles,
    HomeSectionType::Resume,
    HomeSectionType::ResumeAudio,
    HomeSectionType::ResumeBook,
    HomeSectionType::LiveTv,
    HomeSectionType::NextUp,
    HomeSectionType::LatestMedia,
    HomeSectionType::None,
];

/// `GET /DisplayPreferences/{displayPreferencesId}?client=`
/// (`GetDisplayPreferences`).
async fn get_preferences(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    negotiation: Negotiation,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let client = params.required("client")?;
    let user_id = request_user(&state, &authorized, &params).await?;
    let item_id = preferences_id(&raw_id);
    let stored = match user_id {
        Some(user_id) => {
            let key = DisplayPreferencesKey {
                user_id,
                item_id,
                client,
            };
            state.database.display_preferences().get(key).await?
        }
        None => None,
    };
    let preferences = stored.unwrap_or_default();
    negotiation.json(&to_dto(&preferences, item_id, client))
}

/// `POST /DisplayPreferences/{displayPreferencesId}?client=`
/// (`UpdateDisplayPreferences`): 204.
async fn update_preferences(
    authorized: Authorized<DefaultPolicy>,
    State(state): State<AppState>,
    Path(raw_id): Path<String>,
    params: QueryParams,
    body: Result<JsonBody<DisplayPreferencesDto>, JsonBodyRejection>,
) -> Result<Response, ApiError> {
    let JsonBody(dto) = body.map_err(|rejection| rejection.for_parameter("displayPreferences"))?;
    let client = params.required("client")?;
    let user_id = request_user(&state, &authorized, &params).await?;
    let preferences = from_dto(dto)?;
    if let Some(user_id) = user_id {
        let key = DisplayPreferencesKey {
            user_id,
            item_id: preferences_id(&raw_id),
            client,
        };
        state
            .database
            .display_preferences()
            .save(key, &preferences)
            .await?;
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// The user whose preferences these are (`GetUserId`), when that user
/// exists. Jellyfin also keeps preferences for the empty id (an API key)
/// and unknown ids; ours read as defaults and are not stored.
async fn request_user(
    state: &AppState,
    authorized: &Authorized<DefaultPolicy>,
    params: &QueryParams,
) -> Result<Option<Uuid>, ApiError> {
    let requested = items_request::optional_guid(params, "userId")?;
    let id = user_checks::request_user_id(&authorized.auth.info, requested)?;
    if id.is_nil() {
        return Ok(None);
    }
    let user = user_checks::find_user(state, id).await?;
    Ok(user.map(|user| user.id))
}

/// The id as a GUID, or the MD5 of the text (`usersettings`, ...).
fn preferences_id(raw: &str) -> Uuid {
    raw.parse::<JfGuid>()
        .map_or_else(|_| foxden_core::md5_guid(raw), JfGuid::into_uuid)
}

/// The DTO `GetDisplayPreferences` builds: the named values as custom
/// preferences first, then the stored custom ones that do not clash.
fn to_dto(preferences: &DisplayPreferences, item_id: Uuid, client: &str) -> DisplayPreferencesDto {
    let mut custom: BTreeMap<String, Option<String>> = BTreeMap::new();
    for section in &preferences.home_sections {
        let kind = section.kind.as_str().to_lowercase();
        custom.insert(format!("homesection{}", section.order), Some(kind));
    }
    let named = [
        (
            "chromecastVersion",
            Some(preferences.chromecast_version.as_str().to_lowercase()),
        ),
        (
            "skipForwardLength",
            Some(preferences.skip_forward_length.to_string()),
        ),
        (
            "skipBackLength",
            Some(preferences.skip_backward_length.to_string()),
        ),
        (
            "enableNextVideoInfoOverlay",
            Some(dotnet_bool(preferences.enable_next_video_info_overlay).to_owned()),
        ),
        ("tvhome", preferences.tv_home.clone()),
        ("dashboardTheme", preferences.dashboard_theme.clone()),
    ];
    for (key, value) in named {
        custom.insert(key.to_owned(), value);
    }
    for preference in &preferences.custom {
        custom
            .entry(preference.key.clone())
            .or_insert_with(|| preference.value.clone());
    }
    DisplayPreferencesDto {
        client: Some(client.to_owned()),
        custom_prefs: custom,
        id: Some(item_id.hyphenated().to_string()),
        index_by: preferences.index_by.map(|kind| kind.as_str().to_owned()),
        remember_indexing: preferences.remember_indexing,
        remember_sorting: preferences.remember_sorting,
        scroll_direction: match preferences.scroll_direction {
            ScrollDirection::Horizontal => enums::ScrollDirection::Horizontal,
            ScrollDirection::Vertical => enums::ScrollDirection::Vertical,
        },
        show_backdrop: preferences.show_backdrop,
        show_sidebar: preferences.show_sidebar,
        sort_by: Some(preferences.sort_by.clone()),
        sort_order: match preferences.sort_order {
            SortOrder::Ascending => enums::SortOrder::Ascending,
            SortOrder::Descending => enums::SortOrder::Descending,
        },
        ..DisplayPreferencesDto::default()
    }
}

/// C# `bool.ToString()`.
const fn dotnet_bool(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// `UpdateDisplayPreferences`: every value comes from the request (none
/// from what was stored); the named custom preferences become fields and
/// the rest are kept as sent, without `landing-*` values that name no
/// view.
///
/// # Errors
/// A named value that does not parse: 400 (Jellyfin: 400 for the
/// Chromecast version, 500 for the others).
fn from_dto(dto: DisplayPreferencesDto) -> Result<DisplayPreferences, ApiError> {
    let mut custom = dto.custom_prefs;
    let mut take = |key: &str| custom.remove(key);
    let invalid = || ApiError::Exception(StatusCode::BAD_REQUEST);
    let chromecast_version = match non_empty(take("chromecastVersion")) {
        Some(text) => {
            foxden_core::parse_enum(ChromecastVersion::ALL, ChromecastVersion::as_str, &text)
                .ok_or_else(invalid)?
        }
        None => ChromecastVersion::Stable,
    };
    let enable_next_video_info_overlay = match non_empty(take("enableNextVideoInfoOverlay")) {
        Some(text) => dotnet_text::parse_bool(&text).ok_or_else(invalid)?,
        None => true,
    };
    let skip_backward_length = match non_empty(take("skipBackLength")) {
        Some(text) => dotnet_text::parse_int(&text).ok_or_else(invalid)?,
        None => 10_000,
    };
    let skip_forward_length = match non_empty(take("skipForwardLength")) {
        Some(text) => dotnet_text::parse_int(&text).ok_or_else(invalid)?,
        None => 30_000,
    };
    let dashboard_theme = take("dashboardTheme").unwrap_or_else(|| Some(String::new()));
    let tv_home = take("tvhome").unwrap_or_else(|| Some(String::new()));
    let home_sections = take_home_sections(&mut custom)?;
    custom.retain(|key, value| !is_landing(key) || is_view_type(value.as_deref()));
    Ok(DisplayPreferences {
        show_sidebar: dto.show_sidebar,
        show_backdrop: dto.show_backdrop,
        scroll_direction: match dto.scroll_direction {
            enums::ScrollDirection::Horizontal => ScrollDirection::Horizontal,
            enums::ScrollDirection::Vertical => ScrollDirection::Vertical,
        },
        index_by: dto.index_by.and_then(|text| {
            foxden_core::parse_enum(IndexingKind::ALL, IndexingKind::as_str, &text)
        }),
        skip_forward_length,
        skip_backward_length,
        chromecast_version,
        enable_next_video_info_overlay,
        dashboard_theme,
        tv_home,
        home_sections,
        sort_by: dto.sort_by.unwrap_or_else(|| "SortName".to_owned()),
        sort_order: match dto.sort_order {
            enums::SortOrder::Ascending => SortOrder::Ascending,
            enums::SortOrder::Descending => SortOrder::Descending,
        },
        remember_indexing: dto.remember_indexing,
        remember_sorting: dto.remember_sorting,
        custom: custom
            .into_iter()
            .map(|(key, value)| CustomPreference { key, value })
            .collect(),
    })
}

/// A present value that is not null or empty.
fn non_empty(value: Option<Option<String>>) -> Option<String> {
    value.flatten().filter(|text| !text.is_empty())
}

/// Removes the `homesection<n>` keys (any case) and returns their
/// sections; a value naming no section takes the default for `n` (none
/// past 7, and none for negative `n`, where Jellyfin fails).
///
/// # Errors
/// `n` is not a number: 400 (Jellyfin: 500).
fn take_home_sections(
    custom: &mut BTreeMap<String, Option<String>>,
) -> Result<Vec<HomeSection>, ApiError> {
    const PREFIX: &str = "homesection";
    let keys: Vec<String> = custom
        .keys()
        .filter(|key| starts_with_ignore_case(key, PREFIX))
        .cloned()
        .collect();
    let mut sections = Vec::with_capacity(keys.len());
    for key in keys {
        let value = custom.remove(&key).flatten();
        let order = dotnet_text::parse_int(&key[PREFIX.len()..])
            .ok_or(ApiError::Exception(StatusCode::BAD_REQUEST))?;
        let named = value.as_deref().and_then(|text| {
            foxden_core::parse_enum(HomeSectionType::ALL, HomeSectionType::as_str, text)
        });
        let fallback = usize::try_from(order)
            .ok()
            .and_then(|index| DEFAULT_HOME_SECTIONS.get(index).copied())
            .unwrap_or(HomeSectionType::None);
        sections.push(HomeSection {
            order,
            kind: named.unwrap_or(fallback),
        });
    }
    Ok(sections)
}

fn is_landing(key: &str) -> bool {
    starts_with_ignore_case(key, "landing-")
}

fn is_view_type(value: Option<&str>) -> bool {
    value.is_some_and(|text| {
        foxden_core::parse_enum(ViewType::ALL, ViewType::as_str, text).is_some()
    })
}

/// `key.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)` for an
/// ASCII prefix.
fn starts_with_ignore_case(key: &str, prefix: &str) -> bool {
    key.get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto(custom: &[(&str, Option<&str>)]) -> DisplayPreferencesDto {
        DisplayPreferencesDto {
            custom_prefs: custom
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.map(str::to_owned)))
                .collect(),
            ..DisplayPreferencesDto::default()
        }
    }

    #[test]
    fn missing_named_values_take_the_update_defaults() {
        let preferences = from_dto(dto(&[])).expect("valid");
        assert_eq!(preferences.chromecast_version, ChromecastVersion::Stable);
        assert!(preferences.enable_next_video_info_overlay, "on unless sent");
        assert_eq!(preferences.skip_backward_length, 10_000);
        assert_eq!(preferences.skip_forward_length, 30_000);
        assert_eq!(preferences.dashboard_theme.as_deref(), Some(""));
        assert_eq!(preferences.tv_home.as_deref(), Some(""));
        assert_eq!(preferences.sort_by, "SortName");
        assert!(preferences.custom.is_empty());
    }

    #[test]
    fn named_values_become_fields() {
        let preferences = from_dto(dto(&[
            ("chromecastVersion", Some("unstable")),
            ("enableNextVideoInfoOverlay", Some("false")),
            ("skipBackLength", Some(" 5000")),
            ("skipForwardLength", Some("")),
            ("dashboardTheme", None),
            ("tvhome", Some("Movies")),
            ("other", Some("kept")),
        ]))
        .expect("valid");
        assert_eq!(preferences.chromecast_version, ChromecastVersion::Unstable);
        assert!(!preferences.enable_next_video_info_overlay);
        assert_eq!(preferences.skip_backward_length, 5_000);
        assert_eq!(preferences.skip_forward_length, 30_000, "empty: default");
        assert_eq!(preferences.dashboard_theme, None, "sent as null");
        assert_eq!(preferences.tv_home.as_deref(), Some("Movies"));
        let keys: Vec<&str> = preferences.custom.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["other"]);
    }

    #[test]
    fn home_sections_and_landing_views() {
        let preferences = from_dto(dto(&[
            ("homesection0", Some("nextup")),
            ("HomeSection1", Some("nonsense")),
            ("homesection9", None),
            ("landing-abc", Some("movies")),
            ("landing-def", Some("nonsense")),
            ("Landing-ghi", None),
        ]))
        .expect("valid");
        let sections: Vec<(i32, HomeSectionType)> = preferences
            .home_sections
            .iter()
            .map(|section| (section.order, section.kind))
            .collect();
        assert_eq!(
            sections,
            [
                (1, HomeSectionType::Resume),
                (0, HomeSectionType::NextUp),
                (9, HomeSectionType::None),
            ],
            "key order; the default for the position"
        );
        let keys: Vec<&str> = preferences.custom.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["landing-abc"], "landing views that parse");
    }

    #[test]
    fn malformed_named_values_fail() {
        for custom in [
            ("chromecastVersion", "beta"),
            ("enableNextVideoInfoOverlay", "1"),
            ("skipBackLength", "1.5"),
            ("homesectionx", "resume"),
        ] {
            let result = from_dto(dto(&[(custom.0, Some(custom.1))]));
            assert!(result.is_err(), "{custom:?}");
        }
        let negative = from_dto(dto(&[("homesection-1", Some("x"))])).expect("valid");
        assert_eq!(negative.home_sections[0].kind, HomeSectionType::None);
    }

    #[test]
    fn the_dto_lists_named_values_then_stored_custom_ones() {
        let preferences = DisplayPreferences {
            home_sections: vec![HomeSection {
                order: 2,
                kind: HomeSectionType::LatestMedia,
            }],
            custom: vec![
                CustomPreference {
                    key: "tvhome".to_owned(),
                    value: Some("shadowed".to_owned()),
                },
                CustomPreference {
                    key: "other".to_owned(),
                    value: None,
                },
            ],
            ..DisplayPreferences::default()
        };
        let id = foxden_core::md5_guid("usersettings");
        let dto = to_dto(&preferences, id, "emby");
        let custom = &dto.custom_prefs;
        assert_eq!(custom["homesection2"].as_deref(), Some("latestmedia"));
        assert_eq!(custom["chromecastVersion"].as_deref(), Some("stable"));
        assert_eq!(custom["skipForwardLength"].as_deref(), Some("30000"));
        assert_eq!(custom["skipBackLength"].as_deref(), Some("10000"));
        assert_eq!(
            custom["enableNextVideoInfoOverlay"].as_deref(),
            Some("False")
        );
        assert_eq!(custom["tvhome"], None, "the field wins");
        assert_eq!(custom["other"], None);
        assert_eq!(
            dto.id.as_deref(),
            Some(id.hyphenated().to_string().as_str())
        );
        assert_eq!(dto.sort_by.as_deref(), Some("SortName"));
        assert_eq!(preferences_id("usersettings"), id);
        let guid = "6d3c8f3b5f0b4a6e9d1c2b3a4f5e6d7c";
        assert_eq!(preferences_id(guid).simple().to_string(), guid);
    }
}
