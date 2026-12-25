//! The queries behind `routes/oauth.rs` and `/mcp`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

/// Clients registered from `ip` in the last hour.
pub async fn clients_registered(conn: impl sqlx::PgExecutor<'_>, ip: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM oauth_apps WHERE ip = $1 AND created_at > now() - interval '1 hour'",
    )
    .bind(ip)
    .fetch_one(conn)
    .await
}

pub async fn create_client(
    conn: impl sqlx::PgExecutor<'_>,
    name: &str,
    redirect_uris: &[String],
    ip: &Option<String>,
) -> sqlx::Result<(Uuid, DateTime<Utc>)> {
    sqlx::query_as(
        "INSERT INTO oauth_apps (name, redirect_uris, ip) VALUES ($1, $2, $3) \
         RETURNING id, created_at",
    )
    .bind(name)
    .bind(redirect_uris)
    .bind(ip)
    .fetch_one(conn)
    .await
}

#[derive(sqlx::FromRow)]
pub struct ClientRow {
    pub name: String,
    pub redirect_uris: Vec<String>,
}

pub async fn client(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<Option<ClientRow>> {
    sqlx::query_as("SELECT name, redirect_uris FROM oauth_apps WHERE id = $1")
        .bind(id)
        .fetch_optional(conn)
        .await
}

/// Open requests from `ip`.
pub async fn requests_held(conn: impl sqlx::PgExecutor<'_>, ip: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM oauth_requests WHERE ip = $1 AND expires_at > now() \
         AND approved_at IS NULL",
    )
    .bind(ip)
    .fetch_one(conn)
    .await
}

/// What a client asks at `/auth/oauth/authorize`, kept until its person decides.
pub struct NewRequest<'a> {
    pub client_id: Uuid,
    pub redirect_uri: &'a str,
    pub state: &'a Option<String>,
    pub code_challenge: &'a str,
    pub ip: &'a Option<String>,
    pub user_agent: &'a Option<String>,
    /// How long it waits for its person.
    pub seconds: f64,
}

pub async fn create_request(
    conn: impl sqlx::PgExecutor<'_>,
    r: NewRequest<'_>,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO oauth_requests \
         (app_id, redirect_uri, state, code_challenge, ip, user_agent, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, now() + make_interval(secs => $7)) RETURNING id",
    )
    .bind(r.client_id)
    .bind(r.redirect_uri)
    .bind(r.state)
    .bind(r.code_challenge)
    .bind(r.ip)
    .bind(r.user_agent)
    .bind(r.seconds)
    .fetch_one(conn)
    .await
}

/// An open request as its person sees it.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RequestView {
    pub id: Uuid,
    pub client_name: String,
    pub redirect_uri: String,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

pub async fn open_request(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Option<RequestView>> {
    sqlx::query_as(
        "SELECT r.id, c.name AS client_name, r.redirect_uri, r.ip, r.user_agent, r.created_at, \
         r.expires_at FROM oauth_requests r JOIN oauth_apps c ON c.id = r.app_id \
         WHERE r.id = $1 AND r.expires_at > now() AND r.approved_at IS NULL",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// Where a decided request sends the browser back.
#[derive(sqlx::FromRow)]
pub struct Decided {
    pub redirect_uri: String,
    pub state: Option<String>,
}

/// Approves an open request for `user_id`: the client may exchange the code whose hash is
/// `code_hash` within `seconds`.
pub async fn approve_request(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    user_id: Uuid,
    code_hash: &str,
    seconds: f64,
) -> sqlx::Result<Option<Decided>> {
    sqlx::query_as(
        "UPDATE oauth_requests SET user_id = $2, approved_at = now(), code_hash = $3, \
         expires_at = now() + make_interval(secs => $4) \
         WHERE id = $1 AND expires_at > now() AND approved_at IS NULL \
         RETURNING redirect_uri, state",
    )
    .bind(id)
    .bind(user_id)
    .bind(code_hash)
    .bind(seconds)
    .fetch_optional(conn)
    .await
}

/// Refuses an open request; nothing is left to exchange, so it goes at once.
pub async fn deny_request(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Option<Decided>> {
    sqlx::query_as(
        "DELETE FROM oauth_requests \
         WHERE id = $1 AND expires_at > now() AND approved_at IS NULL \
         RETURNING redirect_uri, state",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

/// An approved request, as the token endpoint checks it.
#[derive(sqlx::FromRow)]
pub struct Exchange {
    pub client_id: Uuid,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub user_id: Uuid,
}

/// Takes the approved request whose code hashes to `code_hash`: a code is exchanged once,
/// whether the exchange then passes or not.
pub async fn take_code(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: &str,
) -> sqlx::Result<Option<Exchange>> {
    sqlx::query_as(
        "DELETE FROM oauth_requests r USING oauth_apps c \
         WHERE c.id = r.app_id AND r.code_hash = $1 AND r.approved_at IS NOT NULL \
         AND r.expires_at > now() \
         RETURNING r.app_id AS client_id, c.name AS client_name, r.redirect_uri, r.code_challenge, \
         r.user_id",
    )
    .bind(code_hash)
    .fetch_optional(conn)
    .await
}

pub async fn mark_client_used(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE oauth_apps SET used_at = now() WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await
}

/// The person an approved request belongs to, for the session the code becomes.
pub async fn user_row(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<crate::db::UserRow> {
    sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}

/// The kind of the live session whose token hashes to `hash`: what `/mcp` checks before it
/// answers (an `mcp` session only).
pub async fn session_kind(
    conn: &mut sqlx::PgConnection,
    config: &crate::Config,
    hash: &str,
) -> sqlx::Result<Option<String>> {
    let sql = format!(
        "SELECT s.kind FROM sessions s WHERE s.token_hash = $1 AND {}",
        crate::identity::auth::alive(2, 3, 4)
    );
    sqlx::query_scalar(&sql)
        .bind(hash)
        .bind(config.session_idle_minutes)
        .bind(config.device_idle_days)
        .bind(config.phone_idle_days)
        .fetch_optional(conn)
        .await
}
