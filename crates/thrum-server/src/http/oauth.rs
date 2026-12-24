//! An MCP client signs in by OAuth 2.1: it registers itself (RFC 7591), sends its person's
//! browser to `/auth/oauth/authorize`, which hands them to the app's `/#/connect` page, and
//! exchanges the code it gets back, with its PKCE verifier (RFC 7636), for an `mcp` session.
//! The board says where all of this is in its metadata (RFC 8414, RFC 9728).
//!
//! The person approves with their password, and a second factor unless this session proved one
//! lately, as for a terminal: a credential that outlives the browser's session is being made.
//! The code travels in the redirect, as OAuth has it; it is good once, for a minute, and only
//! with the verifier, which never leaves the client.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Json};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::auth::{confirm_identity, refuse_chat};
use crate::AppState;
use crate::db::UserRow;
use crate::error::{AppError, AppResult};
use crate::http::extract::board_url;
use crate::identity::auth::{self, Client, Session};
use crate::identity::secrets::{new_token, token_hash};
use crate::oauth::{self as store_oauth, RequestView};

/// How long a request waits for its person.
const REQUEST_SECONDS: i64 = 600;
/// How long an approved code waits for its client.
const CODE_SECONDS: i64 = 60;
/// Clients one address may register in an hour, and requests it may hold open.
const CLIENTS_PER_ADDRESS: i64 = 20;
const REQUESTS_PER_ADDRESS: i64 = 10;
const NAME_CHARS: usize = 60;
const REDIRECT_URIS: usize = 5;
const URI_CHARS: usize = 2000;
const STATE_CHARS: usize = 500;

/// Where the board's MCP endpoint and OAuth endpoints are, from `base`.
pub fn mcp_url(base: &str) -> String {
    format!("{base}/mcp")
}

/// `GET /.well-known/oauth-protected-resource[/mcp]`: what protects `/mcp` (RFC 9728).
pub async fn protected_resource(State(state): State<AppState>, headers: HeaderMap) -> Json<Value> {
    let base = board_url(&headers, &state.config);
    Json(json!({
        "resource": mcp_url(&base),
        "authorization_servers": [base],
        "bearer_methods_supported": ["header"],
        "resource_name": "thrum",
    }))
}

