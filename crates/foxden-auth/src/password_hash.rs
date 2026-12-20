//! `PasswordHash`: Jellyfin's stored password format
//! (`MediaBrowser.Model/Cryptography/PasswordHash.cs`): PHC-like
//! `$<id>[$<key>=<value>,...][$<salt>[$<hash>]]` with hex instead of base64.
//! New hashes are Argon2id (M1 review, E: clients never see hashes);
//! Jellyfin's PBKDF2 hashes (imported users) still verify and are rewritten
//! as Argon2id on the next login.

use std::fmt;
use std::num::NonZero;
use std::sync::LazyLock;

use argon2::Algorithm;
use argon2::Argon2;
use argon2::Params;
use argon2::Version;
use pbkdf2::pbkdf2_hmac;
use sha1::Sha1;
use sha2::Sha512;
use thiserror::Error;
use tokio::sync::Semaphore;

/// The hash method we write.
pub const DEFAULT_METHOD: &str = "ARGON2ID";
/// Argon2id memory in KiB, passes and lanes (the OWASP minimum, also the
/// `argon2` crate's defaults).
const ARGON2_MEMORY_KIB: u32 = 19 * 1024;
const ARGON2_PASSES: u32 = 2;
const ARGON2_LANES: u32 = 1;
const ARGON2_LENGTH: usize = 32;
/// The hash method Jellyfin writes.
pub const PBKDF2_SHA512_METHOD: &str = "PBKDF2-SHA512";
/// `Constants.DefaultIterations` (Jellyfin's PBKDF2-SHA512).
pub const DEFAULT_ITERATIONS: u32 = 210_000;
const SALT_LENGTH: usize = 16;
const SHA512_LENGTH: usize = 64;
/// The legacy `PBKDF2` (SHA-1) output length.
const SHA1_LENGTH: usize = 32;

/// Password hashes running at once, twice the cores: each Argon2id holds
/// 19 MiB and a core for a moment, and the login throttle, per address,
/// does not bound a flood from many addresses.
static HASHING: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(hashing_limit()));

fn hashing_limit() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, NonZero::get);
    cores.saturating_mul(2)
}

/// Runs `work`, which hashes passwords, off the async threads and at most
/// `HASHING` at a time; others wait their turn.
///
/// # Errors
/// The task could not run (the runtime is shutting down) or panicked.
pub(crate) async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let _permit = HASHING.acquire().await.map_err(|error| error.to_string())?;
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())
}

/// A stored password hash could not be read or checked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PasswordHashError {
    #[error("malformed password hash: {0}")]
    Format(&'static str),
    #[error("can't verify hash with id: {0}")]
    UnsupportedMethod(String),
    #[error("password hash has no valid iterations parameter")]
    Iterations,
}

/// A parsed password hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasswordHash {
    pub id: String,
    /// In written order (a .NET `Dictionary` keeps insertion order).
    pub parameters: Vec<(String, String)>,
    pub salt: Vec<u8>,
    pub hash: Vec<u8>,
}

impl PasswordHash {
    /// A new Argon2id hash of the password's UTF-8 bytes with a random
    /// 16-byte salt.
    ///
    /// # Panics
    /// The operating system's random source fails.
    #[must_use]
    pub fn create(password: &str) -> Self {
        let mut salt = [0_u8; SALT_LENGTH];
        getrandom::fill(&mut salt).expect("the OS random source works");
        let hash = argon2id(
            password,
            &salt,
            ARGON2_MEMORY_KIB,
            ARGON2_PASSES,
            ARGON2_LANES,
            ARGON2_LENGTH,
        )
        .expect("the fixed Argon2id parameters are valid");
        Self {
            id: DEFAULT_METHOD.to_owned(),
            parameters: vec![
                ("m".to_owned(), ARGON2_MEMORY_KIB.to_string()),
                ("t".to_owned(), ARGON2_PASSES.to_string()),
                ("p".to_owned(), ARGON2_LANES.to_string()),
            ],
            salt: salt.to_vec(),
            hash,
        }
    }

    /// A PBKDF2-SHA512 hash as Jellyfin writes it, with a given salt and
    /// iteration count (tests, and checking imported hashes).
    #[must_use]
    pub fn create_pbkdf2_sha512(password: &str, salt: &[u8], iterations: u32) -> Self {
        let mut hash = vec![0_u8; SHA512_LENGTH];
        pbkdf2_hmac::<Sha512>(password.as_bytes(), salt, iterations, &mut hash);
        Self {
            id: PBKDF2_SHA512_METHOD.to_owned(),
            parameters: vec![("iterations".to_owned(), iterations.to_string())],
            salt: salt.to_vec(),
            hash,
        }
    }

