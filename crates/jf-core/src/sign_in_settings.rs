//! `SignInSettings`: an external sign-in provider's settings (ADR 0063),
//! as an administrator writes them (JSON, PascalCase; absent fields take
//! their defaults). The provider's secret (an LDAP search account's
//! password, an OIDC client secret) is kept apart and never part of
//! these.

use std::str::FromStr;

use serde::Deserialize;
use serde::Serialize;
use serde_json::Value;
use url::Url;

/// The longest text setting.
const MAX_TEXT: usize = 2048;
/// The most OIDC scopes.
const MAX_SCOPES: usize = 20;

/// What kind of provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInKind {
    /// A directory checked by binding with the user's password.
    Ldap,
    /// An OpenID Connect identity provider (browser sign-in).
    Oidc,
}

impl SignInKind {
    /// Its name, as the API and the database write it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ldap => "Ldap",
            Self::Oidc => "Oidc",
        }
    }
}

/// A kind name that is neither `Ldap` nor `Oidc`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("Kind must be Ldap or Oidc.")]
pub struct UnknownSignInKind;

impl FromStr for SignInKind {
    type Err = UnknownSignInKind;

    /// The kind called `name` (any case).
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        [Self::Ldap, Self::Oidc]
            .into_iter()
            .find(|kind| kind.as_str().eq_ignore_ascii_case(name.trim()))
            .ok_or(UnknownSignInKind)
    }
}

/// A provider's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInSettings {
    /// An LDAP directory's.
    Ldap(LdapSettings),
    /// An OpenID Connect provider's.
    Oidc(OidcSettings),
}

/// An LDAP directory: the server searches for the user (as `bind_dn`, or
/// anonymously), then binds as the entry found with the password given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields, default)]
pub struct LdapSettings {
    /// `ldaps://host[:port]` or `ldap://host[:port]`.
    pub url: String,
    /// Upgrade an `ldap://` connection with StartTLS.
    pub start_tls: bool,
    /// Allow `ldap://` without StartTLS (passwords cross the network in
    /// the clear).
    pub allow_plaintext: bool,
    /// The search account's DN; empty to search anonymously.
    pub bind_dn: String,
    /// Where users are searched.
    pub base_dn: String,
    /// The search filter; `{username}` stands for the escaped name.
    pub user_filter: String,
    /// The attribute holding the user name.
    pub username_attribute: String,
    /// The attribute holding the entry's permanent id.
    pub subject_attribute: String,
    /// A group DN whose members alone may sign in; empty for anyone found.
    pub allowed_group: String,
    /// A group DN whose members are administrators; empty for none.
    pub admin_group: String,
    /// Make an account at a person's first sign-in.
    pub create_users: bool,
}

impl Default for LdapSettings {
    fn default() -> Self {
        Self {
            url: String::new(),
            start_tls: false,
            allow_plaintext: false,
            bind_dn: String::new(),
            base_dn: String::new(),
            user_filter: "(uid={username})".to_owned(),
            username_attribute: "uid".to_owned(),
            subject_attribute: "entryUUID".to_owned(),
            allowed_group: String::new(),
            admin_group: String::new(),
            create_users: false,
        }
    }
}

/// An OpenID Connect provider, signed in through with the authorization
/// code flow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields, default)]
pub struct OidcSettings {
    /// The issuer URL (`https://`; `http://` only on this machine).
    pub issuer: String,
    /// The client id the provider gave this server.
    pub client_id: String,
    /// The address the provider sends people back to, as registered
    /// there: this server's `{BaseUrl}/web/login/oidc/callback`, with the
    /// scheme and host people reach it by. Configured, never taken from a
    /// request (a forged `Host` must not choose where codes go).
    pub redirect_uri: String,
    /// The scopes asked for; `openid` among them.
    pub scopes: Vec<String>,
    /// The ID token claim holding the user name.
    pub username_claim: String,
    /// The ID token claim listing the person's groups.
    pub groups_claim: String,
    /// A group whose members alone may sign in; empty for anyone.
    pub allowed_group: String,
    /// A group whose members are administrators; empty for none.
    pub admin_group: String,
    /// Make an account at a person's first sign-in.
    pub create_users: bool,
}

