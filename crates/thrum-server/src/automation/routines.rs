//! Routines: an org's scheduled agent runs that belong to no item. Each run is a
//! board task ([`crate::automation::board_tasks`]) a runner leases only when it says it runs routines; its
//! agent reaches outside systems through the MCP servers the routine names, with the org
//! secrets those name, and answers a report and its findings. A finding is a proposal: staff
//! file it as an item, add it to one, or dismiss it.
//!
//! - **Due.** The background tick ([`run_due`]) queues the routines whose `next_run_at` passed,
//!   then moves it to the schedule's next time after now: missed runs are never caught up.
//! - **Skipped**, with the cause, when the last run is still going or the org's monthly cap is
//!   reached.
//! - **Known findings.** A run is handed what its routine found in the last 30 days, so its
//!   agent names a problem it sees again (`same_as`) instead of reporting it anew; the board
//!   records that as a `repeat`, proposed again only when the first one's item is closed.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr as _;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::Effort;
use thrum_protocol::ItemKind;
use uuid::Uuid;

use crate::automation::board_tasks::{self, Kind, NewTask};
use crate::board::actions as by_hand;
use crate::board::engine::NewItem;
use crate::db::{self, Access, ItemRow, OrgRow, RunnerRow};
use crate::error::{AppError, AppResult};
use crate::vault::{self, By};
use crate::{AppState, board::marks};

/// Two runs of a routine are at least this far apart.
pub const MIN_GAP_MINUTES: i64 = 15;
/// How many of a schedule's next times are checked against [`MIN_GAP_MINUTES`].
const GAP_CHECKS: usize = 50;
/// A run reports at most this many findings.
pub const MAX_FINDINGS: usize = 20;
pub const TITLE_MAX: usize = 200;
pub const BODY_MAX: usize = 8_000;
pub const SUMMARY_MAX: usize = 300;
pub const REPORT_MAX: usize = 60_000;
pub const INSTRUCTIONS_MAX: usize = 20_000;
/// A run is handed its routine's findings of this many days, at most [`KNOWN_MAX`].
const KNOWN_DAYS: i32 = 30;
const KNOWN_MAX: i64 = 40;
/// The org's items shown beside a proposed finding.
const MATCHES: i64 = 3;
/// The runs a routine's page lists.
const RUNS_LISTED: i64 = 30;

// ---------------------------------------------------------------------------------------
// The body

/// docs/api.md `RoutineBody`: a routine as staff write it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineBody {
    pub title: String,
    /// The project's slug: where its findings are filed, whose secrets shadow the org's.
    pub project: String,
    pub instructions: String,
    /// Five cron fields (minute hour day month weekday), in `timezone`.
    pub schedule: String,
    #[serde(default = "d_timezone")]
    pub timezone: String,
    /// Disabled, it runs only when staff run it.
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default = "d_model")]
    pub model: String,
    #[serde(default = "d_effort")]
    pub effort: Effort,
    /// The ceiling of one run; above 0.
    pub max_usd_micros: u64,
    #[serde(default = "d_max_turns")]
    pub max_turns: u32,
    #[serde(default = "d_timeout_seconds")]
    pub timeout_seconds: u32,
    #[serde(default = "d_queue_seconds")]
    pub queue_seconds: u32,
    #[serde(default)]
    pub runner_labels: Vec<String>,
    /// The org's connections its agent may use, each with the tools it may call.
    pub connections: Vec<RoutineConnection>,
    #[serde(default)]
    pub findings: FindingDefaults,
}

/// A connection a routine uses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineConnection {
    /// The connection's name.
    pub connection: String,
    /// The tools it may call; none: every tool.
    #[serde(default)]
    pub tools: Vec<String>,
}

fn d_timezone() -> String {
    "UTC".to_owned()
}
fn d_true() -> bool {
    true
}
fn d_model() -> String {
    "claude-sonnet-5-5".to_owned()
}
fn d_effort() -> Effort {
    Effort::Medium
}
fn d_max_turns() -> u32 {
    40
}
fn d_timeout_seconds() -> u32 {
    1_800
}
fn d_queue_seconds() -> u32 {
    3_600
}

/// How a confirmed finding is filed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingDefaults {
    #[serde(default = "d_item_kind")]
    pub item_kind: ItemKind,
    #[serde(default)]
    pub labels: Vec<String>,
}

fn d_item_kind() -> ItemKind {
    ItemKind::Bug
}

impl Default for FindingDefaults {
    fn default() -> FindingDefaults {
        FindingDefaults {
            item_kind: d_item_kind(),
            labels: Vec::new(),
        }
    }
}

/// Every problem with a routine's name (an empty list: none).
pub fn name_problems(name: &str) -> Vec<String> {
    let ok = (1..=48).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Vec::new()
    } else {
        vec![format!(
            "{name:?}: a routine's name is lower-case letters, digits and -, at most 48"
        )]
    }
}

/// The schedule as croner reads it: exactly five fields, no seconds.
fn cron(schedule: &str) -> Result<croner::Cron, String> {
    if schedule.split_whitespace().count() != 5 {
        return Err(format!(
            "schedule {schedule:?} is not five cron fields (minute hour day month weekday)"
        ));
    }
    croner::Cron::from_str(schedule)
        .map_err(|e| format!("schedule {schedule:?} is not a cron expression: {e}"))
}

