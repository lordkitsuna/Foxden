//! `LdapDirectory`: checks a name and password against an LDAP directory
//! (ADR 0063). It searches for the person (as the search account, or
//! anonymously), then binds as the entry found with the password given:
//! the directory checks the password, nothing is stored here.

use std::time::Duration;

use jf_core::LdapSettings;
use ldap3::Ldap;
use ldap3::LdapConnAsync;
use ldap3::LdapConnSettings;
use ldap3::LdapError;
use ldap3::Scope;
use ldap3::SearchEntry;
use ldap3::SearchOptions;
use ldap3::SearchResult;
use thiserror::Error;

/// How long connecting and each operation may take.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a whole check (connect, search, bind) may take.
const BUDGET: Duration = Duration::from_secs(15);
/// The LDAP result code for more entries than the size limit.
const SIZE_LIMIT_EXCEEDED: u32 = 4;
/// `noSuchObject`: a base DN that does not exist.
const NO_SUCH_OBJECT: u32 = 32;
/// The LDAP result code for wrong credentials.
const INVALID_CREDENTIALS: u32 = 49;
/// The attribute listing an entry's groups (OpenLDAP's `memberof`
/// overlay, Active Directory, LLDAP).
const MEMBER_OF: &str = "memberOf";

/// A person the directory vouched for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    /// The entry's DN.
    pub dn: String,
    /// Its permanent id (the subject attribute; hex when binary, as Active
    /// Directory's `objectGUID`).
    pub subject: String,
    /// The user name the directory gives (the username attribute).
    pub username: String,
    /// The DNs of its groups.
    pub groups: Vec<String>,
}

impl DirectoryEntry {
    /// Whether its `memberOf` lists `group` (DNs, any case).
    #[must_use]
    pub fn is_member(&self, group: &str) -> bool {
        self.groups
            .iter()
            .any(|member_of| member_of.eq_ignore_ascii_case(group))
    }
}

/// Why the directory did not vouch for someone.
#[derive(Debug, Error)]
pub enum DirectoryError {
    /// No such person, several, or a wrong password.
    #[error("the directory refused the name or password")]
    Refused,
    /// The directory could not be asked (unreachable, TLS, the search
    /// account refused, an entry without its subject).
    #[error("the directory is unavailable: {0}")]
    Unavailable(String),
}

impl From<LdapError> for DirectoryError {
    fn from(error: LdapError) -> Self {
        Self::Unavailable(error.to_string())
    }
}

/// An LDAP provider's directory.
#[derive(Clone, Copy)]
pub struct LdapDirectory<'a> {
    settings: &'a LdapSettings,
    /// The search account's password.
    search_password: Option<&'a str>,
}

impl std::fmt::Debug for LdapDirectory<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LdapDirectory")
            .field("url", &self.settings.url)
            .finish_non_exhaustive()
    }
}

impl<'a> LdapDirectory<'a> {
    /// The directory `settings` describe, searched as `bind_dn` with
    /// `search_password`.
    #[must_use]
    pub const fn new(settings: &'a LdapSettings, search_password: Option<&'a str>) -> Self {
        Self {
            settings,
            search_password,
        }
    }

    /// The entry for `username` if `password` is its password (and the
    /// entry is in the allowed group, when one is set), within 15 seconds.
    ///
    /// # Errors
    /// [`DirectoryError`].
    pub async fn authenticate(
        &self,
        username: &str,
        password: &str,
    ) -> Result<DirectoryEntry, DirectoryError> {
        // A name with an empty password is an "unauthenticated bind" that
        // directories answer with success (RFC 4513 5.1.2).
        if password.is_empty() || username.trim().is_empty() {
            return Err(DirectoryError::Refused);
        }
        let checked = tokio::time::timeout(BUDGET, self.check(username, password)).await;
        let entry = checked.map_err(|_| {
            DirectoryError::Unavailable("the directory did not answer in time".to_owned())
        })??;
        let group = &self.settings.allowed_group;
        if !group.is_empty() && !entry.is_member(group) {
            tracing::info!(dn = %entry.dn, "not in the allowed group");
            return Err(DirectoryError::Refused);
        }
        Ok(entry)
    }

