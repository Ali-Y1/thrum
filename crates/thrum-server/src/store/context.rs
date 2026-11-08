//! The queries behind `http/context.rs`.

use uuid::Uuid;

pub async fn projects_of(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, String, String)>> {
    sqlx::query_as("SELECT id, slug, name FROM projects WHERE org_id = $1 ORDER BY name, slug")
        .bind(org_id)
        .fetch_all(conn)
        .await
}

pub async fn open_proposals(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM context_proposals WHERE org_id = $1 AND status = 'proposed'",
    )
    .bind(org_id)
    .fetch_one(conn)
    .await
}
