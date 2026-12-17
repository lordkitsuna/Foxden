//! The metadata editor (`/web/item/{id}/edit`), for administrators, as
//! jellyfin-web's `metadataEditor`: the item's fields as the server
//! answers them (`GET /Items/{id}`), kept as JSON so that what the page
//! does not show goes back unchanged, then sent whole to
//! `POST /Items/{id}`. Which fields show and their labels follow
//! jellyfin-web's rules per item type; the choices (ratings, languages,
//! countries, external ids) come from `GET /Items/{id}/MetadataEditor`.
//! Lists are edited one entry per line, credits in `people_editor`. Air
//! days and times, the 3D format and TV channels' fields are not
//! offered.

use axum::extract::Path;
use axum::extract::Query;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use leptos::prelude::*;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;

use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::people_editor;
use crate::posted_form::PostedForm;
use crate::shell_data::Section;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// Form fields of external ids start with this.
const EXTERNAL_ID_PREFIX: &str = "ProviderId.";

/// What the page says after a save (`?saved=1`).
#[derive(Debug, Default, Deserialize)]
pub struct Outcome {
    #[serde(default)]
    saved: Option<String>,
}

/// `GET /web/item/{id}/edit`.
pub async fn show(
    State(state): State<WebState>,
    Path(id): Path<String>,
    Query(outcome): Query<Outcome>,
    caller: Caller,
) -> Result<Response, PageError> {
    let shell = editor_shell(&state, &caller, &id).await?;
    let item: Value = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let options: Value = state
        .api
        .get(&caller, &format!("/Items/{id}/MetadataEditor"))
        .await?;
    let text = caller.translations();
    let sections = sections(&item, &options, text);
    let external_ids = external_ids(&item, &options, text);
    let people = people_editor::is_shown(kind_of(&item)).then(|| people_editor::rows(&item, text));
    let title = item
        .get("Name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let heading = title.clone();
    let path = item.get("Path").and_then(Value::as_str).map(str::to_owned);
    let action = format!("web/item/{id}/edit");
    let back = format!("web/item/{id}");
    let images = format!("web/item/{id}/images");
    let lyrics = (item.get("MediaType").and_then(Value::as_str) == Some("Audio")).then(|| {
        let href = format!("web/item/{id}/lyrics");
        view! { " · " <a href=href>{text.get("EditLyrics")}</a> }
    });
    let subtitles = (item.get("MediaType").and_then(Value::as_str) == Some("Video")).then(|| {
        let href = format!("web/item/{id}/subtitles");
        view! { " · " <a href=href>{text.get("EditSubtitles")}</a> }
    });
    let saved = outcome.saved.map(
        |_| view! { <p class="settings-hint" role="status">{text.get("MessageItemSaved")}</p> },
    );
    let spoilers = shell.spoilers;
    let display = shell.display;
    let body = move || {
        let fields = config_form::fields_view(sections, &item, text);
        let path = path.map(|path| {
            view! {
                <label class="settings-field">
                    {text.get("LabelPath")}
                    <input class="text-field" type="text" value=path readonly=""/>
                </label>
            }
        });
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{text.get("EditMetadata")}": "{heading}</h1>
                <p>
                    <a href=images>{text.get("EditImages")}</a>
                    {subtitles}
                    {lyrics}
                </p>
                {saved}
                <form class="settings-form config-form" method="post" action=action>
                    {path}
                    {fields}
                    {people}
                    {external_ids}
                    <button class="button" type="submit">{text.get("Save")}</button>
                    <a class="button" href=back>{text.get("ButtonCancel")}</a>
                </form>
            </AppShell>
        }
    };
    let page = Page {
        title: &title,
        caller: &caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
        display,
    };
    Ok(page_shell::render(page, body))
}