    /// The entry for `username` as the search account sees it (no
    /// password is checked), within 15 seconds: for an administrator
    /// linking a user. The allowed group does not apply.
    ///
    /// # Errors
    /// [`DirectoryError`]: `Refused` when the filter finds no one entry.
    pub async fn look_up(&self, username: &str) -> Result<DirectoryEntry, DirectoryError> {
        if username.trim().is_empty() {
            return Err(DirectoryError::Refused);
        }
        let looked_up = tokio::time::timeout(BUDGET, async {
            let mut ldap = self.connect().await?;
            let found = self.find(&mut ldap, username).await;
            let _ = ldap.with_timeout(TIMEOUT).unbind().await;
            found
        })
        .await;
        looked_up.map_err(|_| {
            DirectoryError::Unavailable("the directory did not answer in time".to_owned())
        })?
    }

    /// Connects, finds the entry and binds as it.
    async fn check(
        &self,
        username: &str,
        password: &str,
    ) -> Result<DirectoryEntry, DirectoryError> {
        let mut ldap = self.connect().await?;
        let found = self.find(&mut ldap, username).await;
        let checked = match found {
            Ok(entry) => bind(&mut ldap, &entry.dn, password).await.map(|()| entry),
            Err(error) => Err(error),
        };
        let _ = ldap.with_timeout(TIMEOUT).unbind().await;
        checked
    }