/// The schedule's first time after `after`, in UTC; none when it or the time zone does not
/// read, or it never comes.
pub fn next_after(schedule: &str, timezone: &str, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let tz: chrono_tz::Tz = timezone.parse().ok()?;
    let c = cron(schedule).ok()?;
    // croner keeps the start's fraction of a second; a run is due on the minute.
    let after = chrono::Timelike::with_nanosecond(&after, 0)?;
    c.find_next_occurrence(&after.with_timezone(&tz), false)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// The schedule in words ("At 07:00 on Monday through Friday"), for the apps.
pub fn describe(schedule: &str) -> String {
    cron(schedule).map(|c| c.describe()).unwrap_or_default()
}

impl RoutineBody {
    /// Every problem the body has on its own, at once, in a stable order (the project and the
    /// connections are checked against the board by [`save`]). `now` starts the schedule's check.
    pub fn problems(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut out = Vec::new();
        if self.title.trim().is_empty() {
            out.push("title is empty".to_owned());
        } else if self.title.chars().count() > TITLE_MAX {
            out.push(format!("title is longer than {TITLE_MAX} characters"));
        }
        if self.project.trim().is_empty() {
            out.push("project is empty: name the project its findings are filed in".to_owned());
        }
        if self.instructions.trim().is_empty() {
            out.push("instructions are empty: say what the routine checks".to_owned());
        } else if self.instructions.chars().count() > INSTRUCTIONS_MAX {
            out.push(format!(
                "instructions are longer than {INSTRUCTIONS_MAX} characters"
            ));
        }
        let tz: Option<chrono_tz::Tz> = self.timezone.parse().ok();
        if tz.is_none() {
            out.push(format!(
                "timezone {:?} is not an IANA time zone",
                self.timezone
            ));
        }
        match cron(&self.schedule) {
            Err(e) => out.push(e),
            Ok(c) => {
                if let Some(tz) = tz {
                    let times: Vec<DateTime<Utc>> = c
                        .iter_after(now.with_timezone(&tz))
                        .take(GAP_CHECKS)
                        .map(|t| t.with_timezone(&Utc))
                        .collect();
                    if times.is_empty() {
                        out.push(format!("schedule {:?} never runs", self.schedule));
                    }
                    if let Some(w) = times
                        .windows(2)
                        .find(|w| (w[1] - w[0]).num_minutes() < MIN_GAP_MINUTES)
                    {
                        out.push(format!(
                            "schedule {:?} runs at {} and again at {}: runs are at least \
                             {MIN_GAP_MINUTES} minutes apart",
                            self.schedule,
                            w[0].format("%H:%M"),
                            w[1].format("%H:%M")
                        ));
                    }
                }
            }
        }
        if self.model.trim().is_empty()
            || self.model.len() > 100
            || self.model.contains(char::is_whitespace)
        {
            out.push(format!("model {:?} is not a model's name", self.model));
        }
        if self.max_usd_micros == 0 {
            out.push(
                "max_usd_micros is 0: a run no one watches needs a ceiling above 0".to_owned(),
            );
        }
        if !(1..=200).contains(&self.max_turns) {
            out.push(format!("max_turns {} is not 1 to 200", self.max_turns));
        }
        if !(60..=7_200).contains(&self.timeout_seconds) {
            out.push(format!(
                "timeout_seconds {} is not 60 to 7200",
                self.timeout_seconds
            ));
        }
        if !(60..=86_400).contains(&self.queue_seconds) {
            out.push(format!(
                "queue_seconds {} is not 60 to 86400",
                self.queue_seconds
            ));
        }
        for label in &self.runner_labels {
            if label.trim().is_empty() || label.len() > 64 {
                out.push(format!("runner label {label:?} is empty or too long"));
            }
        }
        if self.connections.is_empty() {
            out.push(
                "connections is empty: a routine reaches what it checks through connections"
                    .to_owned(),
            );
        }
        let mut seen = BTreeSet::new();
        for c in &self.connections {
            if !seen.insert(c.connection.as_str()) {
                out.push(format!("connection {} is named twice", c.connection));
            }
            crate::automation::connections::tool_problems(
                &format!("connection {}", c.connection),
                &c.connection,
                &c.tools,
                &mut out,
            );
        }
        if let Err(problems) = marks::normalize_labels(&self.findings.labels) {
            out.extend(
                problems
                    .into_iter()
                    .map(|p| format!("findings.labels: {p}")),
            );
        }
        out
    }
}

// ---------------------------------------------------------------------------------------
// Routines as stored

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RoutineRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub body: Json<RoutineBody>,
    pub next_run_at: Option<DateTime<Utc>>,
    pub updated_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const COLUMNS: &str =
    "id, org_id, project_id, name, body, next_run_at, updated_by, created_at, updated_at";

/// Routine `name` of org `org_id`.
pub async fn by_name(
    conn: &mut PgConnection,
    org_id: Uuid,
    name: &str,
    lock: bool,
) -> AppResult<RoutineRow> {
    let row: Option<RoutineRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM routines WHERE org_id = $1 AND name = $2{}",
        if lock { " FOR UPDATE" } else { "" }
    ))
    .bind(org_id)
    .bind(name)
    .fetch_optional(conn)
    .await?;
    row.ok_or_else(|| AppError::not_found(format!("routine {name} not found")))
}

async fn by_id(conn: &mut PgConnection, id: Uuid) -> AppResult<RoutineRow> {
    Ok(
        sqlx::query_as(&format!("SELECT {COLUMNS} FROM routines WHERE id = $1"))
            .bind(id)
            .fetch_one(conn)
            .await?,
    )
}

