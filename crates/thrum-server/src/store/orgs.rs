//! The queries behind `http/orgs.rs`.

use crate::db::Dispatch;
use crate::db::{self, RUNNER_COLUMNS, RunnerRow, SpaceRow, UserRow};
use sqlx::postgres::PgQueryResult;
use sqlx::types::Json as Jsonb;
use thrum_lifecycle::Workflow;
use uuid::Uuid;

pub async fn all_keys(
    conn: impl sqlx::PgExecutor<'_>,
    chat_org: Option<Uuid>,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar("SELECT key FROM orgs WHERE ($1::uuid IS NULL OR id = $1) ORDER BY key")
        .bind(chat_org)
        .fetch_all(conn)
        .await
}

pub async fn keys_of(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
    chat_org: Option<Uuid>,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT p.key FROM orgs p JOIN memberships m ON m.org_id = p.id \
             WHERE m.user_id = $1 AND ($2::uuid IS NULL OR p.id = $2) ORDER BY p.key",
    )
    .bind(user_id)
    .bind(chat_org)
    .fetch_all(conn)
    .await
}

pub async fn create(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    key: &str,
    name: &str,
    workflow: Jsonb<&Workflow>,
    cap: i64,
    webhook_secret: &str,
    handoff_secret: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO orgs (id, key, name, workflow, monthly_cap_usd_micros, webhook_secret, handoff_secret, \
         webhook_secret_shown, handoff_secret_shown) VALUES ($1, $2, $3, $4, $5, $6, $7, true, true)",
    )
    .bind(id)
    .bind(key)
    .bind(name)
    .bind(workflow)
    .bind(cap)
    .bind(webhook_secret)
    .bind(handoff_secret)
    .execute(conn)
    .await
}

pub async fn create_main_project(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    name: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("INSERT INTO projects (id, org_id, slug, name) VALUES ($1, $2, 'main', $3)")
        .bind(id)
        .bind(org_id)
        .bind(name)
        .execute(conn)
        .await
}

pub async fn set_name(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    name: &str,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE orgs SET name = $2 WHERE id = $1")
        .bind(org_id)
        .bind(name)
        .execute(conn)
        .await
}

pub async fn set_closed_days(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    days: Option<i32>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE orgs SET closed_days = $2 WHERE id = $1")
        .bind(org_id)
        .bind(days)
        .execute(conn)
        .await
}

pub async fn set_triage_idle(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    idle: Option<i32>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE orgs SET triage_idle_seconds = $2 WHERE id = $1")
        .bind(org_id)
        .bind(idle)
        .execute(conn)
        .await
}

pub async fn set_workflow(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    workflow: Jsonb<&Workflow>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE orgs SET workflow = $2 WHERE id = $1")
        .bind(org_id)
        .bind(workflow)
        .execute(conn)
        .await
}

pub async fn set_dispatch(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    dispatch: Option<Jsonb<&Dispatch>>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE orgs SET dispatch = $2 WHERE id = $1")
        .bind(org_id)
        .bind(dispatch)
        .execute(conn)
        .await
}

