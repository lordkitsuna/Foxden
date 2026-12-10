//! `JsonWebKeySet`: an OpenID provider's signing keys (its `jwks_uri`),
//! and checking a JWS-signed token (compact form) against them with ring.
//! Only the asymmetric algorithms OpenID providers sign ID tokens with
//! are accepted: RS256/384/512, PS256/384/512, ES256/384 and EdDSA
//! (Ed25519); never `none` or a shared-secret HMAC.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature;
use ring::signature::RsaPublicKeyComponents;
use ring::signature::UnparsedPublicKey;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;

/// One key of the set (the members we read).
#[derive(Debug, Clone, Deserialize)]
struct JsonWebKey {
    kty: String,
    kid: Option<String>,
    /// The one algorithm the key is for, when the set says.
    alg: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    crv: Option<String>,
    n: Option<String>,
    e: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

/// A provider's signing keys.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct JsonWebKeySet {
    keys: Vec<JsonWebKey>,
}

/// Why a token was not accepted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TokenError {
    /// Not three base64url parts with JSON header and claims.
    #[error("the token is malformed")]
    Malformed,
    /// An algorithm we do not accept (`none`, HMAC, unknown).
    #[error("the token's algorithm {0} is not accepted")]
    Algorithm(String),
    /// No key of the set fits the token (`kid` and key type).
    #[error("no signing key fits the token")]
    NoKey,
    /// The signature does not verify.
    #[error("the token's signature does not verify")]
    Signature,
}

/// The header members we read.
#[derive(Debug, Deserialize)]
struct Header {
    alg: String,
    kid: Option<String>,
    /// Extensions the token requires understood (none are: RFC 7515
    /// 4.1.11 says to refuse it then).
    crit: Option<Value>,
}

impl JsonWebKeySet {
    /// How many keys the set has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Whether the set has no keys.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Whether a key has id `kid`.
    #[must_use]
    pub fn has_key(&self, kid: &str) -> bool {
        self.keys.iter().any(|key| key.kid.as_deref() == Some(kid))
    }

    /// The claims of `token` when one of the set's keys signed it.
    ///
    /// # Errors
    /// [`TokenError`].
    pub fn verify(&self, token: &str) -> Result<Map<String, Value>, TokenError> {
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(TokenError::Malformed);
        };
        let header: Header = decode_json(header)?;
        if header.crit.is_some() {
            return Err(TokenError::Malformed);
        }
        let signature = URL_SAFE_NO_PAD
            .decode(signature)
            .map_err(|_| TokenError::Malformed)?;
        let signed = &token[..header_and_payload_len(token)];
        let kty = key_type(&header.alg)?;
        let mut candidates = self.keys.iter().filter(|key| {
            key.kty == kty
                && key.usage.as_deref().is_none_or(|usage| usage == "sig")
                && key.alg.as_deref().is_none_or(|alg| alg == header.alg)
                && (header.kid.is_none() || key.kid == header.kid)
        });
        let key = match (candidates.next(), candidates.next()) {
            (Some(key), None) => key,
            _ => return Err(TokenError::NoKey),
        };
        verify_with(key, &header.alg, signed.as_bytes(), &signature)?;
        decode_json(payload)
    }
}

/// The length of `header.payload` in a compact token.
fn header_and_payload_len(token: &str) -> usize {
    token.rfind('.').unwrap_or(0)
}

fn decode_json<T: serde::de::DeserializeOwned>(part: &str) -> Result<T, TokenError> {
    let bytes = URL_SAFE_NO_PAD
        .decode(part)
        .map_err(|_| TokenError::Malformed)?;
    serde_json::from_slice(&bytes).map_err(|_| TokenError::Malformed)
}

/// The key type an accepted algorithm needs.
fn key_type(alg: &str) -> Result<&'static str, TokenError> {
    match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => Ok("RSA"),
        "ES256" | "ES384" => Ok("EC"),
        "EdDSA" => Ok("OKP"),
        other => Err(TokenError::Algorithm(other.to_owned())),
    }
}

