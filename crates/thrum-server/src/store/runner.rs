//! The queries behind `http/runner.rs`.

use sqlx::postgres::PgQueryResult;
use sqlx::types::Json as Jsonb;
use thrum_protocol::Artifact;
use uuid::Uuid;

pub type AnsweredRow = (
    String,
    String,
    serde_json::Value,
    Option<i32>,
    Option<String>,
    chrono::DateTime<chrono::Utc>,
);

pub async fn project_of_job(
    conn: impl sqlx::PgExecutor<'_>,
    job_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT i.project_id FROM jobs j JOIN items i ON i.id = j.item_id WHERE j.id = $1",
    )
    .bind(job_id)
    .fetch_optional(conn)
    .await
}

/// Extend a job's lease; the seconds it now holds, its item and the session that claimed it.
pub async fn extend_lease(
    conn: impl sqlx::PgExecutor<'_>,
    job_id: Uuid,
    lease_seconds: f64,
    claim_seconds: f64,
) -> sqlx::Result<(f64, Uuid, Option<Uuid>)> {
    sqlx::query_as(
        "UPDATE jobs SET lease_expires_at = now() + make_interval(secs => \
           CASE WHEN claimed_by IS NULL THEN $2 ELSE $3 END) \
         WHERE id = $1 RETURNING CASE WHEN claimed_by IS NULL THEN $2 ELSE $3 END, item_id, \
           claimed_by",
    )
    .bind(job_id)
    .bind(lease_seconds)
    .bind(claim_seconds)
    .fetch_one(conn)
    .await
}

pub async fn mark_runner_seen(
    conn: impl sqlx::PgExecutor<'_>,
    job_id: Uuid,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query("UPDATE runners SET last_seen_at = now() WHERE id = (SELECT runner_id FROM jobs WHERE id = $1)")
    .bind(job_id)
        .execute(conn)
        .await
}

pub async fn job_artifact(
    conn: impl sqlx::PgExecutor<'_>,
    artifact_id: Uuid,
    item_id: Uuid,
) -> sqlx::Result<Option<Jsonb<Artifact>>> {
    sqlx::query_scalar(
        "SELECT a.payload FROM artifacts a JOIN items i ON i.id = $2 \
             WHERE a.id = $1 AND (a.item_id = i.id OR a.item_id = i.parent_id)",
    )
    .bind(artifact_id)
    .bind(item_id)
    .fetch_optional(conn)
    .await
}

pub async fn save_job_file(
    conn: impl sqlx::PgExecutor<'_>,
    job_id: Uuid,
    name: &str,
    media_type: &str,
    sha256: &str,
    bytes: i64,
) -> sqlx::Result<PgQueryResult> {
    sqlx::query(
        "INSERT INTO job_files (job_id, name, media_type, sha256, bytes) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (job_id, name) DO UPDATE SET media_type = EXCLUDED.media_type, sha256 = EXCLUDED.sha256, bytes = EXCLUDED.bytes",
    )
    .bind(job_id)
    .bind(name)
    .bind(media_type)
    .bind(sha256)
    .bind(bytes)
    .execute(conn)
    .await
}

pub async fn passing_artifacts(
    conn: impl sqlx::PgExecutor<'_>,
    item_id: Uuid,
) -> sqlx::Result<Vec<(String, String, String)>> {
    sqlx::query_as(
        "SELECT DISTINCT ON (station) station, payload ->> 'summary', \
                coalesce(payload ->> 'body', '') FROM artifacts \
         WHERE item_id = $1 AND verdict = 'pass' \
           AND station IN ('triage', 'plan', 'spec', 'close') \
         ORDER BY station, created_at DESC",
    )
    .bind(item_id)
    .fetch_all(conn)
    .await
}

pub async fn answered_decisions(
    conn: impl sqlx::PgExecutor<'_>,
    org_id: Uuid,
    item_id: Uuid,
    space_id: Option<Uuid>,
    pattern: Option<String>,
) -> sqlx::Result<Vec<AnsweredRow>> {
    sqlx::query_as(
        "SELECT i.key, d.question, d.options, d.choice, d.other_text, d.answered_at \
             FROM decisions d JOIN items i ON i.id = d.item_id \
             WHERE d.status = 'answered' AND i.org_id = $1 \
               AND (i.id = $2 OR (i.space_id IS NOT DISTINCT FROM $3 AND i.kind <> 'epic')) \
               AND ($4::text IS NULL OR d.question ILIKE $4 OR d.other_text ILIKE $4 \
                    OR d.options::text ILIKE $4) \
             ORDER BY d.answered_at DESC LIMIT 30",
    )
    .bind(org_id)
    .bind(item_id)
    .bind(space_id)
    .bind(pattern)
    .fetch_all(conn)
    .await
}
