//! The queries behind `http/pairing.rs`.

use chrono::{DateTime, Utc};
use uuid::Uuid;

#[derive(sqlx::FromRow)]
pub struct PairingRow {
    pub id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub decision: Option<String>,
    pub user_code: Option<String>,
    pub name: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub asked_at: Option<DateTime<Utc>>,
    pub grant_expires_at: Option<DateTime<Utc>>,
}

/// The person's pairing `id` while it lives, with the grant a phone asked with, if any.
pub async fn of_person(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<PairingRow>> {
    sqlx::query_as(
        "SELECT p.id, p.expires_at, p.decision, g.user_code, g.name, g.ip, g.user_agent, \
         g.created_at AS asked_at, g.expires_at AS grant_expires_at \
         FROM device_pairings p LEFT JOIN device_grants g ON g.pairing_id = p.id \
         WHERE p.id = $1 AND p.user_id = $2 AND p.expires_at > now()",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(conn)
    .await
}
