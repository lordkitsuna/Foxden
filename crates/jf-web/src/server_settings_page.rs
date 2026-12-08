//! The dashboard's server settings, as jellyfin-web's: General
//! (`/web/dashboard/settings`: server name, display language, cache and
//! metadata folders, Quick Connect, scan and image concurrency, from
//! `/System/Configuration`), Networking (`/web/dashboard/networking`:
//! the `network` named configuration) and the libraries' default
//! metadata language and country (`/web/dashboard/libraries/metadata`).
//! Plain forms (`config_form`).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use jf_model::generated::objects::CountryInfo;
use jf_model::generated::objects::CultureDto;
use jf_model::generated::objects::LocalizationOption;
use leptos::prelude::*;
use serde_json::Value;

use crate::api_client::ApiClient;
use crate::api_client::ApiFailure;
use crate::app_shell::AppShell;
use crate::caller::Caller;
use crate::config_form;
use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::dashboard_nav::DashboardFrame;
use crate::dashboard_nav::DashboardPage;
use crate::dashboard_page;
use crate::page_error::PageError;
use crate::page_shell;
use crate::page_shell::Hydration;
use crate::page_shell::Page;
use crate::posted_form::PostedForm;
use crate::translations::Translations;
use crate::user_data_change;
use crate::web_state::WebState;

/// A settings page: where its configuration is read and written, and
/// where its form posts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsKind {
    General,
    Networking,
    Metadata,
}

impl SettingsKind {
    fn api_path(self) -> &'static str {
        match self {
            Self::General | Self::Metadata => "/System/Configuration",
            Self::Networking => "/System/Configuration/network",
        }
    }

    fn page_path(self) -> &'static str {
        match self {
            Self::General => "web/dashboard/settings",
            Self::Networking => "web/dashboard/networking",
            Self::Metadata => "web/dashboard/libraries/metadata",
        }
    }

    fn dashboard_page(self) -> DashboardPage {
        match self {
            Self::General => DashboardPage::General,
            Self::Networking => DashboardPage::Networking,
            Self::Metadata => DashboardPage::Metadata,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Networking => "TabNetworking",
            Self::Metadata => "LabelMetadata",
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
            Self::Networking => Ok(network_sections(text)),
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

/// jellyfin-web's networking settings.
fn network_sections(text: Translations) -> Vec<ConfigSection> {
    vec![
        address_section(),
        https_section(),
        remote_access_section(text),
        ip_versions_section(),
        discovery_section(),
        published_section(),
    ]
}

/// The server address section.
fn address_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderServerAddressSettings",
        fields: vec![
            ConfigField::new(
                "InternalHttpPort",
                "LabelLocalHttpServerPortNumber",
                FieldKind::Number,
            )
            .with_help("LabelLocalHttpServerPortNumberHelp"),
            ConfigField::new("EnableHttps", "LabelEnableHttps", FieldKind::Flag)
                .with_help("LabelEnableHttpsHelp"),
            ConfigField::new("InternalHttpsPort", "LabelHttpsPort", FieldKind::Number)
                .with_help("LabelHttpsPortHelp"),
            ConfigField::new("BaseUrl", "LabelBaseUrl", FieldKind::Text)
                .with_help("LabelBaseUrlHelp"),
            ConfigField::new(
                "LocalNetworkAddresses",
                "LabelBindToLocalNetworkAddress",
                FieldKind::List,
            )
            .with_help("LabelBindToLocalNetworkAddressHelp"),
            ConfigField::new("LocalNetworkSubnets", "LabelLanNetworks", FieldKind::List)
                .with_help("LanNetworksHelp"),
            ConfigField::new("KnownProxies", "LabelKnownProxies", FieldKind::List)
                .with_help("KnownProxiesHelp"),
        ],
    }
}

/// The HTTPS section.
fn https_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderHttpsSettings",
        fields: vec![
            ConfigField::new("RequireHttps", "LabelRequireHttps", FieldKind::Flag)
                .with_help("LabelRequireHttpsHelp"),
            ConfigField::new(
                "CertificatePath",
                "LabelCustomCertificatePath",
                FieldKind::Text,
            )
            .with_help("LabelCustomCertificatePathHelp"),
            ConfigField::new(
                "CertificatePassword",
                "LabelCertificatePassword",
                FieldKind::Secret,
            )
            .with_help("LabelCertificatePasswordHelp"),
        ],
    }
}

