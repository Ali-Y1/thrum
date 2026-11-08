//! The queries behind `http/handoff.rs`.

use sqlx::postgres::PgQueryResult;
use uuid::Uuid;

pub async fn earlier_report(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    report_id: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT item_id FROM handoff_reports WHERE org_id = $1 AND report_id = $2")
        .bind(org_id)
        .bind(report_id)
        .fetch_optional(conn)
        .await
}

pub async fn space_by_external_id(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    external_id: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM spaces WHERE org_id = $1 AND external_id = $2")
        .bind(org_id)
        .bind(external_id)
        .fetch_optional(conn)
        .await
}

pub async fn create_space(
    conn: impl sqlx::PgExecutor<'_>,
    id: Uuid,
    org_id: Uuid,
    name: &str,
    external_id: &str,
) -> sqlx::Result<Uuid> {
    sqlx::query_scalar(
        "INSERT INTO spaces (id, org_id, name, external_id) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(id)
    .bind(org_id)
    .bind(name)
    .bind(external_id)
    .fetch_one(conn)
    .await
}

pub async fn user_by_email(
    conn: impl sqlx::PgExecutor<'_>,
    email: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1")
        .bind(email)
        .fetch_optional(conn)
        .await
}

pub async fn membership(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<(String, Option<Uuid>)>> {
    sqlx::query_as("SELECT role, space_id FROM memberships WHERE org_id = $1 AND user_id = $2")
        .bind(org_id)
        .bind(user_id)
        .fetch_optional(conn)
        .await
}

pub async fn add_reporter(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    user_id: Uuid,
    space_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO memberships (org_id, user_id, role, space_id) VALUES ($1, $2, 'reporter', $3)",
    )
    .bind(org_id)
    .bind(user_id)
    .bind(space_id)
    .execute(conn)
    .await
}

pub async fn record_report(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    report_id: &str,
    item_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("INSERT INTO handoff_reports (org_id, report_id, item_id) VALUES ($1, $2, $3)")
        .bind(org_id)
        .bind(report_id)
        .bind(item_id)
        .execute(conn)
        .await
}

pub async fn create_login_code(
    conn: impl sqlx::PgExecutor<'_>,
    code_hash: String,
    user_id: Uuid,
    org_id: Uuid,
    minutes: i32,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO login_codes (code_hash, user_id, org_id, expires_at) \
             VALUES ($1, $2, $3, now() + make_interval(mins => $4))",
    )
    .bind(code_hash)
    .bind(user_id)
    .bind(org_id)
    .bind(minutes)
    .execute(conn)
    .await
}