/// Create or replace routine `name` of `org`, every problem at once (422): its body's, its
/// project's, each connection it names that is none of the org's, and each tool its
/// connection's last check did not find.
pub async fn save(
    conn: &mut PgConnection,
    org: &OrgRow,
    name: &str,
    body: RoutineBody,
    user_id: Uuid,
) -> AppResult<RoutineRow> {
    let now = Utc::now();
    let mut problems = name_problems(name);
    problems.extend(body.problems(now));
    let project: Option<Uuid> = if body.project.trim().is_empty() {
        None
    } else {
        let id = sqlx::query_scalar("SELECT id FROM projects WHERE org_id = $1 AND slug = $2")
            .bind(org.id)
            .bind(body.project.trim())
            .fetch_optional(&mut *conn)
            .await?;
        if id.is_none() {
            problems.push(format!(
                "project {:?} is none of the org's projects",
                body.project
            ));
        }
        id
    };
    let known = crate::automation::connections::catalogs(conn, org.id).await?;
    for c in &body.connections {
        match known.get(&c.connection) {
            None => problems.push(format!(
                "connection {} is none of the org's connections",
                c.connection
            )),
            Some(Some(catalog)) => crate::automation::connections::unknown_tools(
                &format!("connection {}", c.connection),
                &c.connection,
                &c.tools,
                catalog,
                &mut problems,
            ),
            Some(None) => {}
        }
    }
    let Some(project_id) = project.filter(|_| problems.is_empty()) else {
        return Err(AppError::invalid("the routine is refused", problems));
    };
    let next = body
        .enabled
        .then(|| next_after(&body.schedule, &body.timezone, now))
        .flatten();
    let mut body = body;
    body.project = body.project.trim().to_owned();
    let row: RoutineRow = sqlx::query_as(&format!(
        "INSERT INTO routines (id, org_id, project_id, name, body, next_run_at, created_by, \
           updated_by) VALUES ($1, $2, $3, $4, $5, $6, $7, $7) \
         ON CONFLICT (org_id, name) DO UPDATE SET project_id = EXCLUDED.project_id, \
           body = EXCLUDED.body, next_run_at = EXCLUDED.next_run_at, \
           updated_by = EXCLUDED.updated_by, updated_at = now() \
         RETURNING {COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(org.id)
    .bind(project_id)
    .bind(name)
    .bind(Json(&body))
    .bind(next)
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    vault::org_event(
        conn,
        org.id,
        "routine_saved",
        By::Staff(user_id),
        json!({ "routine": name, "enabled": body.enabled,
                "connections": body.connections.iter().map(|c| &c.connection).collect::<Vec<_>>() }),
    )
    .await?;
    Ok(row)
}

/// Delete routine `name` with its runs and findings; its queued run is failed, a leased one
/// finds its run gone when it reports. The items filed from its findings stay.
pub async fn delete(
    conn: &mut PgConnection,
    org: &OrgRow,
    name: &str,
    user_id: Uuid,
) -> AppResult<()> {
    let routine = by_name(conn, org.id, name, true).await?;
    sqlx::query(
        "UPDATE board_tasks SET status = 'failed', cause = 'its routine was deleted', \
           token_hash = NULL, lease_expires_at = NULL, finished_at = now() \
         WHERE status = 'queued' AND id IN (SELECT task_id FROM routine_runs WHERE routine_id = $1)",
    )
    .bind(routine.id)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM routines WHERE id = $1")
        .bind(routine.id)
        .execute(&mut *conn)
        .await?;
    vault::org_event(
        conn,
        org.id,
        "routine_deleted",
        By::Staff(user_id),
        json!({ "routine": name }),
    )
    .await
}

// ---------------------------------------------------------------------------------------
// Runs

/// Who started a run.
#[derive(Debug, Clone, Copy)]
pub enum Trigger {
    /// The background tick, at its schedule's time.
    Schedule,
    /// Staff, by hand.
    Manual(Uuid),
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunRow {
    pub id: Uuid,
    pub routine_id: Uuid,
    pub org_id: Uuid,
    pub task_id: Option<Uuid>,
    pub trigger: String,
    pub started_by: Option<Uuid>,
    pub status: String,
    pub summary: Option<String>,
    pub report: Option<String>,
    pub cost_usd_micros: i64,
    pub cause: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub reported_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

const RUN_COLUMNS: &str = "id, routine_id, org_id, task_id, trigger, started_by, status, summary, \
    report, cost_usd_micros, cause, created_at, started_at, reported_at, finished_at";

/// Start a run of `routine` now: a board task, or a skipped run with the cause when its last
/// run is still going or the org's monthly cap is reached. Staff starting it by hand are
/// refused (409) instead of a skipped run.
pub async fn start(
    conn: &mut PgConnection,
    org: &OrgRow,
    routine: &RoutineRow,
    trigger: Trigger,
) -> AppResult<RunRow> {
    let going: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM routine_runs WHERE routine_id = $1 \
           AND status IN ('queued', 'running'))",
    )
    .bind(routine.id)
    .fetch_one(&mut *conn)
    .await?;
    let capped = org.monthly_cap_usd_micros > 0
        && db::month_spend(conn, org.id).await? >= org.monthly_cap_usd_micros;
    let skip = if going {
        Some("its last run was still going")
    } else if capped {
        Some("the org's monthly cap is reached")
    } else {
        None
    };
    let (trigger_text, started_by) = match trigger {
        Trigger::Schedule => ("schedule", None),
        Trigger::Manual(user) => ("manual", Some(user)),
    };
    if let (Some(cause), Trigger::Manual(_)) = (skip, trigger) {
        return Err(AppError::conflict(format!(
            "{} was not run: {cause}",
            routine.name
        )));
    }
    let id = Uuid::new_v4();
    let task_id = match skip {
        Some(_) => None,
        None => {
            let body = &routine.body.0;
            let task = NewTask {
                org_id: org.id,
                kind: Kind::Routine,
                payload: payload(conn, routine).await?,
                model: body.model.clone(),
                effort: body.effort.as_str().to_owned(),
                max_usd_micros: i64::try_from(body.max_usd_micros).unwrap_or(i64::MAX),
                runner_labels: body.runner_labels.clone(),
                queue_seconds: i32::try_from(body.queue_seconds).unwrap_or(i32::MAX),
                needs_commands: starts_commands(conn, routine).await?,
            };
            Some(board_tasks::queue(conn, &task).await?)
        }
    };
    let run: RunRow = sqlx::query_as(&format!(
        "INSERT INTO routine_runs (id, routine_id, org_id, task_id, trigger, started_by, status, \
           cause, finished_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $7 = 'skipped' THEN now() END) \
         RETURNING {RUN_COLUMNS}"
    ))
    .bind(id)
    .bind(routine.id)
    .bind(org.id)
    .bind(task_id)
    .bind(trigger_text)
    .bind(started_by)
    .bind(if skip.is_some() { "skipped" } else { "queued" })
    .bind(skip)
    .fetch_one(conn)
    .await?;
    Ok(run)
}

/// A finding a run may see again, as its payload names it.
#[derive(sqlx::FromRow)]
struct Known {
    id: Uuid,
    title: String,
    severity: String,
    status: String,
    seen: i32,
    key: Option<String>,
    state: Option<String>,
    outcome: Option<String>,
}

/// Whether one of the connections `routine` names starts a command: its runs go only to a
/// runner that may start commands.
async fn starts_commands(conn: &mut PgConnection, routine: &RoutineRow) -> AppResult<bool> {
    let names: Vec<&str> = routine
        .body
        .0
        .connections
        .iter()
        .map(|c| c.connection.as_str())
        .collect();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM connections WHERE org_id = $1 AND name = ANY($2) \
           AND body->'server'->>'type' = 'stdio')",
    )
    .bind(routine.org_id)
    .bind(&names)
    .fetch_one(conn)
    .await?)
}