fn verify_with(
    key: &JsonWebKey,
    alg: &str,
    signed: &[u8],
    signature_bytes: &[u8],
) -> Result<(), TokenError> {
    let field = |value: &Option<String>| {
        value
            .as_deref()
            .and_then(|value| URL_SAFE_NO_PAD.decode(value).ok())
            .ok_or(TokenError::NoKey)
    };
    let checked = match alg {
        "RS256" | "RS384" | "RS512" | "PS256" | "PS384" | "PS512" => {
            let parameters = match alg {
                "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                "RS512" => &signature::RSA_PKCS1_2048_8192_SHA512,
                "PS256" => &signature::RSA_PSS_2048_8192_SHA256,
                "PS384" => &signature::RSA_PSS_2048_8192_SHA384,
                _ => &signature::RSA_PSS_2048_8192_SHA512,
            };
            // Some providers publish the modulus or exponent with leading
            // zero bytes, which ring refuses.
            let components = RsaPublicKeyComponents {
                n: without_leading_zeros(field(&key.n)?),
                e: without_leading_zeros(field(&key.e)?),
            };
            components.verify(parameters, signed, signature_bytes)
        }
        "ES256" | "ES384" => {
            let (algorithm, curve) = if alg == "ES256" {
                (&signature::ECDSA_P256_SHA256_FIXED, "P-256")
            } else {
                (&signature::ECDSA_P384_SHA384_FIXED, "P-384")
            };
            if key.crv.as_deref() != Some(curve) {
                return Err(TokenError::NoKey);
            }
            let mut point = vec![4_u8];
            point.extend(field(&key.x)?);
            point.extend(field(&key.y)?);
            UnparsedPublicKey::new(algorithm, point).verify(signed, signature_bytes)
        }
        _ => {
            if key.crv.as_deref() != Some("Ed25519") {
                return Err(TokenError::NoKey);
            }
            UnparsedPublicKey::new(&signature::ED25519, field(&key.x)?)
                .verify(signed, signature_bytes)
        }
    };
    checked.map_err(|_| TokenError::Signature)
}

/// A big-endian number without its leading zero bytes.
fn without_leading_zeros(mut number: Vec<u8>) -> Vec<u8> {
    let zeros = number.iter().take_while(|byte| **byte == 0).count();
    number.drain(..zeros);
    number
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(header: &str, payload: &str, signature: &[u8]) -> String {
        format!(
            "{}.{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(payload),
            URL_SAFE_NO_PAD.encode(signature)
        )
    }

    #[test]
    fn unaccepted_algorithms_and_shapes_are_refused() {
        let keys = JsonWebKeySet::default();
        assert_eq!(
            keys.verify(&token(r#"{"alg":"none"}"#, "{}", b"")),
            Err(TokenError::Algorithm("none".to_owned()))
        );
        assert_eq!(
            keys.verify(&token(r#"{"alg":"HS256"}"#, "{}", b"x")),
            Err(TokenError::Algorithm("HS256".to_owned()))
        );
        assert_eq!(keys.verify("a.b"), Err(TokenError::Malformed));
        assert_eq!(keys.verify("a.b.c.d"), Err(TokenError::Malformed));
        assert_eq!(
            keys.verify(&token(r#"{"alg":"RS256"}"#, "{}", b"x")),
            Err(TokenError::NoKey)
        );
    }

    #[test]
    fn an_ed25519_signature_verifies() {
        use ring::rand::SystemRandom;
        use ring::signature::Ed25519KeyPair;
        use ring::signature::KeyPair;

        let random = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random).expect("key");
        let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("key");
        let x = URL_SAFE_NO_PAD.encode(pair.public_key().as_ref());
        let keys: JsonWebKeySet = serde_json::from_value(serde_json::json!({
            "keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "k", "x": x}]
        }))
        .expect("keys");
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"EdDSA","kid":"k"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"me"}"#);
        let signed = format!("{header}.{payload}");
        let signature = URL_SAFE_NO_PAD.encode(pair.sign(signed.as_bytes()).as_ref());
        let claims = keys
            .verify(&format!("{signed}.{signature}"))
            .expect("verified");
        assert_eq!(claims["sub"], "me");
        let other_alg: JsonWebKeySet = serde_json::from_value(serde_json::json!({
            "keys": [{"kty": "OKP", "crv": "Ed25519", "kid": "k", "alg": "ES256", "x": x}]
        }))
        .expect("keys");
        let token = format!("{signed}.{signature}");
        assert_eq!(
            other_alg.verify(&token),
            Err(TokenError::NoKey),
            "the key is for ES256"
        );
        let critical = URL_SAFE_NO_PAD.encode(r#"{"alg":"EdDSA","kid":"k","crit":["exp"]}"#);
        let critical = format!("{critical}.{payload}.{signature}");
        assert_eq!(keys.verify(&critical), Err(TokenError::Malformed));
        let forged = format!(
            "{header}.{}.{signature}",
            URL_SAFE_NO_PAD.encode(r#"{"sub":"you"}"#)
        );
        assert_eq!(keys.verify(&forged), Err(TokenError::Signature));
    }
}