/// `POST /web/item/{id}/edit`: saves the posted fields, back to the
/// editor.
pub async fn save(
    State(state): State<WebState>,
    Path(id): Path<String>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(&headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    editor_shell(&state, &caller, &id).await?;
    let mut item: Value = state.api.get(&caller, &format!("/Items/{id}")).await?;
    let options: Value = state
        .api
        .get(&caller, &format!("/Items/{id}/MetadataEditor"))
        .await?;
    let form = PostedForm::parse(&body);
    apply(&mut item, &options, &form, caller.translations());
    state
        .api
        .post_ignoring_answer(&caller, &format!("/Items/{id}"), &item)
        .await?;
    Ok(Redirect::to(&caller.base().web(&format!("item/{id}/edit?saved=1"))).into_response())
}

/// The page's frame, for administrators only (item edits need one).
pub async fn editor_shell(
    state: &WebState,
    caller: &Caller,
    id: &str,
) -> Result<ShellData, PageError> {
    if !user_data_change::is_item_id(id) {
        return Err(PageError(ApiFailure::Status(StatusCode::NOT_FOUND)));
    }
    let shell = ShellData::load(&state.api, caller).await?;
    if !shell.is_administrator {
        return Err(PageError(ApiFailure::Status(StatusCode::FORBIDDEN)));
    }
    Ok(shell.in_section(Section::Other))
}

/// Writes the posted form into `item`.
fn apply(item: &mut Value, options: &Value, form: &PostedForm, text: Translations) {
    let sections = sections(item, options, text);
    config_form::apply(&sections, item, form);
    let shows_people = people_editor::is_shown(kind_of(item));
    let Some(object) = item.as_object_mut() else {
        return;
    };
    if shows_people {
        people_editor::apply(object, form);
    }
    let mut provider_ids = object
        .get("ProviderIds")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for info in external_id_infos(options) {
        let Some(key) = info.get("Key").and_then(Value::as_str) else {
            continue;
        };
        if let Some(value) = form.value(&format!("{EXTERNAL_ID_PREFIX}{key}")) {
            provider_ids.insert(key.to_owned(), Value::String(value.trim().to_owned()));
        }
    }
    object.insert("ProviderIds".to_owned(), Value::Object(provider_ids));
}

/// The item's type (`Type`).
fn kind_of(item: &Value) -> &str {
    item.get("Type").and_then(Value::as_str).unwrap_or_default()
}

/// The fields jellyfin-web shows for `item`, in its order.
fn sections(item: &Value, options: &Value, text: Translations) -> Vec<ConfigSection> {
    let kind = kind_of(item);
    let mut main = identity_fields(kind, text);
    main.extend(description_fields(item, options, text));
    let mut sections = vec![ConfigSection {
        title: "EditMetadata",
        fields: main,
    }];
    let is_special =
        kind == "Episode" && item.get("ParentIndexNumber").and_then(Value::as_i64) == Some(0);
    if is_special {
        sections.push(special_episode_section());
    }
    sections.extend(settings_sections(kind, options, text));
    sections
}

/// The names, the date added, the series' status, the music fields and
/// the numbers.
fn identity_fields(kind: &str, text: Translations) -> Vec<ConfigField> {
    let is_person = kind == "Person";
    let field = ConfigField::new;
    let mut main = vec![field(
        "Name",
        if is_person { "LabelName" } else { "LabelTitle" },
        FieldKind::Text,
    )];
    if matches!(
        kind,
        "Series" | "Season" | "Episode" | "Movie" | "Trailer" | "Person"
    ) {
        let label = if is_person {
            "LabelOriginalName"
        } else {
            "LabelOriginalTitle"
        };
        main.push(field("OriginalTitle", label, FieldKind::Text));
    }
    let sort_label = if is_person {
        "LabelSortName"
    } else {
        "LabelSortTitle"
    };
    main.push(field("ForcedSortName", sort_label, FieldKind::Text));
    main.push(field("DateCreated", "LabelDateAdded", FieldKind::Date));
    if kind == "Series" {
        main.push(field(
            "Status",
            "LabelStatus",
            FieldKind::Choice(status_choices(text)),
        ));
    }
    if matches!(kind, "Audio" | "MusicAlbum" | "MusicVideo") {
        main.push(field("ArtistItems", "LabelArtists", FieldKind::NamedLines));
        main.push(field(
            "AlbumArtists",
            "LabelAlbumArtists",
            FieldKind::NamedLines,
        ));
    }
    if matches!(kind, "Audio" | "MusicVideo") {
        main.push(field("Album", "LabelAlbum", FieldKind::Text));
    }
    if let Some(label) = parent_number_label(kind) {
        main.push(field("ParentIndexNumber", label, FieldKind::OptionalNumber));
    }
    if let Some(label) = number_label(kind) {
        main.push(field("IndexNumber", label, FieldKind::OptionalNumber));
    }
    main
}

/// The ratings, texts, dates, display order and lists.
fn description_fields(item: &Value, options: &Value, text: Translations) -> Vec<ConfigField> {
    let kind = kind_of(item);
    let is_video = item.get("MediaType").and_then(Value::as_str) == Some("Video");
    let is_person = kind == "Person";
    let by_name = matches!(kind, "Person" | "Genre" | "Studio" | "MusicGenre");
    let field = ConfigField::new;
    let mut main = Vec::new();
    if !by_name {
        main.push(field(
            "CommunityRating",
            "LabelCommunityRating",
            FieldKind::OptionalDecimal,
        ));
    }
    if matches!(kind, "Movie" | "Trailer") {
        main.push(field(
            "CriticRating",
            "LabelCriticRating",
            FieldKind::OptionalDecimal,
        ));
    }
    main.push(field("Taglines", "LabelTagline", FieldKind::Lines));
    main.push(field("Overview", "LabelOverview", FieldKind::Paragraph));
    let (date_label, year_label, end_label) = if is_person {
        ("LabelBirthDate", "LabelBirthYear", "LabelDeathDate")
    } else {
        ("LabelReleaseDate", "LabelYear", "LabelEndDate")
    };
    main.push(field("PremiereDate", date_label, FieldKind::Date));
    main.push(field(
        "ProductionYear",
        year_label,
        FieldKind::OptionalNumber,
    ));
    if matches!(kind, "Series" | "Person") {
        main.push(field("EndDate", end_label, FieldKind::Date));
    }
    if is_person {
        main.push(field(
            "ProductionLocations",
            "BirthLocation",
            FieldKind::Lines,
        ));
    }
    if !by_name {
        let ratings = rating_choices(item, options);
        main.push(field(
            "OfficialRating",
            "LabelParentalRating",
            FieldKind::Choice(ratings.clone()),
        ));
        main.push(field(
            "CustomRating",
            "LabelCustomRating",
            FieldKind::Choice(ratings),
        ));
    }
    if is_video {
        main.push(field(
            "AspectRatio",
            "LabelOriginalAspectRatio",
            FieldKind::Text,
        ));
    }
    if let Some(orders) = display_orders(kind, text) {
        main.push(field(
            "DisplayOrder",
            "LabelDisplayOrder",
            FieldKind::Choice(orders),
        ));
    }
    if !by_name {
        main.push(field("Genres", "Genres", FieldKind::Lines));
        main.push(field("Studios", "Studios", FieldKind::NamedLines));
    }
    main.push(field("Tags", "Tags", FieldKind::Lines));
    main
}

/// Where a special airs among the regular episodes.
fn special_episode_section() -> ConfigSection {
    let field = ConfigField::new;
    ConfigSection {
        title: "HeaderSpecialEpisodeInfo",
        fields: vec![
            field(
                "AirsBeforeSeasonNumber",
                "LabelAirsBeforeSeason",
                FieldKind::OptionalNumber,
            ),
            field(
                "AirsAfterSeasonNumber",
                "LabelAirsAfterSeason",
                FieldKind::OptionalNumber,
            ),
            field(
                "AirsBeforeEpisodeNumber",
                "LabelAirsBeforeEpisode",
                FieldKind::OptionalNumber,
            ),
        ],
    }
}

/// The metadata settings and which fields a refresh may change.
fn settings_sections(kind: &str, options: &Value, text: Translations) -> [ConfigSection; 2] {
    let field = ConfigField::new;
    [
        ConfigSection {
            title: "HeaderMetadataSettings",
            fields: vec![
                field(
                    "PreferredMetadataLanguage",
                    "LabelMetadataDownloadLanguage",
                    FieldKind::Choice(language_choices(options)),
                ),
                field(
                    "PreferredMetadataCountryCode",
                    "LabelCountry",
                    FieldKind::Choice(country_choices(options)),
                ),
                field("LockData", "LabelLockItemToPreventChanges", FieldKind::Flag),
            ],
        },
        ConfigSection {
            title: "HeaderEnabledFields",
            fields: vec![
                field(
                    "LockedFields",
                    "HeaderEnabledFields",
                    FieldKind::Unticked(locked_field_choices(kind, text)),
                )
                .with_help("HeaderEnabledFieldsHelp"),
            ],
        },
    ]
}

/// The label of `IndexNumber`, for the types that show it.
fn number_label(kind: &str) -> Option<&'static str> {
    match kind {
        "Episode" => Some("LabelEpisodeNumber"),
        "Season" => Some("LabelSeasonNumber"),
        "Audio" => Some("LabelTrackNumber"),
        _ => None,
    }
}

