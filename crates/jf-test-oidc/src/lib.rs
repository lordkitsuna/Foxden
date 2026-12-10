//! An in-process OpenID Connect provider for sign-in tests (ADR 0063):
//! discovery, a token endpoint (authorization code with PKCE S256, the
//! client authenticated with HTTP Basic), JWKS and userinfo over plain
//! HTTP on a local port. Approval needs no browser: the test hands the
//! authorization URL to [`Served::approve`], which answers the callback
//! address. ID tokens are signed with RS256 or ES256 and can be spoiled
//! one way at a time ([`Tamper`]) to test the client's checks.
//!
//! `keys/test-rsa-2048.pk8` is a key made for these tests and used for
//! nothing else.

mod identity_provider;

pub use identity_provider::IdentityProvider;
pub use identity_provider::Served;
pub use identity_provider::Signing;
pub use identity_provider::Tamper;
