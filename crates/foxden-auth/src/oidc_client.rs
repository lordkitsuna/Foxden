//! `OidcClient`: signing in through OpenID Connect providers (ADR 0063):
//! the authorization code flow with PKCE (S256), `state` and `nonce`, as a
//! confidential client (HTTP Basic) or a public one (no secret). A sign-in
//! is bound to the browser that began it (a secret the caller keeps in a
//! cookie). Discovery documents and signing keys are kept an hour per
//! provider; the keys are fetched again once when a token names a key they
//! lack. Sign-ins under way are kept in memory for ten minutes, each used
//! once; past the limit the oldest is forgotten.

use std::collections::HashMap;
use std::collections::VecDeque;
use std::fmt;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use foxden_core::OidcSettings;
use reqwest::Client;
use reqwest::Response;
use reqwest::header::CONTENT_TYPE;
use reqwest::redirect::Policy;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Map;
use serde_json::Value;
use sha2::Digest;
use sha2::Sha256;
use url::Url;
use url::form_urlencoded::Serializer;
use uuid::Uuid;

use crate::JsonWebKeySet;
use crate::login_throttle;

/// A request's time limit.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The largest answer read from a provider.
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
/// How long discovery and keys are kept.
const DOCUMENTS_LIFETIME: Duration = Duration::from_secs(3600);
/// How soon keys may be fetched again for a token naming an unknown key.
const KEYS_REFETCH_AFTER: Duration = Duration::from_secs(60);
/// How long a sign-in may take at the provider.
const PENDING_LIFETIME: Duration = Duration::from_secs(600);
/// The most sign-ins under way at once.
const MAX_PENDING: usize = 10_000;
/// The most sign-ins under way from one client address: past it, that
/// client's oldest is forgotten, so one address cannot push out others'.
const MAX_PENDING_PER_CLIENT: usize = 100;
/// Clock difference allowed for `exp` and `iat`, in seconds.
const LEEWAY_SECONDS: f64 = 60.0;

/// Why an OpenID Connect sign-in failed.
#[derive(Debug, thiserror::Error)]
pub enum OidcError {
    /// The `state` is unknown, used or expired.
    #[error("the sign-in is unknown or has expired")]
    UnknownState,
    /// The provider could not be asked (unreachable, bad answer).
    #[error("the provider is unavailable: {0}")]
    Unavailable(String),
    /// The provider refused, or its answer failed a check.
    #[error("the sign-in was refused: {0}")]
    Refused(String),
}

/// What a provider's discovery document says (the members we use).
#[derive(Debug, Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    userinfo_endpoint: Option<String>,
    /// Whether callbacks carry `iss` (RFC 9207): then one must.
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

/// A provider's discovery document and keys, as fetched.
#[derive(Debug, Clone)]
struct ProviderDocuments {
    /// The issuer they were fetched for (settings can change).
    issuer: String,
    discovery: Discovery,
    keys: JsonWebKeySet,
    fetched: Instant,
}

/// Whether the kept keys will do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Keys {
    Kept,
    /// Fetched again (unless that was just done).
    Refetched,
    /// Fetched again, always (an administrator's test).
    Fresh,
}

/// A sign-in under way (its secrets left out of `Debug`).
#[derive(Clone)]
struct Pending {
    provider_id: Uuid,
    nonce: String,
    verifier: String,
    /// SHA-256 of the browser's binding secret.
    binding: [u8; 32],
    redirect_uri: String,
    /// The address the sign-in began from (an IPv6 address by its /64,
    /// once kept).
    client: IpAddr,
    purpose: OidcPurpose,
    /// The caller's, given back at the end (where to go next).
    return_to: String,
    started: Instant,
}

impl fmt::Debug for Pending {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Pending")
            .field("provider_id", &self.provider_id)
            .field("started", &self.started)
            .finish_non_exhaustive()
    }
}

/// A person a provider vouched for.
#[derive(Debug, Clone)]
pub struct OidcPerson {
    pub provider_id: Uuid,
    /// The provider's `sub` for them.
    pub subject: String,
    /// The user name claim, when there is one.
    pub username: Option<String>,
    /// The groups claim.
    pub groups: Vec<String>,
    /// What the caller gave at the start.
    pub return_to: String,
    /// What the sign-in was begun for.
    pub purpose: OidcPurpose,
}

