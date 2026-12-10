//! Signing in through an OpenID Connect provider (ADR 0063): beginning at
//! an enabled provider, and at the callback the user its ID token vouches
//! for (`external_sign_in::vouched_user`): the user linked to the
//! provider's `sub` (a provider names one issuer), or a new one when the
//! provider makes accounts and no user has the name. Unlike LDAP, a
//! claimed name never links an existing user.

use std::net::IpAddr;

use jf_core::OidcSettings;
use jf_core::SignInKind;
use jf_core::SignInSettings;
use jf_db::Database;
use jf_db::SignInProvider;
use uuid::Uuid;

use crate::LoginContext;
use crate::LoginError;
use crate::OidcCallback;
use crate::OidcClient;
use crate::OidcError;
use crate::OidcStart;
use crate::OidcStarted;
use crate::SignedIn;
use crate::external_sign_in;
use crate::external_sign_in::Vouched;
use crate::login;

/// Why an OpenID Connect sign-in failed.
#[derive(Debug, thiserror::Error)]
pub enum OidcSignInError {
    /// No enabled OpenID Connect provider of that id.
    #[error("no such sign-in provider")]
    NoProvider,
    /// The flow failed (see [`OidcError`]).
    #[error(transparent)]
    Oidc(#[from] OidcError),
    /// The person (named as the provider names them) is not in the
    /// provider's allowed group.
    #[error("{0} is not in the allowed group")]
    NotAllowed(String),
    /// No user is linked to the person (named as the provider names
    /// them), and none was made.
    #[error("no user is linked to {0}")]
    NoUser(String),
    /// The user may not sign in (disabled, remote access, schedule).
    #[error(transparent)]
    Login(#[from] LoginError),
}

impl From<jf_db::Error> for OidcSignInError {
    fn from(error: jf_db::Error) -> Self {
        Self::Login(LoginError::Database(error))
    }
}

/// Someone signed in through an OpenID Connect provider.
#[derive(Debug, Clone)]
pub struct OidcSignedIn {
    pub signed_in: SignedIn,
    /// What the caller gave when beginning.
    pub return_to: String,
}

/// Begins a sign-in at enabled provider `provider_id` for a browser at
/// `browser`: the address to send the browser to and the secret it keeps
/// (see [`OidcStarted`]). The provider comes back to its settings'
/// `RedirectUri`, and `return_to` is given back at the end.
///
/// # Errors
/// [`OidcSignInError::NoProvider`], or the provider is unavailable.
pub async fn start_oidc_sign_in(
    database: &Database,
    client: &OidcClient,
    provider_id: Uuid,
    browser: IpAddr,
    return_to: &str,
) -> Result<OidcStarted, OidcSignInError> {
    let found = OidcProvider::enabled(database, provider_id).await?;
    let start = OidcStart {
        provider_id,
        settings: &found.settings,
        client: browser,
        return_to,
    };
    Ok(client.start(start).await?)
}

/// Ends a sign-in at its callback: the user the person signs in as,
/// after the access checks (as a password sign-in). A person is matched
/// by their `sub` only, never by a claimed name: an administrator links
/// existing users, or the provider makes accounts.
///
/// # Errors
/// [`OidcSignInError`].
pub async fn finish_oidc_sign_in(
    database: &Database,
    client: &OidcClient,
    callback: OidcCallback<'_>,
    context: LoginContext,
) -> Result<OidcSignedIn, OidcSignInError> {
    let provider_id = client
        .provider_of(callback.state)
        .ok_or(OidcError::UnknownState)?;
    let OidcProvider { provider, settings } = OidcProvider::enabled(database, provider_id).await?;
    let person = client
        .finish(callback, &settings, provider.secret.as_deref())
        .await?;
    // Group names are compared exactly, as OpenID Connect claims are.
    let is_member = |group: &str| person.groups.iter().any(|member_of| member_of == group);
    if !settings.allowed_group.is_empty() && !is_member(&settings.allowed_group) {
        tracing::info!(provider = %provider.name, subject = %person.subject, "not in the allowed group");
        return Err(OidcSignInError::NotAllowed(person.described()));
    }
    let Some(username) = person
        .username
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    else {
        tracing::warn!(provider = %provider.name, claim = %settings.username_claim, "the provider gave no user name");
        return Err(OidcSignInError::NoUser(person.described()));
    };
    let vouched = Vouched {
        provider: &provider,
        subject: &person.subject,
        username,
        described: &person.subject,
        // A claim the person may be able to change: never trusted to link.
        link_by_name: false,
        create_users: settings.create_users,
        administrator: (!settings.admin_group.is_empty()).then(|| is_member(&settings.admin_group)),
    };
    let Some(found) = external_sign_in::vouched_user(database, &vouched).await? else {
        return Err(OidcSignInError::NoUser(person.described()));
    };
    login::check_access(&found.user, context)?;
    let signed_in = login::complete_sign_in(
        database,
        found.user,
        found.created,
        found.administrator,
        context,
    )
    .await?;
    Ok(OidcSignedIn {
        signed_in,
        return_to: person.return_to,
    })
}

/// An enabled OpenID Connect provider and its settings.
struct OidcProvider {
    provider: SignInProvider,
    settings: OidcSettings,
}

impl OidcProvider {
    /// Provider `provider_id`, when enabled, of that kind, and its
    /// settings read.
    async fn enabled(database: &Database, provider_id: Uuid) -> Result<Self, OidcSignInError> {
        let provider = database
            .sign_in_providers()
            .get(provider_id)
            .await?
            .filter(|provider| {
                provider.enabled && provider.kind.parse::<SignInKind>() == Ok(SignInKind::Oidc)
            })
            .ok_or(OidcSignInError::NoProvider)?;
        match SignInSettings::parse(SignInKind::Oidc, &provider.settings) {
            Ok(SignInSettings::Oidc(settings)) => Ok(Self { provider, settings }),
            _ => {
                tracing::error!(provider = %provider.name, "stored OIDC settings do not read");
                Err(OidcSignInError::NoProvider)
            }
        }
    }
}
