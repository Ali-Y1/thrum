//! Upkeep: a board task of kind `feature_upkeep` that keeps a project's feature files
//! honest. It reads each repository's source for drift and uncovered surfaces and drives each
//! feature once; it ends clean, changed (its runner opened a draft pull request with corrected or
//! new feature files) or blocked. Beside the survey, on its own settings of the survey's type
//! (`feature_maps.upkeep`), started by staff or by the schedule. Staff only.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::StationKind;
use uuid::Uuid;

use crate::automation::board_tasks::{self, Kind, NewTask};
use crate::db::{self, OrgRow, ProjectRow, RunnerRow};
use crate::error::{AppError, AppResult};
use crate::feature_map::SurveySettings;
use crate::vault;
use crate::{AppState, routines};

/// The board's own text for an upkeep's agent.
const INSTRUCTIONS: &str = include_str!("upkeep.md");
const LISTED: i64 = 30;
pub const SUMMARY_MAX: usize = 300;
pub const REPORT_MAX: usize = 60_000;
/// The most findings and pull requests one upkeep reports.
pub const FINDINGS_MAX: usize = 100;
const FINDING_MAX: usize = 1_000;

/// docs/api.md `Upkeep`.
#[derive(Debug, Clone, Serialize)]
pub struct UpkeepView {
    pub settings: SurveySettings,
    pub schedule_text: String,
    pub next_at: Option<DateTime<Utc>>,
    pub last: Option<UpkeepRun>,
    pub browser: bool,
}

/// docs/api.md `UpkeepRun`.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct UpkeepRun {
    pub id: Uuid,
    pub project: String,
    pub status: String,
    pub trigger: String,
    pub started_by: Option<String>,
    pub outcome: Option<String>,
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    pub report: Option<String>,
    pub pull_requests: Json<Value>,
    pub findings: Json<Value>,
    pub cause: Option<String>,
    pub cost_usd_micros: i64,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub org_id: Uuid,
    #[serde(skip)]
    pub project_id: Uuid,
    #[serde(skip)]
    pub reported_at: Option<DateTime<Utc>>,
}

const COLUMNS: &str = "s.id, p.slug AS project, s.status, s.trigger, u.name AS started_by, \
    s.outcome, s.summary, s.pull_requests, s.findings, s.cause, s.cost_usd_micros, s.created_at, \
    s.started_at, s.finished_at, s.org_id, s.project_id, s.reported_at";
const FROM: &str = "feature_upkeeps s JOIN projects p ON p.id = s.project_id \
    LEFT JOIN users u ON u.id = s.started_by";

async fn settings(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<(SurveySettings, Option<DateTime<Utc>>)> {
    let row: Option<(Json<Value>, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT upkeep, upkeep_next_at FROM feature_maps WHERE project_id = $1")
            .bind(project_id)
            .fetch_optional(conn)
            .await?;
    Ok(match row {
        Some((Json(v), next)) => (serde_json::from_value(v).unwrap_or_default(), next),
        None => (SurveySettings::default(), None),
    })
}

/// The project's upkeep: its settings, its schedule and its last run.
pub async fn view(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<UpkeepView> {
    let (settings, next_at) = settings(conn, project.id).await?;
    let last: Option<UpkeepRun> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE s.project_id = $1 ORDER BY s.created_at DESC, s.id \
         LIMIT 1"
    ))
    .bind(project.id)
    .fetch_optional(&mut *conn)
    .await?;
    let (browser, _) = crate::feature_map::browser(conn, project.org_id).await?;
    Ok(UpkeepView {
        schedule_text: settings.cron().map(routines::describe).unwrap_or_default(),
        settings,
        next_at,
        last,
        browser,
    })
}

/// Save the upkeep's settings: the survey's type and checks, kept apart.
pub async fn put_settings(
    conn: &mut PgConnection,
    project: &ProjectRow,
    mut body: SurveySettings,
) -> AppResult<UpkeepView> {
    let now = Utc::now();
    let problems: Vec<String> = body
        .problems(now)
        .into_iter()
        .map(|p| {
            p.replace(
                "a survey walks the whole app",
                "an upkeep reads every feature",
            )
        })
        .collect();
    if !problems.is_empty() {
        return Err(AppError::invalid(
            "the upkeep's settings are not valid",
            problems,
        ));
    }
    body.schedule = body.cron().map(str::to_owned);
    let next = body
        .cron()
        .and_then(|s| routines::next_after(s, &body.timezone, now));
    crate::feature_map::lock_map(conn, project.org_id, project.id).await?;
    sqlx::query(
        "UPDATE feature_maps SET upkeep = $2, upkeep_next_at = $3, updated_at = now() \
         WHERE project_id = $1",
    )
    .bind(project.id)
    .bind(Json(&body))
    .bind(next)
    .execute(&mut *conn)
    .await?;
    view(conn, project).await
}

async fn run_by_id(conn: &mut PgConnection, id: Uuid) -> AppResult<UpkeepRun> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS}, s.report FROM {FROM} WHERE s.id = $1"
    ))
    .bind(id)
    .fetch_one(conn)
    .await?)
}

