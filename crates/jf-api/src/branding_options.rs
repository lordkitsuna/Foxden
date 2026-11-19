//! `BrandingOptions`: the `branding` named configuration
//! (`MediaBrowser.Model/Branding/BrandingOptions.cs`), kept in
//! `branding.toml` like the other configuration files.

use serde::Deserialize;
use serde::Serialize;

/// Login disclaimer, custom CSS and splash screen settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrandingOptions {
    #[serde(rename = "LoginDisclaimer", skip_serializing_if = "Option::is_none")]
    pub login_disclaimer: Option<String>,
    #[serde(rename = "CustomCss", skip_serializing_if = "Option::is_none")]
    pub custom_css: Option<String>,
    #[serde(rename = "SplashscreenEnabled")]
    pub splashscreen_enabled: bool,
    #[serde(
        rename = "SplashscreenLocation",
        skip_serializing_if = "Option::is_none"
    )]
    pub splashscreen_location: Option<String>,
}
