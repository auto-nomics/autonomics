//! Official Sign in with ChatGPT flow for local open-source clients.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use super::oauth::{AUTH_ISSUER, LOGIN_TIMEOUT, TokenBlob, generate_pkce, random_state};

pub const API_ORIGIN: &str = "https://api.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const REGISTER: &str = "dynamic_agent_client";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Registration {
    pub client_id: String,
    pub session_id: uuid::Uuid,
    subject: String,
    id_token: String,
    scopes: String,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    scope: Option<String>,
    token_type: String,
    expires_in: i64,
}

#[derive(Deserialize)]
struct Identity {
    sub: String,
    iss: String,
    aud: serde_json::Value,
    exp: i64,
    nonce: String,
    email: Option<String>,
}

#[derive(Deserialize)]
struct JwtHeader {
    alg: String,
    kid: String,
}

#[derive(Deserialize)]
struct Jwk {
    kid: String,
    kty: String,
    n: Option<String>,
    e: Option<String>,
}

async fn validate_identity(token: &str, client_id: &str, nonce: &str) -> Result<Identity, String> {
    let invalid = || "Invalid ChatGPT identity token".to_string();
    let (signed, signature) = token.rsplit_once('.').ok_or_else(invalid)?;
    let (header, payload) = signed.split_once('.').ok_or_else(invalid)?;
    let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).map_err(|_| invalid());
    let header: JwtHeader = serde_json::from_slice(&decode(header)?).map_err(|_| invalid())?;
    if header.alg != "RS256" {
        return Err(invalid());
    }
    #[derive(Deserialize)]
    struct KeySet {
        keys: Vec<Jwk>,
    }
    let keys: KeySet = http_client()?
        .get(format!("{AUTH_ISSUER}/.well-known/jwks.json"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "Could not fetch OpenAI signing keys".to_string())?
        .json()
        .await
        .map_err(|_| "Could not decode OpenAI signing keys".to_string())?;
    let key = keys
        .keys
        .iter()
        .find(|key| key.kid == header.kid && key.kty == "RSA")
        .ok_or_else(invalid)?;
    ring::signature::RsaPublicKeyComponents {
        n: decode(key.n.as_deref().ok_or_else(invalid)?)?,
        e: decode(key.e.as_deref().ok_or_else(invalid)?)?,
    }
    .verify(
        &ring::signature::RSA_PKCS1_2048_8192_SHA256,
        signed.as_bytes(),
        &decode(signature)?,
    )
    .map_err(|_| invalid())?;

    let identity: Identity = serde_json::from_slice(&decode(payload)?).map_err(|_| invalid())?;
    let valid_audience = identity.aud.as_str() == Some(client_id)
        || identity
            .aud
            .as_array()
            .is_some_and(|aud| aud.len() == 1 && aud[0].as_str() == Some(client_id));
    if !valid_audience
        || identity.iss != AUTH_ISSUER
        || identity.nonce != nonce
        || identity.exp <= chrono::Utc::now().timestamp()
        || identity.sub.is_empty()
    {
        return Err(invalid());
    }
    Ok(identity)
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Could not initialize the ChatGPT OAuth HTTP client".to_string())
}

