//! Signing in by name and password through LDAP providers (ADR 0063), for
//! `authenticate_by_name`. A provider vouches for a person by their
//! permanent id (the subject); `user_identities` says which user that is.

use foxden_core::LdapSettings;
use foxden_core::SignInKind;
use foxden_core::SignInSettings;
use foxden_db::Database;
use foxden_db::LinkedUserCreation;
use foxden_db::NewUser;
use foxden_db::SignInProvider;
use foxden_db::UserDetails;
use uuid::Uuid;

use crate::DEFAULT_PASSWORD_RESET_PROVIDER;
use crate::DirectoryEntry;
use crate::DirectoryError;
use crate::LdapDirectory;
use crate::LoginError;
use crate::login;
use crate::login::Verdict;

/// An enabled LDAP provider and its settings.
pub(crate) struct LdapProvider {
    provider: SignInProvider,
    settings: LdapSettings,
}

impl LdapProvider {
    /// `provider` when it is an enabled LDAP provider with good settings.
    fn from_provider(provider: SignInProvider) -> Option<Self> {
        if !provider.enabled || provider.kind.parse::<SignInKind>() != Ok(SignInKind::Ldap) {
            return None;
        }
        match SignInSettings::parse(SignInKind::Ldap, &provider.settings) {
            Ok(SignInSettings::Ldap(settings)) => Some(Self { provider, settings }),
            Ok(SignInSettings::Oidc(_)) => None,
            Err(problems) => {
                tracing::error!(provider = %provider.name, ?problems, "stored LDAP settings do not read");
                None
            }
        }
    }

    /// What the directory says about `username` (unavailability logged).
    async fn authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> Result<DirectoryEntry, DirectoryError> {
        let directory = LdapDirectory::new(&self.settings, self.provider.secret.as_deref());
        let answer = directory.authenticate(username, password).await;
        if let Err(DirectoryError::Unavailable(reason)) = &answer {
            tracing::error!(provider = %self.provider.name, %reason, "LDAP sign-in unavailable");
        }
        answer
    }

    /// Whether `entry` should be an administrator, when this provider has
    /// an administrators' group.
    fn administrator(&self, entry: &DirectoryEntry) -> Option<bool> {
        let group = &self.settings.admin_group;
        (!group.is_empty()).then(|| entry.is_member(group))
    }
}

/// The entry LDAP provider `provider` (enabled or not) finds for
/// `username`, for an administrator linking a user to it.
///
/// # Errors
/// [`DirectoryError`]; `Unavailable` for a provider of another kind or
/// with settings that do not read.
pub async fn look_up_entry(
    provider: &SignInProvider,
    username: &str,
) -> Result<DirectoryEntry, DirectoryError> {
    let settings = ldap_settings(provider)?;
    let directory = LdapDirectory::new(&settings, provider.secret.as_deref());
    directory.look_up(username).await
}

/// Whether LDAP provider `provider` (enabled or not) answers as its
/// settings expect (`LdapDirectory::check_connection`), for an
/// administrator's test.
///
/// # Errors
/// [`DirectoryError::Unavailable`] saying what failed.
pub async fn check_connection(provider: &SignInProvider) -> Result<(), DirectoryError> {
    let settings = ldap_settings(provider)?;
    let directory = LdapDirectory::new(&settings, provider.secret.as_deref());
    directory.check_connection().await
}

/// `provider`'s LDAP settings.
fn ldap_settings(provider: &SignInProvider) -> Result<LdapSettings, DirectoryError> {
    let settings = match provider.kind.parse::<SignInKind>() {
        Ok(SignInKind::Ldap) => SignInSettings::parse(SignInKind::Ldap, &provider.settings),
        _ => {
            return Err(DirectoryError::Unavailable(
                "not an LDAP provider".to_owned(),
            ));
        }
    };
    match settings {
        Ok(SignInSettings::Ldap(settings)) => Ok(settings),
        _ => Err(DirectoryError::Unavailable(
            "the LDAP settings do not read".to_owned(),
        )),
    }
}