/// What a run's runner is handed (docs/api.md, "Routines"): what the agent reads, the
/// connections it names, and the routine's findings it may see again. The connections' servers
/// and secrets come with the lease, never here.
async fn payload(conn: &mut PgConnection, routine: &RoutineRow) -> AppResult<Value> {
    let body = &routine.body.0;
    let known: Vec<Known> = sqlx::query_as(
        "SELECT f.id, f.title, f.severity, f.status, f.seen, i.key, i.state, i.outcome \
         FROM routine_findings f LEFT JOIN items i ON i.id = f.item_id \
         WHERE f.routine_id = $1 AND f.status <> 'repeat' \
           AND f.last_seen_at > now() - make_interval(days => $2) \
         ORDER BY f.last_seen_at DESC LIMIT $3",
    )
    .bind(routine.id)
    .bind(KNOWN_DAYS)
    .bind(KNOWN_MAX)
    .fetch_all(conn)
    .await?;
    let known: Vec<Value> = known
        .into_iter()
        .map(|k| {
            json!({
                "id": k.id, "title": k.title, "severity": k.severity, "status": k.status,
                "seen": k.seen,
                "item": k.key.map(|key| json!({ "key": key, "state": k.state, "outcome": k.outcome })),
            })
        })
        .collect();
    Ok(json!({
        "routine": routine.name,
        "title": body.title,
        "instructions": body.instructions,
        "connections": body.connections,
        "max_turns": body.max_turns,
        "timeout_seconds": body.timeout_seconds,
        "known": known,
    }))
}

/// Queue the routines that are due, and move each one's next run to its schedule's next time
/// after now; then expire the lost and waiting board tasks (also when the related-items
/// tuning, which does so too, is off) and settle the runs whose task ended without them.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let err = |e: AppError| anyhow::anyhow!("{}: {}", e.code, e.message);
    let mut tx = state.db.begin().await?;
    let due: Vec<RoutineRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM routines WHERE next_run_at <= now() \
         ORDER BY next_run_at LIMIT 20 FOR UPDATE SKIP LOCKED"
    ))
    .fetch_all(&mut *tx)
    .await?;
    for routine in &due {
        let org = db::org_by_id(&mut tx, routine.org_id).await.map_err(err)?;
        start(&mut tx, &org, routine, Trigger::Schedule)
            .await
            .map_err(err)?;
        let body = &routine.body.0;
        let next = body
            .enabled
            .then(|| next_after(&body.schedule, &body.timezone, Utc::now()))
            .flatten();
        sqlx::query("UPDATE routines SET next_run_at = $2 WHERE id = $1")
            .bind(routine.id)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let mut conn = state.db.acquire().await?;
    board_tasks::expire(&mut conn).await.map_err(err)?;
    settle(&mut conn).await.map_err(err)?;
    crate::automation::connections::settle(&mut conn)
        .await
        .map_err(err)?;
    Ok(())
}

/// The run of task `task_id`, locked.
async fn run_of_task(conn: &mut PgConnection, task_id: Uuid) -> AppResult<Option<RunRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS} FROM routine_runs WHERE task_id = $1 FOR UPDATE"
    ))
    .bind(task_id)
    .fetch_optional(conn)
    .await?)
}

/// Runner `runner` leased routine task `task`: the connections its routine names, with their
/// secrets, and the run is running. `None` when the run cannot go: its routine is gone, or a
/// connection was left out (disabled, deleted, a command on a runner that may not start one, a
/// secret held back); the task and the run are failed with why.
pub async fn leased(
    conn: &mut PgConnection,
    keys: vault::Keys<'_>,
    task: &board_tasks::Task,
    runner: &RunnerRow,
    commands: bool,
) -> AppResult<Option<crate::automation::connections::Delivery>> {
    let Some(run) = run_of_task(conn, task.id).await? else {
        board_tasks::finish(conn, task.id, Some("its routine was deleted"), 0).await?;
        return Ok(None);
    };
    let routine = by_id(conn, run.routine_id).await?;
    let delivery = crate::automation::connections::deliver(
        conn,
        keys,
        routine.org_id,
        Some(routine.project_id),
        crate::automation::connections::Target::Routine(&routine.body.0.connections),
        crate::automation::connections::Receiver::Runner(runner),
        commands,
    )
    .await?;
    if !delivery.withheld.is_empty() {
        let cause = format!("connections left out: {}", delivery.withheld.join("; "));
        board_tasks::finish(conn, task.id, Some(&cause), 0).await?;
        ended(conn, &run, "failed", Some(&cause), 0).await?;
        return Ok(None);
    }
    sqlx::query("UPDATE routine_runs SET status = 'running', started_at = now() WHERE id = $1")
        .bind(run.id)
        .execute(conn)
        .await?;
    Ok(Some(delivery))
}

async fn ended(
    conn: &mut PgConnection,
    run: &RunRow,
    status: &str,
    cause: Option<&str>,
    cost: i64,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE routine_runs SET status = $2, cause = $3, cost_usd_micros = $4, \
           finished_at = now() WHERE id = $1",
    )
    .bind(run.id)
    .bind(status)
    .bind(cause)
    .bind(cost.max(0))
    .execute(conn)
    .await?;
    Ok(())
}

/// Task `task_id` finished on its runner: its run, if it is a routine's, ends with it. A run
/// whose task is done but sent no report failed.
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
        "done" if run.reported_at.is_some() => ended(conn, &run, "done", None, cost).await,
        "done" => ended(conn, &run, "failed", Some("the run sent no report"), cost).await,
        _ => ended(conn, &run, "failed", cause.as_deref(), cost).await,
    }
}

/// End the runs whose task ended without its runner: a lease lost too often, or no runner
/// took it in time.
pub async fn settle(conn: &mut PgConnection) -> AppResult<()> {
    sqlx::query(
        "UPDATE routine_runs r SET \
           status = CASE WHEN t.status = 'expired' THEN 'expired' ELSE 'failed' END, \
           cause = coalesce(t.cause, 'its task ended'), cost_usd_micros = t.cost_usd_micros, \
           finished_at = coalesce(t.finished_at, now()) \
         FROM board_tasks t WHERE t.id = r.task_id AND r.status IN ('queued', 'running') \
           AND t.status IN ('failed', 'expired')",
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// The report

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
            Severity::Critical => "critical",
        }
    }
}

/// docs/api.md `RoutineReport`: what a run answers.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub summary: String,
    #[serde(default)]
    pub report: String,
    #[serde(default)]
    pub findings: Vec<FindingIn>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingIn {
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub severity: Severity,
    /// A known finding (from the run's payload) this one is again.
    #[serde(default)]
    pub same_as: Option<Uuid>,
}

