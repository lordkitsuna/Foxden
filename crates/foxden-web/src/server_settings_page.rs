//! The dashboard's server settings, as jellyfin-web's: General
//! (`/web/dashboard/settings`: server name, display language, cache and
//! metadata folders, Quick Connect, scan and image concurrency, from
//! `/System/Configuration`), Networking (`/web/dashboard/networking`:
//! the `network` named configuration), Branding
//! (`/web/dashboard/branding`: the `branding` one, `branding_page`),
//! the libraries' default metadata language and country (`/web/dashboard/libraries/metadata`),
//! their display (`/web/dashboard/libraries/display`), the playback
//! pages (`playback_settings`, trickplay's fields in `TrickplayOptions`)
//! the rustpiped address (`/web/dashboard/subscriptions`) and the
//! Denkeeper connection (`/web/dashboard/denkeeper`, ADR 0081).
//! Plain forms (`config_form`).

use axum::extract::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use foxden_model::generated::objects::CountryInfo;
use foxden_model::generated::objects::CultureDto;
use foxden_model::generated::objects::LocalizationOption;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::branding_page;
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::library_scan_settings::LibraryScanSettings;
use crate::network_settings;
use crate::page_error::PageError;
use crate::playback_settings;
use crate::posted_form::PostedForm;
use crate::shell_data::ShellData;
use crate::translations::Translations;
use crate::web_state::WebState;

/// A settings page: where its configuration is read and written, and
/// where its form posts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsKind {
    General,
    Networking,
    Branding,
    Metadata,
    /// The libraries' display (jellyfin-web's Libraries > Display).
    LibraryDisplay,
    Trickplay,
    /// The rustpiped instance users link their accounts at (ADR 0010).
    Subscriptions,
    /// Our own: the Denkeeper instance asked about missing episodes
    /// (ADR 0081).
    Denkeeper,
    Resume,
    Streaming,
    /// Our own: how many streams one user may have made at once.
    StreamLimits,
    /// Our own: the trickplay folder (ADR 0071).
    Storage,
    Transcoding,
}