    /// Checks a password: `ARGON2ID` (our hashes), or Jellyfin's
    /// `CryptographyProvider.Verify`: `PBKDF2` (SHA-1, 32 bytes) or
    /// `PBKDF2-SHA512` (64 bytes) with the stored salt and iterations.
    ///
    /// # Errors
    /// Another method, or missing or invalid parameters.
    pub fn verify(&self, password: &str) -> Result<bool, PasswordHashError> {
        let computed = match self.id.as_str() {
            DEFAULT_METHOD => {
                let number = |key| {
                    self.parameter(key)
                        .ok_or(PasswordHashError::Format("Argon2id parameters"))
                };
                argon2id(
                    password,
                    &self.salt,
                    number("m")?,
                    number("t")?,
                    number("p")?,
                    self.hash.len(),
                )
                .ok_or(PasswordHashError::Format("Argon2id parameters"))?
            }
            "PBKDF2" => {
                let iterations = self
                    .parameter("iterations")
                    .ok_or(PasswordHashError::Iterations)?;
                let mut out = vec![0_u8; SHA1_LENGTH];
                pbkdf2_hmac::<Sha1>(password.as_bytes(), &self.salt, iterations, &mut out);
                out
            }
            PBKDF2_SHA512_METHOD => {
                let iterations = self
                    .parameter("iterations")
                    .ok_or(PasswordHashError::Iterations)?;
                let mut out = vec![0_u8; SHA512_LENGTH];
                pbkdf2_hmac::<Sha512>(password.as_bytes(), &self.salt, iterations, &mut out);
                out
            }
            other => return Err(PasswordHashError::UnsupportedMethod(other.to_owned())),
        };
        Ok(constant_time_eq(&computed, &self.hash))
    }

    /// Whether this hash should be rewritten with the current method and
    /// parameters (any PBKDF2 hash, or Argon2id with other costs).
    #[must_use]
    pub fn needs_rehash(&self) -> bool {
        self.id != DEFAULT_METHOD
            || self.parameter("m") != Some(ARGON2_MEMORY_KIB)
            || self.parameter("t") != Some(ARGON2_PASSES)
            || self.parameter("p") != Some(ARGON2_LANES)
    }

    /// A numeric parameter (.NET `int.Parse`, invariant culture: a
    /// non-negative `i32`).
    fn parameter(&self, name: &str) -> Option<u32> {
        self.parameters
            .iter()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.trim().parse::<i32>().ok())
            .and_then(|value| u32::try_from(value).ok())
    }

    /// `PasswordHash.Parse`.
    ///
    /// # Errors
    /// The text is not a valid hash string.
    pub fn parse(text: &str) -> Result<Self, PasswordHashError> {
        use PasswordHashError::Format;

        let rest = text.strip_prefix('$').ok_or(Format("must start with $"))?;
        let Some((id, mut rest)) = rest.split_once('$') else {
            if rest.is_empty() {
                return Err(Format("no id"));
            }
            return Ok(Self::bare(rest, Vec::new()));
        };
        if id.is_empty() {
            return Err(Format("no id"));
        }
        let mut parameters = Vec::new();
        let (segment, after) = rest
            .split_once('$')
            .map_or((rest, None), |(a, b)| (a, Some(b)));
        if segment.contains('=') {
            for parameter in segment.split(',') {
                let Some((key, value)) = parameter.split_once('=') else {
                    return Err(Format("malformed parameter"));
                };
                if key.is_empty() || value.is_empty() {
                    return Err(Format("malformed parameter"));
                }
                if parameters.iter().any(|(existing, _)| existing == key) {
                    return Err(Format("duplicate parameter"));
                }
                parameters.push((key.to_owned(), value.to_owned()));
            }
            let Some(after) = after else {
                return Ok(Self::bare(id, parameters));
            };
            rest = after;
        }
        let (salt, hash) = match rest.split_once('$') {
            None if rest.is_empty() => return Err(Format("empty segment")),
            None => (Vec::new(), from_hex(rest)?),
            Some((salt, hash)) => {
                if salt.is_empty() {
                    return Err(Format("empty segment"));
                }
                if hash.contains('$') {
                    return Err(Format("too many segments"));
                }
                if hash.is_empty() {
                    return Err(Format("empty hash"));
                }
                (from_hex(salt)?, from_hex(hash)?)
            }
        };
        Ok(Self {
            id: id.to_owned(),
            parameters,
            salt,
            hash,
        })
    }

    fn bare(id: &str, parameters: Vec<(String, String)>) -> Self {
        Self {
            id: id.to_owned(),
            parameters,
            salt: Vec::new(),
            hash: Vec::new(),
        }
    }
}

impl fmt::Display for PasswordHash {
    /// `PasswordHash.ToString`: upper-case hex; empty parts left out.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "${}", self.id)?;
        if !self.parameters.is_empty() {
            let parameters: Vec<String> = self
                .parameters
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect();
            write!(formatter, "${}", parameters.join(","))?;
        }
        if !self.salt.is_empty() {
            write!(formatter, "${}", hex::encode_upper(&self.salt))?;
        }
        if !self.hash.is_empty() {
            write!(formatter, "${}", hex::encode_upper(&self.hash))?;
        }
        Ok(())
    }
}

/// .NET `Convert.FromHexString`: even length, hex digits in any case.
fn from_hex(text: &str) -> Result<Vec<u8>, PasswordHashError> {
    hex::decode(text).map_err(|_| PasswordHashError::Format("invalid hex"))
}

/// Argon2id (version 0x13) of the password's UTF-8 bytes; `None` for
/// parameters the algorithm refuses.
fn argon2id(
    password: &str,
    salt: &[u8],
    memory_kib: u32,
    passes: u32,
    lanes: u32,
    length: usize,
) -> Option<Vec<u8>> {
    let params = Params::new(memory_kib, passes, lanes, Some(length)).ok()?;
    let mut out = vec![0_u8; length];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .ok()?;
    Some(out)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

#[cfg(test)]
mod tests;