impl Report {
    /// Every problem with it, at once.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.summary.trim().is_empty() {
            out.push("summary is empty".to_owned());
        } else if self.summary.chars().count() > SUMMARY_MAX {
            out.push(format!("summary is longer than {SUMMARY_MAX} characters"));
        }
        if self.report.chars().count() > REPORT_MAX {
            out.push(format!("report is longer than {REPORT_MAX} characters"));
        }
        if self.findings.len() > MAX_FINDINGS {
            out.push(format!(
                "{} findings, more than {MAX_FINDINGS}",
                self.findings.len()
            ));
        }
        for (n, f) in self.findings.iter().enumerate() {
            if f.title.trim().is_empty() {
                out.push(format!("finding {}: title is empty", n + 1));
            } else if f.title.chars().count() > TITLE_MAX {
                out.push(format!(
                    "finding {}: title is longer than {TITLE_MAX} characters",
                    n + 1
                ));
            }
            if f.body.chars().count() > BODY_MAX {
                out.push(format!(
                    "finding {}: body is longer than {BODY_MAX} characters",
                    n + 1
                ));
            }
        }
        out
    }
}

/// Record the report of routine task `task`, once: its summary and report on the run, each
/// finding a proposal, or a repeat of the known finding it names. How many it proposed.
pub async fn report(
    conn: &mut PgConnection,
    task: &board_tasks::TaskRow,
    report: &Report,
) -> AppResult<usize> {
    if task.kind != Kind::Routine.as_str() {
        return Err(AppError::conflict("this task takes no report"));
    }
    let problems = report.problems();
    if !problems.is_empty() {
        return Err(AppError::invalid("the report is refused", problems));
    }
    let run = run_of_task(conn, task.id)
        .await?
        .ok_or_else(|| AppError::not_found("its routine was deleted"))?;
    if run.reported_at.is_some() {
        return Err(AppError::conflict("the run has reported already"));
    }
    sqlx::query(
        "UPDATE routine_runs SET summary = $2, report = $3, reported_at = now() WHERE id = $1",
    )
    .bind(run.id)
    .bind(report.summary.trim())
    .bind(report.report.trim())
    .execute(&mut *conn)
    .await?;
    let mut proposed = 0;
    for f in &report.findings {
        let first = match f.same_as {
            Some(id) => first_of(conn, run.routine_id, id).await?,
            None => None,
        };
        // Seen again: a repeat, unless the first one's item was closed (it came back).
        let status = match &first {
            Some((_, _, closed)) if !closed => "repeat",
            _ => "proposed",
        };
        if let Some((first_id, _, false)) = &first {
            sqlx::query(
                "UPDATE routine_findings SET seen = seen + 1, last_seen_at = now() WHERE id = $1",
            )
            .bind(first_id)
            .execute(&mut *conn)
            .await?;
        }
        sqlx::query(
            "INSERT INTO routine_findings (id, run_id, routine_id, org_id, title, body, severity, \
               status, repeat_of) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(Uuid::new_v4())
        .bind(run.id)
        .bind(run.routine_id)
        .bind(run.org_id)
        .bind(f.title.trim())
        .bind(f.body.trim())
        .bind(f.severity.as_str())
        .bind(status)
        .bind(first.map(|(id, _, _)| id))
        .execute(&mut *conn)
        .await?;
        if status == "proposed" {
            proposed += 1;
        }
    }
    Ok(proposed)
}

/// The first finding of a problem `id` names, if it is routine `routine_id`'s: its id, status,
/// and whether its item is closed (only a filed or added finding has one).
async fn first_of(
    conn: &mut PgConnection,
    routine_id: Uuid,
    id: Uuid,
) -> AppResult<Option<(Uuid, String, bool)>> {
    Ok(sqlx::query_as(
        "SELECT f.id, f.status, coalesce(i.state = 'close', false) FROM routine_findings f \
         LEFT JOIN items i ON i.id = f.item_id \
         WHERE f.routine_id = $1 AND f.id = (SELECT coalesce(repeat_of, id) FROM routine_findings \
           WHERE id = $2 AND routine_id = $1)",
    )
    .bind(routine_id)
    .bind(id)
    .fetch_optional(conn)
    .await?)
}

// ---------------------------------------------------------------------------------------
// Findings: staff decide

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FindingRow {
    pub id: Uuid,
    pub run_id: Uuid,
    pub routine_id: Uuid,
    pub org_id: Uuid,
    pub title: String,
    pub body: String,
    pub severity: String,
    pub status: String,
    pub repeat_of: Option<Uuid>,
    pub seen: i32,
    pub last_seen_at: DateTime<Utc>,
    pub item_id: Option<Uuid>,
    pub matches: Option<Json<Vec<Match>>>,
    pub decided_by: Option<Uuid>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

pub const FINDING_COLUMNS: &str = "id, run_id, routine_id, org_id, title, body, severity, status, \
    repeat_of, seen, last_seen_at, item_id, matches, decided_by, decided_at, created_at";

/// An item of the org like a finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Match {
    pub key: String,
    pub title: String,
    pub state: Option<String>,
    pub outcome: Option<String>,
    pub similarity: Option<f64>,
}

/// Finding `id` and staff's access to its org; hidden from anyone else (404).
pub async fn finding_for_staff(
    conn: &mut PgConnection,
    user: &db::UserRow,
    id: Uuid,
) -> AppResult<(Access, FindingRow)> {
    let missing = || AppError::not_found("finding not found");
    let row: FindingRow = sqlx::query_as(&format!(
        "SELECT {FINDING_COLUMNS} FROM routine_findings WHERE id = $1 FOR UPDATE"
    ))
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(missing)?;
    let org = db::org_by_id(conn, row.org_id).await?;
    let access = db::access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        return Err(missing());
    }
    Ok((access, row))
}

fn proposed(finding: &FindingRow) -> AppResult<()> {
    if finding.status == "proposed" {
        Ok(())
    } else {
        Err(AppError::conflict(format!(
            "the finding is {} already",
            finding.status
        )))
    }
}

