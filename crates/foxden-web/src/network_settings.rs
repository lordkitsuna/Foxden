//! The networking settings' fields (jellyfin-web's networking page, the
//! `network` named configuration), shown by `server_settings_page`.

use crate::config_form::Choice;
use crate::config_form::ConfigField;
use crate::config_form::ConfigSection;
use crate::config_form::FieldKind;
use crate::translations::Translations;

/// jellyfin-web's networking settings.
pub fn sections(text: Translations) -> Vec<ConfigSection> {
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
