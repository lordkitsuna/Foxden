//! `IdentityProvider`: the fake provider's settings, and its server.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use axum::Form;
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::IntoResponse;
use axum::response::Response;
use axum::routing;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SecureRandom;
use ring::rand::SystemRandom;
use ring::rsa::PublicKeyComponents;
use ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING;
use ring::signature::EcdsaKeyPair;
use ring::signature::KeyPair;
use ring::signature::RSA_PKCS1_SHA256;
use ring::signature::RsaKeyPair;
use serde::Deserialize;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use sha2::Digest;
use sha2::Sha256;
use url::Url;

/// The test RSA key (PKCS#8, DER).
const RSA_KEY: &[u8] = include_bytes!("../keys/test-rsa-2048.pk8");

/// How ID tokens are signed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Signing {
    #[default]
    Rs256,
    Es256,
}

/// One way to spoil the ID token.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Tamper {
    #[default]
    Nothing,
    /// Another audience.
    Audience(String),
    /// Another issuer.
    Issuer(String),
    /// Another nonce.
    Nonce(String),
    /// Expired an hour ago.
    Expired,
    /// `alg: none`, no signature.
    Unsigned,
    /// Signed with a key the JWKS does not list under that `kid`.
    OtherKey,
}

/// The provider's settings.
#[derive(Debug, Clone, Default)]
pub struct IdentityProvider {
    pub client_id: String,
    pub client_secret: String,
    pub signing: Signing,
    pub tamper: Tamper,
    /// Claims given at userinfo only, not in the ID token.
    pub userinfo_only: Vec<String>,
}

/// A running provider.
#[derive(Clone)]
pub struct Served {
    /// Its issuer (`http://127.0.0.1:<port>`).
    pub issuer: String,
    state: Arc<Shared>,
}

struct Shared {
    settings: IdentityProvider,
    issuer: String,
    rsa: RsaKeyPair,
    ec: EcdsaKeyPair,
    /// Signs `Tamper::OtherKey` tokens.
    other_ec: EcdsaKeyPair,
    random: SystemRandom,
    /// The person signing in: `sub` and their claims.
    person: Mutex<Option<(String, Map<String, Value>)>>,
    codes: Mutex<HashMap<String, Grant>>,
    tokens: Mutex<HashMap<String, Map<String, Value>>>,
    /// Token requests answered, for tests.
    token_requests: Mutex<usize>,
}

/// An approved authorization, until its code is redeemed.
struct Grant {
    redirect_uri: String,
    challenge: String,
    nonce: Option<String>,
    claims: Map<String, Value>,
}

impl IdentityProvider {
    /// Serves the provider on a free local port.
    ///
    /// # Panics
    /// The port or a test key cannot be had (a broken test machine).
    pub async fn serve(self) -> Served {
        let random = SystemRandom::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let issuer = format!("http://{}", listener.local_addr().expect("address"));
        let ec_key = |random: &SystemRandom| {
            let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, random)
                .expect("key");
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), random)
                .expect("key")
        };
        let state = Arc::new(Shared {
            settings: self,
            issuer: issuer.clone(),
            rsa: RsaKeyPair::from_pkcs8(RSA_KEY).expect("the test key"),
            ec: ec_key(&random),
            other_ec: ec_key(&random),
            random,
            person: Mutex::new(None),
            codes: Mutex::new(HashMap::new()),
            tokens: Mutex::new(HashMap::new()),
            token_requests: Mutex::new(0),
        });
        let app = Router::new()
            .route("/.well-known/openid-configuration", routing::get(discovery))
            .route("/token", routing::post(token))
            .route("/jwks", routing::get(jwks))
            .route("/userinfo", routing::get(userinfo))
            .with_state(Arc::clone(&state));
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Served { issuer, state }
    }
}

impl Served {
    /// The person who approves from now on: `sub` and their claims.
    ///
    /// # Panics
    /// A lock is poisoned (a test failed already).
    pub fn sign_in_as(&self, subject: &str, claims: &Value) {
        let claims = claims.as_object().cloned().unwrap_or_default();
        *self.state.person.lock().expect("lock") = Some((subject.to_owned(), claims));
    }