async fn decided(
    conn: &mut PgConnection,
    finding: &FindingRow,
    status: &str,
    item_id: Option<Uuid>,
    user_id: Uuid,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE routine_findings SET status = $2, item_id = $3, decided_by = $4, \
           decided_at = now() WHERE id = $1",
    )
    .bind(finding.id)
    .bind(status)
    .bind(item_id)
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// The line under a finding's body that says where it comes from.
async fn provenance(conn: &mut PgConnection, finding: &FindingRow) -> AppResult<String> {
    let routine = by_id(conn, finding.routine_id).await?;
    Ok(format!(
        "Found by the routine {} ({}) on {}, severity {}.",
        routine.body.title,
        routine.name,
        finding.created_at.format("%Y-%m-%d %H:%M UTC"),
        finding.severity
    ))
}

/// docs/api.md `FileFinding`: what staff may change when they file a finding.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileFinding {
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub item_kind: Option<ItemKind>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
}

/// File a proposed finding as an internal item, in staff's name, with the routine's labels.
pub async fn file(
    conn: &mut PgConnection,
    access: &Access,
    finding: &FindingRow,
    with: FileFinding,
) -> AppResult<ItemRow> {
    proposed(finding)?;
    let routine = by_id(conn, finding.routine_id).await?;
    let defaults = &routine.body.0.findings;
    let line = provenance(conn, finding).await?;
    let body = with.body.unwrap_or_else(|| finding.body.clone());
    let project = with
        .project
        .unwrap_or_else(|| routine.body.0.project.clone());
    let item = by_hand::file_as(
        conn,
        access,
        None,
        Some(&project),
        NewItem {
            title: with.title.unwrap_or_else(|| finding.title.clone()),
            body: format!("{}\n\n{line}", body.trim()).trim().to_owned(),
            kind: with.item_kind.unwrap_or(defaults.item_kind),
            context: BTreeMap::new(),
            files: Vec::new(),
            follows_up: None,
        },
    )
    .await?;
    if !defaults.labels.is_empty() {
        by_hand::labels_as(conn, access, &item, &defaults.labels, &[]).await?;
    }
    decided(conn, finding, "filed", Some(item.id), access.user.id).await?;
    Ok(item)
}

/// Add a proposed finding to item `key`'s conversation, in staff's name.
pub async fn attach(
    conn: &mut PgConnection,
    access: &Access,
    finding: &FindingRow,
    key: &str,
) -> AppResult<ItemRow> {
    proposed(finding)?;
    let (_, item) = by_hand::visible_item(conn, &access.user, key, true).await?;
    if item.org_id != finding.org_id {
        return Err(AppError::not_found(format!("item {key} not found")));
    }
    let line = provenance(conn, finding).await?;
    let text = format!(
        "**{}**\n\n{}\n\n{line}",
        finding.title.trim(),
        finding.body.trim()
    );
    let item_id = item.id;
    by_hand::say_as(conn, access, item.clone(), &text, &[]).await?;
    decided(conn, finding, "attached", Some(item_id), access.user.id).await?;
    Ok(item)
}

/// Dismiss a proposed finding: not a problem. A later repeat of it is proposed no more.
pub async fn dismiss(
    conn: &mut PgConnection,
    access: &Access,
    finding: &FindingRow,
) -> AppResult<()> {
    proposed(finding)?;
    decided(conn, finding, "dismissed", None, access.user.id).await
}

/// Search the org's items like each proposed finding of `ids` not searched yet, and keep what
/// was found (at most [`MATCHES`]): by meaning when the board embeds, else by words.
pub async fn fill_matches(state: &AppState, org_id: Uuid, ids: &[Uuid]) -> AppResult<()> {
    let mut conn = state.db.acquire().await?;
    let open: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT id, title, body FROM routine_findings WHERE id = ANY($1) AND org_id = $2 \
           AND status = 'proposed' AND matches IS NULL",
    )
    .bind(ids)
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    if open.is_empty() {
        return Ok(());
    }
    let settings = crate::chat::file(&mut conn, org_id)
        .await?
        .map(|f| f.search)
        .unwrap_or_default();
    drop(conn);
    for (id, title, body) in open {
        let text: String = format!("{title}\n{body}").chars().take(2_000).collect();
        // Embedded with no connection held.
        let vector = crate::triage::embeddings::query_vector(state, org_id, &text).await;
        let mut conn = state.db.acquire().await?;
        let found = crate::triage::related::search_org(
            &mut conn,
            org_id,
            None,
            &text,
            vector.as_ref().map(|(m, v)| (m.as_str(), v.as_slice())),
            settings.min_similarity,
            false,
            MATCHES,
        )
        .await?;
        let mut matches = Vec::new();
        for (item_id, similarity) in found {
            let item = db::item_by_id(&mut conn, item_id, false).await?;
            matches.push(Match {
                key: item.key,
                title: item.title,
                state: item.state,
                outcome: item.outcome,
                similarity,
            });
        }
        sqlx::query("UPDATE routine_findings SET matches = $2 WHERE id = $1")
            .bind(id)
            .bind(Json(&matches))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Views

/// docs/api.md `Routine`.
#[derive(Debug, Serialize)]
pub struct RoutineView {
    pub name: String,
    pub title: String,
    pub project: String,
    pub enabled: bool,
    pub schedule: String,
    /// The schedule in words.
    pub schedule_text: String,
    pub timezone: String,
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run: Option<RunSummary>,
    /// Its latest runs, newest first, at most [`RECENT`]: how it has been going.
    pub recent: Vec<RecentRun>,
    /// Its findings that wait for staff.
    pub proposed: i64,
    pub body: RoutineBody,
    pub updated_by: Option<String>,
    pub updated_at: DateTime<Utc>,
}

/// The runs a routine's view shows as its recent history.
const RECENT: i64 = 12;

/// docs/api.md `Routine.recent`: one run, as a mark in a routine's history.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RecentRun {
    pub id: Uuid,
    pub status: String,
    pub created_at: DateTime<Utc>,
}

/// docs/api.md `RoutineRunSummary`.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct RunSummary {
    pub id: Uuid,
    pub status: String,
    pub trigger: String,
    pub started_by: Option<String>,
    pub summary: Option<String>,
    pub cause: Option<String>,
    pub cost_usd_micros: i64,
    /// What it proposed, and saw again.
    pub proposed: i64,
    pub repeats: i64,
    pub created_at: DateTime<Utc>,
    /// When a runner took it.
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

