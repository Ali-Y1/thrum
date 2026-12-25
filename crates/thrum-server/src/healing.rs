//! Failed runs heal themselves.
//!
//! - **A runner's health**: a runner that cannot work says so (`PUT /runner/health`, [`report`]);
//!   the board leases it nothing until it says it can again, and staff see it
//!   ([`attention`]) with what fixes it ([`fix`]).
//! - **The runner's trouble**: an `error` artifact with an infrastructure cause queues its
//!   station again at once, at most [`MAX_REQUEUES`] times since the item entered its column or
//!   a person ran the station ([`after_error`]).
//! - **A budget stop**: the first runs the station again with half as much again of what stopped
//!   it, at most twice the step's own, continuing the stopped run; a second asks staff
//!   ([`BUDGET_DECISION`], [`budget_answered`]).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use thrum_lifecycle::{Budget, State, StationKind, StationStep};
use thrum_protocol::{Artifact, Cause, Decision, DecisionOption, Job};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::board::parts;
use crate::db::{self, ItemRow, JobRow, OrgRow, RUNNER_COLUMNS, RunnerRow, from_text};
use crate::error::{AppError, AppResult};
use crate::vault::{self, By};

/// How many times the board queues a station again for its runner's trouble, between a
/// column's start (or a person's run of the station) and staff.
pub const MAX_REQUEUES: i64 = 3;

/// The key of the board's decision after a second budget stop.
pub const BUDGET_DECISION: &str = "raise-budget";

/// A runner seen this recently is online: it long-polls every 25 seconds, and its jobs'
/// heartbeats count.
pub const ONLINE_SECONDS: i64 = 60;

/// The longest detail of a runner's report the board keeps.
const DETAIL_CHARS: usize = 500;

// ---------------------------------------------------------------------------------------
// A runner's health

/// What a runner reports (`PUT /runner/health`): a cause when it cannot work, `null` when it
/// can.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthReport {
    pub cause: Option<Cause>,
    #[serde(default)]
    pub detail: Option<String>,
    /// Since when it cannot work, as the runner saw it.
    #[serde(default)]
    pub since: Option<DateTime<Utc>>,
    /// When it checks itself again.
    #[serde(default)]
    pub next_check_at: Option<DateTime<Utc>>,
}

/// Keep what `runner` reports; the org's events say when it stopped and started working, and
/// its boards refresh.
pub async fn report(
    conn: &mut PgConnection,
    runner: &RunnerRow,
    body: &HealthReport,
) -> AppResult<RunnerRow> {
    if body.cause.is_some_and(|c| !c.is_infrastructure()) {
        return Err(AppError::invalid(
            "a runner reports an infrastructure cause (agent_sign_in, disk_full, \
             repository_access, model_provider), or null",
            Vec::new(),
        ));
    }
    let detail = body
        .detail
        .as_deref()
        .map(|d| d.trim().chars().take(DETAIL_CHARS).collect::<String>())
        .filter(|d| !d.is_empty());
    let before: Option<String> =
        sqlx::query_scalar("SELECT health_cause FROM runners WHERE id = $1 FOR UPDATE")
            .bind(runner.id)
            .fetch_one(&mut *conn)
            .await?;
    let cause = body.cause.map(Cause::as_str);
    let sql = format!(
        "UPDATE runners SET health_cause = $2, health_detail = $3, \
           health_since = CASE WHEN $2::text IS NULL THEN NULL \
                               WHEN health_cause IS DISTINCT FROM $2 THEN coalesce($4, now()) \
                               ELSE health_since END, \
           health_checked_at = now(), health_next_check_at = $5, last_seen_at = now() \
         WHERE id = $1 RETURNING {RUNNER_COLUMNS}"
    );
    let row: RunnerRow = sqlx::query_as(&sql)
        .bind(runner.id)
        .bind(cause)
        .bind(detail.as_deref().filter(|_| cause.is_some()))
        .bind(body.since.filter(|t| *t <= Utc::now()))
        .bind(body.next_check_at.filter(|_| cause.is_some()))
        .fetch_one(&mut *conn)
        .await?;
    if before.as_deref() != cause {
        let (kind, data) = match cause {
            Some(c) => (
                "runner_unhealthy",
                json!({ "runner": runner.name, "runner_id": runner.id, "cause": c,
                        "detail": detail }),
            ),
            None => (
                "runner_recovered",
                json!({ "runner": runner.name, "runner_id": runner.id, "cause": before }),
            ),
        };
        vault::org_event(conn, runner.org_id, kind, By::Board, data).await?;
        tracing::info!(runner = %runner.name, ?cause, "a runner's health changed");
    }
    // Every board of the org looks again.
    sqlx::query("SELECT pg_notify('thrum_org', $1)")
        .bind(runner.org_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(row)
}

/// A runner's health as staff see it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HealthView {
    pub cause: Cause,
    pub detail: Option<String>,
    pub since: Option<DateTime<Utc>>,
    /// When it last told the board.
    pub checked_at: Option<DateTime<Utc>>,
    pub next_check_at: Option<DateTime<Utc>>,
    /// What fixes it, for staff.
    pub fix: String,
}