impl SettingsKind {
    fn api_path(self) -> &'static str {
        match self {
            Self::General
            | Self::Metadata
            | Self::LibraryDisplay
            | Self::Trickplay
            | Self::Resume
            | Self::Streaming => "/System/Configuration",
            Self::Transcoding => "/System/Configuration/encoding",
            Self::Networking => "/System/Configuration/network",
            Self::Branding => "/System/Configuration/branding",
            Self::Subscriptions => "/foxden/Rustpiped/Settings",
            Self::Denkeeper => "/foxden/Denkeeper/Settings",
            Self::StreamLimits => "/foxden/Streaming/Settings",
            Self::Storage => "/foxden/System/Storage",
        }
    }

    fn page_path(self) -> &'static str {
        match self {
            Self::General => "web/dashboard/settings",
            Self::Networking => "web/dashboard/networking",
            Self::Branding => "web/dashboard/branding",
            Self::Metadata => "web/dashboard/libraries/metadata",
            Self::LibraryDisplay => "web/dashboard/libraries/display",
            Self::Trickplay => "web/dashboard/playback/trickplay",
            Self::Subscriptions => "web/dashboard/subscriptions",
            Self::Denkeeper => "web/dashboard/denkeeper",
            Self::Resume => "web/dashboard/playback/resume",
            Self::Streaming => "web/dashboard/playback/streaming",
            Self::StreamLimits => "web/dashboard/playback/streamlimits",
            Self::Storage => "web/dashboard/playback/storage",
            Self::Transcoding => "web/dashboard/playback/transcoding",
        }
    }

    fn dashboard_page(self) -> DashboardPage {
        match self {
            Self::General => DashboardPage::General,
            Self::Networking => DashboardPage::Networking,
            Self::Branding => DashboardPage::Branding,
            Self::Metadata => DashboardPage::Metadata,
            Self::LibraryDisplay => DashboardPage::LibraryDisplay,
            Self::Trickplay => DashboardPage::Trickplay,
            Self::Subscriptions => DashboardPage::Subscriptions,
            Self::Denkeeper => DashboardPage::Denkeeper,
            Self::Resume => DashboardPage::Resume,
            Self::Streaming => DashboardPage::Streaming,
            Self::StreamLimits => DashboardPage::StreamLimits,
            Self::Storage => DashboardPage::Storage,
            Self::Transcoding => DashboardPage::Transcoding,
        }
    }

    /// The object in the configuration the fields are in, if not the
    /// configuration itself.
    fn scope(self) -> Option<&'static str> {
        match self {
            Self::Trickplay => Some("TrickplayOptions"),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Networking => "TabNetworking",
            Self::Branding => "HeaderBranding",
            Self::Metadata => "LabelMetadata",
            Self::LibraryDisplay => "Display",
            Self::Trickplay => "Trickplay",
            Self::Subscriptions => "FoxdenSubscriptions",
            Self::Denkeeper => "FoxdenDenkeeper",
            Self::Resume => "ButtonResume",
            Self::Streaming => "TabStreaming",
            Self::StreamLimits => "FoxdenStreamLimits",
            Self::Storage => "FoxdenStorage",
            Self::Transcoding => "Transcoding",
        }
    }

    /// The page's fields; the general page's languages are asked of the
    /// server.
    async fn sections(
        self,
        api: &ApiClient,
        caller: &Caller,
        text: Translations,
    ) -> Result<Vec<ConfigSection>, ApiFailure> {
        match self {
            Self::General => {
                let languages: Vec<LocalizationOption> =
                    api.get(caller, "/Localization/Options").await?;
                Ok(general_sections(&languages))
            }
            Self::Networking => Ok(network_settings::sections(text)),
            Self::Branding => Ok(vec![ConfigSection {
                title: "HeaderBranding",
                fields: vec![
                    ConfigField::new(
                        "LoginDisclaimer",
                        "LabelLoginDisclaimer",
                        FieldKind::Paragraph,
                    )
                    .with_help("LabelLoginDisclaimerHelp"),
                    ConfigField::new("CustomCss", "LabelCustomCss", FieldKind::Paragraph)
                        .with_help("LabelCustomCssHelp"),
                    ConfigField::new("SplashscreenEnabled", "EnableSplashScreen", FieldKind::Flag),
                ],
            }]),
            Self::Subscriptions => Ok(vec![ConfigSection {
                title: "FoxdenSubscriptions",
                fields: vec![
                    ConfigField::new("Address", "FoxdenRustpipedAddress", FieldKind::Text)
                        .with_help("FoxdenRustpipedAddressHelp"),
                ],
            }]),
            Self::Denkeeper => Ok(vec![ConfigSection {
                title: "FoxdenDenkeeper",
                fields: vec![
                    ConfigField::new("Address", "FoxdenDenkeeperAddress", FieldKind::Text)
                        .with_help("FoxdenDenkeeperAddressHelp"),
                    ConfigField::new("ApiKey", "FoxdenDenkeeperKey", FieldKind::Secret)
                        .with_help("FoxdenDenkeeperKeyHelp"),
                ],
            }]),
            Self::Resume => Ok(playback_settings::resume_sections()),
            Self::Streaming => Ok(playback_settings::streaming_sections()),
            Self::StreamLimits => Ok(vec![ConfigSection {
                title: "FoxdenStreamLimits",
                fields: vec![
                    ConfigField::new(
                        "MaxStreamsPerUser",
                        "FoxdenMaxStreamsPerUser",
                        FieldKind::Number,
                    )
                    .with_help("FoxdenMaxStreamsPerUserHelp"),
                ],
            }]),
            Self::Storage => Ok(vec![ConfigSection {
                title: "FoxdenStorage",
                fields: vec![
                    ConfigField::new("TrickplayPath", "FoxdenTrickplayPath", FieldKind::Text)
                        .with_help("FoxdenTrickplayPathHelp"),
                ],
            }]),
            Self::Transcoding => Ok(playback_settings::transcoding_sections(text)),
            Self::LibraryDisplay => Ok(library_display_sections()),
            Self::Trickplay => Ok(playback_settings::trickplay_sections()),
            Self::Metadata => {
                let (languages, countries) = metadata_choices(api, caller).await?;
                Ok(vec![ConfigSection {
                    title: "HeaderPreferredMetadataLanguage",
                    fields: vec![
                        ConfigField::new(
                            "PreferredMetadataLanguage",
                            "LabelLanguage",
                            FieldKind::Choice(languages),
                        )
                        .with_help("DefaultMetadataLangaugeDescription"),
                        ConfigField::new(
                            "MetadataCountryCode",
                            "LabelCountry",
                            FieldKind::Choice(countries),
                        ),
                    ],
                }])
            }
        }
    }
}

