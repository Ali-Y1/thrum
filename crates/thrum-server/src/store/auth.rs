//! The queries behind `http/auth.rs`.

use crate::db::UserRow;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

const USER_COLUMNS: &str = "id, email, name, password_hash, is_admin";

pub async fn user_by_email(
    conn: impl sqlx::PgExecutor<'_>,
    email: String,
) -> sqlx::Result<Option<UserRow>> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE lower(email) = $1");
    sqlx::query_as(&sql).bind(email).fetch_optional(conn).await
}

pub async fn swap_password(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    hash: &str,
    old: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1 AND password_hash = $3")
        .bind(user_id)
        .bind(hash)
        .bind(old)
        .execute(conn)
        .await
}

pub async fn use_login_code(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: String,
) -> sqlx::Result<Option<(Uuid, Uuid)>> {
    sqlx::query_as(
        "UPDATE login_codes SET used_at = now() \
         WHERE code_hash = $1 AND used_at IS NULL AND expires_at > now() \
         RETURNING user_id, org_id",
    )
    .bind(code_hash)
    .fetch_optional(conn)
    .await
}

pub async fn user_row(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<UserRow> {
    let sql = format!("SELECT {USER_COLUMNS} FROM users WHERE id = $1");
    sqlx::query_as(&sql).bind(id).fetch_one(conn).await
}

pub async fn set_password(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    hash: String,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE users SET password_hash = $2 WHERE id = $1")
        .bind(user_id)
        .bind(hash)
        .execute(conn)
        .await
}

pub async fn factor_is_recent(
    conn: impl sqlx::PgExecutor<'_>,
    session_id: Option<Uuid>,
    minutes: i32,
) -> sqlx::Result<Option<Option<bool>>> {
    sqlx::query_scalar(
        "SELECT factor_at > now() - make_interval(mins => $2) FROM sessions WHERE id = $1",
    )
    .bind(session_id)
    .bind(minutes)
    .fetch_optional(conn)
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

pub async fn sessions_of(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    session_id: Option<Uuid>,
    idle_minutes: i32,
    idle_days: i32,
    phone_idle_days: i32,
) -> sqlx::Result<Vec<SessionView>> {
    let sql = format!(
        "SELECT id, created_at, last_seen_at, expires_at, ip, user_agent, \
         id IS NOT DISTINCT FROM $2 AS current, kind, name \
         FROM sessions s WHERE user_id = $1 AND {} ORDER BY created_at DESC",
        crate::identity::auth::alive(3, 4, 5)
    );
    sqlx::query_as(&sql)
        .bind(user_id)
        .bind(session_id)
        .bind(idle_minutes)
        .bind(idle_days)
        .bind(phone_idle_days)
        .fetch_all(conn)
        .await
}

pub async fn end_own_session(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM sessions WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(conn)
        .await
}

pub async fn auth_events(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<Vec<AuthEventView>> {
    sqlx::query_as(
        "SELECT kind, ip, user_agent, at FROM auth_events WHERE user_id = $1 \
         ORDER BY at DESC LIMIT 50",
    )
    .bind(user_id)
    .fetch_all(conn)
    .await
}

pub async fn memberships(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    chat_org: Option<Uuid>,
) -> sqlx::Result<Vec<(String, String, Option<Uuid>)>> {
    sqlx::query_as(
        "SELECT p.key, m.role, m.space_id FROM memberships m JOIN orgs p ON p.id = m.org_id \
         WHERE m.user_id = $1 AND ($2::uuid IS NULL OR p.id = $2) ORDER BY p.key",
    )
    .bind(user_id)
    .bind(chat_org)
    .fetch_all(conn)
    .await
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct SessionView {
    pub id: Uuid,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub current: bool,
    /// `sign_in`, `device` for a terminal's device session, `mcp` for an MCP client's, `phone`
    /// for the native app's refreshing session.
    pub kind: String,
    /// What a terminal, an MCP client or a phone called itself.
    pub name: Option<String>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct AuthEventView {
    pub kind: String,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub at: DateTime<Utc>,
}