/// Whether `password` is `user`'s at the provider the user's
/// `AuthenticationProviderId` names. One not (or no longer) available
/// refuses, as Jellyfin's `InvalidAuthProvider` does: never the local
/// password (a password check is spent, so the answer takes as long).
///
/// The first time the directory vouches for the user with an entry of
/// the user's own name, its subject is linked to them: an administrator
/// chose the provider for this user. A directory that cannot answer, or
/// a link to sort out, is [`Verdict::Unavailable`] (not a failed attempt).
pub(crate) async fn check_linked_user(
    database: &Database,
    user: &UserDetails,
    password: &str,
) -> Result<Vouching, LoginError> {
    // Spent whatever the provider: the answer takes as long as for a
    // local password (and for a name nobody has).
    login::spend_a_password_check(password).await?;
    let provider = match Uuid::try_parse(&user.authentication_provider_id) {
        Ok(id) => database.sign_in_providers().get(id).await?,
        Err(_) => None,
    };
    let Some(provider) = provider.and_then(LdapProvider::from_provider) else {
        tracing::warn!(
            user = %user.username,
            provider = %user.authentication_provider_id,
            "the user's authentication provider is not available"
        );
        return Ok(Vouching::from(Verdict::Invalid));
    };
    match provider.authenticate(&user.username, password).await {
        Ok(entry) => Ok(Vouching {
            verdict: linked(database, provider.provider.id, &entry, user).await?,
            administrator: provider.administrator(&entry),
        }),
        Err(DirectoryError::Refused) => Ok(Vouching::from(Verdict::Invalid)),
        Err(DirectoryError::Unavailable(_)) => Ok(Vouching::from(Verdict::Unavailable)),
    }
}

/// What a provider said about a user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Vouching {
    pub(crate) verdict: Verdict,
    /// Whether the user should be an administrator, when the provider
    /// has an administrators' group (applied after the access checks).
    pub(crate) administrator: Option<bool>,
}

impl From<Verdict> for Vouching {
    fn from(verdict: Verdict) -> Self {
        Self {
            verdict,
            administrator: None,
        }
    }
}

/// Whether `entry`, vouched for by provider `provider_id`, is `user`:
/// linked to them, or (the first time) bearing their name, then linked.
async fn linked(
    database: &Database,
    provider_id: Uuid,
    entry: &DirectoryEntry,
    user: &UserDetails,
) -> Result<Verdict, LoginError> {
    let providers = database.sign_in_providers();
    let verdict = match providers.linked_user(provider_id, &entry.subject).await? {
        Some(linked) if linked == user.id => Verdict::Valid,
        Some(_) => {
            tracing::warn!(user = %user.username, dn = %entry.dn, "the directory entry is linked to another user");
            Verdict::Unavailable
        }
        // Only the entry bearing the user's own name, never another the
        // filter happens to match (a mail address, a renamed entry).
        None if foxden_core::normalize_username(&entry.username)
            != foxden_core::normalize_username(&user.username) =>
        {
            tracing::warn!(
                user = %user.username,
                dn = %entry.dn,
                "the directory entry has another name; an administrator must link it"
            );
            Verdict::Unavailable
        }
        None if providers.link(provider_id, &entry.subject, user.id).await? => {
            tracing::info!(user = %user.username, dn = %entry.dn, "linked at the first LDAP sign-in");
            Verdict::Valid
        }
        None => {
            tracing::warn!(
                user = %user.username,
                dn = %entry.dn,
                "the user is linked to another directory entry; an administrator must unlink it"
            );
            Verdict::Unavailable
        }
    };
    Ok(verdict)
}

/// The user an enabled LDAP provider vouches for as `username`, when no
/// local user has that name: the providers are asked oldest first, and
/// the first that accepts the name and password decides (see
/// [`vouched_user`]).
pub(crate) async fn directory_user(
    database: &Database,
    username: &str,
    password: &str,
) -> Result<Option<ProviderUser>, LoginError> {
    // Spent whatever happens: an unknown name takes as long as a known one.
    login::spend_a_password_check(password).await?;
    let mut providers = Vec::new();
    for provider in database.sign_in_providers().list().await? {
        providers.extend(LdapProvider::from_provider(provider));
    }
    for provider in &providers {
        let Ok(entry) = provider.authenticate(username, password).await else {
            continue;
        };
        let vouched = Vouched {
            provider: &provider.provider,
            subject: &entry.subject,
            username: &entry.username,
            described: &entry.dn,
            // The directory's own name attribute, not one the person sets.
            link_by_name: true,
            requires_provider: true,
            create_users: provider.settings.create_users,
            administrator: provider.administrator(&entry),
        };
        return vouched_user(database, &vouched).await;
    }
    Ok(None)
}

