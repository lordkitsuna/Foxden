//! Signing in by name and password through LDAP providers (ADR 0063), for
//! `authenticate_by_name`. A provider vouches for a person by their
//! permanent id (the subject); `user_identities` says which user that is.

use jf_core::LdapSettings;
use jf_core::SignInKind;
use jf_core::SignInSettings;
use jf_db::Database;
use jf_db::LinkedUserCreation;
use jf_db::NewUser;
use jf_db::SignInProvider;
use jf_db::UserDetails;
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

    /// Whether `id` names this provider (as a user's provider id).
    fn is_named_by(&self, id: &str) -> bool {
        Uuid::try_parse(id).is_ok_and(|id| id == self.provider.id)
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
        None if jf_core::normalize_username(&entry.username)
            != jf_core::normalize_username(&user.username) =>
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
/// the first that accepts the name and password decides. Only a linked user of that
/// provider signs in, or a new one when the provider makes accounts.
pub(crate) async fn directory_user(
    database: &Database,
    username: &str,
    password: &str,
) -> Result<Option<DirectoryUser>, LoginError> {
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
        let id = provider.provider.id;
        let linked = database
            .sign_in_providers()
            .linked_user(id, &entry.subject)
            .await?;
        let Some(user_id) = linked else {
            return new_user(database, provider, &entry).await;
        };
        let Some(user) = database.users().details(&[user_id]).await?.pop() else {
            return Ok(None);
        };
        if !provider.is_named_by(&user.authentication_provider_id) {
            tracing::warn!(user = %user.username, dn = %entry.dn, "the linked user signs in with another provider");
            return Ok(None);
        }
        return Ok(Some(DirectoryUser {
            user,
            created: false,
            administrator: provider.administrator(&entry),
        }));
    }
    Ok(None)
}

/// A user a directory vouched for.
pub(crate) struct DirectoryUser {
    pub(crate) user: UserDetails,
    /// Made at this sign-in.
    pub(crate) created: bool,
    /// As [`Vouching`]'s.
    pub(crate) administrator: Option<bool>,
}

/// A new user for `entry`, when its provider makes accounts at a first
/// sign-in: named as the directory names the person, signing in through
/// the provider, linked to the entry, an administrator when in the
/// administrators' group. `None` when the provider does not make
/// accounts or the name is taken or not a valid user name.
async fn new_user(
    database: &Database,
    provider: &LdapProvider,
    entry: &DirectoryEntry,
) -> Result<Option<DirectoryUser>, LoginError> {
    let name = &provider.provider.name;
    if !provider.settings.create_users {
        tracing::info!(provider = %name, dn = %entry.dn, "no user is linked to this directory entry");
        return Ok(None);
    }
    if !jf_core::is_valid_username(&entry.username) {
        tracing::warn!(provider = %name, dn = %entry.dn, "the directory's user name is not a valid user name");
        return Ok(None);
    }
    let id = Uuid::new_v4();
    let authentication_provider = login::authentication_provider_id(provider.provider.id);
    let new = NewUser {
        id,
        username: &entry.username,
        normalized_username: &jf_core::normalize_username(&entry.username),
        authentication_provider_id: &authentication_provider,
        password_reset_provider_id: DEFAULT_PASSWORD_RESET_PROVIDER,
        administrator: provider.administrator(entry).unwrap_or(false),
    };
    let providers = database.sign_in_providers();
    let creation = providers
        .create_linked_user(&new, provider.provider.id, &entry.subject)
        .await?;
    let (user_id, created) = match creation {
        LinkedUserCreation::Created => {
            tracing::info!(provider = %name, dn = %entry.dn, user = %entry.username, "made a user at the first sign-in");
            (id, true)
        }
        // Another sign-in of the same person may have just made it.
        LinkedUserCreation::NameTaken | LinkedUserCreation::SubjectLinked => {
            match providers
                .linked_user(provider.provider.id, &entry.subject)
                .await?
            {
                Some(linked) => (linked, false),
                None => {
                    tracing::warn!(provider = %name, dn = %entry.dn, "a user of the directory's name exists; an administrator must link them");
                    return Ok(None);
                }
            }
        }
    };
    let Some(user) = database.users().details(&[user_id]).await?.pop() else {
        return Ok(None);
    };
    if !provider.is_named_by(&user.authentication_provider_id) {
        return Ok(None);
    }
    Ok(Some(DirectoryUser {
        user,
        created,
        administrator: None,
    }))
}