    /// How many token requests were answered.
    ///
    /// # Panics
    /// A lock is poisoned.
    #[must_use]
    pub fn token_requests(&self) -> usize {
        *self.state.token_requests.lock().expect("lock")
    }

    /// Approves `authorization_url` for the person signing in: the
    /// callback address with `code` and `state`, or why it is refused.
    ///
    /// # Errors
    /// The request is not one this provider accepts.
    ///
    /// # Panics
    /// A lock is poisoned.
    pub fn approve(&self, authorization_url: &str) -> Result<String, String> {
        let url = Url::parse(authorization_url).map_err(|error| error.to_string())?;
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let asked = |name: &str| query.get(name).cloned().unwrap_or_default();
        if !authorization_url.starts_with(&format!("{}/authorize?", self.issuer)) {
            return Err(format!("not this provider: {authorization_url}"));
        }
        let settings = &self.state.settings;
        if asked("client_id") != settings.client_id || asked("response_type") != "code" {
            return Err("unknown client or response type".to_owned());
        }
        if asked("code_challenge_method") != "S256" || asked("code_challenge").is_empty() {
            return Err("PKCE S256 is required".to_owned());
        }
        if !asked("scope").split(' ').any(|scope| scope == "openid") {
            return Err("openid scope missing".to_owned());
        }
        let Some((subject, mut claims)) = self.state.person.lock().expect("lock").clone() else {
            return Err("nobody signs in".to_owned());
        };
        claims.insert("sub".to_owned(), Value::String(subject));
        let code = random_text(&self.state.random);
        let grant = Grant {
            redirect_uri: asked("redirect_uri"),
            challenge: asked("code_challenge"),
            nonce: query.get("nonce").cloned(),
            claims,
        };
        self.state
            .codes
            .lock()
            .expect("lock")
            .insert(code.clone(), grant);
        let mut back = Url::parse(&asked("redirect_uri")).map_err(|error| error.to_string())?;
        back.query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &asked("state"));
        Ok(back.to_string())
    }
}

fn random_text(random: &SystemRandom) -> String {
    let mut bytes = [0_u8; 24];
    random.fill(&mut bytes).expect("random bytes");
    URL_SAFE_NO_PAD.encode(bytes)
}

async fn discovery(State(state): State<Arc<Shared>>) -> Json<Value> {
    let issuer = &state.issuer;
    Json(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/jwks"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256", "ES256"],
        "code_challenge_methods_supported": ["S256"],
    }))
}

async fn jwks(State(state): State<Arc<Shared>>) -> Json<Value> {
    let rsa = PublicKeyComponents::<Vec<u8>>::from(state.rsa.public());
    let point = state.ec.public_key().as_ref();
    // With a leading zero byte, as some providers publish the modulus.
    let mut modulus = vec![0_u8];
    modulus.extend_from_slice(&rsa.n);
    Json(json!({"keys": [
        {"kty": "RSA", "kid": "rsa-1", "use": "sig", "alg": "RS256",
         "n": URL_SAFE_NO_PAD.encode(&modulus), "e": URL_SAFE_NO_PAD.encode(&rsa.e)},
        {"kty": "EC", "kid": "ec-1", "use": "sig", "crv": "P-256",
         "x": URL_SAFE_NO_PAD.encode(&point[1..33]), "y": URL_SAFE_NO_PAD.encode(&point[33..65])},
    ]}))
}

/// A token request's form.
#[derive(Debug, Deserialize)]
struct TokenRequest {
    grant_type: String,
    code: String,
    redirect_uri: String,
    code_verifier: String,
}

