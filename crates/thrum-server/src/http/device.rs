//! A terminal signs in through a grant its person approves in the app (after RFC 8628).

use crate::store::{
    self,
    device::{DeviceRequest, Grant},
};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth::{SignedIn, confirm_identity, refuse_chat};
use crate::AppState;
use crate::db::UserRow;
use crate::error::{AppError, AppResult};
use crate::identity::auth::{self, Client, Session};
use crate::identity::secrets::{new_token, token_hash};

/// How long a grant waits for its person.
const GRANT_SECONDS: i64 = 600;
/// How often the terminal may ask; asking sooner answers `slow_down`.
const INTERVAL_SECONDS: i64 = 5;
/// Grants one address may hold at a time.
const GRANTS_PER_ADDRESS: i64 = 5;
const NAME_CHARS: usize = 60;
/// The user code's letters: no vowels, so no words, and none that look alike.
const LETTERS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";
const CODE_LETTERS: usize = 8;

/// Eight letters from [`LETTERS`], drawn without bias.
fn user_code() -> String {
    let mut out = String::with_capacity(CODE_LETTERS);
    while out.len() < CODE_LETTERS {
        let mut bytes = [0u8; 16];
        rand::fill(&mut bytes);
        // 240 is the largest multiple of 20 a byte holds: above it, a letter would be likelier.
        for b in bytes.into_iter().filter(|b| *b < 240) {
            if out.len() < CODE_LETTERS {
                out.push(LETTERS[usize::from(b) % LETTERS.len()] as char);
            }
        }
    }
    out
}

/// A user code as people type it: `bcdf-ghjk`, `BCDF GHJK` and `BCDFGHJK` are one code.
fn normalize(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// `BCDFGHJK` as shown: `BCDF-GHJK`.
fn shown(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..])
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    #[serde(default)]
    name: Option<String>,
}

