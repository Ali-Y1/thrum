//! The queries behind `http/items.rs`.

use crate::db::{ITEM_COLUMNS, ItemRow};
use sqlx::postgres::PgQueryResult;
use sqlx::types::Json as Jsonb;
use thrum_protocol::{Artifact, Contract};
use uuid::Uuid;

pub async fn list_items(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    space: Option<Uuid>,
    state: Option<&str>,
    project: Option<Uuid>,
    epic: Option<Uuid>,
    no_epic: bool,
    labels: &[String],
    priorities: &[String],
    kinds: &[String],
    patterns: &[String],
    internal: bool,
    order_by: &'static str,
) -> sqlx::Result<Vec<ItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM items WHERE org_id = $1 \
         AND ($2::uuid IS NULL OR space_id = $2) AND ($3::text IS NULL OR state = $3) \
         AND parent_id IS NULL AND ($4::uuid IS NULL OR project_id = $4) \
         AND ($5::uuid IS NULL OR epic_id = $5) \
         AND (NOT $6 OR (kind <> 'epic' AND epic_id IS NULL)) \
         AND labels @> $7::text[] \
         AND (cardinality($8::text[]) = 0 OR priority = ANY($8)) \
         AND (cardinality($9::text[]) = 0 OR kind = ANY($9)) \
         AND NOT EXISTS (SELECT 1 FROM unnest($10::text[]) AS w(p) \
             WHERE NOT (key ILIKE w.p OR title ILIKE w.p OR body ILIKE w.p)) \
         AND (NOT $11 OR space_id IS NULL) \
         ORDER BY {}",
        order_by
    );
    sqlx::query_as(&sql)
        .bind(org_id)
        .bind(space)
        .bind(state)
        .bind(project)
        .bind(epic)
        .bind(no_epic)
        .bind(labels)
        .bind(priorities)
        .bind(kinds)
        .bind(patterns)
        .bind(internal)
        .fetch_all(conn)
        .await
}

pub async fn org_key(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<String> {
    sqlx::query_scalar("SELECT key FROM orgs WHERE id = $1")
        .bind(org_id)
        .fetch_one(conn)
        .await
}

pub async fn set_contract(
    conn: impl sqlx::PgExecutor<'_>,
    item_id: Uuid,
    contract: Jsonb<&Contract>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE items SET contract = $2, updated_at = now() WHERE id = $1")
        .bind(item_id)
        .bind(contract)
        .execute(conn)
        .await
}

pub async fn artifact_with_item(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Option<(String, Jsonb<Artifact>)>> {
    sqlx::query_as(
        "SELECT i.key, a.payload FROM artifacts a JOIN items i ON i.id = a.item_id WHERE a.id = $1",
    )
    .bind(id)
    .fetch_optional(conn)
    .await
}

pub async fn open_jobs(conn: impl sqlx::PgExecutor<'_>, ids: &[Uuid]) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT count(*) FROM jobs WHERE item_id = ANY($1) AND status IN ('queued', 'leased')",
    )
    .bind(ids)
    .fetch_one(conn)
    .await
}

pub async fn repository_names(
    conn: impl sqlx::PgExecutor<'_>,
    project_id: Uuid,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT name FROM repositories WHERE project_id = $1")
        .bind(project_id)
        .fetch_all(conn)
        .await
}

pub async fn move_to_project(
    conn: impl sqlx::PgExecutor<'_>,
    ids: &[Uuid],
    project_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE items SET project_id = $2, updated_at = now() WHERE id = ANY($1)")
        .bind(ids)
        .bind(project_id)
        .execute(conn)
        .await
}