impl OidcPerson {
    /// How the person is named in logs: their user name claim, else
    /// their subject.
    #[must_use]
    pub fn described(&self) -> String {
        self.username
            .clone()
            .unwrap_or_else(|| self.subject.clone())
    }
}

/// What a sign-in at a provider is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OidcPurpose {
    /// Signing in to this server.
    SignIn,
    /// Linking the person to this signed-in user.
    Link(Uuid),
}

/// A sign-in to begin: the provider and its settings.
#[derive(Debug, Clone, Copy)]
pub struct OidcStart<'a> {
    pub provider_id: Uuid,
    pub settings: &'a OidcSettings,
    /// The address beginning it (each address has a share of the
    /// sign-ins kept).
    pub client: IpAddr,
    /// Signing in, or linking a signed-in user.
    pub purpose: OidcPurpose,
    pub return_to: &'a str,
}

/// What a provider's test found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OidcCheck {
    /// The issuer its discovery document names.
    pub issuer: String,
    /// How many keys it publishes.
    pub key_count: usize,
    /// Whether it has a userinfo endpoint.
    pub has_userinfo: bool,
}

/// A sign-in begun.
#[derive(Clone)]
pub struct OidcStarted {
    /// Where to send the browser.
    pub url: String,
    /// A secret for the browser to keep (an `HttpOnly` cookie) and give
    /// back at the callback: the sign-in ends only in that browser.
    pub binding: String,
}

impl fmt::Debug for OidcStarted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OidcStarted")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// The callback's parameters, and the browser's binding secret.
#[derive(Clone, Copy)]
pub struct OidcCallback<'a> {
    pub state: &'a str,
    pub code: &'a str,
    /// The callback's `iss` parameter, when the provider sends one
    /// (RFC 9207).
    pub issuer: Option<&'a str>,
    pub binding: &'a str,
}

impl fmt::Debug for OidcCallback<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OidcCallback")
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

/// Sign-ins under way, by `state`, their states oldest first, and how
/// many each client address has.
#[derive(Default)]
struct PendingSignIns {
    by_state: HashMap<String, Pending>,
    order: VecDeque<String>,
    per_client: HashMap<IpAddr, usize>,
}

impl PendingSignIns {
    /// Keeps `pending` under `state`, forgetting expired ones, the
    /// client's oldest past its share, and the oldest of all past the
    /// limit. Clients count as the login throttle counts them: IPv6 by
    /// the /64, which one host usually holds whole.
    fn insert(&mut self, state: String, mut pending: Pending) {
        pending.client = login_throttle::address_key(pending.client);
        while let Some(oldest) = self.order.front() {
            let ended = self.by_state.get(oldest).is_none_or(|kept| {
                kept.started.elapsed() >= PENDING_LIFETIME || self.order.len() >= MAX_PENDING
            });
            if !ended {
                break;
            }
            if let Some(oldest) = self.order.pop_front() {
                self.forget(&oldest);
            }
        }
        let count = self.per_client.get(&pending.client).copied().unwrap_or(0);
        if count >= MAX_PENDING_PER_CLIENT {
            let client = pending.client;
            let oldest = self
                .order
                .iter()
                .find(|kept| {
                    self.by_state
                        .get(*kept)
                        .is_some_and(|kept| kept.client == client)
                })
                .cloned();
            if let Some(oldest) = oldest {
                self.remove(&oldest);
            }
        }
        *self.per_client.entry(pending.client).or_default() += 1;
        self.order.push_back(state.clone());
        self.by_state.insert(state, pending);
    }

    /// Sign-in `state`, no longer kept.
    fn remove(&mut self, state: &str) -> Option<Pending> {
        // Usually a recent one: searched from the newest.
        if let Some(index) = self.order.iter().rposition(|kept| kept == state) {
            self.order.remove(index);
        }
        self.forget(state)
    }

