//! The queries behind `http/mfa.rs`.

use crate::db::UserRow;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;
use webauthn_rs::prelude::Passkey;

pub async fn user_row(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<UserRow> {
    sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}

pub async fn save_passkey_use(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    passkey: sqlx::types::Json<&Passkey>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE passkeys SET passkey = $2, last_used_at = now() WHERE id = $1")
        .bind(id)
        .bind(passkey)
        .execute(conn)
        .await
}

pub async fn passkeys_of(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<Vec<PasskeyView>> {
    sqlx::query_as(
        "SELECT id, name, created_at, last_used_at FROM passkeys WHERE user_id = $1 \
         ORDER BY created_at",
    )
    .bind(user_id)
    .fetch_all(conn)
    .await
}

pub async fn lock_user(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(conn)
        .await
}

pub async fn mark_factor(
    conn: impl sqlx::PgExecutor<'_>,
    session_id: Option<Uuid>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE sessions SET factor_at = now() WHERE id = $1")
        .bind(session_id)
        .execute(conn)
        .await
}

pub async fn delete_recovery_codes(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await
}

pub async fn delete_totp(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM user_totp WHERE user_id = $1")
        .bind(user_id)
        .execute(conn)
        .await
}

pub async fn hold_registration(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    state: Value,
    minutes: i32,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO passkey_registrations (user_id, state, expires_at) \
         VALUES ($1, $2, now() + make_interval(mins => $3)) \
         ON CONFLICT (user_id) DO UPDATE SET state = $2, expires_at = EXCLUDED.expires_at",
    )
    .bind(user_id)
    .bind(state)
    .bind(minutes)
    .execute(conn)
    .await
}

pub async fn take_registration(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<Option<Value>> {
    sqlx::query_scalar(
        "DELETE FROM passkey_registrations WHERE user_id = $1 AND expires_at > now() \
         RETURNING state",
    )
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

pub async fn add_passkey(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    user_id: Uuid,
    name: &str,
    credential_id: String,
    passkey: sqlx::types::Json<&Passkey>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO passkeys (id, user_id, name, credential_id, passkey) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (credential_id) DO NOTHING",
    )
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(credential_id)
    .bind(passkey)
    .execute(conn)
    .await
}

pub async fn remove_passkey(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM passkeys WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(conn)
        .await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct PasskeyView {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}