/// `GET /.well-known/oauth-authorization-server`: the board as an authorization server
/// (RFC 8414).
pub async fn authorization_server(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Json<Value> {
    let base = board_url(&headers, &state.config);
    let at = |path: &str| format!("{base}/api/v1/auth/oauth/{path}");
    Json(json!({
        "issuer": base,
        "authorization_endpoint": at("authorize"),
        "token_endpoint": at("token"),
        "registration_endpoint": at("register"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": [],
    }))
}

/// A redirect URI a public client may name: `https`, or plain `http` back to this very machine
/// (RFC 8252), without a fragment.
fn redirect_allowed(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else {
        return false;
    };
    let loopback = matches!(
        url.host(),
        Some(url::Host::Domain("localhost"))
            | Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
            | Some(url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST))
    );
    let scheme = url.scheme() == "https" || (url.scheme() == "http" && loopback);
    scheme && url.host().is_some() && url.fragment().is_none() && uri.len() <= URI_CHARS
}

/// What a client sends to register. RFC 7591 lets it send more metadata than the board keeps;
/// what the board does not use is ignored, not refused.
#[derive(Debug, Deserialize)]
pub struct Register {
    #[serde(default)]
    redirect_uris: Vec<String>,
    #[serde(default)]
    client_name: Option<String>,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
    #[serde(default)]
    grant_types: Option<Vec<String>>,
    #[serde(default)]
    response_types: Option<Vec<String>>,
}

fn metadata_refused(message: impl Into<String>) -> AppError {
    AppError::oauth("invalid_client_metadata", message)
}

/// `POST /auth/oauth/register`: a client registers itself, and gets its `client_id`.
pub async fn register(
    State(state): State<AppState>,
    client: Client,
    Json(body): Json<Register>,
) -> AppResult<Response> {
    if body.redirect_uris.is_empty() || body.redirect_uris.len() > REDIRECT_URIS {
        return Err(AppError::oauth(
            "invalid_redirect_uri",
            format!("name one to {REDIRECT_URIS} redirect URIs"),
        ));
    }
    if let Some(bad) = body.redirect_uris.iter().find(|u| !redirect_allowed(u)) {
        return Err(AppError::oauth(
            "invalid_redirect_uri",
            format!("{bad:?} is neither https nor http to this machine"),
        ));
    }
    if body
        .token_endpoint_auth_method
        .as_deref()
        .is_some_and(|m| m != "none")
    {
        return Err(metadata_refused(
            "the board registers public clients only: token_endpoint_auth_method is none",
        ));
    }
    if body
        .grant_types
        .as_ref()
        .is_some_and(|g| !g.iter().any(|g| g == "authorization_code"))
    {
        return Err(metadata_refused("the board grants authorization_code only"));
    }
    if body
        .response_types
        .as_ref()
        .is_some_and(|r| !r.iter().any(|r| r == "code"))
    {
        return Err(metadata_refused(
            "the board answers response_type code only",
        ));
    }
    let name = body
        .client_name
        .as_deref()
        .map(str::trim)
        .unwrap_or_default();
    let name = if name.is_empty() { "MCP client" } else { name };
    if name.chars().count() > NAME_CHARS || name.chars().any(char::is_control) {
        return Err(metadata_refused(format!(
            "a client_name has at most {NAME_CHARS} characters and no control characters"
        )));
    }
    let ip = client.ip.map(|ip| ip.to_string());
    let mut tx = state.db.begin().await?;
    if let Some(ip) = &ip {
        if store_oauth::clients_registered(&mut *tx, ip).await? >= CLIENTS_PER_ADDRESS {
            return Err(AppError::too_many_attempts(Some(3600)));
        }
    }
    let (id, at) = store_oauth::create_client(&mut *tx, name, &body.redirect_uris, &ip).await?;
    tx.commit().await?;
    let answer = json!({
        "client_id": id,
        "client_id_issued_at": at.timestamp(),
        "client_name": name,
        "redirect_uris": body.redirect_uris,
        "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code"],
        "response_types": ["code"],
    });
    Ok((StatusCode::CREATED, Json(answer)).into_response())
}

#[derive(Debug, Deserialize)]
pub struct Authorize {
    #[serde(default)]
    response_type: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    code_challenge: Option<String>,
    #[serde(default)]
    code_challenge_method: Option<String>,
}

/// `uri` with `pairs` added to its query.
fn with_query(uri: &str, pairs: &[(&str, &str)]) -> String {
    let mut url = url::Url::parse(uri).expect("a redirect URI was checked when it registered");
    url.query_pairs_mut().extend_pairs(pairs);
    url.into()
}

/// Back to the client with an error, as RFC 6749 section 4.1.2.1 has it.
fn send_back(uri: &str, state: Option<&str>, error: &str) -> Response {
    let mut pairs = vec![("error", error)];
    if let Some(state) = state {
        pairs.push(("state", state));
    }
    Redirect::to(&with_query(uri, &pairs)).into_response()
}