/// jellyfin-web's library display settings that the server acts on; its
/// date added choice is left out (scans take the file's write time), as
/// is its NFO page (we write no NFO files, ADR 0018).
fn library_display_sections() -> Vec<ConfigSection> {
    let flag =
        |key: &'static str, label: &'static str| ConfigField::new(key, label, FieldKind::Flag);
    vec![ConfigSection {
        title: "Display",
        fields: vec![
            flag("EnableFolderView", "OptionDisplayFolderView")
                .with_help("OptionDisplayFolderViewHelp"),
            flag(
                "DisplaySpecialsWithinSeasons",
                "LabelDisplaySpecialsWithinSeasons",
            ),
            flag(
                "EnableGroupingMoviesIntoCollections",
                "LabelGroupMoviesIntoCollections",
            )
            .with_help("LabelGroupMoviesIntoCollectionsHelp"),
            flag(
                "EnableGroupingShowsIntoCollections",
                "LabelGroupShowsIntoCollections",
            )
            .with_help("LabelGroupShowsIntoCollectionsHelp"),
            flag(
                "EnableExternalContentInSuggestions",
                "OptionEnableExternalContentInSuggestions",
            )
            .with_help("OptionEnableExternalContentInSuggestionsHelp"),
        ],
    }]
}

/// The metadata languages and countries (`/Localization/Cultures`,
/// `/Localization/Countries`, valued by two-letter codes as
/// jellyfin-web's), each list with "none" first.
pub async fn metadata_choices(
    api: &ApiClient,
    caller: &Caller,
) -> Result<(Vec<Choice>, Vec<Choice>), ApiFailure> {
    let (cultures, countries) = futures_util::join!(
        api.get::<Vec<CultureDto>>(caller, "/Localization/Cultures"),
        api.get::<Vec<CountryInfo>>(caller, "/Localization/Countries"),
    );
    let none = || Choice {
        value: String::new(),
        label: String::new(),
    };
    let mut languages = vec![none()];
    for culture in cultures? {
        languages.push(Choice {
            value: culture.two_letter_iso_language_name,
            label: culture.display_name,
        });
    }
    let mut regions = vec![none()];
    for country in countries? {
        if let (Some(value), Some(label)) =
            (country.two_letter_iso_region_name, country.display_name)
        {
            regions.push(Choice { value, label });
        }
    }
    Ok((languages, regions))
}

