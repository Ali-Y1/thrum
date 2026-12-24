//! Board tasks: work the board hands to a runner that belongs to no item, leased
//! like a chat turn to a runner that says it takes tasks. The first kind judges a
//! related-items tuning's candidates ([`crate::triage::related_tuning`]); the second runs a
//! routine ([`crate::automation::routines`]), only on a runner that says it runs those too; a
//! `feature_survey` maps a project's app ([`crate::feature_map`]), likewise.
//!
//! - **Leased last.** A runner gets a task only when it has no job and no chat turn to take,
//!   and only when its labels cover the task's.
//! - **Its own token.** A leased task carries a fresh token, stored hashed, valid until the
//!   lease ends. It may only report on its own task (`/runner/tasks/{id}/…`); it reads nothing.
//! - **Lost and waiting.** A lease that ends unanswered queues the task again, at most
//!   [`MAX_ATTEMPTS`] times, then fails it; a task no runner took within its `queue_seconds`
//!   expires. Whoever queued it reads how it ended ([`ended`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use crate::db::{self, RunnerRow};
use crate::error::{AppError, AppResult};

/// How many leases a task gets before it fails.
pub const MAX_ATTEMPTS: i32 = 3;

/// What a task is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Judge which candidates of each item are related.
    RelatedJudge,
    /// Run a routine.
    Routine,
    /// Ask a connection's command for its tools.
    ConnectionCheck,
    /// Walk a project's app and map its screens.
    FeatureSurvey,
    /// Keep a project's feature files honest.
    FeatureUpkeep,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::RelatedJudge => "related_judge",
            Kind::Routine => "routine",
            Kind::ConnectionCheck => "connection_check",
            Kind::FeatureSurvey => "feature_survey",
            Kind::FeatureUpkeep => "feature_upkeep",
        }
    }

    fn parse(text: &str) -> Option<Kind> {
        match text {
            "related_judge" => Some(Kind::RelatedJudge),
            "routine" => Some(Kind::Routine),
            "connection_check" => Some(Kind::ConnectionCheck),
            "feature_survey" => Some(Kind::FeatureSurvey),
            "feature_upkeep" => Some(Kind::FeatureUpkeep),
            _ => None,
        }
    }
}

/// A task to queue.
#[derive(Debug, Clone)]
pub struct NewTask {
    pub org_id: Uuid,
    pub kind: Kind,
    pub payload: Value,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub runner_labels: Vec<String>,
    pub queue_seconds: i32,
    /// It starts a connection's command: only a runner that may start commands takes it.
    pub needs_commands: bool,
}

/// Queue `task`: its id.
pub async fn queue(conn: &mut PgConnection, task: &NewTask) -> AppResult<Uuid> {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO board_tasks (id, org_id, kind, payload, model, effort, max_usd_micros, \
         runner_labels, queue_seconds, needs_commands) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(task.org_id)
    .bind(task.kind.as_str())
    .bind(Json(&task.payload))
    .bind(&task.model)
    .bind(&task.effort)
    .bind(task.max_usd_micros)
    .bind(&task.runner_labels)
    .bind(task.queue_seconds)
    .bind(task.needs_commands)
    .execute(conn)
    .await?;
    Ok(id)
}

/// docs/api.md `BoardTask`: what a runner is handed.
#[derive(Debug, Clone, Serialize)]
pub struct Task {
    pub id: Uuid,
    pub kind: Kind,
    pub org: String,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub payload: Value,
}

/// A task as the board keeps it.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct TaskRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub kind: String,
    pub status: String,
    pub payload: Json<Value>,
    pub model: String,
    pub effort: String,
    pub max_usd_micros: i64,
    pub attempts: i32,
    pub cost_usd_micros: i64,
    pub cause: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "id, org_id, kind, status, payload, model, effort, max_usd_micros, \
    attempts, cost_usd_micros, cause, finished_at";