/// A person a provider vouched for (a directory entry, an ID token).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Vouched<'a> {
    pub(crate) provider: &'a SignInProvider,
    /// The provider's permanent id for the person.
    pub(crate) subject: &'a str,
    /// The person's user name there.
    pub(crate) username: &'a str,
    /// Names the person in the log (a DN, a subject).
    pub(crate) described: &'a str,
    /// Whether the user name is the provider's to give (a directory
    /// attribute), so that a first sign-in may link the user of that name
    /// an administrator gave the provider. Not for names a person can
    /// change themselves (OpenID Connect's `preferred_username`): there an
    /// administrator links by subject.
    pub(crate) link_by_name: bool,
    /// Whether a linked user must also have the provider as their
    /// password provider (LDAP: it checks their password). An OpenID
    /// Connect link alone lets its person sign in: a user may link their
    /// own account and keep their password.
    pub(crate) requires_provider: bool,
    /// Whether the provider makes accounts at a first sign-in.
    pub(crate) create_users: bool,
    /// What its administrators' group says, when it has one.
    pub(crate) administrator: Option<bool>,
}

/// A user a provider vouched for.
#[derive(Debug, Clone)]
pub(crate) struct ProviderUser {
    pub(crate) user: UserDetails,
    /// Made at this sign-in.
    pub(crate) created: bool,
    /// As [`Vouched`]'s (applied after the access checks).
    pub(crate) administrator: Option<bool>,
}

/// The user `vouched` signs in as: the one linked to the person (who,
/// with [`Vouched::requires_provider`], must still sign in through that
/// provider); else, the first time and
/// when the provider's names are trusted ([`Vouched::link_by_name`]), the
/// user of the person's own name whom an administrator gave the provider
/// (then linked); else, when no user has the name, a new user when the
/// provider makes accounts.
/// `None` when none applies (an administrator must link them).
pub(crate) async fn vouched_user(
    database: &Database,
    vouched: &Vouched<'_>,
) -> Result<Option<ProviderUser>, LoginError> {
    let provider = vouched.provider;
    let providers = database.sign_in_providers();
    let user_id = match providers.linked_user(provider.id, vouched.subject).await? {
        Some(linked) => linked,
        None => match first_link(database, vouched).await? {
            FirstLink::Linked(user_id) => user_id,
            FirstLink::Refused => return Ok(None),
            FirstLink::Nobody => return new_user(database, vouched).await,
        },
    };
    let Some(user) = database.users().details(&[user_id]).await?.pop() else {
        return Ok(None);
    };
    if vouched.requires_provider && !is_named_by(provider.id, &user.authentication_provider_id) {
        tracing::warn!(user = %user.username, person = %vouched.described, "the linked user signs in with another provider");
        return Ok(None);
    }
    Ok(Some(ProviderUser {
        user,
        created: false,
        administrator: vouched.administrator,
    }))
}

/// What a person no user is linked to finds under their own name.
enum FirstLink {
    /// The user an administrator gave the provider, now linked.
    Linked(Uuid),
    /// A user of that name who is not to be linked by a sign-in.
    Refused,
    /// No user of that name.
    Nobody,
}