impl Default for OidcSettings {
    fn default() -> Self {
        Self {
            issuer: String::new(),
            client_id: String::new(),
            redirect_uri: String::new(),
            scopes: vec!["openid".to_owned(), "profile".to_owned()],
            username_claim: "preferred_username".to_owned(),
            groups_claim: "groups".to_owned(),
            allowed_group: String::new(),
            admin_group: String::new(),
            create_users: false,
        }
    }
}

impl SignInSettings {
    /// `value` read as `kind`'s settings, or what is wrong with it.
    ///
    /// # Errors
    /// The problems, one sentence each.
    pub fn parse(kind: SignInKind, value: &Value) -> Result<Self, Vec<String>> {
        if !value.is_object() {
            return Err(vec!["Settings must be an object.".to_owned()]);
        }
        let settings = match kind {
            SignInKind::Ldap => {
                LdapSettings::deserialize(value).map(|ldap| Self::Ldap(ldap.trimmed()))
            }
            SignInKind::Oidc => {
                OidcSettings::deserialize(value).map(|oidc| Self::Oidc(oidc.trimmed()))
            }
        }
        .map_err(|error| vec![format!("The settings do not read: {error}.")])?;
        let problems = match &settings {
            Self::Ldap(ldap) => ldap.problems(),
            Self::Oidc(oidc) => oidc.problems(),
        };
        if problems.is_empty() {
            Ok(settings)
        } else {
            Err(problems)
        }
    }

    /// Which kind of provider these are for.
    #[must_use]
    pub const fn kind(&self) -> SignInKind {
        match self {
            Self::Ldap(_) => SignInKind::Ldap,
            Self::Oidc(_) => SignInKind::Oidc,
        }
    }

    /// As JSON, every field written.
    ///
    /// # Panics
    /// Never: the settings are plain strings, flags and lists.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let value = match self {
            Self::Ldap(ldap) => serde_json::to_value(ldap),
            Self::Oidc(oidc) => serde_json::to_value(oidc),
        };
        value.expect("settings are plain JSON")
    }
}

impl LdapSettings {
    /// These settings with surrounding spaces taken off their text.
    fn trimmed(mut self) -> Self {
        for text in [
            &mut self.url,
            &mut self.bind_dn,
            &mut self.base_dn,
            &mut self.user_filter,
            &mut self.username_attribute,
            &mut self.subject_attribute,
            &mut self.allowed_group,
            &mut self.admin_group,
        ] {
            trim(text);
        }
        self
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = too_long(&[
            ("Url", &self.url),
            ("BindDn", &self.bind_dn),
            ("BaseDn", &self.base_dn),
            ("UserFilter", &self.user_filter),
            ("UsernameAttribute", &self.username_attribute),
            ("SubjectAttribute", &self.subject_attribute),
            ("AllowedGroup", &self.allowed_group),
            ("AdminGroup", &self.admin_group),
        ]);
        let scheme = server_url(&self.url).map(|url| url.scheme().to_owned());
        if scheme.as_deref() == Some("ldaps") {
            if self.start_tls {
                problems.push("StartTls is for ldap:// URLs (ldaps:// is TLS already).".to_owned());
            }
        } else if scheme.as_deref() == Some("ldap") {
            if !self.start_tls && !self.allow_plaintext {
                problems.push(
                    "An ldap:// Url needs StartTls, or AllowPlaintext to send passwords in the clear."
                        .to_owned(),
                );
            }
        } else {
            problems.push("Url must be ldaps://host[:port] or ldap://host[:port].".to_owned());
        }
        if self.base_dn.trim().is_empty() {
            problems.push("BaseDn is required.".to_owned());
        }
        let filter = &self.user_filter;
        if !filter.starts_with('(')
            || !filter.ends_with(')')
            || !filter.contains("{username}")
            || !is_balanced(filter)
        {
            problems.push(
                "UserFilter must be an LDAP filter in parentheses with {username} in it."
                    .to_owned(),
            );
        }
        for (name, attribute) in [
            ("UsernameAttribute", &self.username_attribute),
            ("SubjectAttribute", &self.subject_attribute),
        ] {
            if !is_attribute_name(attribute) {
                problems.push(format!("{name} must be an attribute name."));
            }
        }
        problems
    }
}