/// jellyfin-web's general settings.
fn general_sections(languages: &[LocalizationOption]) -> Vec<ConfigSection> {
    let languages = languages
        .iter()
        .filter_map(|option| {
            Some(Choice {
                value: option.value.clone()?,
                label: option.name.clone()?,
            })
        })
        .collect();
    vec![
        ConfigSection {
            title: "Settings",
            fields: vec![
                ConfigField::new("ServerName", "LabelServerName", FieldKind::Text)
                    .with_help("LabelServerNameHelp"),
                ConfigField::new(
                    "UICulture",
                    "LabelPreferredDisplayLanguage",
                    FieldKind::Choice(languages),
                )
                .with_help("LabelDisplayLanguageHelp"),
            ],
        },
        ConfigSection {
            title: "HeaderPaths",
            fields: vec![
                ConfigField::new("CachePath", "LabelCachePath", FieldKind::Text)
                    .with_help("LabelCachePathHelp"),
                ConfigField::new("MetadataPath", "LabelMetadataPath", FieldKind::Text)
                    .with_help("LabelMetadataPathHelp"),
            ],
        },
        ConfigSection {
            title: "QuickConnect",
            fields: vec![ConfigField::new(
                "QuickConnectAvailable",
                "EnableQuickConnect",
                FieldKind::Flag,
            )],
        },
        ConfigSection {
            title: "HeaderPerformance",
            fields: vec![
                ConfigField::new(
                    "LibraryScanFanoutConcurrency",
                    "LibraryScanFanoutConcurrency",
                    FieldKind::Number,
                )
                .with_help("LibraryScanFanoutConcurrencyHelp"),
                ConfigField::new(
                    "ParallelImageEncodingLimit",
                    "LabelParallelImageEncodingLimit",
                    FieldKind::Number,
                )
                .with_help("LabelParallelImageEncodingLimitHelp"),
            ],
        },
    ]
}

/// `GET /web/dashboard/settings`.
pub async fn show_general(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::General).await
}

/// `GET /web/dashboard/libraries/metadata`.
pub async fn show_metadata(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::Metadata).await
}

/// `POST /web/dashboard/libraries/metadata`.
pub async fn save_metadata(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::Metadata).await
}

/// `GET /web/dashboard/playback/{resume|streaming|streamlimits|storage|transcoding|trickplay}`.
pub async fn show_playback(
    State(state): State<WebState>,
    Path(page): Path<String>,
    caller: Caller,
) -> Result<Response, PageError> {
    let Some(kind) = playback_kind(&page) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    show(&state, &caller, kind).await
}

/// `POST /web/dashboard/playback/{resume|streaming|streamlimits|storage|transcoding|trickplay}`.
pub async fn save_playback(
    State(state): State<WebState>,
    Path(page): Path<String>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    let Some(kind) = playback_kind(&page) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    save(&state, &caller, &body, kind).await
}

/// The playback page named in the address.
fn playback_kind(page: &str) -> Option<SettingsKind> {
    match page {
        "resume" => Some(SettingsKind::Resume),
        "streaming" => Some(SettingsKind::Streaming),
        "streamlimits" => Some(SettingsKind::StreamLimits),
        "storage" => Some(SettingsKind::Storage),
        "transcoding" => Some(SettingsKind::Transcoding),
        "trickplay" => Some(SettingsKind::Trickplay),
        _ => None,
    }
}

/// `GET /web/dashboard/networking`.
pub async fn show_networking(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::Networking).await
}

async fn show(
    state: &WebState,
    caller: &Caller,
    kind: SettingsKind,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, caller).await?;
    let text = caller.translations();
    let (config, sections) = futures_util::join!(
        state.api.get::<Value>(caller, kind.api_path()),
        kind.sections(&state.api, caller, text),
    );
    let (config, sections) = (config?, sections?);
    render(state, caller, shell, kind, config, sections, None).await
}