/// The remote access section.
fn remote_access_section(text: Translations) -> ConfigSection {
    let filter_modes = vec![
        Choice {
            value: "false".to_owned(),
            label: text.get("Whitelist").to_owned(),
        },
        Choice {
            value: "true".to_owned(),
            label: text.get("Blacklist").to_owned(),
        },
    ];
    ConfigSection {
        title: "HeaderRemoteAccessSettings",
        fields: vec![
            ConfigField::new("EnableRemoteAccess", "AllowRemoteAccess", FieldKind::Flag)
                .with_help("AllowRemoteAccessHelp"),
            ConfigField::new(
                "RemoteIPFilter",
                "LabelAllowedRemoteAddresses",
                FieldKind::List,
            )
            .with_help("AllowedRemoteAddressesHelp"),
            ConfigField::new(
                "IsRemoteIPFilterBlacklist",
                "LabelAllowedRemoteAddressesMode",
                FieldKind::Choice(filter_modes),
            ),
            ConfigField::new("PublicHttpPort", "LabelPublicHttpPort", FieldKind::Number)
                .with_help("LabelPublicHttpPortHelp"),
            ConfigField::new("PublicHttpsPort", "LabelPublicHttpsPort", FieldKind::Number)
                .with_help("LabelPublicHttpsPortHelp"),
        ],
    }
}

/// The IP versions section.
fn ip_versions_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderNetworking",
        fields: vec![
            ConfigField::new("EnableIPv4", "LabelEnableIP4", FieldKind::Flag)
                .with_help("LabelEnableIP4Help"),
            ConfigField::new("EnableIPv6", "LabelEnableIP6", FieldKind::Flag)
                .with_help("LabelEnableIP6Help"),
        ],
    }
}

/// The auto discovery section.
fn discovery_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderAutoDiscovery",
        fields: vec![
            ConfigField::new("AutoDiscovery", "LabelAutomaticDiscovery", FieldKind::Flag)
                .with_help("LabelAutomaticDiscoveryHelp"),
        ],
    }
}

/// The published addresses section.
fn published_section() -> ConfigSection {
    ConfigSection {
        title: "HeaderPortRanges",
        fields: vec![
            ConfigField::new(
                "PublishedServerUriBySubnet",
                "LabelPublishedServerUri",
                FieldKind::List,
            )
            .with_help("LabelPublishedServerUriHelp"),
        ],
    }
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
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &headers, &body, SettingsKind::Metadata).await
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
    let title = text.get(kind.title());
    let spoilers = shell.spoilers;
    let body = move || {
        let form = config_form::render(sections, &config, kind.page_path(), text);
        view! {
            <AppShell shell=shell>
                <h1 class="page-title">{title}</h1>
                <DashboardFrame current=kind.dashboard_page()>{form}</DashboardFrame>
            </AppShell>
        }
    };
    let page = Page {
        title,
        caller,
        options: &state.options,
        hydration: Hydration::None,
        spoilers,
    };
    Ok(page_shell::render(page, body))
}

/// `POST /web/dashboard/settings`.
pub async fn save_general(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &headers, &body, SettingsKind::General).await
}

/// `POST /web/dashboard/networking`.
pub async fn save_networking(
    State(state): State<WebState>,
    caller: Caller,
    headers: HeaderMap,
    body: String,
) -> Result<Response, PageError> {
    save(&state, &caller, &headers, &body, SettingsKind::Networking).await
}

async fn save(
    state: &WebState,
    caller: &Caller,
    headers: &HeaderMap,
    body: &str,
    kind: SettingsKind,
) -> Result<Response, PageError> {
    if user_data_change::is_cross_site(headers) {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    dashboard_page::admin_shell(&state.api, caller).await?;
    let text = caller.translations();
    let (config, sections) = futures_util::join!(
        state.api.get::<Value>(caller, kind.api_path()),
        kind.sections(&state.api, caller, text),
    );
    let (mut config, sections) = (config?, sections?);
    config_form::apply(&sections, &mut config, &PostedForm::parse(body));
    state
        .api
        .post_ignoring_answer(caller, kind.api_path(), &config)
        .await?;
    Ok(Redirect::to(
        &caller
            .base()
            .web(kind.page_path().trim_start_matches("web/")),
    )
    .into_response())
}
