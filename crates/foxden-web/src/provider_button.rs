//! `ProviderButton`: an enabled OpenID Connect provider, as
//! `/foxden/SignIn/Providers` lists it, for a sign-in button.

use serde::Deserialize;

/// An enabled OpenID Connect provider, for a button.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ProviderButton {
    /// The provider's id (dashless).
    pub id: String,
    /// Its name, as the button shows it.
    pub name: String,
}