async fn token(
    State(state): State<Arc<Shared>>,
    headers: HeaderMap,
    Form(request): Form<TokenRequest>,
) -> Response {
    *state.token_requests.lock().expect("lock") += 1;
    let settings = &state.settings;
    let basic = format!("{}:{}", settings.client_id, settings.client_secret);
    let expected = format!("Basic {}", STANDARD.encode(basic));
    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if authorized != Some(expected.as_str()) {
        return refused(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    let Some(grant) = state.codes.lock().expect("lock").remove(&request.code) else {
        return refused(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(request.code_verifier.as_bytes()));
    if request.grant_type != "authorization_code"
        || request.redirect_uri != grant.redirect_uri
        || challenge != grant.challenge
    {
        return refused(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let access_token = random_text(&state.random);
    state
        .tokens
        .lock()
        .expect("lock")
        .insert(access_token.clone(), grant.claims.clone());
    let id_token = id_token(&state, grant);
    Json(json!({"access_token": access_token, "token_type": "Bearer", "expires_in": 300, "id_token": id_token})).into_response()
}

fn refused(status: StatusCode, error: &str) -> Response {
    (status, Json(json!({"error": error}))).into_response()
}

/// The signed (or spoiled) ID token for `grant`.
fn id_token(state: &Shared, grant: Grant) -> String {
    let claims = id_token_claims(state, grant);
    sign(state, claims)
}

/// The ID token's claims, spoiled as `Tamper` says.
fn id_token_claims(state: &Shared, grant: Grant) -> Map<String, Value> {
    let settings = &state.settings;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs();
    let mut claims = grant.claims;
    for name in &settings.userinfo_only {
        claims.remove(name);
    }
    let (issuer, audience, nonce, issued) = match &settings.tamper {
        Tamper::Issuer(other) => (other.clone(), settings.client_id.clone(), grant.nonce, now),
        Tamper::Audience(other) => (state.issuer.clone(), other.clone(), grant.nonce, now),
        Tamper::Nonce(other) => (
            state.issuer.clone(),
            settings.client_id.clone(),
            Some(other.clone()),
            now,
        ),
        Tamper::Expired => (
            state.issuer.clone(),
            settings.client_id.clone(),
            grant.nonce,
            now - 7200,
        ),
        _ => (
            state.issuer.clone(),
            settings.client_id.clone(),
            grant.nonce,
            now,
        ),
    };
    claims.insert("iss".to_owned(), json!(issuer));
    claims.insert("aud".to_owned(), json!(audience));
    claims.insert("iat".to_owned(), json!(issued));
    claims.insert("exp".to_owned(), json!(issued + 3600));
    if let Some(nonce) = nonce {
        claims.insert("nonce".to_owned(), json!(nonce));
    }
    claims
}

/// `claims` signed as the settings say (or not at all).
fn sign(state: &Shared, claims: Map<String, Value>) -> String {
    let settings = &state.settings;
    let (alg, kid) = match (&settings.tamper, settings.signing) {
        (Tamper::Unsigned, _) => ("none", "rsa-1"),
        (_, Signing::Rs256) => ("RS256", "rsa-1"),
        (_, Signing::Es256) => ("ES256", "ec-1"),
    };
    let header = URL_SAFE_NO_PAD.encode(json!({"alg": alg, "kid": kid, "typ": "JWT"}).to_string());
    let payload = URL_SAFE_NO_PAD.encode(Value::Object(claims).to_string());
    let signed = format!("{header}.{payload}");
    let signature = match (&settings.tamper, settings.signing) {
        (Tamper::Unsigned, _) => Vec::new(),
        (Tamper::OtherKey, _) => state
            .other_ec
            .sign(&state.random, signed.as_bytes())
            .expect("signed")
            .as_ref()
            .to_vec(),
        (_, Signing::Es256) => state
            .ec
            .sign(&state.random, signed.as_bytes())
            .expect("signed")
            .as_ref()
            .to_vec(),
        (_, Signing::Rs256) => {
            let mut signature = vec![0; state.rsa.public().modulus_len()];
            state
                .rsa
                .sign(
                    &RSA_PKCS1_SHA256,
                    &state.random,
                    signed.as_bytes(),
                    &mut signature,
                )
                .expect("signed");
            signature
        }
    };
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature))
}

async fn userinfo(State(state): State<Arc<Shared>>, headers: HeaderMap) -> Response {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    match state.tokens.lock().expect("lock").get(token) {
        Some(claims) => Json(Value::Object(claims.clone())).into_response(),
        None => refused(StatusCode::UNAUTHORIZED, "invalid_token"),
    }
}
