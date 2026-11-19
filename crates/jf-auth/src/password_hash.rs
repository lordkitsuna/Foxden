//! `PasswordHash`: Jellyfin's stored password format
//! (`MediaBrowser.Model/Cryptography/PasswordHash.cs`): PHC-like
//! `$<id>[$<key>=<value>,...][$<salt>[$<hash>]]` with hex instead of base64,
//! and `CryptographyProvider`'s PBKDF2 hashing.

use std::fmt;

use pbkdf2::pbkdf2_hmac;
use sha1::Sha1;
use sha2::Sha512;
use thiserror::Error;

/// The hash method Jellyfin writes.
pub const DEFAULT_METHOD: &str = "PBKDF2-SHA512";
/// `Constants.DefaultIterations`.
pub const DEFAULT_ITERATIONS: u32 = 210_000;
const SALT_LENGTH: usize = 16;
const SHA512_LENGTH: usize = 64;
/// The legacy `PBKDF2` (SHA-1) output length.
const SHA1_LENGTH: usize = 32;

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
    /// `CryptographyProvider.CreatePasswordHash`: PBKDF2-HMAC-SHA512 of the
    /// password's UTF-8 bytes, 210 000 iterations, a 16-byte salt without
    /// zero bytes (`GetNonZeroBytes`), 64 bytes out.
    ///
    /// # Panics
    /// The operating system's random source fails.
    #[must_use]
    pub fn create(password: &str) -> Self {
        let mut salt = [0_u8; SALT_LENGTH];
        for byte in &mut salt {
            loop {
                let mut one = [0_u8; 1];
                getrandom::fill(&mut one).expect("the OS random source works");
                if one[0] != 0 {
                    *byte = one[0];
                    break;
                }
            }
        }
        Self::create_with(password, &salt, DEFAULT_ITERATIONS)
    }

    /// A PBKDF2-SHA512 hash with a given salt and iteration count.
    #[must_use]
    pub fn create_with(password: &str, salt: &[u8], iterations: u32) -> Self {
        let mut hash = vec![0_u8; SHA512_LENGTH];
        pbkdf2_hmac::<Sha512>(password.as_bytes(), salt, iterations, &mut hash);
        Self {
            id: DEFAULT_METHOD.to_owned(),
            parameters: vec![("iterations".to_owned(), iterations.to_string())],
            salt: salt.to_vec(),
            hash,
        }
    }

    /// `CryptographyProvider.Verify`: `PBKDF2` (SHA-1, 32 bytes) or
    /// `PBKDF2-SHA512` (64 bytes) with the stored salt and iterations.
    ///
    /// # Errors
    /// Another method, or no numeric `iterations` parameter.
    pub fn verify(&self, password: &str) -> Result<bool, PasswordHashError> {
        let iterations = self.iterations().ok_or(PasswordHashError::Iterations)?;
        let computed = match self.id.as_str() {
            "PBKDF2" => {
                let mut out = vec![0_u8; SHA1_LENGTH];
                pbkdf2_hmac::<Sha1>(password.as_bytes(), &self.salt, iterations, &mut out);
                out
            }
            DEFAULT_METHOD => {
                let mut out = vec![0_u8; SHA512_LENGTH];
                pbkdf2_hmac::<Sha512>(password.as_bytes(), &self.salt, iterations, &mut out);
                out
            }
            other => return Err(PasswordHashError::UnsupportedMethod(other.to_owned())),
        };
        Ok(constant_time_eq(&computed, &self.hash))
    }

    /// Whether this hash should be rewritten with the current method
    /// (`DefaultAuthenticationProvider`: other id or iteration count).
    #[must_use]
    pub fn needs_rehash(&self) -> bool {
        self.id != DEFAULT_METHOD || self.iterations() != Some(DEFAULT_ITERATIONS)
    }

    /// The `iterations` parameter (.NET `int.Parse`, invariant culture).
    fn iterations(&self) -> Option<u32> {
        self.parameters
            .iter()
            .find(|(key, _)| key == "iterations")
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