/// Hand the oldest task `runner` may take to it, with a fresh token; a routine's only when
/// the runner said it runs `routines`, a survey only when it said it runs `surveys`, one that
/// starts a connection's command only when it said it may start
/// `commands`.
pub async fn lease(
    conn: &mut PgConnection,
    runner: &RunnerRow,
    lease_seconds: i64,
    routines: bool,
    surveys: bool,
    upkeeps: bool,
    commands: bool,
) -> AppResult<Option<(Task, String)>> {
    // As the runner stands now, not as its token was read: a long-poll may have begun before it
    // was paused or said it cannot work. A runner that cannot work takes no task, a survey
    // included, as it takes no job.
    let able: bool =
        sqlx::query_scalar("SELECT NOT paused AND health_cause IS NULL FROM runners WHERE id = $1")
            .bind(runner.id)
            .fetch_one(&mut *conn)
            .await?;
    if !able {
        return Ok(None);
    }
    let row: Option<TaskRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM board_tasks \
         WHERE org_id = $1 AND status = 'queued' AND runner_labels <@ $2::text[] \
           AND (kind <> 'routine' OR $3) AND (kind <> 'feature_survey' OR $4) \
           AND (NOT needs_commands OR $5) AND (kind <> 'feature_upkeep' OR $6) \
         ORDER BY created_at, id LIMIT 1 FOR UPDATE SKIP LOCKED"
    ))
    .bind(runner.org_id)
    .bind(&runner.labels)
    .bind(routines)
    .bind(surveys)
    .bind(commands)
    .bind(upkeeps)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let token = crate::identity::secrets::new_token();
    sqlx::query(
        "UPDATE board_tasks SET status = 'leased', runner_id = $2, token_hash = $3, \
           lease_expires_at = now() + make_interval(secs => $4), attempts = attempts + 1, \
           leased_at = now() WHERE id = $1",
    )
    .bind(row.id)
    .bind(runner.id)
    .bind(crate::identity::secrets::token_hash(&token))
    .bind(lease_seconds as f64)
    .execute(&mut *conn)
    .await?;
    let org = db::org_by_id(conn, row.org_id).await?;
    let Some(kind) = Kind::parse(&row.kind) else {
        return Err(AppError::internal(format!(
            "a task of no known kind {}",
            row.kind
        )));
    };
    Ok(Some((
        Task {
            id: row.id,
            kind,
            org: org.key,
            model: row.model,
            effort: row.effort,
            max_usd_micros: row.max_usd_micros,
            payload: row.payload.0,
        },
        token,
    )))
}

/// The leased task `id` whose token the caller holds, before its lease ends; locked when
/// `lock`. Anything else is 401.
pub async fn leased(
    conn: &mut PgConnection,
    id: Uuid,
    token: &str,
    lock: bool,
) -> AppResult<TaskRow> {
    let row: Option<TaskRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM board_tasks WHERE id = $1 AND token_hash = $2 \
         AND status = 'leased' AND lease_expires_at > now(){}",
        if lock { " FOR UPDATE" } else { "" }
    ))
    .bind(id)
    .bind(crate::identity::secrets::token_hash(token))
    .fetch_optional(conn)
    .await?;
    row.ok_or_else(AppError::unauthenticated)
}

/// The task's runner is still at it: its lease runs `lease_seconds` from now.
pub async fn heartbeat(conn: &mut PgConnection, id: Uuid, lease_seconds: i64) -> AppResult<()> {
    sqlx::query(
        "UPDATE board_tasks SET lease_expires_at = now() + make_interval(secs => $2) \
         WHERE id = $1",
    )
    .bind(id)
    .bind(lease_seconds as f64)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE runners SET last_seen_at = now() \
         WHERE id = (SELECT runner_id FROM board_tasks WHERE id = $1)",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// End the task: `done`, or `failed` with `error`; its cost as the runner reports it.
pub async fn finish(
    conn: &mut PgConnection,
    id: Uuid,
    error: Option<&str>,
    cost_usd_micros: i64,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE board_tasks SET status = $2, cause = $3, cost_usd_micros = $4, \
           token_hash = NULL, lease_expires_at = NULL, finished_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(if error.is_some() { "failed" } else { "done" })
    .bind(error)
    .bind(cost_usd_micros.max(0))
    .execute(conn)
    .await?;
    Ok(())
}

/// Queue again the tasks whose lease ended unanswered (fail those out of attempts), and expire
/// those no runner took in time.
pub async fn expire(conn: &mut PgConnection) -> AppResult<()> {
    sqlx::query(
        "UPDATE board_tasks SET token_hash = NULL, lease_expires_at = NULL, runner_id = NULL, \
           status = CASE WHEN attempts >= $1 THEN 'failed' ELSE 'queued' END, \
           cause = CASE WHEN attempts >= $1 \
               THEN 'its runner stopped answering ' || attempts || ' times' END, \
           finished_at = CASE WHEN attempts >= $1 THEN now() END \
         WHERE status = 'leased' AND lease_expires_at < now()",
    )
    .bind(MAX_ATTEMPTS)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE board_tasks SET status = 'expired', finished_at = now(), \
           cause = 'no runner took it within ' || (queue_seconds / 60) || ' minutes' \
         WHERE status = 'queued' AND attempts = 0 \
           AND created_at < now() - make_interval(secs => queue_seconds)",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// How task `id` ended: `None` while it is queued or leased, else its status, cost and cause.
pub async fn ended(
    conn: &mut PgConnection,
    id: Uuid,
) -> AppResult<Option<(String, i64, Option<String>)>> {
    let row: (String, i64, Option<String>) =
        sqlx::query_as("SELECT status, cost_usd_micros, cause FROM board_tasks WHERE id = $1")
            .bind(id)
            .fetch_one(conn)
            .await?;
    Ok((row.0 != "queued" && row.0 != "leased").then_some(row))
}