    /// Sign-in `state` out of the map and its client's count (the
    /// queue's entry is the caller's).
    fn forget(&mut self, state: &str) -> Option<Pending> {
        let pending = self.by_state.remove(state)?;
        if let Some(count) = self.per_client.get_mut(&pending.client) {
            *count -= 1;
            if *count == 0 {
                self.per_client.remove(&pending.client);
            }
        }
        Some(pending)
    }
}

/// The OpenID Connect client (one per server).
pub struct OidcClient {
    http: Client,
    documents: Mutex<HashMap<Uuid, ProviderDocuments>>,
    pending: Mutex<PendingSignIns>,
}

impl fmt::Debug for OidcClient {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("OidcClient").finish_non_exhaustive()
    }
}

/// The token endpoint's answer (the members we use).
#[derive(Deserialize)]
struct TokenAnswer {
    id_token: Option<String>,
    access_token: Option<String>,
}

impl OidcClient {
    /// A client.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new() -> Result<Self, OidcError> {
        // reqwest's rustls needs a process-wide provider: ring.
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; kept, docs/pitfalls.md"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = Client::builder()
            .timeout(TIMEOUT)
            .redirect(Policy::none())
            .build()
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        Ok(Self {
            http,
            documents: Mutex::new(HashMap::new()),
            pending: Mutex::new(PendingSignIns::default()),
        })
    }

    /// Begins a sign-in: the address to send the browser to, and the
    /// secret binding the sign-in to that browser.
    ///
    /// # Errors
    /// [`OidcError::Unavailable`] when discovery fails.
    ///
    /// # Panics
    /// A lock is poisoned.
    pub async fn start(&self, start: OidcStart<'_>) -> Result<OidcStarted, OidcError> {
        let documents = self
            .documents(start.provider_id, start.settings, Keys::Kept)
            .await?;
        let state = random_text();
        let nonce = random_text();
        let verifier = random_text();
        let binding = random_text();
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut scopes = vec!["openid".to_owned()];
        for scope in &start.settings.scopes {
            if !scopes.contains(scope) {
                scopes.push(scope.clone());
            }
        }
        let mut url = Url::parse(&documents.discovery.authorization_endpoint)
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &start.settings.client_id)
            .append_pair("redirect_uri", &start.settings.redirect_uri)
            .append_pair("scope", &scopes.join(" "))
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if let OidcPurpose::Link(_) = start.purpose {
            // The person must sign in now, not ride a provider session
            // someone else may have left in this browser (login CSRF).
            url.query_pairs_mut().append_pair("prompt", "login");
        }
        let pending = Pending {
            provider_id: start.provider_id,
            nonce,
            verifier,
            binding: Sha256::digest(binding.as_bytes()).into(),
            redirect_uri: start.settings.redirect_uri.clone(),
            client: start.client,
            purpose: start.purpose,
            return_to: start.return_to.to_owned(),
            started: Instant::now(),
        };
        self.pending
            .lock()
            .expect("pending sign-ins")
            .insert(state, pending);
        Ok(OidcStarted {
            url: url.into(),
            binding,
        })
    }

    /// Fetches provider `provider_id`'s discovery document and keys
    /// afresh, checked as a sign-in checks them (kept for sign-ins).
    ///
    /// # Errors
    /// [`OidcError::Unavailable`] saying what failed.
    pub async fn check(
        &self,
        provider_id: Uuid,
        settings: &OidcSettings,
    ) -> Result<OidcCheck, OidcError> {
        let documents = self.documents(provider_id, settings, Keys::Fresh).await?;
        Ok(OidcCheck {
            issuer: documents.discovery.issuer.clone(),
            key_count: documents.keys.len(),
            has_userinfo: documents.discovery.userinfo_endpoint.is_some(),
        })
    }

    /// The provider a sign-in under way (`state`) is for, without ending it.
    ///
    /// # Panics
    /// A lock is poisoned (a thread panicked holding it).
    #[must_use]
    pub fn provider_of(&self, state: &str) -> Option<Uuid> {
        let pending = self.pending.lock().expect("pending sign-ins");
        pending
            .by_state
            .get(state)
            .filter(|pending| pending.started.elapsed() < PENDING_LIFETIME)
            .map(|pending| pending.provider_id)
    }

    /// Ends a sign-in at its callback: in the browser that began it, the
    /// code is exchanged, the ID token checked (signature, `iss`, `aud`,
    /// `azp`, `exp`, `iat`, `nonce`) and missing claims read from userinfo.
    ///
    /// # Errors
    /// [`OidcError`].
    ///
    /// # Panics
    /// A lock is poisoned.
    pub async fn finish(
        &self,
        callback: OidcCallback<'_>,
        settings: &OidcSettings,
        client_secret: Option<&str>,
    ) -> Result<OidcPerson, OidcError> {
        let pending = self.take_pending(callback)?;
        let documents = self
            .documents(pending.provider_id, settings, Keys::Kept)
            .await?;
        let issuer_fits = match callback.issuer {
            Some(issuer) => issuer == documents.discovery.issuer,
            None => {
                !documents
                    .discovery
                    .authorization_response_iss_parameter_supported
            }
        };
        if !issuer_fits {
            return Err(OidcError::Refused(
                "the callback is from another issuer".to_owned(),
            ));
        }
        let answer = self
            .redeem(
                &documents.discovery,
                settings,
                client_secret,
                &pending,
                callback.code,
            )
            .await?;
        let id_token = answer
            .id_token
            .ok_or_else(|| OidcError::Refused("no ID token".to_owned()))?;
        let mut claims = self.checked_claims(&id_token, &pending, settings).await?;
        let subject = claims
            .get("sub")
            .and_then(Value::as_str)
            .filter(|subject| !subject.is_empty())
            .ok_or_else(|| OidcError::Refused("the ID token has no subject".to_owned()))?
            .to_owned();
        if lacks_claims(&claims, settings)
            && let (Some(endpoint), Some(token)) =
                (&documents.discovery.userinfo_endpoint, &answer.access_token)
        {
            self.add_userinfo(&mut claims, endpoint, token, &subject)
                .await?;
        }
        Ok(OidcPerson {
            provider_id: pending.provider_id,
            subject,
            username: claims
                .get(&settings.username_claim)
                .and_then(Value::as_str)
                .map(str::to_owned),
            groups: groups(claims.get(&settings.groups_claim)),
            return_to: pending.return_to,
            purpose: pending.purpose,
        })
    }

    /// Sign-in `callback.state`, ended (used once) when unexpired and
    /// begun in this browser.
    fn take_pending(&self, callback: OidcCallback<'_>) -> Result<Pending, OidcError> {
        let pending = self
            .pending
            .lock()
            .expect("pending sign-ins")
            .remove(callback.state)
            .filter(|pending| pending.started.elapsed() < PENDING_LIFETIME)
            .ok_or(OidcError::UnknownState)?;
        // Digests of equal length: no early exit on a matching prefix.
        let binding: [u8; 32] = Sha256::digest(callback.binding.as_bytes()).into();
        if binding != pending.binding {
            return Err(OidcError::Refused(
                "the sign-in began in another browser".to_owned(),
            ));
        }
        Ok(pending)
    }

    /// The code exchanged at the token endpoint.
    async fn redeem(
        &self,
        discovery: &Discovery,
        settings: &OidcSettings,
        client_secret: Option<&str>,
        pending: &Pending,
        code: &str,
    ) -> Result<TokenAnswer, OidcError> {
        let secret = client_secret.filter(|secret| !secret.is_empty());
        // Built before any await: the serializer is not `Send`.
        let form = {
            let mut form = Serializer::new(String::new());
            form.append_pair("grant_type", "authorization_code")
                .append_pair("code", code)
                .append_pair("redirect_uri", &pending.redirect_uri)
                .append_pair("code_verifier", &pending.verifier);
            if secret.is_none() {
                form.append_pair("client_id", &settings.client_id);
            }
            form.finish()
        };
        let mut request = self.http.post(&discovery.token_endpoint);
        if let Some(secret) = secret {
            // RFC 6749 2.3.1: both form-encoded, then Basic.
            request = request.basic_auth(
                form_encoded(&settings.client_id),
                Some(form_encoded(secret)),
            );
        }
        let response = request
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        let status = response.status();
        let body = read_limited(response).await?;
        if !status.is_success() {
            let error: Value = serde_json::from_slice(&body).unwrap_or_default();
            let reason = error
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no reason");
            return Err(OidcError::Refused(format!(
                "the token endpoint answered {status} ({reason})"
            )));
        }
        decode(&body)
    }

    /// The ID token's claims after its checks.
    async fn checked_claims(
        &self,
        id_token: &str,
        pending: &Pending,
        settings: &OidcSettings,
    ) -> Result<Map<String, Value>, OidcError> {
        let mut documents = self
            .documents(pending.provider_id, settings, Keys::Kept)
            .await?;
        let kid = token_kid(id_token);
        if kid
            .as_deref()
            .is_some_and(|kid| !documents.keys.has_key(kid))
        {
            // Keys may have rotated since they were fetched.
            documents = self
                .documents(pending.provider_id, settings, Keys::Refetched)
                .await?;
        }
        let claims = documents
            .keys
            .verify(id_token)
            .map_err(|error| OidcError::Refused(error.to_string()))?;
        let expected = Expected {
            issuer: &documents.discovery.issuer,
            client_id: &settings.client_id,
            nonce: &pending.nonce,
        };
        check_claims(&claims, expected)?;
        Ok(claims)
    }

    /// Adds the userinfo claims `claims` lacks (its `sub` must match; the
    /// ID token's claims are never replaced).
    async fn add_userinfo(
        &self,
        claims: &mut Map<String, Value>,
        endpoint: &str,
        access_token: &str,
        subject: &str,
    ) -> Result<(), OidcError> {
        let response = self
            .http
            .get(endpoint)
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|error| OidcError::Unavailable(error.to_string()))?;
        if !response.status().is_success() {
            return Err(OidcError::Unavailable(format!(
                "userinfo answered {}",
                response.status()
            )));
        }
        let info: Map<String, Value> = decode(&read_limited(response).await?)?;
        if info.get("sub").and_then(Value::as_str) != Some(subject) {
            return Err(OidcError::Refused(
                "userinfo is about someone else".to_owned(),
            ));
        }
        for (name, value) in info {
            claims.entry(name).or_insert(value);
        }
        Ok(())
    }

    /// The provider's discovery and keys: kept ones, unless older than an
    /// hour, fetched for another issuer, or to be refetched (at most once
    /// a minute).
    async fn documents(
        &self,
        provider_id: Uuid,
        settings: &OidcSettings,
        keys: Keys,
    ) -> Result<ProviderDocuments, OidcError> {
        let kept = self
            .documents
            .lock()
            .expect("provider documents")
            .get(&provider_id)
            .cloned();
        if let Some(kept) = kept
            && kept.issuer == settings.issuer
            && kept.fetched.elapsed() < DOCUMENTS_LIFETIME
            && match keys {
                Keys::Kept => true,
                Keys::Refetched => kept.fetched.elapsed() < KEYS_REFETCH_AFTER,
                Keys::Fresh => false,
            }
        {
            return Ok(kept);
        }
        let issuer = settings.issuer.trim_end_matches('/');
        let discovery: Discovery = self
            .fetch(&format!("{issuer}/.well-known/openid-configuration"))
            .await?;
        check_discovery(&discovery, issuer)?;
        let keys: JsonWebKeySet = self.fetch(&discovery.jwks_uri).await?;
        let documents = ProviderDocuments {
            issuer: settings.issuer.clone(),
            discovery,
            keys,
            fetched: Instant::now(),
        };
        self.documents
            .lock()
            .expect("provider documents")
            .insert(provider_id, documents.clone());
        Ok(documents)
    }

    async fn fetch<T: DeserializeOwned>(&self, url: &str) -> Result<T, OidcError> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|error| OidcError::Unavailable(format!("{url}: {error}")))?;
        if !response.status().is_success() {
            return Err(OidcError::Unavailable(format!(
                "{url} answered {}",
                response.status()
            )));
        }
        decode(&read_limited(response).await?)
    }
}

