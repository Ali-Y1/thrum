//! Signing in a phone by QR code, and keeping it signed in: a signed-in person makes
//! a pairing and shows it, watches who asks with it, and approves that request as a terminal's;
//! the phone trades its refresh token for a new pair whenever its access token runs out.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use super::auth::refuse_chat;
use crate::AppState;
use crate::error::{AppError, AppResult};
use crate::identity::auth::{self, Client, Session};
use crate::identity::phone::{self, Refreshed};
use crate::store;

/// `POST /me/pairings`: a pairing for a phone to scan, as text and as a QR code to draw.
pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    headers: HeaderMap,
) -> AppResult<Json<Value>> {
    refuse_chat(&user)?;
    let mut tx = state.db.begin().await?;
    let pairing = phone::new_pairing(&mut tx, user.id).await?;
    tx.commit().await?;
    let payload = phone::payload(
        &crate::http::extract::board_url(&headers, &state.config),
        &pairing.secret,
    );
    let qr = crate::identity::mfa::qr_rows(&payload)?;
    Ok(Json(json!({
        "id": pairing.id,
        "payload": payload,
        "qr": qr,
        "expires_at": pairing.expires_at,
        "expires_in": phone::PAIRING_SECONDS,
    })))
}

/// What a phone that asked with a pairing said about itself.
#[derive(Debug, Serialize)]
pub struct Asking {
    user_code: String,
    name: String,
    ip: Option<String>,
    user_agent: Option<String>,
    created_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct PairingView {
    id: Uuid,
    /// `waiting` for a phone, `asked` by one, then `approved` or `denied`.
    status: &'static str,
    expires_at: DateTime<Utc>,
    /// The phone's request while it waits for a decision.
    request: Option<Asking>,
}

/// `GET /me/pairings/{id}`: whether a phone asked with the caller's pairing, and what it is.
/// Another person's, or one that expired, is a 404.
pub async fn show(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<PairingView>> {
    refuse_chat(&user)?;
    let row = store::pairing::of_person(&state.db, id, user.id).await?;
    let row = row.ok_or_else(|| AppError::not_found("no such pairing, or it expired"))?;
    let request = match (&row.decision, row.user_code, row.name, row.asked_at) {
        (None, Some(code), Some(name), Some(asked_at)) => Some(Asking {
            user_code: format!("{}-{}", &code[..4], &code[4..]),
            name,
            ip: row.ip,
            user_agent: row.user_agent,
            created_at: asked_at,
            expires_at: row.grant_expires_at.unwrap_or(row.expires_at),
        }),
        _ => None,
    };
    let status = match (row.decision.as_deref(), &request) {
        (Some("approved"), _) => "approved",
        (Some(_), _) => "denied",
        (None, Some(_)) => "asked",
        (None, None) => "waiting",
    };
    Ok(Json(PairingView {
        id: row.id,
        status,
        expires_at: row.expires_at,
        request,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refresh {
    refresh_token: String,
}

fn ended() -> AppError {
    AppError {
        message: "this sign-in ended: sign in again".to_owned(),
        ..AppError::unauthenticated()
    }
}

/// `POST /auth/refresh`: a phone trades its refresh token for a new pair. A refresh token turned
/// in once and presented again ends the session: whoever holds a copy is signed out with the
/// phone, which signs in again.
pub async fn refresh(
    State(state): State<AppState>,
    client: Client,
    Json(body): Json<Refresh>,
) -> AppResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    match phone::refresh(&mut tx, &state.config, &body.refresh_token).await? {
        Refreshed::Turned(tokens, _) => {
            tx.commit().await?;
            Ok(Json(json!({
                "token": tokens.token,
                "refresh_token": tokens.refresh_token,
                "expires_in": phone::ACCESS_SECONDS,
            })))
        }
        Refreshed::Reused(user_id) => {
            auth::record(&mut tx, user_id, "refresh_reused", &client).await?;
            tx.commit().await?;
            tracing::warn!(%user_id, "a spent refresh token came back: the session ended");
            Err(ended())
        }
        Refreshed::Unknown => Err(ended()),
    }
}