/// A PKCE challenge as S256 makes it: 43 characters of base64url.
fn challenge_shape(challenge: &str) -> bool {
    challenge.len() == 43
        && challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `GET /auth/oauth/authorize`: a client sends its person's browser here. A client or redirect
/// URI the board does not know is refused here, never sent back to; anything else wrong is sent
/// back to the client. A good request waits for its person on the app's `/#/connect` page.
pub async fn authorize(
    State(state): State<AppState>,
    client: Client,
    headers: HeaderMap,
    Query(query): Query<Authorize>,
) -> AppResult<Response> {
    let unknown = || AppError::oauth("invalid_request", "no such client or redirect URI");
    let client_id = query
        .client_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(unknown)?;
    let registered = store_oauth::client(&state.db, client_id)
        .await?
        .ok_or_else(unknown)?;
    let redirect_uri = match (&query.redirect_uri, registered.redirect_uris.as_slice()) {
        (Some(uri), uris) if uris.contains(uri) => uri.clone(),
        // OAuth 2.1 lets a client with one redirect URI leave it out.
        (None, [only]) => only.clone(),
        _ => return Err(unknown()),
    };
    let client_state = query.state.as_deref();
    if query.response_type.as_deref() != Some("code") {
        return Ok(send_back(
            &redirect_uri,
            client_state,
            "unsupported_response_type",
        ));
    }
    let challenge = query.code_challenge.as_deref().unwrap_or_default();
    if query.code_challenge_method.as_deref() != Some("S256") || !challenge_shape(challenge) {
        return Ok(send_back(&redirect_uri, client_state, "invalid_request"));
    }
    if client_state.is_some_and(|s| s.len() > STATE_CHARS) {
        return Ok(send_back(&redirect_uri, None, "invalid_request"));
    }
    let ip = client.ip.map(|ip| ip.to_string());
    let mut tx = state.db.begin().await?;
    if let Some(ip) = &ip {
        if store_oauth::requests_held(&mut *tx, ip).await? >= REQUESTS_PER_ADDRESS {
            return Ok(send_back(
                &redirect_uri,
                client_state,
                "temporarily_unavailable",
            ));
        }
    }
    let id = store_oauth::create_request(
        &mut *tx,
        store_oauth::NewRequest {
            client_id,
            redirect_uri: &redirect_uri,
            state: &query.state,
            code_challenge: challenge,
            ip: &ip,
            user_agent: &client.user_agent,
            seconds: REQUEST_SECONDS as f64,
        },
    )
    .await?;
    tx.commit().await?;
    let base = board_url(&headers, &state.config);
    Ok(Redirect::to(&format!("{base}/#/connect?request={id}")).into_response())
}

fn no_request() -> AppError {
    AppError::not_found("no such request to connect, or it expired or was decided")
}

fn request_id(id: &str) -> AppResult<Uuid> {
    Uuid::parse_str(id).map_err(|_| no_request())
}

/// `GET /auth/oauth/requests/{id}`: what asks to connect, for its person to recognise.
pub async fn show(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<String>,
) -> AppResult<Json<RequestView>> {
    refuse_chat(&user)?;
    let found = store_oauth::open_request(&state.db, request_id(&id)?).await?;
    Ok(Json(found.ok_or_else(no_request)?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    password: String,
    #[serde(default)]
    code: Option<String>,
}

/// `POST /auth/oauth/requests/{id}/approve`: the person lets the client in; the answer says where
/// to send the browser, with the code.
pub async fn approve(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(id): Path<String>,
    Json(body): Json<Approve>,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let id = request_id(&id)?;
    // Before the identity check, which may spend a recovery code on a request that is gone.
    store_oauth::open_request(&state.db, id)
        .await?
        .ok_or_else(no_request)?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    let code = new_token();
    let mut tx = state.db.begin().await?;
    // A password changed since this request began ends sessions and requests; this one too.
    auth::hold_account(&mut tx, &user).await?;
    let decided = store_oauth::approve_request(
        &mut *tx,
        id,
        user.id,
        &token_hash(&code),
        CODE_SECONDS as f64,
    )
    .await?
    .ok_or_else(no_request)?;
    auth::record(&mut tx, user.id, "mcp_approved", &client).await?;
    tx.commit().await?;
    let mut pairs = vec![("code", code.as_str())];
    if let Some(state) = decided.state.as_deref() {
        pairs.push(("state", state));
    }
    Ok(Json(
        json!({ "redirect_uri": with_query(&decided.redirect_uri, &pairs) }),
    ))
}

/// `POST /auth/oauth/requests/{id}/deny`: the person refuses; the client is told so.
pub async fn deny(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(id): Path<String>,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let id = request_id(&id)?;
    let mut tx = state.db.begin().await?;
    let decided = store_oauth::deny_request(&mut *tx, id)
        .await?
        .ok_or_else(no_request)?;
    auth::record(&mut tx, user.id, "mcp_denied", &client).await?;
    tx.commit().await?;
    let mut pairs = vec![("error", "access_denied")];
    if let Some(state) = decided.state.as_deref() {
        pairs.push(("state", state));
    }
    Ok(Json(
        json!({ "redirect_uri": with_query(&decided.redirect_uri, &pairs) }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct TokenRequest {
    grant_type: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    redirect_uri: Option<String>,
    #[serde(default)]
    client_id: Option<String>,
    #[serde(default)]
    code_verifier: Option<String>,
}

/// Whether `verifier` is the one `challenge` was made from (RFC 7636 section 4.6).
fn verifier_matches(verifier: &str, challenge: &str) -> bool {
    let shaped = (43..=128).contains(&verifier.len())
        && verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b));
    shaped && URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == challenge
}

/// `POST /auth/oauth/token`: the client exchanges its code and verifier for its session's token,
/// once. Form-encoded, as RFC 6749 has it.
pub async fn token(
    State(state): State<AppState>,
    client: Client,
    Form(body): Form<TokenRequest>,
) -> AppResult<Json<Value>> {
    if body.grant_type != "authorization_code" {
        return Err(AppError::oauth(
            "unsupported_grant_type",
            "the board grants authorization_code only",
        ));
    }
    let refused = || AppError::oauth("invalid_grant", "that code is used, expired or not yours");
    let code = body.code.as_deref().map(str::trim).unwrap_or_default();
    let mut tx = state.db.begin().await?;
    // Taken whatever follows: a code is good for one try.
    let found = store_oauth::take_code(&mut *tx, &token_hash(code))
        .await?
        .ok_or_else(refused)?;
    let client_matches = body
        .client_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        == Some(found.client_id);
    let redirect_matches = body
        .redirect_uri
        .as_deref()
        .is_none_or(|uri| uri == found.redirect_uri);
    let verified = body
        .code_verifier
        .as_deref()
        .is_some_and(|v| verifier_matches(v, &found.code_challenge));
    if !(client_matches && redirect_matches && verified) {
        tx.commit().await?;
        return Err(refused());
    }
    let user: UserRow = store_oauth::user_row(&mut *tx, found.user_id).await?;
    // Refuses an account disabled, or whose password changed, since it approved.
    auth::hold_account(&mut tx, &user)
        .await
        .map_err(|_| refused())?;
    let token =
        auth::new_mcp_session(&mut tx, &state.config, user.id, &found.client_name, &client).await?;
    store_oauth::mark_client_used(&mut *tx, found.client_id).await?;
    auth::record(&mut tx, user.id, "signed_in", &client).await?;
    tx.commit().await?;
    Ok(Json(json!({
        "access_token": token,
        "token_type": "Bearer",
        "expires_in": i64::from(state.config.device_max_days) * 86_400,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_client_may_name_https_or_this_machine() {
        assert!(redirect_allowed("https://claude.ai/api/mcp/auth_callback"));
        assert!(redirect_allowed("http://localhost:33418/callback"));
        assert!(redirect_allowed("http://127.0.0.1:9000/cb?x=1"));
        assert!(redirect_allowed("http://[::1]:9000/cb"));
        assert!(!redirect_allowed("http://evil.example/cb"));
        assert!(!redirect_allowed("http://localhost.evil.example/cb"));
        assert!(!redirect_allowed("https://claude.ai/cb#frag"));
        assert!(!redirect_allowed("javascript:alert(1)"));
        assert!(!redirect_allowed("myapp://callback"));
        assert!(!redirect_allowed("not a url"));
    }

    #[test]
    fn the_verifier_must_be_the_one_the_challenge_was_made_from() {
        // RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(challenge_shape(challenge));
        assert!(verifier_matches(verifier, challenge));
        assert!(!verifier_matches(&verifier.replace('d', "e"), challenge));
        assert!(!verifier_matches("short", challenge));
    }

    #[test]
    fn a_redirect_keeps_its_own_query() {
        assert_eq!(
            with_query(
                "http://127.0.0.1:9/cb?x=1",
                &[("code", "a b"), ("state", "s&t")]
            ),
            "http://127.0.0.1:9/cb?x=1&code=a+b&state=s%26t"
        );
    }
}