/// A discovery document fit for `issuer` (configured, without a trailing
/// `/`): it names that issuer, and its endpoints are https.
fn check_discovery(discovery: &Discovery, issuer: &str) -> Result<(), OidcError> {
    if discovery.issuer.trim_end_matches('/') != issuer {
        return Err(OidcError::Unavailable(format!(
            "the provider names itself {} rather than {issuer}",
            discovery.issuer
        )));
    }
    let endpoints = [
        Some(&discovery.authorization_endpoint),
        Some(&discovery.token_endpoint),
        Some(&discovery.jwks_uri),
        discovery.userinfo_endpoint.as_ref(),
    ];
    for endpoint in endpoints.into_iter().flatten() {
        if !is_endpoint(endpoint) {
            return Err(OidcError::Unavailable(format!(
                "{endpoint} is not an https address"
            )));
        }
    }
    Ok(())
}

/// What an ID token must say.
#[derive(Debug, Clone, Copy)]
struct Expected<'a> {
    /// The discovery document's issuer, exactly.
    issuer: &'a str,
    client_id: &'a str,
    nonce: &'a str,
}

/// The ID token's `iss`, `aud`, `azp`, `exp`, `iat` and `nonce` checks
/// (OpenID Connect Core 3.1.3.7).
fn check_claims(claims: &Map<String, Value>, expected: Expected<'_>) -> Result<(), OidcError> {
    let refused = |reason: &str| Err(OidcError::Refused(reason.to_owned()));
    if claims.get("iss").and_then(Value::as_str) != Some(expected.issuer) {
        return refused("the ID token is from another issuer");
    }
    let audiences: Vec<&str> = match claims.get("aud") {
        Some(Value::String(audience)) => vec![audience.as_str()],
        Some(Value::Array(audiences)) => audiences.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    if !audiences.contains(&expected.client_id) {
        return refused("the ID token is for another client");
    }
    let party = claims.get("azp").and_then(Value::as_str);
    let party_needed = audiences.len() > 1;
    if (party_needed || party.is_some()) && party != Some(expected.client_id) {
        return refused("the ID token was issued to another party");
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "seconds since 1970 fit an f64 exactly"
    )]
    let now = Utc::now().timestamp() as f64;
    let date = |name: &str| claims.get(name).and_then(Value::as_f64);
    if date("exp").is_none_or(|expires| expires + LEEWAY_SECONDS < now) {
        return refused("the ID token has expired");
    }
    if date("iat").is_none_or(|issued| issued - LEEWAY_SECONDS > now) {
        return refused("the ID token has no issue time, or one in the future");
    }
    if claims.get("nonce").and_then(Value::as_str) != Some(expected.nonce) {
        return refused("the ID token's nonce does not match");
    }
    Ok(())
}