/// What an upkeep's runner is handed: the agent's text, the project's context, its repositories
/// to check out and the features as the board last read them. Secrets and the browser come with
/// the lease, never here.
async fn payload(
    conn: &mut PgConnection,
    project: &ProjectRow,
    settings: &SurveySettings,
) -> AppResult<Value> {
    let repos: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, url, github_full_name FROM repositories WHERE project_id = $1 ORDER BY name",
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;
    let features: Vec<Value> = crate::features::rows(conn, project.id)
        .await?
        .into_iter()
        .map(|r| {
            json!({ "repository": r.repository, "id": r.slug, "path": r.path,
                    "title": r.parsed.as_ref().map(|p| p.0.title.clone()),
                    "problems": r.problems.0.iter().map(ToString::to_string).collect::<Vec<_>>() })
        })
        .collect();
    let context = crate::board::context::for_job(conn, project.org_id, project.id).await?;
    Ok(json!({
        "project": project.slug,
        "project_name": project.name,
        "instructions": INSTRUCTIONS,
        "context": context,
        "repositories": repos.iter().map(|(name, url, github)| {
            json!({ "name": name, "url": url, "github": github })
        }).collect::<Vec<_>>(),
        "features": features,
        "max_turns": settings.max_turns,
        "timeout_seconds": settings.timeout_seconds,
    }))
}

