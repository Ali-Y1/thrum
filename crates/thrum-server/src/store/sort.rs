//! The queries behind `http/sort.rs`.

use sqlx::types::Json as Jsonb;
use thrum_protocol::Artifact;
use uuid::Uuid;

pub async fn artifact_payload(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Jsonb<Artifact>> {
    sqlx::query_scalar("SELECT payload FROM artifacts WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}