/// What `runner` reported, when it cannot work.
pub fn health_of(runner: &RunnerRow) -> Option<HealthView> {
    let cause: Cause = runner.health_cause.as_deref()?.parse().ok()?;
    Some(HealthView {
        cause,
        detail: runner.health_detail.clone(),
        since: runner.health_since,
        checked_at: runner.health_checked_at,
        next_check_at: runner.health_next_check_at,
        fix: fix(cause, &runner.name, runner.health_next_check_at),
    })
}

/// Whether `runner` was seen in the last [`ONLINE_SECONDS`].
pub fn online(runner: &RunnerRow, now: DateTime<Utc>) -> bool {
    runner
        .last_seen_at
        .is_some_and(|t| t > now - chrono::Duration::seconds(ONLINE_SECONDS))
}

/// What fixes `cause` on runner `name`, in a sentence for staff.
pub fn fix(cause: Cause, name: &str, next: Option<DateTime<Utc>>) -> String {
    let resumes = match next {
        Some(t) => format!(
            "it checks itself again at {} UTC and resumes by itself",
            t.format("%H:%M")
        ),
        None => "it resumes by itself".to_owned(),
    };
    match cause {
        Cause::AgentSignIn => format!(
            "Sign Claude Code in again on runner {name}: `claude auth login` as the runner's \
             user; {resumes}."
        ),
        Cause::DiskFull => format!(
            "Free disk space on runner {name} (its work directory and the home directory, where \
             Claude Code keeps its transcripts); {resumes}."
        ),
        Cause::RepositoryAccess => format!(
            "Give runner {name} its repository access again (its git credentials or \
             THRUM_GITHUB_TOKEN); {resumes}."
        ),
        Cause::ModelProvider => format!(
            "Nothing to do unless it lasts: the model provider is overloaded or limits this \
             account on runner {name}; {resumes}."
        ),
        // A runner never reports a budget or a wait; read as nothing to fix.
        Cause::TimeBudget | Cause::DollarBudget | Cause::NotDeployed => {
            format!("Runner {name}: {resumes}.")
        }
    }
}

/// Why a queued job waits with no runner that may take it now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// A runner with its labels cannot work.
    Unhealthy,
    /// Staff paused every runner with its labels.
    Paused,
    /// No runner with its labels was seen in the last minute.
    Offline,
    /// No runner of the org carries its labels.
    NoRunner,
}