/// Start an upkeep of `project` now: a board task, or a skipped run with the cause when its last
/// upkeep is still going, the org's monthly cap is reached or no repository has a GitHub name.
/// Staff starting one by hand are refused instead (409, 422).
pub async fn start(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    trigger: crate::feature_map::Trigger,
) -> AppResult<UpkeepRun> {
    use crate::feature_map::Trigger;
    let going: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM feature_upkeeps WHERE project_id = $1 \
           AND status IN ('queued', 'running'))",
    )
    .bind(project.id)
    .fetch_one(&mut *conn)
    .await?;
    let capped = org.monthly_cap_usd_micros > 0
        && db::month_spend(conn, org.id).await? >= org.monthly_cap_usd_micros;
    let on_github: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM repositories WHERE project_id = $1 \
           AND github_full_name IS NOT NULL)",
    )
    .bind(project.id)
    .fetch_one(&mut *conn)
    .await?;
    let skip = if going {
        Some("its last upkeep was still going")
    } else if capped {
        Some("the org's monthly cap is reached")
    } else if !on_github {
        Some("no repository of the project has a GitHub name to open a pull request in")
    } else {
        None
    };
    let (trigger_text, started_by) = match trigger {
        Trigger::Schedule => ("schedule", None),
        Trigger::Manual(user) => ("manual", Some(user)),
    };
    if let (Some(cause), Trigger::Manual(_)) = (skip, trigger) {
        let message = format!("no upkeep of {} started: {cause}", project.slug);
        return Err(if going || capped {
            AppError::conflict(message)
        } else {
            AppError::invalid(message, Vec::new())
        });
    }
    let (settings, _) = settings(conn, project.id).await?;
    let (_, commands) = crate::feature_map::browser(conn, org.id).await?;
    let id = Uuid::new_v4();
    let task_id = match skip {
        Some(_) => None,
        None => {
            let task = NewTask {
                org_id: org.id,
                kind: Kind::FeatureUpkeep,
                payload: payload(conn, project, &settings).await?,
                model: settings.model.clone(),
                effort: settings.effort.as_str().to_owned(),
                max_usd_micros: i64::try_from(settings.max_usd_micros).unwrap_or(i64::MAX),
                runner_labels: settings.labels(&org.workflow),
                queue_seconds: i32::try_from(settings.queue_seconds).unwrap_or(i32::MAX),
                needs_commands: commands,
            };
            Some(board_tasks::queue(conn, &task).await?)
        }
    };
    sqlx::query(
        "INSERT INTO feature_upkeeps (id, org_id, project_id, task_id, trigger, started_by, \
           status, cause, finished_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $7 = 'skipped' THEN now() END)",
    )
    .bind(id)
    .bind(org.id)
    .bind(project.id)
    .bind(task_id)
    .bind(trigger_text)
    .bind(started_by)
    .bind(if skip.is_some() { "skipped" } else { "queued" })
    .bind(skip)
    .execute(&mut *conn)
    .await?;
    let mut run = run_by_id(conn, id).await?;
    run.report = None;
    Ok(run)
}

async fn run_of_task(conn: &mut PgConnection, task_id: Uuid) -> AppResult<Option<UpkeepRun>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE s.task_id = $1 FOR UPDATE OF s"
    ))
    .bind(task_id)
    .fetch_optional(conn)
    .await?)
}

async fn ended(
    conn: &mut PgConnection,
    id: Uuid,
    status: &str,
    cause: Option<&str>,
    cost: i64,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_upkeeps SET status = $2, cause = $3, cost_usd_micros = $4, \
           finished_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(cause)
    .bind(cost.max(0))
    .execute(conn)
    .await?;
    Ok(())
}

/// Runner `runner` leased upkeep task `task`: verify's connections (the browser it drives each
/// feature with, when one is granted) and secrets, and the upkeep is running. `None` when its
/// upkeep is gone; the task is failed with why.
pub async fn leased(
    conn: &mut PgConnection,
    keys: vault::Keys<'_>,
    task: &board_tasks::Task,
    runner: &RunnerRow,
    commands: bool,
) -> AppResult<Option<(vault::Env, crate::automation::connections::Delivery)>> {
    let Some(run) = run_of_task(conn, task.id).await? else {
        board_tasks::finish(conn, task.id, Some("its upkeep was deleted"), 0).await?;
        return Ok(None);
    };
    let delivery = crate::automation::connections::deliver(
        conn,
        keys,
        run.org_id,
        Some(run.project_id),
        crate::automation::connections::Target::Station(StationKind::Verify),
        crate::automation::connections::Receiver::Runner(runner),
        commands,
    )
    .await?;
    let env = vault::deliver_task(
        conn,
        keys,
        run.org_id,
        run.project_id,
        json!({ "upkeep_id": run.id }),
        runner.id,
    )
    .await?;
    sqlx::query("UPDATE feature_upkeeps SET status = 'running', started_at = now() WHERE id = $1")
        .bind(run.id)
        .execute(conn)
        .await?;
    Ok(Some((env, delivery)))
}

/// A draft pull request an upkeep opened.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenedPull {
    pub repository: String,
    pub url: String,
    pub branch: String,
}