/// Links the user of `vouched`'s own name, when an administrator gave
/// them the provider (and they are linked to no one else there), and the
/// provider's names are trusted.
async fn first_link(database: &Database, vouched: &Vouched<'_>) -> Result<FirstLink, LoginError> {
    let normalized = foxden_core::normalize_username(vouched.username);
    let Some(user_id) = database.users().id_by_normalized_name(&normalized).await? else {
        return Ok(FirstLink::Nobody);
    };
    let Some(user) = database.users().details(&[user_id]).await?.pop() else {
        return Ok(FirstLink::Nobody);
    };
    let provider = vouched.provider;
    if !vouched.link_by_name || !is_named_by(provider.id, &user.authentication_provider_id) {
        tracing::warn!(provider = %provider.name, person = %vouched.described, "a user of the person's name exists; an administrator must link them");
        return Ok(FirstLink::Refused);
    }
    if database
        .sign_in_providers()
        .link(provider.id, vouched.subject, user.id)
        .await?
    {
        tracing::info!(user = %user.username, person = %vouched.described, "linked at the first sign-in");
        return Ok(FirstLink::Linked(user.id));
    }
    // Linked to another person there, or just now to this one.
    match database
        .sign_in_providers()
        .linked_user(provider.id, vouched.subject)
        .await?
    {
        Some(linked) => Ok(FirstLink::Linked(linked)),
        None => {
            tracing::warn!(user = %user.username, person = %vouched.described, "the user is linked to another person; an administrator must unlink them");
            Ok(FirstLink::Refused)
        }
    }
}

/// Whether `id` (a user's `AuthenticationProviderId`) names provider
/// `provider_id`, in any form a GUID is written: whether that provider
/// keeps the user's password.
#[must_use]
pub fn is_named_by(provider_id: Uuid, id: &str) -> bool {
    Uuid::try_parse(id).is_ok_and(|id| id == provider_id)
}

/// Whether `user`'s `AuthenticationProviderId` names an OpenID Connect
/// provider (enabled or not): such a user (made at a first sign-in there)
/// has no password of their own, so a check that asks for one can never
/// succeed and must not count as a failed sign-in.
///
/// # Errors
/// The query fails.
pub async fn signs_in_through_oidc(
    database: &Database,
    user: &UserDetails,
) -> Result<bool, foxden_db::Error> {
    let Ok(id) = Uuid::try_parse(&user.authentication_provider_id) else {
        return Ok(false);
    };
    let provider = database.sign_in_providers().get(id).await?;
    Ok(
        provider
            .is_some_and(|provider| provider.kind.parse::<SignInKind>() == Ok(SignInKind::Oidc)),
    )
}

/// A new user for `vouched`, when its provider makes accounts at a first
/// sign-in: named as the provider names the person, signing in through
/// it, linked to the person, an administrator when in the
/// administrators' group. `None` when the provider makes no accounts or
/// the name is not a valid user name.
async fn new_user(
    database: &Database,
    vouched: &Vouched<'_>,
) -> Result<Option<ProviderUser>, LoginError> {
    let provider = vouched.provider;
    if !vouched.create_users {
        tracing::info!(provider = %provider.name, person = %vouched.described, "no user is linked to this person");
        return Ok(None);
    }
    if !foxden_core::is_valid_username(vouched.username) {
        tracing::warn!(provider = %provider.name, person = %vouched.described, "the provider's user name is not a valid user name");
        return Ok(None);
    }
    let id = Uuid::new_v4();
    let authentication_provider = login::authentication_provider_id(provider.id);
    let new = NewUser {
        id,
        username: vouched.username,
        normalized_username: &foxden_core::normalize_username(vouched.username),
        authentication_provider_id: &authentication_provider,
        password_reset_provider_id: DEFAULT_PASSWORD_RESET_PROVIDER,
        administrator: vouched.administrator.unwrap_or(false),
    };
    let providers = database.sign_in_providers();
    let creation = providers
        .create_linked_user(&new, provider.id, vouched.subject)
        .await?;
    let (user_id, created) = match creation {
        LinkedUserCreation::Created => {
            tracing::info!(provider = %provider.name, person = %vouched.described, user = %vouched.username, "made a user at the first sign-in");
            (id, true)
        }
        // Another sign-in of the same person may have just made it.
        LinkedUserCreation::NameTaken | LinkedUserCreation::SubjectLinked => {
            match providers.linked_user(provider.id, vouched.subject).await? {
                Some(linked) => (linked, false),
                None => {
                    tracing::warn!(provider = %provider.name, person = %vouched.described, user = %vouched.username, "the user name is taken; an administrator must link them");
                    return Ok(None);
                }
            }
        }
    };
    let Some(user) = database.users().details(&[user_id]).await?.pop() else {
        return Ok(None);
    };
    if !is_named_by(provider.id, &user.authentication_provider_id) {
        return Ok(None);
    }
    Ok(Some(ProviderUser {
        user,
        created,
        administrator: None,
    }))
}