/// The page of `kind` showing `config` (as the server answers it), with
/// the reasons the server `refused` a save above the form.
async fn render(
    state: &WebState,
    caller: &Caller,
    shell: ShellData,
    kind: SettingsKind,
    config: Value,
    sections: Vec<ConfigSection>,
    refused: Option<Vec<String>>,
) -> Result<Response, PageError> {
    let text = caller.translations();
    let scan = match kind {
        SettingsKind::LibraryDisplay => Some(LibraryScanSettings::load(&state.api, caller).await?),
        _ => None,
    };
    let title = text.get(kind.title());
    let config = match kind.scope() {
        Some(scope) => config[scope].clone(),
        None => config,
    };
    let content = move || {
        let refused = refused.map(|problems| refused_view(kind, problems, text));
        let splash =
            (kind == SettingsKind::Branding).then(|| branding_page::splash_section(&config, text));
        let scan = scan.map(|scan| scan.section(text));
        let form = config_form::render(sections, &config, kind.page_path(), text);
        view! { {refused}{form}{splash}{scan} }
    };
    Ok(dashboard_page::render_page(
        state,
        caller,
        shell,
        title,
        kind.dashboard_page(),
        content,
    ))
}

/// The server's reasons for refusing a save of `kind`.
fn refused_view(
    kind: SettingsKind,
    problems: Vec<String>,
    text: Translations,
) -> impl IntoView + use<> {
    let mut items = Vec::new();
    for problem in problems {
        items.push(view! { <li>{problem}</li> });
    }
    // The form does not show a typed API key again.
    let secret_again =
        (kind == SettingsKind::Denkeeper).then(|| view! { <p>{text.get("FoxdenSecretAgain")}</p> });
    view! {
        <div class="settings-hint" role="alert">
            <p>{text.get("FoxdenProviderRefused")}</p>
            <ul>{items}</ul>
            {secret_again}
        </div>
    }
}

/// `POST /web/dashboard/settings`.
pub async fn save_general(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::General).await
}

/// `GET /web/dashboard/branding`.
pub async fn show_branding(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::Branding).await
}

/// `POST /web/dashboard/branding`.
pub async fn save_branding(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::Branding).await
}

/// `GET /web/dashboard/libraries/display`.
pub async fn show_library_display(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::LibraryDisplay).await
}

/// `POST /web/dashboard/libraries/display`.
pub async fn save_library_display(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::LibraryDisplay).await
}

/// `GET /web/dashboard/subscriptions`.
pub async fn show_subscriptions(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::Subscriptions).await
}

/// `POST /web/dashboard/subscriptions`.
pub async fn save_subscriptions(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::Subscriptions).await
}

/// `GET /web/dashboard/denkeeper`.
pub async fn show_denkeeper(
    State(state): State<WebState>,
    caller: Caller,
) -> Result<Response, PageError> {
    show(&state, &caller, SettingsKind::Denkeeper).await
}

/// `POST /web/dashboard/denkeeper`.
pub async fn save_denkeeper(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::Denkeeper).await
}

/// `POST /web/dashboard/networking`.
pub async fn save_networking(
    State(state): State<WebState>,
    caller: Caller,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &body, SettingsKind::Networking).await
}

async fn save(
    state: &WebState,
    caller: &Caller,
    body: &str,
    kind: SettingsKind,
) -> Result<Response, PageError> {
    let shell = dashboard_page::admin_shell(&state.api, caller).await?;
    let text = caller.translations();
    let (config, sections) = futures_util::join!(
        state.api.get::<Value>(caller, kind.api_path()),
        kind.sections(&state.api, caller, text),
    );
    let (mut config, sections) = (config?, sections?);
    let posted = PostedForm::parse(body);
    match kind.scope() {
        Some(scope) => config_form::apply(&sections, &mut config[scope], &posted),
        None => config_form::apply(&sections, &mut config, &posted),
    }
    // A refused save (a folder overlapping a library, a Denkeeper that
    // does not answer) shows the server's reasons above the form as
    // posted, instead of an error page.
    if let Err(problems) = state
        .api
        .post_checked(caller, kind.api_path(), &config)
        .await?
    {
        let mut response =
            render(state, caller, shell, kind, config, sections, Some(problems)).await?;
        *response.status_mut() = StatusCode::UNPROCESSABLE_ENTITY;
        return Ok(response);
    }
    Ok(Redirect::to(
        &caller
            .base()
            .web(kind.page_path().trim_start_matches("web/")),
    )
    .into_response())
}
