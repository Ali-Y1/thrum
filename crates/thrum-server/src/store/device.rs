//! The queries behind `http/device.rs`.

use crate::db::UserRow;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

pub async fn grants_held(conn: impl sqlx::PgExecutor<'_>, ip: &str) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM device_grants WHERE ip = $1 AND expires_at > now()")
        .bind(ip)
        .fetch_one(conn)
        .await
}

pub async fn create_grant(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: String,
    user_code: &str,
    name: &str,
    ip: &Option<String>,
    user_agent: &Option<String>,
    seconds: f64,
    pairing: Option<Uuid>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO device_grants \
         (device_code_hash, user_code, name, ip, user_agent, expires_at, pairing_id) \
         VALUES ($1, $2, $3, $4, $5, now() + make_interval(secs => $6), $7) \
         ON CONFLICT (user_code) DO NOTHING",
    )
    .bind(code_hash)
    .bind(user_code)
    .bind(name)
    .bind(ip)
    .bind(user_agent)
    .bind(seconds)
    .bind(pairing)
    .execute(conn)
    .await
}

pub async fn grant_for_poll(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: &str,
    interval: f64,
) -> sqlx::Result<Option<Grant>> {
    sqlx::query_as(
        "SELECT name, user_id, approved_at IS NOT NULL AS approved, denied_at IS NOT NULL AS denied, \
         coalesce(polled_at > now() - make_interval(secs => $2), false) AS too_soon, \
         pairing_id IS NOT NULL AS phone \
         FROM device_grants WHERE device_code_hash = $1 AND expires_at > now() FOR UPDATE",
    )
    .bind(code_hash)
    .bind(interval)
    .fetch_optional(conn)
    .await
}

pub async fn delete_grant(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM device_grants WHERE device_code_hash = $1")
        .bind(code_hash)
        .execute(conn)
        .await
}

pub async fn mark_polled(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE device_grants SET polled_at = now() WHERE device_code_hash = $1")
        .bind(code_hash)
        .execute(conn)
        .await
}

pub async fn delete_grant_collected(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM device_grants WHERE device_code_hash = $1")
        .bind(code_hash)
        .execute(conn)
        .await
}

pub async fn user_row(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<UserRow> {
    sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}

/// A phone's grant is its pairing's person's to see and decide; to anyone else it is not there.
const PAIRED_TO: &str = "(pairing_id IS NULL OR pairing_id IN \
     (SELECT id FROM device_pairings WHERE user_id = $2))";

pub async fn open_request(
    conn: impl sqlx::PgExecutor<'_>,
    user_code: String,
    user_id: Uuid,
) -> sqlx::Result<Option<DeviceRequest>> {
    sqlx::query_as(&format!(
        "SELECT user_code, name, ip, user_agent, created_at, expires_at FROM device_grants \
         WHERE user_code = $1 AND expires_at > now() AND approved_at IS NULL \
         AND denied_at IS NULL AND {PAIRED_TO}"
    ))
    .bind(user_code)
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

/// Decides an open grant; `None` when there is none, else the pairing it came with, if any.
pub async fn decide_grant(
    conn: impl sqlx::PgExecutor<'_>,
    user_code: String,
    user_id: Uuid,
    column: &'static str,
) -> sqlx::Result<Option<Option<Uuid>>> {
    sqlx::query_scalar(&format!(
        "UPDATE device_grants SET user_id = $2, {column} = now() \
         WHERE user_code = $1 AND expires_at > now() AND approved_at IS NULL \
         AND denied_at IS NULL AND {PAIRED_TO} RETURNING pairing_id"
    ))
    .bind(user_code)
    .bind(user_id)
    .fetch_optional(conn)
    .await
}

pub async fn decide_pairing(
    conn: impl sqlx::PgExecutor<'_>,
    pairing: Uuid,
    decision: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE device_pairings SET decision = $2 WHERE id = $1")
        .bind(pairing)
        .bind(decision)
        .execute(conn)
        .await
}

#[derive(sqlx::FromRow)]
pub struct Grant {
    pub name: String,
    pub user_id: Option<Uuid>,
    pub approved: bool,
    pub denied: bool,
    pub too_soon: bool,
    /// It came with a pairing: a phone's, which becomes a phone session.
    pub phone: bool,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct DeviceRequest {
    pub user_code: String,
    pub name: String,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}