async fn exchange(fields: &[(&str, &str)]) -> Result<TokenResponse, String> {
    let body: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish();
    let response = http_client()?
        .post(format!("{AUTH_ISSUER}/api/accounts/oauth/token"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .map_err(|_| "ChatGPT token request failed".to_string())?;
    if !response.status().is_success() {
        return Err(format!(
            "ChatGPT token endpoint returned HTTP {}. Sign in again if authorization has expired.",
            response.status()
        ));
    }
    let token: TokenResponse = response
        .json()
        .await
        .map_err(|_| "Invalid ChatGPT token response".to_string())?;
    if !token.token_type.eq_ignore_ascii_case("Bearer")
        || token.access_token.is_empty()
        || !(1..=31_536_000).contains(&token.expires_in)
    {
        return Err("Invalid ChatGPT access token response".to_string());
    }
    Ok(token)
}

fn check_scope(scope: &str) -> Result<(), String> {
    if scope
        .split_ascii_whitespace()
        .any(|scope| scope == PLAN_SCOPE)
    {
        Ok(())
    } else {
        Err(
            "ChatGPT plan usage was not authorized. Sign in again and allow plan usage."
                .to_string(),
        )
    }
}

type RefreshSession = Arc<tokio::sync::Mutex<Option<TokenBlob>>>;

pub async fn refresh(blob: &TokenBlob, registration: &Registration) -> Result<TokenBlob, String> {
    // The model worker and independently resolved models can refresh the same
    // account. Serialize by session and let callers with stale snapshots reuse
    // the already-rotated token.
    static SESSIONS: OnceLock<Mutex<HashMap<uuid::Uuid, RefreshSession>>> = OnceLock::new();
    let session = SESSIONS
        .get_or_init(Mutex::default)
        .lock()
        .map_err(|_| "ChatGPT refresh state is unavailable".to_string())?
        .entry(registration.session_id)
        .or_default()
        .clone();
    let mut latest = session.lock().await;
    if let Some(current) = latest.as_ref()
        && current.last_refresh > blob.last_refresh
    {
        return Ok(current.clone());
    }
    let tokens = exchange(&[
        ("grant_type", "refresh_token"),
        ("client_id", &registration.client_id),
        ("refresh_token", &blob.refresh_token),
        ("resource", RESOURCE),
    ])
    .await?;
    let scopes = tokens.scope.unwrap_or_else(|| registration.scopes.clone());
    check_scope(&scopes)?;
    let now = chrono::Utc::now();
    let mut result = blob.clone();
    result.access_token = tokens.access_token;
    if let Some(refresh_token) = tokens.refresh_token {
        result.refresh_token = refresh_token;
    }
    result.last_refresh = now;
    result.registration = Some(Registration {
        scopes,
        expires_at: now + chrono::Duration::seconds(tokens.expires_in),
        ..registration.clone()
    });
    *latest = Some(result.clone());
    Ok(result)
}

pub struct Login {
    server: tiny_http::Server,
    redirect_uri: String,
    state: String,
    nonce: String,
    verifier: String,
    previous: Option<Registration>,
}

impl Login {
    pub fn start(host_id: &str, previous: Option<Registration>) -> Result<(String, Self), String> {
        let server = tiny_http::Server::http("127.0.0.1:0")
            .map_err(|_| "Could not listen for the ChatGPT sign-in callback".to_string())?;
        let addr = server
            .server_addr()
            .to_ip()
            .ok_or("Missing ChatGPT callback address")?;
        let redirect_uri = format!("http://{addr}/auth/callback");
        let pkce = generate_pkce()?;
        let state = random_state()?;
        let nonce = random_state()?;
        let mut url = url::Url::parse(&format!("{AUTH_ISSUER}/api/accounts/authorize"))
            .map_err(|e| e.to_string())?;
        url.query_pairs_mut().extend_pairs([
            (
                "client_id",
                previous
                    .as_ref()
                    .map_or(REGISTER, |reg| reg.client_id.as_str()),
            ),
            ("ext_agent_host_id", host_id),
            ("redirect_uri", &redirect_uri),
            ("response_type", "code"),
            ("scope", SCOPE),
            ("resource", RESOURCE),
            ("state", &state),
            ("nonce", &nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &pkce.challenge),
        ]);
        if previous.is_none() {
            url.query_pairs_mut()
                .append_pair("agent_name_hint", "Autonomics");
        }
        Ok((
            url.into(),
            Self {
                server,
                redirect_uri,
                state,
                nonce,
                verifier: pkce.verifier,
                previous,
            },
        ))
    }

    pub async fn wait(self) -> Result<TokenBlob, String> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        std::thread::Builder::new()
            .name("chatgpt-oauth-callback".to_string())
            .spawn(move || {
                let result = self.callback();
                let Login {
                    redirect_uri,
                    nonce,
                    verifier,
                    previous,
                    ..
                } = self;
                let _ = sender.send(result.map(|(code, client_id)| {
                    (redirect_uri, nonce, verifier, previous, code, client_id)
                }));
            })
            .map_err(|_| "Could not start ChatGPT callback listener".to_string())?;
        let (redirect_uri, nonce, verifier, previous, code, client_id) = receiver
            .await
            .map_err(|_| "ChatGPT callback task failed".to_string())??;
        let tokens = exchange(&[
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("redirect_uri", &redirect_uri),
            ("code", &code),
            ("code_verifier", &verifier),
            ("resource", RESOURCE),
        ])
        .await?;
        let scopes = tokens.scope.unwrap_or_default();
        check_scope(&scopes)?;
        let id_token = tokens.id_token.ok_or("Missing ChatGPT ID token")?;
        let identity = validate_identity(&id_token, &client_id, &nonce).await?;
        if previous.is_some_and(|reg| reg.subject != identity.sub) {
            return Err("ChatGPT authorization returned a different account".to_string());
        }
        let now = chrono::Utc::now();
        Ok(TokenBlob {
            access_token: tokens.access_token,
            refresh_token: tokens
                .refresh_token
                .filter(|token| !token.is_empty())
                .ok_or("Missing ChatGPT refresh token")?,
            account_id: String::new(),
            email: identity.email,
            plan_type: None,
            last_refresh: now,
            registration: Some(Registration {
                client_id,
                session_id: uuid::Uuid::new_v4(),
                subject: identity.sub,
                id_token,
                scopes,
                expires_at: now + chrono::Duration::seconds(tokens.expires_in),
            }),
        })
    }

    fn callback(&self) -> Result<(String, String), String> {
        let deadline = Instant::now() + LOGIN_TIMEOUT;
        while Instant::now() < deadline
            && let Some(request) = self
                .server
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| "ChatGPT callback listener failed".to_string())?
        {
            let (path, query) = request.url().split_once('?').unwrap_or((request.url(), ""));
            let params: std::collections::HashMap<_, _> =
                url::form_urlencoded::parse(query.as_bytes())
                    .into_owned()
                    .collect();
            if request.method() != &tiny_http::Method::Get
                || path != "/auth/callback"
                || params.get("state") != Some(&self.state)
            {
                let _ = request.respond(
                    tiny_http::Response::from_string("Invalid callback").with_status_code(400),
                );
                continue;
            }
            let result = self.callback_result(&params);
            let message = if result.is_ok() {
                "Authorization received. Return to Autonomics to see the result."
            } else {
                "Authorization failed. Return to Autonomics for details."
            };
            let _ = request.respond(tiny_http::Response::from_string(message));
            return result;
        }
        Err("ChatGPT sign-in timed out".to_string())
    }

    fn callback_result(
        &self,
        params: &std::collections::HashMap<String, String>,
    ) -> Result<(String, String), String> {
        if params.contains_key("error") {
            return Err("ChatGPT sign-in was denied or cancelled".to_string());
        }
        let code = params
            .get("code")
            .filter(|code| !code.is_empty())
            .ok_or("Missing ChatGPT authorization code")?;
        let client_id = match (&self.previous, params.get("client_id")) {
            (Some(reg), None) => &reg.client_id,
            (Some(reg), Some(id)) if *id == reg.client_id => id,
            (None, Some(id)) if !id.is_empty() && id != REGISTER => id,
            _ => return Err("Missing or mismatched ChatGPT client registration".to_string()),
        };
        Ok((code.clone(), client_id.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_uses_public_flow_and_a_loopback_callback() {
        let host = "urn:uuid:6a830940-acde-4780-a5b1-2fcd0d23cf52";
        let (url, login) = Login::start(host, None).unwrap();
        let url = url::Url::parse(&url).unwrap();
        let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(url.origin().ascii_serialization(), AUTH_ISSUER);
        assert_eq!(url.path(), "/api/accounts/authorize");
        assert_eq!(query["client_id"], REGISTER);
        assert_eq!(query["ext_agent_host_id"], host);
        assert_eq!(query["agent_name_hint"], "Autonomics");
        assert_eq!(query["resource"], RESOURCE);
        assert_eq!(query["redirect_uri"], login.redirect_uri);
        assert!(login.redirect_uri.starts_with("http://127.0.0.1:"));
        assert_eq!(query["state"], login.state);
        assert_eq!(query["nonce"], login.nonce);
        assert!(check_scope(&query["scope"]).is_ok());
        assert!(check_scope("openid email").is_err());
    }

    #[tokio::test]
    async fn callback_rejects_bad_state_before_accepting_registration() {
        let (_, login) = Login::start("urn:uuid:test", None).unwrap();
        let callback = login.redirect_uri.clone();
        let state = login.state.clone();
        let waiter = tokio::task::spawn_blocking(move || login.callback());
        let client = reqwest::Client::new();
        let denied = client
            .get(&callback)
            .query(&[("state", "wrong"), ("error", "access_denied")])
            .send()
            .await
            .unwrap();
        assert_eq!(denied.status(), reqwest::StatusCode::BAD_REQUEST);
        let accepted = client
            .get(&callback)
            .query(&[
                ("state", state.as_str()),
                ("code", "code"),
                ("client_id", "oaiapp_test"),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(accepted.status(), reqwest::StatusCode::OK);
        assert_eq!(
            waiter.await.unwrap().unwrap(),
            ("code".into(), "oaiapp_test".into())
        );
    }
}