/// A queued job that no healthy runner may take now.
#[derive(Debug, Clone, Serialize)]
pub struct Stranded {
    pub item: ItemRef,
    pub station: StationKind,
    pub queued_at: DateTime<Utc>,
    pub labels: Vec<String>,
    pub why: Why,
    /// The runners that carry its labels, by name.
    pub runners: Vec<String>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ItemRef {
    pub key: String,
    pub title: String,
}

/// Why `labels` find no runner among `runners` that may take a job now; `None` when one may.
pub fn why_stranded(labels: &[String], runners: &[RunnerRow], now: DateTime<Utc>) -> Option<Why> {
    let want: BTreeSet<&String> = labels.iter().collect();
    let able: Vec<&RunnerRow> = runners
        .iter()
        .filter(|r| want.iter().all(|l| r.labels.contains(l)))
        .collect();
    if able.is_empty() {
        return Some(Why::NoRunner);
    }
    if able
        .iter()
        .any(|r| !r.paused && r.health_cause.is_none() && online(r, now))
    {
        return None;
    }
    Some(if able.iter().any(|r| r.health_cause.is_some()) {
        Why::Unhealthy
    } else if able.iter().all(|r| r.paused) {
        Why::Paused
    } else {
        Why::Offline
    })
}

/// The org's runners, by name.
pub async fn runners_of(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<RunnerRow>> {
    let sql = format!("SELECT {RUNNER_COLUMNS} FROM runners WHERE org_id = $1 ORDER BY name");
    Ok(sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await?)
}

/// The most stranded jobs [`stranded`] lists.
const STRANDED_LIMIT: usize = 50;

/// The org's queued jobs that no online, healthy, unpaused runner with their labels may take,
/// oldest first. A job that waits for its item's sort, or that a GitHub Actions run takes
/// (`github`), is left out; so is every job of an org without a device runner: its stations
/// run in people's sessions.
pub async fn stranded(
    conn: &mut PgConnection,
    org_id: Uuid,
    runners: &[RunnerRow],
) -> AppResult<Vec<Stranded>> {
    if !runners.iter().any(|r| r.kind == "device") {
        return Ok(Vec::new());
    }
    #[derive(sqlx::FromRow)]
    struct Row {
        station: String,
        created_at: DateTime<Utc>,
        runner_labels: Vec<String>,
        key: String,
        title: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT j.station, j.created_at, j.runner_labels, i.key, i.title FROM jobs j \
         JOIN items i ON i.id = j.item_id \
         WHERE j.org_id = $1 AND j.status = 'queued' \
           AND (j.sort_hold_until IS NULL OR j.sort_hold_until < now()) \
           AND NOT ('github' = ANY (j.runner_labels)) \
         ORDER BY j.created_at, j.id",
    )
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    let now = Utc::now();
    let mut out = Vec::new();
    for r in rows {
        let Some(why) = why_stranded(&r.runner_labels, runners, now) else {
            continue;
        };
        let names = runners
            .iter()
            .filter(|x| r.runner_labels.iter().all(|l| x.labels.contains(l)))
            .map(|x| x.name.clone())
            .collect();
        out.push(Stranded {
            item: ItemRef {
                key: r.key,
                title: r.title,
            },
            station: from_text(&r.station)?,
            queued_at: r.created_at,
            labels: r.runner_labels,
            why,
            runners: names,
        });
        if out.len() >= STRANDED_LIMIT {
            break;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// After an error

/// An accepted `error` artifact: queue its station again when its runner's trouble ended it,
/// run it once more with a larger budget when its budget did.
pub async fn after_error(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    job_row: &JobRow,
    artifact: &Artifact,
) -> AppResult<()> {
    let Some(cause) = artifact.cause else {
        return Ok(());
    };
    if cause.is_waiting() {
        Ok(())
    } else if cause.is_infrastructure() {
        requeue(conn, org, item, job_row, artifact, cause).await
    } else {
        budget_stop(conn, org, item, job_row, artifact, cause).await
    }
}

/// Where `job`'s station may run again on `item` now: its place and step, when the item still
/// stands in the job's column, the station runs on it there and nothing of it is open.
pub(crate) async fn runs_again(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    job: &Job,
) -> AppResult<Option<(usize, StationStep)>> {
    let station = job.station.kind;
    let column: State = item.column()?;
    if column != job.column {
        return Ok(None);
    }
    let Some((place, step)) = org.workflow.step(column, station) else {
        return Ok(None);
    };
    let split = parts::has_parts(conn, item.id).await?;
    if !parts::station_runs(item, split, station) {
        return Ok(None);
    }
    if station == StationKind::Build && parts::held_by(conn, item.id).await?.is_some() {
        return Ok(None);
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND station = $2 \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .bind(station.as_str())
    .fetch_one(&mut *conn)
    .await?;
    Ok((!open).then(|| (place, step.clone())))
}

/// How many times the board queued `station` again for its runner's trouble since the item
/// entered its column, its column started again, or a person ran the station.
async fn requeues_since(
    conn: &mut PgConnection,
    item_id: Uuid,
    station: StationKind,
) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM events WHERE item_id = $1 AND kind = 'requeued' \
           AND data ->> 'station' = $2 \
           AND id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 \
                     AND (kind IN ('filed', 'moved', 'restarted') \
                          OR (kind = 'sent_back' AND data ->> 'station' = $2)))",
    )
    .bind(item_id)
    .bind(station.as_str())
    .fetch_one(conn)
    .await?)
}

/// The runner's trouble ended the run: the same station again at once, with the same feedback,
/// budget and continuation, for a healthy runner; at most [`MAX_REQUEUES`] times.
async fn requeue(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    job_row: &JobRow,
    artifact: &Artifact,
    cause: Cause,
) -> AppResult<()> {
    let job = &job_row.payload.0;
    let station = job.station.kind;
    let Some((place, step)) = runs_again(conn, org, item, job).await? else {
        return Ok(());
    };
    let times = requeues_since(conn, item.id, station).await?;
    if times >= MAX_REQUEUES {
        return engine::system_event(
            conn,
            item.id,
            "requeue_stopped",
            json!({ "station": station, "cause": cause, "artifact_id": artifact.id,
                    "times": times }),
        )
        .await;
    }
    let queued = engine::queue_job_with(
        conn,
        org,
        item.id,
        job.column,
        place,
        &step,
        job.feedback.as_deref(),
        engine::Queue {
            budget: Some(job.budget),
            continues: job.continues,
            not_before: None,
        },
    )
    .await?;
    if let Some(id) = queued {
        engine::system_event(
            conn,
            item.id,
            "requeued",
            json!({ "station": station, "cause": cause, "job_id": id,
                    "artifact_id": artifact.id, "attempt": times + 1, "of": MAX_REQUEUES }),
        )
        .await?;
    }
    Ok(())
}

/// Half as much again of `amount`, in integers, and never the same.
pub fn raised(amount: u64) -> u64 {
    amount.saturating_add((amount / 2).max(1))
}

/// The budget `budget` with `cause`'s dimension set to `to`.
fn with(budget: Budget, cause: Cause, to: u64) -> Budget {
    let mut b = budget;
    match cause {
        Cause::DollarBudget => b.usd_micros = to,
        _ => b.seconds = to,
    }
    b
}

/// What stopped a run, in its dimension: (what it had, the step's own).
fn dimension(job: &Budget, step: &Budget, cause: Cause) -> (u64, u64) {
    match cause {
        Cause::DollarBudget => (job.usd_micros, step.usd_micros),
        _ => (job.seconds, step.seconds),
    }
}

/// An amount of `cause`'s dimension as people read it: `5400 s`, `$4.50`.
pub fn amount(cause: Cause, value: u64) -> String {
    match cause {
        Cause::DollarBudget => {
            format!("${}.{:02}", value / 1_000_000, (value % 1_000_000) / 10_000)
        }
        _ => format!("{value} s"),
    }
}

/// The run stopped at its budget: the first time, the station runs again with half as much
/// again (at most twice the step's own) and continues the stopped run; after that, staff are
/// asked.
async fn budget_stop(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    job_row: &JobRow,
    artifact: &Artifact,
    cause: Cause,
) -> AppResult<()> {
    let job = &job_row.payload.0;
    let station = job.station.kind;
    let Some((place, step)) = runs_again(conn, org, item, job).await? else {
        return Ok(());
    };
    let (from, set) = dimension(&job.budget, &step.budget, cause);
    let ceiling = set.saturating_mul(2);
    if job.continues.is_none() && from < ceiling && set > 0 {
        let to = raised(from).min(ceiling);
        let queued = engine::queue_job_with(
            conn,
            org,
            item.id,
            job.column,
            place,
            &step,
            job.feedback.as_deref(),
            engine::Queue {
                budget: Some(with(job.budget, cause, to)),
                continues: Some(artifact.id),
                not_before: None,
            },
        )
        .await?;
        if let Some(id) = queued {
            engine::system_event(
                conn,
                item.id,
                "budget_raised",
                json!({ "station": station, "cause": cause, "from": from, "to": to,
                        "artifact_id": artifact.id, "job_id": id, "by": "board" }),
            )
            .await?;
        }
        return Ok(());
    }
    // A second stop: staff choose.
    let offer = raised(from);
    let what = match cause {
        Cause::DollarBudget => "dollar budget",
        _ => "time budget",
    };
    let decision = Decision {
        id: BUDGET_DECISION.to_owned(),
        question: format!(
            "The {station} stopped at its {what} again ({}): raise it and run it again?",
            amount(cause, from)
        ),
        why: Some(format!(
            "The board runs a station once more by itself after a budget stop, with at most \
             twice the step's {}; this run had {} and stopped too.",
            amount(cause, set),
            amount(cause, from)
        )),
        options: vec![
            DecisionOption {
                label: format!("Raise to {} and run again", amount(cause, offer)),
                effect: Some(format!(
                    "The {station} runs again from what this run had done, with {}.",
                    amount(cause, offer)
                )),
                recommended: true,
            },
            DecisionOption {
                label: "Leave it".to_owned(),
                effect: Some(
                    "Nothing runs; the item stays held for you to skip, send back or run again."
                        .to_owned(),
                ),
                recommended: false,
            },
        ],
        other: false,
        answered: None,
    };
    crate::board::decisions::ask(conn, item.id, artifact.id, station, &decision, false, None).await
}

/// Whether the decision `key` on artifact `artifact_id` is the board's after a budget stop: an
/// error artifact asks no decision of its own.
pub async fn is_budget_decision(
    conn: &mut PgConnection,
    key: &str,
    artifact_id: Uuid,
) -> AppResult<bool> {
    if key != BUDGET_DECISION {
        return Ok(false);
    }
    let verdict: Option<String> = sqlx::query_scalar("SELECT verdict FROM artifacts WHERE id = $1")
        .bind(artifact_id)
        .fetch_optional(conn)
        .await?;
    Ok(verdict.as_deref() == Some("error"))
}

/// Staff answered the budget decision on `artifact_id`: option 0 runs the station again with
/// half as much again of what stopped it, continuing that run (a person's raise, no ceiling);
/// anything else changes nothing.
pub async fn budget_answered(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    artifact_id: Uuid,
    choice: Option<i32>,
    actor: Actor,
) -> AppResult<()> {
    if choice != Some(0) {
        return Ok(());
    }
    let row: Option<(sqlx::types::Json<Artifact>, sqlx::types::Json<Job>)> = sqlx::query_as(
        "SELECT a.payload, j.payload FROM artifacts a JOIN jobs j ON j.id = a.job_id \
         WHERE a.id = $1",
    )
    .bind(artifact_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((artifact, job)) = row else {
        return Ok(());
    };
    let (artifact, job) = (artifact.0, job.0);
    let Some(cause) = artifact.cause.filter(|c| c.is_budget()) else {
        return Ok(());
    };
    let item = db::item_by_id(conn, item.id, false).await?;
    let Some((place, step)) = runs_again(conn, org, &item, &job).await? else {
        return Ok(());
    };
    let (from, _) = dimension(&job.budget, &step.budget, cause);
    let to = raised(from);
    let queued = engine::queue_job_with(
        conn,
        org,
        item.id,
        job.column,
        place,
        &step,
        job.feedback.as_deref(),
        engine::Queue {
            budget: Some(with(job.budget, cause, to)),
            continues: Some(artifact_id),
            not_before: None,
        },
    )
    .await?;
    if let Some(id) = queued {
        engine::event(
            conn,
            item.id,
            "budget_raised",
            actor,
            json!({ "station": job.station.kind, "cause": cause, "from": from, "to": to,
                    "artifact_id": artifact_id, "job_id": id, "by": "staff" }),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner(
        name: &str,
        labels: &[&str],
        paused: bool,
        cause: Option<&str>,
        seen: i64,
    ) -> RunnerRow {
        RunnerRow {
            id: Uuid::new_v4(),
            org_id: Uuid::nil(),
            name: name.to_owned(),
            kind: "device".to_owned(),
            labels: labels.iter().map(|l| (*l).to_owned()).collect(),
            paused,
            last_seen_at: Some(Utc::now() - chrono::Duration::seconds(seen)),
            health_cause: cause.map(str::to_owned),
            health_detail: None,
            health_since: None,
            health_checked_at: None,
            health_next_check_at: None,
        }
    }

    #[test]
    fn a_job_is_stranded_when_no_healthy_online_runner_has_its_labels() {
        let now = Utc::now();
        let build = vec!["build".to_owned(), "push".to_owned()];
        let ec2 = runner("ec2", &["build", "push"], false, Some("agent_sign_in"), 5);
        let laptop = runner("laptop", &["build", "push"], false, None, 5);
        assert_eq!(
            why_stranded(&build, &[ec2.clone(), laptop.clone()], now),
            None
        );
        assert_eq!(
            why_stranded(&build, std::slice::from_ref(&ec2), now),
            Some(Why::Unhealthy)
        );
        let away = runner("laptop", &["build", "push"], false, None, 600);
        assert_eq!(
            why_stranded(&build, std::slice::from_ref(&away), now),
            Some(Why::Offline)
        );
        let paused = runner("laptop", &["build", "push"], true, None, 5);
        assert_eq!(
            why_stranded(&build, std::slice::from_ref(&paused), now),
            Some(Why::Paused)
        );
        let plain = runner("plain", &[], false, None, 5);
        assert_eq!(
            why_stranded(&build, std::slice::from_ref(&plain), now),
            Some(Why::NoRunner)
        );
        // A triage needs no label: any healthy runner takes it.
        assert_eq!(why_stranded(&[], &[plain, ec2], now), None);
    }

    #[test]
    fn a_raise_is_half_as_much_again_in_integers() {
        assert_eq!(raised(3600), 5400);
        assert_eq!(raised(3_000_000), 4_500_000);
        assert_eq!(raised(u64::MAX), u64::MAX);
        assert_eq!(raised(1), 2, "a raise always raises");
        assert_eq!(amount(Cause::DollarBudget, 4_500_000), "$4.50");
        assert_eq!(amount(Cause::TimeBudget, 5400), "5400 s");
    }

    #[test]
    fn each_cause_says_what_fixes_it() {
        let at: DateTime<Utc> = "2026-11-19T13:30:00Z".parse().unwrap();
        assert_eq!(
            fix(Cause::AgentSignIn, "ec2", Some(at)),
            "Sign Claude Code in again on runner ec2: `claude auth login` as the runner's \
             user; it checks itself again at 13:30 UTC and resumes by itself."
        );
        assert!(
            fix(Cause::DiskFull, "laptop", None).starts_with("Free disk space on runner laptop")
        );
    }
}
