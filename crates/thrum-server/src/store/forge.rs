//! The queries behind `http/forge.rs`.

use uuid::Uuid;

pub async fn org_of_installation(
    conn: impl sqlx::PgExecutor<'_>,
    installation_id: i64,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT org_id FROM github_installations WHERE installation_id = $1")
        .bind(installation_id)
        .fetch_optional(conn)
        .await
}

pub async fn items_linking(
    conn: impl sqlx::PgExecutor<'_>,
    url: &str,
    org_id: Uuid,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT i.key FROM item_links l JOIN items i ON i.id = l.item_id \
             WHERE l.kind = 'pull_request' AND l.url = $1 AND i.org_id = $2 ORDER BY i.number",
    )
    .bind(url)
    .bind(org_id)
    .fetch_all(conn)
    .await
}