/// What an upkeep found for staff to file: a regression, a surface no feature covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpkeepFinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub text: String,
    /// The source path it rests on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// docs/api.md: an upkeep's report, once.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpkeepReport {
    /// `clean`, `changed` or `blocked`.
    pub outcome: String,
    pub summary: String,
    #[serde(default)]
    pub report: Option<String>,
    #[serde(default)]
    pub pull_requests: Vec<OpenedPull>,
    #[serde(default)]
    pub findings: Vec<UpkeepFinding>,
}

/// What a report is refused for, every problem in order.
pub fn report_problems(body: &UpkeepReport) -> Vec<String> {
    let mut out = Vec::new();
    if !["clean", "changed", "blocked"].contains(&body.outcome.as_str()) {
        out.push(format!(
            "outcome {:?} is not clean, changed or blocked",
            body.outcome
        ));
    }
    let summary = body.summary.trim();
    if summary.is_empty() || summary.chars().count() > SUMMARY_MAX {
        out.push(format!("summary is 1 to {SUMMARY_MAX} characters"));
    }
    if body
        .report
        .as_deref()
        .is_some_and(|r| r.chars().count() > REPORT_MAX)
    {
        out.push(format!("report is longer than {REPORT_MAX} characters"));
    }
    if body.outcome == "changed" && body.pull_requests.is_empty() {
        out.push("a changed upkeep names the pull request it opened".to_owned());
    }
    if body.outcome != "changed" && !body.pull_requests.is_empty() {
        out.push("only a changed upkeep opens a pull request".to_owned());
    }
    for p in &body.pull_requests {
        if crate::integrations::forge::pull_of(&p.url).is_none() || p.branch.trim().is_empty() {
            out.push(format!(
                "pull request {:?} is no GitHub pull request",
                p.url
            ));
        }
    }
    if body.findings.len() > FINDINGS_MAX || body.pull_requests.len() > FINDINGS_MAX {
        out.push(format!("at most {FINDINGS_MAX} findings and pull requests"));
    }
    for (i, f) in body.findings.iter().enumerate() {
        if f.text.trim().is_empty() || f.text.chars().count() > FINDING_MAX {
            out.push(format!(
                "finding {}: its text is 1 to {FINDING_MAX} characters",
                i + 1
            ));
        }
    }
    out
}

/// Keep upkeep task `task`'s report: its outcome, summary, the draft pull requests it opened and
/// what it found for staff. 422 lists every problem; 409 once it reported.
pub async fn report(
    conn: &mut PgConnection,
    task: &board_tasks::TaskRow,
    body: &UpkeepReport,
) -> AppResult<UpkeepRun> {
    if task.kind != Kind::FeatureUpkeep.as_str() {
        return Err(AppError::conflict("this task is no upkeep"));
    }
    let run = run_of_task(conn, task.id)
        .await?
        .ok_or_else(|| AppError::not_found("its upkeep was deleted"))?;
    if run.reported_at.is_some() {
        return Err(AppError::conflict("the upkeep already reported"));
    }
    let problems = report_problems(body);
    if !problems.is_empty() {
        return Err(AppError::invalid(
            "the upkeep's report is not valid",
            problems,
        ));
    }
    sqlx::query(
        "UPDATE feature_upkeeps SET outcome = $2, summary = $3, report = $4, pull_requests = $5, \
           findings = $6, reported_at = now() WHERE id = $1",
    )
    .bind(run.id)
    .bind(&body.outcome)
    .bind(body.summary.trim())
    .bind(
        body.report
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty()),
    )
    .bind(Json(&body.pull_requests))
    .bind(Json(&body.findings))
    .execute(&mut *conn)
    .await?;
    run_by_id(conn, run.id).await
}

