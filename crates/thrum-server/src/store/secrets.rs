//! The queries behind `http/secrets.rs`.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

const SELECT: &str = "SELECT s.name, p.slug AS project, s.key_id, s.stations, \
     s.sessions, s.connections, u.name AS set_by, s.set_at, s.created_at \
     FROM secrets s LEFT JOIN projects p ON p.id = s.project_id LEFT JOIN users u ON u.id = s.set_by";

pub async fn list_rows(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<Vec<Row>> {
    let sql = format!("{SELECT} WHERE s.org_id = $1 ORDER BY s.name, p.slug NULLS FIRST");
    sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await
}

pub async fn find_for_update(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    project_id: Option<Uuid>,
    name: &str,
) -> sqlx::Result<Option<(Uuid, bool)>> {
    sqlx::query_as(
        "SELECT id, connections FROM secrets WHERE org_id = $1 AND project_id IS NOT DISTINCT FROM $2 \
         AND name = $3 FOR UPDATE",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(name)
    .fetch_optional(conn)
    .await
}

pub async fn insert_secret(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    project_id: Option<Uuid>,
    name: &str,
    ciphertext: &[u8],
    nonce: &[u8],
    key_id: &str,
    stations: &[&str],
    sessions: bool,
    connections: bool,
    set_by: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
                "INSERT INTO secrets (id, org_id, project_id, name, ciphertext, nonce, key_id, stations, sessions, connections, set_by) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
    .bind(id)
    .bind(org_id)
    .bind(project_id)
    .bind(name)
    .bind(ciphertext)
    .bind(nonce)
    .bind(key_id)
    .bind(stations)
    .bind(sessions)
    .bind(connections)
    .bind(set_by)
            .execute(conn)
            .await
}

pub async fn update_value(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    ciphertext: &[u8],
    nonce: &[u8],
    key_id: &str,
    stations: &[&str],
    sessions: bool,
    connections: bool,
    set_by: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
                "UPDATE secrets SET ciphertext = $2, nonce = $3, key_id = $4, stations = $5, sessions = $6, \
                 connections = $7, set_by = $8, set_at = now() WHERE id = $1",
            )
    .bind(id)
    .bind(ciphertext)
    .bind(nonce)
    .bind(key_id)
    .bind(stations)
    .bind(sessions)
    .bind(connections)
    .bind(set_by)
            .execute(conn)
            .await
}

pub async fn update_grants(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    stations: &[&str],
    sessions: bool,
    connections: bool,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE secrets SET stations = $2, sessions = $3, connections = $4 WHERE id = $1")
        .bind(id)
        .bind(stations)
        .bind(sessions)
        .bind(connections)
        .execute(conn)
        .await
}

pub async fn row_by_name(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    project_id: Option<Uuid>,
    name: &str,
) -> sqlx::Result<Row> {
    let sql = format!(
        "{SELECT} WHERE s.org_id = $1 AND s.project_id IS NOT DISTINCT FROM $2 AND s.name = $3"
    );
    sqlx::query_as(&sql)
        .bind(org_id)
        .bind(project_id)
        .bind(name)
        .fetch_one(conn)
        .await
}

pub async fn delete_secret(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    project_id: Option<Uuid>,
    name: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "DELETE FROM secrets WHERE org_id = $1 AND project_id IS NOT DISTINCT FROM $2 AND name = $3",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(name)
    .execute(conn)
    .await
}

pub async fn org_events(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    kind: Option<String>,
    before: Option<i64>,
) -> sqlx::Result<Vec<OrgEvent>> {
    sqlx::query_as(
        "SELECT e.id, e.kind, e.actor_kind, u.name AS actor, e.data, e.created_at \
             FROM org_events e LEFT JOIN users u ON u.id = e.actor_user_id \
             WHERE e.org_id = $1 AND ($2::text IS NULL OR e.kind = $2) \
               AND ($3::bigint IS NULL OR e.id < $3) \
             ORDER BY e.id DESC LIMIT 100",
    )
    .bind(org_id)
    .bind(kind)
    .bind(before)
    .fetch_all(conn)
    .await
}

pub async fn reveal_hmac(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    shown: &'static str,
    column: &'static str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(&format!(
        "UPDATE orgs SET {shown} = true WHERE id = $1 AND NOT {shown} RETURNING {column}"
    ))
    .bind(org_id)
    .fetch_optional(conn)
    .await
}

pub async fn rotate_hmac(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    secret: &str,
    shown: &'static str,
    column: &'static str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(&format!(
        "UPDATE orgs SET {column} = $2, {shown} = true WHERE id = $1"
    ))
    .bind(org_id)
    .bind(secret)
    .execute(conn)
    .await
}

#[derive(sqlx::FromRow)]
pub struct Row {
    pub name: String,
    pub project: Option<String>,
    pub key_id: String,
    pub stations: Vec<String>,
    pub sessions: bool,
    pub connections: bool,
    pub set_by: Option<String>,
    pub set_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct OrgEvent {
    pub id: i64,
    pub kind: String,
    pub actor_kind: String,
    pub actor: Option<String>,
    pub data: Value,
    pub created_at: DateTime<Utc>,
}