pub async fn spaces(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<Vec<SpaceRow>> {
    sqlx::query_as(
        "SELECT id, org_id, name, external_id FROM spaces WHERE org_id = $1 ORDER BY name",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await
}

pub async fn create_space(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    name: &str,
    external_id: Option<String>,
) -> sqlx::Result<SpaceRow> {
    sqlx::query_as(
        "INSERT INTO spaces (id, org_id, name, external_id) VALUES ($1, $2, $3, $4) \
             RETURNING id, org_id, name, external_id",
    )
    .bind(id)
    .bind(org_id)
    .bind(name)
    .bind(external_id)
    .fetch_one(conn)
    .await
}

pub async fn lock_space(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM spaces WHERE id = $1 AND org_id = $2 FOR UPDATE")
        .bind(id)
        .bind(org_id)
        .fetch_optional(conn)
        .await
}

pub async fn space_members(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM memberships WHERE space_id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}

pub async fn clear_space(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE items SET space_id = NULL WHERE space_id = $1")
        .bind(id)
        .execute(conn)
        .await
}

pub async fn delete_space(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM spaces WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await
}

pub async fn members(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, String, Option<Uuid>)>> {
    sqlx::query_as(
        "SELECT m.user_id, m.role, m.space_id FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.org_id = $1 ORDER BY u.name",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await
}

pub async fn user_row(conn: impl sqlx::PgExecutor<'_>, id: Uuid) -> sqlx::Result<UserRow> {
    sqlx::query_as("SELECT id, email, name, password_hash, is_admin FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await
}

pub async fn user_by_email(
    conn: impl sqlx::PgExecutor<'_>,
    email: &str,
) -> sqlx::Result<Option<(Uuid, bool, bool)>> {
    sqlx::query_as(
        "SELECT id, password_hash IS NOT NULL, is_admin FROM users WHERE lower(email) = $1",
    )
    .bind(email)
    .fetch_optional(conn)
    .await
}

pub async fn role_of(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar("SELECT role FROM memberships WHERE org_id = $1 AND user_id = $2")
        .bind(org_id)
        .bind(user_id)
        .fetch_optional(conn)
        .await
}

pub async fn is_staff_anywhere(
    conn: impl sqlx::PgExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM memberships WHERE user_id = $1 AND role = 'staff')",
    )
    .bind(user_id)
    .fetch_one(conn)
    .await
}

pub async fn put_member(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    user_id: Uuid,
    role: String,
    space_id: Option<Uuid>,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO memberships (org_id, user_id, role, space_id) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (org_id, user_id) DO UPDATE SET role = EXCLUDED.role, space_id = EXCLUDED.space_id",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(role)
    .bind(space_id)
    .execute(conn)
    .await
}

pub async fn lock_staff(conn: impl sqlx::PgExecutor<'_>, org_id: Uuid) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT user_id FROM memberships WHERE org_id = $1 AND role = 'staff' FOR UPDATE",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await
}

pub async fn remove_member(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM memberships WHERE org_id = $1 AND user_id = $2")
        .bind(org_id)
        .bind(user_id)
        .execute(conn)
        .await
}

pub async fn create_user(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    email: String,
    name: &str,
    hash: Option<String>,
    is_admin: bool,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, is_admin) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(email)
    .bind(name)
    .bind(hash)
    .bind(is_admin)
    .execute(conn)
    .await
}

pub async fn runners(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
) -> sqlx::Result<Vec<RunnerRow>> {
    let sql = format!("SELECT {RUNNER_COLUMNS} FROM runners WHERE org_id = $1 ORDER BY name");
    sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await
}

pub async fn create_runner(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    name: &str,
    kind: &str,
    labels: &[String],
    token_hash: String,
) -> sqlx::Result<RunnerRow> {
    let sql = format!(
        "INSERT INTO runners (id, org_id, name, kind, labels, token_hash) VALUES ($1, $2, $3, $4, $5, $6) \
         RETURNING {RUNNER_COLUMNS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(org_id)
        .bind(name)
        .bind(kind)
        .bind(labels)
        .bind(token_hash)
        .fetch_one(conn)
        .await
}

pub async fn update_runner(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    paused: Option<bool>,
    labels: Option<Vec<String>>,
) -> sqlx::Result<Option<RunnerRow>> {
    let sql = format!(
        "UPDATE runners SET paused = coalesce($3, paused), labels = coalesce($4, labels) \
         WHERE id = $1 AND org_id = $2 RETURNING {RUNNER_COLUMNS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(org_id)
        .bind(paused)
        .bind(labels)
        .fetch_optional(conn)
        .await
}

pub async fn rotate_runner_token(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    token_hash: String,
) -> sqlx::Result<Option<RunnerRow>> {
    let sql = format!(
        "UPDATE runners SET token_hash = $3 WHERE id = $1 AND org_id = $2 RETURNING {RUNNER_COLUMNS}"
    );
    sqlx::query_as(&sql)
        .bind(id)
        .bind(org_id)
        .bind(token_hash)
        .fetch_optional(conn)
        .await
}

pub async fn lock_runner(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM runners WHERE id = $1 AND org_id = $2 FOR UPDATE")
        .bind(id)
        .bind(org_id)
        .fetch_optional(conn)
        .await
}

pub async fn jobs_held_by(
    conn: impl sqlx::PgExecutor<'_>,
    runner_id: Uuid,
) -> sqlx::Result<Vec<db::JobRow>> {
    let sql = format!(
        "SELECT {} FROM jobs WHERE runner_id = $1 AND status = 'leased' FOR UPDATE",
        db::JOB_COLUMNS
    );
    sqlx::query_as(&sql).bind(runner_id).fetch_all(conn).await
}

pub async fn delete_runner(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("DELETE FROM runners WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await
}
