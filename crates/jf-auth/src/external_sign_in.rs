//! Signing in by name and password through LDAP providers (ADR 0063), for
//! `authenticate_by_name`. A provider vouches for a person by their
//! permanent id (the subject); `user_identities` says which user that is.

use jf_core::LdapSettings;
use jf_core::SignInKind;
use jf_core::SignInSettings;
use jf_db::Database;
use jf_db::SignInProvider;
use jf_db::UserDetails;
use uuid::Uuid;

use crate::DirectoryEntry;
use crate::DirectoryError;
use crate::LdapDirectory;
use crate::LoginError;
use crate::login;
use crate::login::Verdict;

/// An enabled LDAP provider and its settings.
struct LdapProvider {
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

    /// Whether `id` names this provider (as a user's provider id).
    fn is_named_by(&self, id: &str) -> bool {
        Uuid::try_parse(id).is_ok_and(|id| id == self.provider.id)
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
) -> Result<Verdict, LoginError> {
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
        return Ok(Verdict::Invalid);
    };
    match provider.authenticate(&user.username, password).await {
        Ok(entry) => linked(database, provider.provider.id, &entry, user).await,
        Err(DirectoryError::Refused) => Ok(Verdict::Invalid),
        Err(DirectoryError::Unavailable(_)) => Ok(Verdict::Unavailable),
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
/// provider signs in.
pub(crate) async fn directory_user(
    database: &Database,
    username: &str,
    password: &str,
) -> Result<Option<UserDetails>, LoginError> {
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
        let Some(user_id) = database
            .sign_in_providers()
            .linked_user(id, &entry.subject)
            .await?
        else {
            tracing::info!(provider = %provider.provider.name, dn = %entry.dn, "no user is linked to this directory entry");
            return Ok(None);
        };
        let Some(user) = database.users().details(&[user_id]).await?.pop() else {
            return Ok(None);
        };
        if !provider.is_named_by(&user.authentication_provider_id) {
            tracing::warn!(user = %user.username, dn = %entry.dn, "the linked user signs in with another provider");
            return Ok(None);
        }
        return Ok(Some(user));
    }
    Ok(None)
}