/// `POST /auth/device`: a terminal asks to sign in. Only it ever sees the device code.
pub async fn start(
    State(state): State<AppState>,
    client: Client,
    Json(body): Json<Start>,
) -> AppResult<Json<Value>> {
    let name = body.name.as_deref().map(str::trim).unwrap_or_default();
    let name = if name.is_empty() { "thrumctl" } else { name };
    if name.chars().count() > NAME_CHARS || name.chars().any(char::is_control) {
        return Err(AppError::bad_request(format!(
            "a name has at most {NAME_CHARS} characters and no control characters"
        )));
    }
    let ip = client.ip.map(|ip| ip.to_string());
    let mut tx = state.db.begin().await?;
    if let Some(ip) = &ip {
        let held: i64 = store::device::grants_held(&mut *tx, ip).await?;
        if held >= GRANTS_PER_ADDRESS {
            return Err(AppError::too_many_attempts(Some(GRANT_SECONDS)));
        }
    }
    let device_code = new_token();
    let mut code = None;
    for _ in 0..5 {
        let candidate = user_code();
        let inserted = store::device::create_grant(
            &mut *tx,
            token_hash(&device_code),
            &candidate,
            name,
            &ip,
            &client.user_agent,
            GRANT_SECONDS as f64,
        )
        .await?;
        if inserted.rows_affected() == 1 {
            code = Some(candidate);
            break;
        }
    }
    let code = code.ok_or_else(|| AppError::internal("no free user code in five draws"))?;
    tx.commit().await?;
    let page = state
        .config
        .public_url
        .as_ref()
        .map(|url| format!("{url}/#/device"));
    Ok(Json(json!({
        "device_code": device_code,
        "user_code": shown(&code),
        "verification_uri": page,
        "verification_uri_complete": page.as_ref().map(|p| format!("{p}?code={code}")),
        "expires_in": GRANT_SECONDS,
        "interval": INTERVAL_SECONDS,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Poll {
    device_code: String,
}

fn expired() -> AppError {
    AppError {
        message: "that sign-in request expired: run `thrumctl login` again".to_owned(),
        ..AppError::unauthenticated()
    }
}

/// `POST /auth/device/token`: the terminal asks whether its grant was decided. Approved, it gets
/// its device session's token, once.
pub async fn token(
    State(state): State<AppState>,
    client: Client,
    Json(body): Json<Poll>,
) -> AppResult<Json<SignedIn>> {
    let hash = token_hash(body.device_code.trim());
    let mut tx = state.db.begin().await?;
    let grant: Option<Grant> =
        store::device::grant_for_poll(&mut *tx, &hash, (INTERVAL_SECONDS - 1) as f64).await?;
    let grant = grant.ok_or_else(expired)?;
    if grant.denied {
        store::device::delete_grant(&mut *tx, &hash).await?;
        tx.commit().await?;
        return Err(AppError::access_denied());
    }
    let user_id = match grant.user_id.filter(|_| grant.approved) {
        Some(user_id) => user_id,
        None => {
            let error = if grant.too_soon {
                AppError::slow_down()
            } else {
                AppError::authorization_pending()
            };
            store::device::mark_polled(&mut *tx, &hash).await?;
            tx.commit().await?;
            return Err(error);
        }
    };
    store::device::delete_grant_collected(&mut *tx, &hash).await?;
    let user: UserRow = store::device::user_row(&mut *tx, user_id).await?;
    // Refuses an account disabled since it approved.
    auth::hold_account(&mut tx, &user)
        .await
        .map_err(|_| expired())?;
    let token =
        auth::new_device_session(&mut tx, &state.config, user.id, &grant.name, &client).await?;
    auth::record(&mut tx, user.id, "signed_in", &client).await?;
    tx.commit().await?;
    Ok(Json(SignedIn::with_token(token, &user)))
}

fn no_request() -> AppError {
    AppError::not_found("no such sign-in request, or it expired or was decided")
}

async fn open_request(state: &AppState, code: &str) -> AppResult<DeviceRequest> {
    let found: Option<DeviceRequest> =
        store::device::open_request(&state.db, normalize(code)).await?;
    let mut found = found.ok_or_else(no_request)?;
    found.user_code = shown(&found.user_code);
    Ok(found)
}

/// `GET /auth/device/{code}`: what asks to sign in, for its person to recognise.
pub async fn show(
    State(state): State<AppState>,
    Session(user): Session,
    Path(code): Path<String>,
) -> AppResult<Json<DeviceRequest>> {
    refuse_chat(&user)?;
    Ok(Json(open_request(&state, &code).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    password: String,
    #[serde(default)]
    code: Option<String>,
}

/// `POST /auth/device/{code}/approve`: the person lets the terminal in, with their password and,
/// unless this session proved one lately, a second factor: a credential that outlives this
/// session is being made.
pub async fn approve(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(code): Path<String>,
    Json(body): Json<Approve>,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    // Before the identity check, which may spend a recovery code on a request that is gone.
    open_request(&state, &code).await?;
    confirm_identity(&state, &user, &client, &body.password, body.code.as_deref()).await?;
    decide(&state, &user, &client, &code, true).await
}

/// `POST /auth/device/{code}/deny`: the person refuses; the terminal is told so.
pub async fn deny(
    State(state): State<AppState>,
    Session(user): Session,
    client: Client,
    Path(code): Path<String>,
) -> AppResult<StatusCode> {
    refuse_chat(&user)?;
    decide(&state, &user, &client, &code, false).await
}

async fn decide(
    state: &AppState,
    user: &UserRow,
    client: &Client,
    code: &str,
    approve: bool,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    // A password changed since this request began ends sessions and grants; this one too.
    auth::hold_account(&mut tx, user).await?;
    let column = if approve { "approved_at" } else { "denied_at" };
    let decided = store::device::decide_grant(&mut *tx, normalize(code), user.id, column).await?;
    if decided.rows_affected() == 0 {
        return Err(no_request());
    }
    let kind = if approve {
        "device_approved"
    } else {
        "device_denied"
    };
    auth::record(&mut tx, user.id, kind, client).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_user_code_is_eight_letters_of_the_alphabet() {
        for _ in 0..200 {
            let code = user_code();
            assert_eq!(code.len(), CODE_LETTERS);
            assert!(code.bytes().all(|b| LETTERS.contains(&b)), "{code}");
        }
    }

    #[test]
    fn a_user_code_is_read_however_it_is_typed() {
        assert_eq!(normalize("bcdf-ghjk"), "BCDFGHJK");
        assert_eq!(normalize(" BCDF GHJK "), "BCDFGHJK");
        assert_eq!(shown("BCDFGHJK"), "BCDF-GHJK");
    }
}