/// The label of `ParentIndexNumber`, for the types that show it.
fn parent_number_label(kind: &str) -> Option<&'static str> {
    match kind {
        "Episode" => Some("LabelSeasonNumber"),
        "Audio" => Some("LabelDiscNumber"),
        _ => None,
    }
}

/// A choice with a translated label.
fn choice(value: &str, label: &'static str, text: Translations) -> Choice {
    Choice {
        value: value.to_owned(),
        label: text.get(label).to_owned(),
    }
}

/// A series' status (none, continuing, ended, unreleased).
fn status_choices(text: Translations) -> Vec<Choice> {
    vec![
        Choice {
            value: String::new(),
            label: String::new(),
        },
        choice("Continuing", "Continuing", text),
        choice("Ended", "Ended", text),
        choice("Unreleased", "Unreleased", text),
    ]
}

/// The display orders of a collection or series.
fn display_orders(kind: &str, text: Translations) -> Option<Vec<Choice>> {
    let named = |value: &str, label: &str| Choice {
        value: value.to_owned(),
        label: label.to_owned(),
    };
    match kind {
        "BoxSet" => Some(vec![
            choice("Default", "DateModified", text),
            choice("SortName", "SortName", text),
            choice("PremiereDate", "ReleaseDate", text),
        ]),
        "Series" => Some(vec![
            choice("", "Aired", text),
            choice("originalAirDate", "OriginalAirDate", text),
            choice("absolute", "Absolute", text),
            named("dvd", "DVD"),
            choice("digital", "Digital", text),
            choice("storyArc", "StoryArc", text),
            choice("production", "Production", text),
            named("tv", "TV"),
            choice("alternate", "FoxdenAlternate", text),
            choice("regional", "FoxdenRegional", text),
            choice("altdvd", "FoxdenAlternateDvd", text),
        ]),
        _ => None,
    }
}