/// Whether the user name or groups claim is missing from `claims`.
fn lacks_claims(claims: &Map<String, Value>, settings: &OidcSettings) -> bool {
    !claims.contains_key(&settings.username_claim)
        || (!settings.groups_claim.is_empty() && !claims.contains_key(&settings.groups_claim))
}

/// A groups claim: a list of names, or one.
fn groups(claim: Option<&Value>) -> Vec<String> {
    match claim {
        Some(Value::Array(groups)) => groups
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(group)) => vec![group.clone()],
        _ => Vec::new(),
    }
}

/// The `kid` of a compact token's header.
fn token_kid(token: &str) -> Option<String> {
    let header = token.split('.').next()?;
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(header).ok()?).ok()?;
    header.get("kid")?.as_str().map(str::to_owned)
}

/// `https://`, or `http://` to this machine.
fn is_endpoint(address: &str) -> bool {
    let Ok(url) = Url::parse(address) else {
        return false;
    };
    match url.scheme() {
        "https" => true,
        "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

fn form_encoded(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// 32 random bytes, base64url: a state, nonce, verifier or binding.
fn random_text() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("the OS random source works");
    URL_SAFE_NO_PAD.encode(bytes)
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, OidcError> {
    serde_json::from_slice(body)
        .map_err(|error| OidcError::Unavailable(format!("unexpected answer: {error}")))
}

/// The body, refused past [`MAX_ANSWER_BYTES`].
async fn read_limited(mut response: Response) -> Result<Vec<u8>, OidcError> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| OidcError::Unavailable(error.to_string()))?
    {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(OidcError::Unavailable("the answer is too large".to_owned()));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;
    use std::net::Ipv6Addr;

    use super::*;

    fn claims(value: &Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn several_audiences_need_the_authorized_party() {
        let expected = Expected {
            issuer: "https://idp",
            client_id: "jf",
            nonce: "n",
        };
        let now = Utc::now().timestamp();
        let base =
            serde_json::json!({"iss": "https://idp", "exp": now + 60, "iat": now, "nonce": "n"});
        let with = |extra: Value| {
            let mut all = claims(&base);
            all.extend(claims(&extra));
            check_claims(&all, expected)
        };
        assert!(with(serde_json::json!({"aud": "jf"})).is_ok());
        assert!(
            with(serde_json::json!({"aud": ["jf", "other"]})).is_err(),
            "no azp"
        );
        assert!(with(serde_json::json!({"aud": ["jf", "other"], "azp": "jf"})).is_ok());
        assert!(with(serde_json::json!({"aud": "jf", "azp": "other"})).is_err());
        let fractional =
            serde_json::json!({"aud": "jf", "exp": now as f64 + 60.5, "iat": now as f64 - 0.5});
        assert!(with(fractional).is_ok(), "NumericDate may have a fraction");
        let mut no_iat = claims(&base);
        no_iat.remove("iat");
        no_iat.insert("aud".to_owned(), Value::from("jf"));
        assert!(check_claims(&no_iat, expected).is_err(), "iat is required");
    }

    fn pending(client: IpAddr) -> Pending {
        Pending {
            provider_id: Uuid::nil(),
            nonce: String::new(),
            verifier: String::new(),
            binding: [0; 32],
            redirect_uri: String::new(),
            client,
            purpose: OidcPurpose::SignIn,
            return_to: String::new(),
            started: Instant::now(),
        }
    }

    fn address(number: usize) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(u32::try_from(number).expect("small")))
    }

    #[test]
    fn past_the_limit_the_oldest_sign_in_is_forgotten() {
        let mut all = PendingSignIns::default();
        all.insert("oldest".to_owned(), pending(address(0)));
        for count in 1..=MAX_PENDING {
            all.insert(count.to_string(), pending(address(count)));
        }
        assert!(!all.by_state.contains_key("oldest"));
        assert!(all.by_state.contains_key(&MAX_PENDING.to_string()));
        assert_eq!(
            (all.by_state.len(), all.order.len()),
            (MAX_PENDING, MAX_PENDING)
        );
    }

    #[test]
    fn one_address_cannot_push_out_others() {
        let mut all = PendingSignIns::default();
        all.insert("someone".to_owned(), pending(address(1)));
        for count in 0..MAX_PENDING * 2 {
            let state = format!("flood-{count}");
            all.insert(state.clone(), pending(address(2)));
            if count % 2 == 0 {
                // Ended at once (a wrong binding): gone from the queue too.
                assert!(all.remove(&state).is_some());
            }
        }
        assert!(all.by_state.contains_key("someone"));
        assert_eq!(all.per_client[&address(2)], MAX_PENDING_PER_CLIENT);
        assert_eq!(all.order.len(), MAX_PENDING_PER_CLIENT + 1);
    }

    #[test]
    fn an_ipv6_client_counts_by_its_64() {
        let mut all = PendingSignIns::default();
        let someone: IpAddr = "2001:db8:9:9::1".parse().expect("an address");
        all.insert("someone".to_owned(), pending(someone));
        for count in 0..MAX_PENDING_PER_CLIENT * 2 {
            // Another address of one /64 each time.
            let host = u16::try_from(count).expect("small") + 1;
            let flood = Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, host);
            all.insert(format!("flood-{count}"), pending(IpAddr::V6(flood)));
        }
        assert!(
            all.by_state.contains_key("someone"),
            "another /64 keeps its own"
        );
        let network = IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 2, 0, 0, 0, 0));
        assert_eq!(all.per_client[&network], MAX_PENDING_PER_CLIENT);
        assert_eq!(all.order.len(), MAX_PENDING_PER_CLIENT + 1);
    }
}