impl OidcSettings {
    /// These settings with surrounding spaces taken off their text.
    fn trimmed(mut self) -> Self {
        for text in [
            &mut self.issuer,
            &mut self.client_id,
            &mut self.redirect_uri,
            &mut self.username_claim,
            &mut self.groups_claim,
            &mut self.allowed_group,
            &mut self.admin_group,
        ] {
            trim(text);
        }
        self
    }

    fn problems(&self) -> Vec<String> {
        let mut problems = too_long(&[
            ("Issuer", &self.issuer),
            ("ClientId", &self.client_id),
            ("RedirectUri", &self.redirect_uri),
            ("UsernameClaim", &self.username_claim),
            ("GroupsClaim", &self.groups_claim),
            ("AllowedGroup", &self.allowed_group),
            ("AdminGroup", &self.admin_group),
        ]);
        if !is_issuer(&self.issuer) {
            problems.push(
                "Issuer must be an https:// URL (http:// only for localhost, 127.0.0.1 or [::1])."
                    .to_owned(),
            );
        }
        if self.client_id.is_empty() {
            problems.push("ClientId is required.".to_owned());
        }
        if !is_redirect_uri(&self.redirect_uri) {
            problems.push(
                "RedirectUri must be an http:// or https:// URL without a fragment.".to_owned(),
            );
        }
        if self.scopes.len() > MAX_SCOPES
            || self.scopes.iter().any(|scope| {
                scope.is_empty() || scope.len() > MAX_TEXT || scope.contains(char::is_whitespace)
            })
        {
            problems.push(format!(
                "Scopes must be up to {MAX_SCOPES} words without spaces."
            ));
        }
        if !self.scopes.iter().any(|scope| scope == "openid") {
            problems.push("Scopes must include openid.".to_owned());
        }
        if self.username_claim.is_empty() {
            problems.push("UsernameClaim is required.".to_owned());
        }
        problems
    }
}

/// A problem for each of `fields` (name, value) longer than `MAX_TEXT`.
fn too_long(fields: &[(&str, &str)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, value) in fields {
        if value.chars().count() > MAX_TEXT {
            problems.push(format!("{name} is longer than {MAX_TEXT} characters."));
        }
    }
    problems
}

/// An LDAP attribute description: a letter, then letters, digits and
/// hyphens (or a numeric OID).
fn is_attribute_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if first.is_ascii_digit() {
        return name
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.');
    }
    first.is_ascii_alphabetic()
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '-')
}

/// Takes surrounding spaces off `text`.
fn trim(text: &mut String) {
    let trimmed = text.trim();
    if trimmed.len() != text.len() {
        *text = trimmed.to_owned();
    }
}