/// The parental ratings the server knows, after none; the item's own
/// when it is not one of them.
fn rating_choices(item: &Value, options: &Value) -> Vec<Choice> {
    let mut choices = vec![Choice {
        value: String::new(),
        label: String::new(),
    }];
    let ratings = options
        .get("ParentalRatingOptions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|rating| rating.get("Name").and_then(Value::as_str));
    for name in ratings {
        if !choices.iter().any(|known| known.value == name) {
            choices.push(Choice {
                value: name.to_owned(),
                label: name.to_owned(),
            });
        }
    }
    for key in ["OfficialRating", "CustomRating"] {
        if let Some(own) = item.get(key).and_then(Value::as_str)
            && !choices.iter().any(|known| known.value == own)
        {
            choices.push(Choice {
                value: own.to_owned(),
                label: own.to_owned(),
            });
        }
    }
    choices
}

/// The metadata languages (two-letter codes), after none.
fn language_choices(options: &Value) -> Vec<Choice> {
    named_choices(options, "Cultures", "TwoLetterISOLanguageName")
}

/// The metadata countries (two-letter codes), after none.
fn country_choices(options: &Value) -> Vec<Choice> {
    named_choices(options, "Countries", "TwoLetterISORegionName")
}

/// `options[list]` as choices of their `code`, labelled with their
/// display names, after none.
fn named_choices(options: &Value, list: &str, code: &str) -> Vec<Choice> {
    let mut choices = vec![Choice {
        value: String::new(),
        label: String::new(),
    }];
    for entry in options
        .get(list)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(value), Some(label)) = (
            entry.get(code).and_then(Value::as_str),
            entry.get("DisplayName").and_then(Value::as_str),
        ) else {
            continue;
        };
        choices.push(Choice {
            value: value.to_owned(),
            label: label.to_owned(),
        });
    }
    choices
}

/// The fields a refresh may change (ticked) or not (`LockedFields`).
fn locked_field_choices(kind: &str, text: Translations) -> Vec<Choice> {
    let mut choices = vec![
        choice("Name", "Name", text),
        choice("Overview", "Overview", text),
        choice("Genres", "Genres", text),
        choice("OfficialRating", "ParentalRating", text),
        choice("Cast", "People", text),
    ];
    if kind == "Person" {
        choices.push(choice("ProductionLocations", "BirthLocation", text));
    } else {
        choices.push(choice("ProductionLocations", "ProductionLocations", text));
    }
    if kind == "Series" {
        choices.push(choice("Runtime", "Runtime", text));
    }
    choices.push(choice("Studios", "Studios", text));
    choices.push(choice("Tags", "Tags", text));
    choices
}

/// The external ids the server offers for the item.
fn external_id_infos(options: &Value) -> impl Iterator<Item = &Map<String, Value>> {
    options
        .get("ExternalIdInfos")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
}

/// The external id fields (`LabelDynamicExternalId`), under their header.
fn external_ids(item: &Value, options: &Value, text: Translations) -> Option<AnyView> {
    let stored = item.get("ProviderIds");
    let mut fields: Vec<AnyView> = Vec::new();
    for info in external_id_infos(options) {
        let Some(key) = info.get("Key").and_then(Value::as_str) else {
            continue;
        };
        let name = info.get("Name").and_then(Value::as_str).unwrap_or(key);
        let full_name = match info.get("Type").and_then(Value::as_str) {
            Some(kind) if !kind.is_empty() => format!("{name} {kind}"),
            _ => name.to_owned(),
        };
        let value = stored
            .and_then(|ids| ids.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let field_name = format!("{EXTERNAL_ID_PREFIX}{key}");
        let label = text.format("LabelDynamicExternalId", &full_name);
        fields.push(
            view! {
                <label class="settings-field">
                    {label}
                    <input class="text-field" type="text" name=field_name value=value autocomplete="off"/>
                </label>
            }
            .into_any(),
        );
    }
    if fields.is_empty() {
        return None;
    }
    Some(
        view! {
            <h2>{text.get("HeaderExternalIds")}</h2>
            {fields}
        }
        .into_any(),
    )
}