const SUMMARY_SELECT: &str = "SELECT r.id, r.status, r.trigger, u.name AS started_by, r.summary, \
    r.cause, r.cost_usd_micros, \
    (SELECT count(*) FROM routine_findings f WHERE f.run_id = r.id AND f.status <> 'repeat') AS proposed, \
    (SELECT count(*) FROM routine_findings f WHERE f.run_id = r.id AND f.status = 'repeat') AS repeats, \
    r.created_at, r.started_at, r.finished_at FROM routine_runs r LEFT JOIN users u ON u.id = r.started_by";

/// The view of `routine`.
pub async fn view(conn: &mut PgConnection, routine: &RoutineRow) -> AppResult<RoutineView> {
    let last_run: Option<RunSummary> = sqlx::query_as(&format!(
        "{SUMMARY_SELECT} WHERE r.routine_id = $1 ORDER BY r.created_at DESC LIMIT 1"
    ))
    .bind(routine.id)
    .fetch_optional(&mut *conn)
    .await?;
    let recent: Vec<RecentRun> = sqlx::query_as(
        "SELECT id, status, created_at FROM routine_runs WHERE routine_id = $1 \
         ORDER BY created_at DESC LIMIT $2",
    )
    .bind(routine.id)
    .bind(RECENT)
    .fetch_all(&mut *conn)
    .await?;
    let proposed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM routine_findings WHERE routine_id = $1 AND status = 'proposed'",
    )
    .bind(routine.id)
    .fetch_one(&mut *conn)
    .await?;
    let updated_by: Option<String> = match routine.updated_by {
        Some(id) => {
            sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    let body = routine.body.0.clone();
    Ok(RoutineView {
        name: routine.name.clone(),
        title: body.title.clone(),
        project: body.project.clone(),
        enabled: body.enabled,
        schedule_text: describe(&body.schedule),
        schedule: body.schedule.clone(),
        timezone: body.timezone.clone(),
        next_run_at: routine.next_run_at,
        last_run,
        recent,
        proposed,
        body,
        updated_by,
        updated_at: routine.updated_at,
    })
}

/// The org's routines, by name.
pub async fn list(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<RoutineView>> {
    let rows: Vec<RoutineRow> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM routines WHERE org_id = $1 ORDER BY name"
    ))
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for row in &rows {
        out.push(view(conn, row).await?);
    }
    Ok(out)
}

/// A routine's latest runs, newest first.
pub async fn runs(conn: &mut PgConnection, routine_id: Uuid) -> AppResult<Vec<RunSummary>> {
    Ok(sqlx::query_as(&format!(
        "{SUMMARY_SELECT} WHERE r.routine_id = $1 ORDER BY r.created_at DESC LIMIT $2"
    ))
    .bind(routine_id)
    .bind(RUNS_LISTED)
    .fetch_all(conn)
    .await?)
}

/// docs/api.md `RoutineFinding`.
#[derive(Debug, Serialize)]
pub struct FindingView {
    pub id: Uuid,
    pub run_id: Uuid,
    pub routine: String,
    pub routine_title: String,
    pub title: String,
    pub body: String,
    pub severity: String,
    pub status: String,
    pub repeat_of: Option<Uuid>,
    pub seen: i32,
    pub last_seen_at: DateTime<Utc>,
    pub item: Option<Match>,
    pub matches: Vec<Match>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// The views of `rows`, in their order.
pub async fn finding_views(
    conn: &mut PgConnection,
    rows: Vec<FindingRow>,
) -> AppResult<Vec<FindingView>> {
    let mut names: BTreeMap<Uuid, (String, String)> = BTreeMap::new();
    let mut out = Vec::new();
    for row in rows {
        if let std::collections::btree_map::Entry::Vacant(e) = names.entry(row.routine_id) {
            let r = by_id(conn, row.routine_id).await?;
            e.insert((r.name, r.body.0.title));
        }
        let (routine, routine_title) = names[&row.routine_id].clone();
        let item = match row.item_id {
            Some(id) => {
                let i = db::item_by_id(conn, id, false).await?;
                Some(Match {
                    key: i.key,
                    title: i.title,
                    state: i.state,
                    outcome: i.outcome,
                    similarity: None,
                })
            }
            None => None,
        };
        let decided_by: Option<String> = match row.decided_by {
            Some(id) => {
                sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                    .bind(id)
                    .fetch_optional(&mut *conn)
                    .await?
            }
            None => None,
        };
        out.push(FindingView {
            id: row.id,
            run_id: row.run_id,
            routine,
            routine_title,
            title: row.title,
            body: row.body,
            severity: row.severity,
            status: row.status,
            repeat_of: row.repeat_of,
            seen: row.seen,
            last_seen_at: row.last_seen_at,
            item,
            matches: row.matches.map(|m| m.0).unwrap_or_default(),
            decided_by,
            decided_at: row.decided_at,
            created_at: row.created_at,
        });
    }
    Ok(out)
}

/// The findings of `run_id`, in the order they were reported.
pub async fn run_findings(conn: &mut PgConnection, run_id: Uuid) -> AppResult<Vec<FindingRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {FINDING_COLUMNS} FROM routine_findings WHERE run_id = $1 ORDER BY created_at, id"
    ))
    .bind(run_id)
    .fetch_all(conn)
    .await?)
}

/// The org's findings with `status` (all when none), newest first, at most 200.
pub async fn org_findings(
    conn: &mut PgConnection,
    org_id: Uuid,
    status: Option<&str>,
) -> AppResult<Vec<FindingRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {FINDING_COLUMNS} FROM routine_findings WHERE org_id = $1 \
           AND ($2::text IS NULL OR status = $2) ORDER BY created_at DESC, id LIMIT 200"
    ))
    .bind(org_id)
    .bind(status)
    .fetch_all(conn)
    .await?)
}

/// docs/api.md `RoutineRun`.
#[derive(Debug, Serialize)]
pub struct RunView {
    pub id: Uuid,
    pub org: String,
    pub routine: String,
    pub routine_title: String,
    pub status: String,
    pub trigger: String,
    pub started_by: Option<String>,
    pub summary: Option<String>,
    pub report: Option<String>,
    pub cause: Option<String>,
    pub cost_usd_micros: i64,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub reported_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub findings: Vec<FindingView>,
}

/// Run `id` and staff's access to its org; hidden from anyone else (404).
pub async fn run_for_staff(
    conn: &mut PgConnection,
    user: &db::UserRow,
    id: Uuid,
) -> AppResult<(Access, RunRow)> {
    let missing = || AppError::not_found("run not found");
    let run: RunRow = sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS} FROM routine_runs WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(missing)?;
    let org = db::org_by_id(conn, run.org_id).await?;
    let access = db::access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        return Err(missing());
    }
    Ok((access, run))
}

