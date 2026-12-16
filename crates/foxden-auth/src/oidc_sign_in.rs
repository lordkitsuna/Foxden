//! Signing in through an OpenID Connect provider (ADR 0063): beginning at
//! an enabled provider, and at the callback the user its ID token vouches
//! for (`external_sign_in::vouched_user`): the user linked to the
//! provider's `sub` (a provider names one issuer), or a new one when the
//! provider makes accounts and no user has the name. Unlike LDAP, a
//! claimed name never links an existing user.

use std::net::IpAddr;

use foxden_core::OidcSettings;
use foxden_core::SignInKind;
use foxden_core::SignInSettings;
use foxden_db::Database;
use foxden_db::SignInProvider;
use uuid::Uuid;

use crate::LoginContext;
use crate::LoginError;
use crate::OidcCallback;
use crate::OidcCheck;
use crate::OidcClient;
use crate::OidcError;
use crate::OidcPerson;
use crate::OidcPurpose;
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
    /// A link was finished by another user than the one who began it, or
    /// by no one signed in.
    #[error("the link was begun by another user")]
    OtherUser,
    /// The person is linked to another user there, or the user to
    /// another person.
    #[error("already linked otherwise")]
    AlreadyLinked,
    /// The user may not sign in (disabled, remote access, schedule).
    #[error(transparent)]
    Login(#[from] LoginError),
}

impl From<foxden_db::Error> for OidcSignInError {
    fn from(error: foxden_db::Error) -> Self {
        Self::Login(LoginError::Database(error))
    }
}

/// How a sign-in at a provider ended.
#[derive(Debug, Clone)]
pub enum OidcOutcome {
    /// Boxed: a user's details are large beside a link.
    SignedIn(Box<OidcSignedIn>),
    /// A signed-in user linked to the person.
    Linked(OidcLinked),
}

/// A user linked to a person at a provider by their own sign-in there.
#[derive(Debug, Clone)]
pub struct OidcLinked {
    /// The user the person is now linked to.
    pub user_id: Uuid,
    /// What the caller gave when beginning.
    pub return_to: String,
}

/// Someone signed in through an OpenID Connect provider.
#[derive(Debug, Clone)]
pub struct OidcSignedIn {
    pub signed_in: SignedIn,
    /// What the caller gave when beginning.
    pub return_to: String,
}

/// Begins a sign-in at enabled provider `provider_id` for a browser at
/// `browser`, to sign in or (`purpose`) to link a signed-in user: the
/// address to send the browser to and the secret it keeps (see
/// [`OidcStarted`]). The provider comes back to its settings'
/// `RedirectUri`, and `return_to` is given back at the end.
///
/// # Errors
/// [`OidcSignInError::NoProvider`], or the provider is unavailable.
pub async fn start_oidc_sign_in(
    database: &Database,
    client: &OidcClient,
    provider_id: Uuid,
    browser: IpAddr,
    purpose: OidcPurpose,
    return_to: &str,
) -> Result<OidcStarted, OidcSignInError> {
    let found = OidcProvider::enabled(database, provider_id).await?;
    let start = OidcStart {
        provider_id,
        settings: &found.settings,
        client: browser,
        purpose,
        return_to,
    };
    Ok(client.start(start).await?)
}

/// Ends a sign-in at its callback: the user the person signs in as,
/// after the access checks (as a password sign-in), or, for a link, the
/// person linked to the user who began it (`signed_in_as`, the user the
/// callback's request is signed in as, must be them). A person is matched
/// by their `sub` only, never by a claimed name: an administrator or the
/// user links existing users, or the provider makes accounts.
///
/// # Errors
/// [`OidcSignInError`].
pub async fn finish_oidc_sign_in(
    database: &Database,
    client: &OidcClient,
    callback: OidcCallback<'_>,
    signed_in_as: Option<Uuid>,
    context: LoginContext,
) -> Result<OidcOutcome, OidcSignInError> {
    let provider_id = client
        .provider_of(callback.state)
        .ok_or(OidcError::UnknownState)?;
    let OidcProvider { provider, settings } = OidcProvider::enabled(database, provider_id).await?;
    let person = client
        .finish(callback, &settings, provider.secret.as_deref())
        .await?;
    // Group names are compared exactly, as OpenID Connect claims are.
    if !settings.allowed_group.is_empty() && !person.groups.contains(&settings.allowed_group) {
        tracing::info!(provider = %provider.name, subject = %person.subject, "not in the allowed group");
        return Err(OidcSignInError::NotAllowed(person.described()));
    }
    match person.purpose {
        OidcPurpose::Link(user_id) if signed_in_as == Some(user_id) => {
            link_own(database, &provider, &person, user_id).await
        }
        OidcPurpose::Link(_) => Err(OidcSignInError::OtherUser),
        OidcPurpose::SignIn => {
            let signed_in = sign_in_person(database, &provider, &settings, person, context).await?;
            Ok(OidcOutcome::SignedIn(Box::new(signed_in)))
        }
    }
}

/// `person` linked to `user_id` (again, when they already are).
async fn link_own(
    database: &Database,
    provider: &SignInProvider,
    person: &OidcPerson,
    user_id: Uuid,
) -> Result<OidcOutcome, OidcSignInError> {
    let providers = database.sign_in_providers();
    let linked = providers
        .link(provider.id, &person.subject, user_id)
        .await?
        || providers.linked_user(provider.id, &person.subject).await? == Some(user_id);
    if !linked {
        tracing::info!(provider = %provider.name, person = %person.described(), "a link was refused: linked otherwise");
        return Err(OidcSignInError::AlreadyLinked);
    }
    tracing::info!(provider = %provider.name, person = %person.described(), %user_id, "a user linked their account");
    Ok(OidcOutcome::Linked(OidcLinked {
        user_id,
        return_to: person.return_to.clone(),
    }))
}

/// The user `person` signs in as, after the access checks.
async fn sign_in_person(
    database: &Database,
    provider: &SignInProvider,
    settings: &OidcSettings,
    person: OidcPerson,
    context: LoginContext,
) -> Result<OidcSignedIn, OidcSignInError> {
    let Some(username) = person
        .username
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    else {
        tracing::warn!(provider = %provider.name, claim = %settings.username_claim, "the provider gave no user name");
        return Err(OidcSignInError::NoUser(person.described()));
    };
    let vouched = Vouched {
        provider,
        subject: &person.subject,
        username,
        described: &person.subject,
        // A claim the person may be able to change: never trusted to link.
        link_by_name: false,
        requires_provider: false,
        create_users: settings.create_users,
        administrator: (!settings.admin_group.is_empty())
            .then(|| person.groups.contains(&settings.admin_group)),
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

/// What OpenID Connect provider `provider` (enabled or not) publishes,
/// for an administrator's test.
///
/// # Errors
/// [`OidcError::Unavailable`] saying what failed, also for a provider of
/// another kind or with settings that do not read.
pub async fn check_oidc_provider(
    client: &OidcClient,
    provider: &SignInProvider,
) -> Result<OidcCheck, OidcError> {
    let unreadable =
        || OidcError::Unavailable("the OpenID Connect settings do not read".to_owned());
    if provider.kind.parse::<SignInKind>() != Ok(SignInKind::Oidc) {
        return Err(unreadable());
    }
    let Ok(SignInSettings::Oidc(settings)) =
        SignInSettings::parse(SignInKind::Oidc, &provider.settings)
    else {
        return Err(unreadable());
    };
    client.check(provider.id, &settings).await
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