/// Whether `filter`'s parentheses pair up.
fn is_balanced(filter: &str) -> bool {
    let mut depth: usize = 0;
    for character in filter.chars() {
        match character {
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(outer) => depth = outer,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

/// `text` as the URL of a server: a host (and port) only, without user
/// information, a query or a fragment; the path empty or `/`.
fn server_url(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    let plain = url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && matches!(url.path(), "" | "/");
    plain.then_some(url)
}

/// `https://host[/path]`, or `http://` to this machine; no user
/// information, query or fragment.
fn is_issuer(issuer: &str) -> bool {
    let Ok(url) = Url::parse(issuer) else {
        return false;
    };
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let host = url.host_str().unwrap_or_default();
    plain
        && match url.scheme() {
            "https" => !host.is_empty(),
            "http" => matches!(host, "localhost" | "127.0.0.1" | "[::1]"),
            _ => false,
        }
}

/// An absolute `http(s)://` address with a host, without user info or a
/// fragment (RFC 6749 3.1.2).
fn is_redirect_uri(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    matches!(url.scheme(), "https" | "http")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ldap_settings_take_defaults_and_need_tls() {
        let value = json!({"Url": "ldaps://dir.example", "BaseDn": "ou=people,dc=example"});
        let Ok(SignInSettings::Ldap(ldap)) = SignInSettings::parse(SignInKind::Ldap, &value) else {
            panic!("valid LDAP settings");
        };
        assert_eq!(ldap.user_filter, "(uid={username})");
        assert_eq!(ldap.subject_attribute, "entryUUID");
        let plain = json!({"Url": "ldap://dir.example", "BaseDn": "dc=example"});
        let problems = SignInSettings::parse(SignInKind::Ldap, &plain).expect_err("no TLS");
        assert!(problems[0].contains("StartTls"), "{problems:?}");
        let allowed =
            json!({"Url": "ldap://dir.example", "BaseDn": "dc=example", "AllowPlaintext": true});
        assert!(
            SignInSettings::parse(SignInKind::Ldap, &allowed).is_ok(),
            "allowed in the clear"
        );
        for bad in [
            json!({"Url": "ldaps://d", "BaseDn": "dc=x", "UserFilter": "uid={username}"}),
            json!({"Url": "ldaps://d", "BaseDn": "dc=x", "SubjectAttribute": "entry UUID"}),
            json!({"Url": "ldaps://d", "BaseDn": ""}),
            json!({"Url": "https://d", "BaseDn": "dc=x"}),
            json!({"Url": "ldaps://d", "BaseDn": "dc=x", "Unknown": 1}),
            json!({"Url": "ldaps:///", "BaseDn": "dc=x"}),
            json!({"Url": "ldaps://a b", "BaseDn": "dc=x"}),
            json!({"Url": "ldaps://u@h", "BaseDn": "dc=x"}),
            json!({"Url": "ldaps://h/dc=x", "BaseDn": "dc=x"}),
            json!({"Url": "ldaps://d", "BaseDn": "dc=x", "UserFilter": "(|(uid={username})"}),
            json!(["ldaps://x", false, false, "", "dc=x"]),
        ] {
            assert!(
                SignInSettings::parse(SignInKind::Ldap, &bad).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn oidc_issuers_are_https_or_local() {
        let settings = |issuer: &str| json!({"Issuer": issuer, "ClientId": "jellyfin", "RedirectUri": "https://media.example/web/login/oidc/callback"});
        for good in [
            "https://id.example",
            "http://localhost:9000",
            "http://127.0.0.1/realm",
        ] {
            assert!(
                SignInSettings::parse(SignInKind::Oidc, &settings(good)).is_ok(),
                "{good}"
            );
        }
        for bad in [
            "http://id.example",
            "http://localhost.example.com",
            "ftp://x",
            "https://",
        ] {
            assert!(
                SignInSettings::parse(SignInKind::Oidc, &settings(bad)).is_err(),
                "{bad}"
            );
        }
        for redirect in [
            None,
            Some("/web/login/oidc/callback"),
            Some("javascript:alert(1)"),
            Some("https://user@media.example/cb"),
            Some("https://media.example/cb#x"),
        ] {
            let mut settings = json!({"Issuer": "https://id.example", "ClientId": "jellyfin"});
            if let Some(redirect) = redirect {
                settings["RedirectUri"] = json!(redirect);
            }
            assert!(
                SignInSettings::parse(SignInKind::Oidc, &settings).is_err(),
                "{redirect:?}"
            );
        }
        let no_openid = json!({"Issuer": "https://i", "ClientId": "c", "Scopes": ["profile"]});
        assert!(
            SignInSettings::parse(SignInKind::Oidc, &no_openid).is_err(),
            "openid needed"
        );
    }

    #[test]
    fn written_settings_read_back() {
        let value = json!({"Issuer": "https://id.example", "ClientId": "jf", "RedirectUri": "https://media.example/web/login/oidc/callback", "CreateUsers": true});
        let settings = SignInSettings::parse(SignInKind::Oidc, &value).expect("valid");
        let again = SignInSettings::parse(SignInKind::Oidc, &settings.to_value()).expect("valid");
        assert_eq!(settings, again);
        assert_eq!("ldap".parse::<SignInKind>(), Ok(SignInKind::Ldap));
        assert_eq!("Saml".parse::<SignInKind>(), Err(UnknownSignInKind));
        let padded = json!({"Issuer": " https://id.example ", "ClientId": " jf ", "RedirectUri": "https://media.example/web/login/oidc/callback"});
        let Ok(SignInSettings::Oidc(oidc)) = SignInSettings::parse(SignInKind::Oidc, &padded)
        else {
            panic!("valid once trimmed");
        };
        assert_eq!(
            (oidc.issuer.as_str(), oidc.client_id.as_str()),
            ("https://id.example", "jf")
        );
    }
}