pub async fn run_view(conn: &mut PgConnection, access: &Access, run: RunRow) -> AppResult<RunView> {
    let routine = by_id(conn, run.routine_id).await?;
    let started_by: Option<String> = match run.started_by {
        Some(id) => {
            sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    let findings = run_findings(conn, run.id).await?;
    let findings = finding_views(conn, findings).await?;
    Ok(RunView {
        id: run.id,
        org: access.org.key.clone(),
        routine: routine.name,
        routine_title: routine.body.0.title,
        status: run.status,
        trigger: run.trigger,
        started_by,
        summary: run.summary,
        report: run.report,
        cause: run.cause,
        cost_usd_micros: run.cost_usd_micros,
        created_at: run.created_at,
        started_at: run.started_at,
        reported_at: run.reported_at,
        finished_at: run.finished_at,
        findings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as _;

    fn body() -> RoutineBody {
        serde_json::from_value(json!({
            "title": "Production errors",
            "project": "api",
            "instructions": "Read the error logs.",
            "schedule": "0 7 * * 1-5",
            "timezone": "Europe/Berlin",
            "max_usd_micros": 2_000_000,
            "connections": [{ "connection": "grafana" },
                            { "connection": "sentry", "tools": ["list_issues"] }]
        }))
        .unwrap()
    }

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 5, 12, 0, 0).unwrap()
    }

    #[test]
    fn a_body_reads_with_its_defaults() {
        let b = body();
        assert!(b.problems(now()).is_empty(), "{:?}", b.problems(now()));
        assert!(b.enabled);
        assert_eq!(b.model, "claude-sonnet-5-5");
        assert_eq!(b.effort, Effort::Medium);
        assert_eq!(b.findings.item_kind, ItemKind::Bug);
        assert_eq!(b.connections[1].tools, ["list_issues"]);
        let unknown = serde_json::from_value::<RoutineBody>(json!({
            "title": "t", "project": "p", "instructions": "i", "schedule": "0 7 * * *",
            "max_usd_micros": 1, "connections": [], "servers": {}
        }));
        assert!(
            unknown.is_err(),
            "servers is an earlier draft, now connections"
        );
    }

    #[test]
    fn the_schedule_runs_next_in_its_time_zone() {
        // Thursday 12:00 UTC is 13:00 in Berlin: the next weekday 07:00 there is Friday's,
        // 06:00 UTC.
        assert_eq!(
            next_after("0 7 * * 1-5", "Europe/Berlin", now()),
            Some(Utc.with_ymd_and_hms(2026, 11, 6, 6, 0, 0).unwrap())
        );
        assert_eq!(
            next_after(
                "0 7 * * 1-5",
                "Europe/Berlin",
                now() + chrono::Duration::milliseconds(558)
            ),
            Some(Utc.with_ymd_and_hms(2026, 11, 6, 6, 0, 0).unwrap()),
            "on the minute"
        );
        assert_eq!(next_after("0 7 * * 1-5", "Mars/Olympus", now()), None);
        assert_eq!(next_after("0 0 7 * * 1-5", "UTC", now()), None);
        assert_eq!(
            describe("0 7 * * 1-5"),
            "At 07:00, on Monday, Tuesday, Wednesday, Thursday, and Friday."
        );
        assert_eq!(describe("nope"), "");
    }

    #[test]
    fn every_problem_is_named_at_once() {
        let mut b = body();
        b.title = " ".to_owned();
        b.project = String::new();
        b.schedule = "*/5 * * * *".to_owned();
        b.timezone = "Mars/Olympus".to_owned();
        b.max_usd_micros = 0;
        b.max_turns = 0;
        b.connections.push(RoutineConnection {
            connection: "grafana".to_owned(),
            tools: vec!["a b".to_owned(), "mcp__grafana__query_loki_logs".to_owned()],
        });
        b.findings.labels = vec![" ".to_owned()];
        assert_eq!(
            b.problems(now()),
            vec![
                "title is empty".to_owned(),
                "project is empty: name the project its findings are filed in".to_owned(),
                "timezone \"Mars/Olympus\" is not an IANA time zone".to_owned(),
                "max_usd_micros is 0: a run no one watches needs a ceiling above 0".to_owned(),
                "max_turns 0 is not 1 to 200".to_owned(),
                "connection grafana is named twice".to_owned(),
                "connection grafana: \"a b\" is not a tool's name".to_owned(),
                "connection grafana: \"mcp__grafana__query_loki_logs\" is Claude Code's name of \
                 the tool: write the server's, \"query_loki_logs\""
                    .to_owned(),
                "findings.labels: a label is empty".to_owned(),
            ]
        );
        b.connections.clear();
        assert!(
            b.problems(now()).contains(
                &"connections is empty: a routine reaches what it checks through connections"
                    .to_owned()
            )
        );
    }

    #[test]
    fn runs_are_at_least_a_quarter_hour_apart() {
        let mut b = body();
        b.schedule = "0,10 * * * *".to_owned();
        assert_eq!(
            b.problems(now()),
            vec![
                "schedule \"0,10 * * * *\" runs at 13:00 and again at 13:10: runs are at least \
                 15 minutes apart"
            ]
        );
        b.schedule = "*/15 * * * *".to_owned();
        assert!(b.problems(now()).is_empty());
        b.schedule = "0 7 * *".to_owned();
        assert_eq!(
            b.problems(now()),
            vec!["schedule \"0 7 * *\" is not five cron fields (minute hour day month weekday)"]
        );
    }

    #[test]
    fn names_and_tools() {
        assert!(name_problems("prod-errors").is_empty());
        assert_eq!(name_problems("Prod errors").len(), 1);
        assert_eq!(name_problems("").len(), 1);
        let report = Report {
            summary: String::new(),
            report: String::new(),
            findings: vec![FindingIn {
                title: "x".repeat(TITLE_MAX + 1),
                body: String::new(),
                severity: Severity::High,
                same_as: None,
            }],
        };
        assert_eq!(
            report.problems(),
            vec![
                "summary is empty".to_owned(),
                format!("finding 1: title is longer than {TITLE_MAX} characters"),
            ]
        );
    }
}