    /// A connection, with TLS as the settings ask.
    async fn connect(&self) -> Result<Ldap, DirectoryError> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let options = LdapConnSettings::new()
            .set_conn_timeout(TIMEOUT)
            .set_starttls(self.settings.start_tls);
        let (connection, ldap) = LdapConnAsync::with_settings(options, &self.settings.url).await?;
        tokio::spawn(async move {
            if let Err(error) = connection.drive().await {
                tracing::debug!(%error, "LDAP connection ended");
            }
        });
        Ok(ldap)
    }

    /// Binds as the search account, when the settings name one.
    async fn bind_search_account(&self, ldap: &mut Ldap) -> Result<(), DirectoryError> {
        let bind_dn = &self.settings.bind_dn;
        if bind_dn.is_empty() {
            return Ok(());
        }
        let password = self.search_password.unwrap_or_default();
        if password.is_empty() {
            return Err(DirectoryError::Unavailable(
                "the search account has no password".to_owned(),
            ));
        }
        let bound = ldap
            .with_timeout(TIMEOUT)
            .simple_bind(bind_dn, password)
            .await?;
        if bound.rc != 0 {
            return Err(DirectoryError::Unavailable(format!(
                "the search account was refused ({})",
                bound.rc
            )));
        }
        Ok(())
    }

    /// Whether the directory answers as the settings expect: it connects
    /// (with TLS as asked), the search account binds and the base DN can
    /// be read; within 15 seconds. For an administrator's test.
    ///
    /// # Errors
    /// [`DirectoryError::Unavailable`] saying what failed.
    pub async fn check_connection(&self) -> Result<(), DirectoryError> {
        let checked = tokio::time::timeout(BUDGET, async {
            let mut ldap = self.connect().await?;
            let checked = self.read_base(&mut ldap).await;
            let _ = ldap.with_timeout(TIMEOUT).unbind().await;
            checked
        })
        .await;
        checked.map_err(|_| {
            DirectoryError::Unavailable("the directory did not answer in time".to_owned())
        })?
    }

    /// Binds as the search account and reads the base DN's entry.
    async fn read_base(&self, ldap: &mut Ldap) -> Result<(), DirectoryError> {
        self.bind_search_account(ldap).await?;
        let SearchResult(entries, outcome) = ldap
            .with_timeout(TIMEOUT)
            .search(
                &self.settings.base_dn,
                Scope::Base,
                "(objectClass=*)",
                ["1.1"],
            )
            .await?;
        match (outcome.rc, entries.is_empty()) {
            (0, false) => Ok(()),
            (0, true) | (NO_SUCH_OBJECT, _) => Err(DirectoryError::Unavailable(format!(
                "the base DN {} was not found",
                self.settings.base_dn
            ))),
            (code, _) => Err(DirectoryError::Unavailable(format!(
                "reading the base DN failed ({code})"
            ))),
        }
    }

    /// The one entry the filter finds for `username`, as the search account.
    async fn find(
        &self,
        ldap: &mut Ldap,
        username: &str,
    ) -> Result<DirectoryEntry, DirectoryError> {
        let settings = self.settings;
        self.bind_search_account(ldap).await?;
        let filter = settings
            .user_filter
            .replace("{username}", &ldap3::ldap_escape(username.trim()));
        let attributes = [
            settings.username_attribute.as_str(),
            settings.subject_attribute.as_str(),
            MEMBER_OF,
        ];
        let options = SearchOptions::new().sizelimit(2);
        let SearchResult(entries, outcome) = ldap
            .with_timeout(TIMEOUT)
            .with_search_options(options)
            .search(&settings.base_dn, Scope::Subtree, &filter, attributes)
            .await?;
        match outcome.rc {
            0 => {}
            SIZE_LIMIT_EXCEEDED => {
                tracing::warn!("the user filter finds several entries for one name");
                return Err(DirectoryError::Refused);
            }
            code => {
                return Err(DirectoryError::Unavailable(format!(
                    "the search failed ({code})"
                )));
            }
        }
        if entries.len() > 1 {
            tracing::warn!("the user filter finds several entries for one name");
        }
        let mut entries = entries.into_iter();
        let (Some(entry), None) = (entries.next(), entries.next()) else {
            return Err(DirectoryError::Refused);
        };
        self.read(&SearchEntry::construct(entry))
    }

    /// `entry` as a [`DirectoryEntry`].
    fn read(&self, entry: &SearchEntry) -> Result<DirectoryEntry, DirectoryError> {
        let settings = self.settings;
        let subject = first_value(entry, &settings.subject_attribute)
            .or_else(|| first_binary(entry, &settings.subject_attribute))
            .ok_or_else(|| {
                DirectoryError::Unavailable(format!(
                    "{} has no {}",
                    entry.dn, settings.subject_attribute
                ))
            })?;
        let username = first_value(entry, &settings.username_attribute).ok_or_else(|| {
            DirectoryError::Unavailable(format!(
                "{} has no {}",
                entry.dn, settings.username_attribute
            ))
        })?;
        let groups = values(entry, MEMBER_OF);
        Ok(DirectoryEntry {
            dn: entry.dn.clone(),
            subject,
            username,
            groups,
        })
    }
}

/// Binds as `dn` with `password`: refused on wrong credentials.
async fn bind(ldap: &mut Ldap, dn: &str, password: &str) -> Result<(), DirectoryError> {
    let result = ldap.with_timeout(TIMEOUT).simple_bind(dn, password).await?;
    match result.rc {
        0 => Ok(()),
        INVALID_CREDENTIALS => Err(DirectoryError::Refused),
        code => Err(DirectoryError::Unavailable(format!(
            "the bind failed ({code})"
        ))),
    }
}

/// The values of attribute `name` (any case).
fn values(entry: &SearchEntry, name: &str) -> Vec<String> {
    entry
        .attrs
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|(_, values)| values.clone())
        .unwrap_or_default()
}

fn first_value(entry: &SearchEntry, name: &str) -> Option<String> {
    values(entry, name)
        .into_iter()
        .find(|value| !value.is_empty())
}

/// The first binary value of attribute `name`, in hex.
fn first_binary(entry: &SearchEntry, name: &str) -> Option<String> {
    entry
        .bin_attrs
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .and_then(|(_, values)| values.first())
        .filter(|value| !value.is_empty())
        .map(hex::encode)
}