/// Task `task_id` finished on its runner: its upkeep, if it is one, ends with it.
pub async fn task_finished(conn: &mut PgConnection, task_id: Uuid) -> AppResult<()> {
    let Some(run) = run_of_task(conn, task_id).await? else {
        return Ok(());
    };
    let (status, cost, cause): (String, i64, Option<String>) =
        sqlx::query_as("SELECT status, cost_usd_micros, cause FROM board_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(&mut *conn)
            .await?;
    match status.as_str() {
        "done" if run.reported_at.is_some() => ended(conn, run.id, "done", None, cost).await,
        "done" => {
            ended(
                conn,
                run.id,
                "failed",
                Some("the upkeep sent no report"),
                cost,
            )
            .await
        }
        _ => ended(conn, run.id, "failed", cause.as_deref(), cost).await,
    }
}

/// Start the upkeeps whose schedule is due, and end those whose task ended without them.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let err = |e: AppError| anyhow::anyhow!("{}: {}", e.code, e.message);
    let mut tx = state.db.begin().await?;
    let due: Vec<(Uuid, Json<Value>)> = sqlx::query_as(
        "SELECT project_id, upkeep FROM feature_maps WHERE upkeep_next_at <= now() \
         ORDER BY upkeep_next_at LIMIT 20 FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (project_id, Json(body)) in due {
        let project = db::project_by_id(&mut tx, project_id).await.map_err(err)?;
        let org = db::org_by_id(&mut tx, project.org_id).await.map_err(err)?;
        start(
            &mut tx,
            &org,
            &project,
            crate::feature_map::Trigger::Schedule,
        )
        .await
        .map_err(err)?;
        let settings: SurveySettings = serde_json::from_value(body).unwrap_or_default();
        let next = settings
            .cron()
            .and_then(|s| routines::next_after(s, &settings.timezone, Utc::now()));
        sqlx::query("UPDATE feature_maps SET upkeep_next_at = $2 WHERE project_id = $1")
            .bind(project_id)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    sqlx::query(
        "UPDATE feature_upkeeps s SET \
           status = CASE WHEN t.status = 'expired' THEN 'expired' ELSE 'failed' END, \
           cause = coalesce(t.cause, 'its task ended'), cost_usd_micros = t.cost_usd_micros, \
           finished_at = coalesce(t.finished_at, now()) \
         FROM board_tasks t WHERE t.id = s.task_id AND s.status IN ('queued', 'running') \
           AND t.status IN ('failed', 'expired')",
    )
    .execute(&state.db)
    .await?;
    Ok(())
}

/// The project's upkeeps, newest first, without their reports.
pub async fn list(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<Vec<UpkeepRun>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE s.project_id = $1 \
         ORDER BY s.created_at DESC, s.id LIMIT $2"
    ))
    .bind(project.id)
    .bind(LISTED)
    .fetch_all(conn)
    .await?)
}

/// Upkeep `id` with its report, for a staff member of its org; not found for anyone else.
pub async fn for_staff(
    conn: &mut PgConnection,
    user: &db::UserRow,
    id: Uuid,
) -> AppResult<UpkeepRun> {
    let missing = || AppError::not_found("upkeep not found");
    let org: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM feature_upkeeps WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let org = db::org_by_id(conn, org.ok_or_else(missing)?).await?;
    let access = db::access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        return Err(missing());
    }
    run_by_id(conn, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_every_problem() {
        let body = UpkeepReport {
            outcome: "done".into(),
            summary: " ".into(),
            report: None,
            pull_requests: vec![OpenedPull {
                repository: "api".into(),
                url: "https://example.com/x".into(),
                branch: "thrum/features-upkeep-2026-11-20".into(),
            }],
            findings: vec![UpkeepFinding {
                feature: None,
                repository: None,
                text: String::new(),
                source: None,
            }],
        };
        assert_eq!(
            report_problems(&body),
            [
                "outcome \"done\" is not clean, changed or blocked",
                "summary is 1 to 300 characters",
                "only a changed upkeep opens a pull request",
                "pull request \"https://example.com/x\" is no GitHub pull request",
                "finding 1: its text is 1 to 1000 characters",
            ]
        );
    }
}
