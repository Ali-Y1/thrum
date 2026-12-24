//! The doctor: a project's setting that says, per repository, where its stage says
//! what commit it runs; the checks a verify job carries; and what the board does when verify's
//! doctor finds the item's merges not deployed yet.
//!
//! - [`Setting`] (`projects.doctor`): per repository name, a URL, a JSON pointer and a label.
//!   [`check_patch`] checks staff's change of it.
//! - [`for_job`]: the checks a verify job carries at its lease: each repository of the setting
//!   with a merged pull request of the item (or of its parts), and those merges.
//! - [`after_artifact`]: an `error` artifact with cause `not_deployed` queues verify again
//!   with a not-before, 5 minutes doubling to 30, and the item says what it waits for; after 6
//!   hours of waiting since its column started, the held artifact is staff's.

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use thrum_lifecycle::StationKind;
use thrum_protocol::doctor::{DEFAULT_LABEL, DOCTOR_LABEL_MAX, DOCTOR_URL_MAX, is_pointer};
use thrum_protocol::{
    Artifact, Cause, DOCTOR_FILE, DoctorCheck, DoctorMerge, DoctorReport, JobDoctor,
};
use uuid::Uuid;

use crate::board::engine;
use crate::db::{self, ItemRow, JobRow};
use crate::error::AppResult;
use crate::files::FileStore;

/// The first wait for a deploy, in minutes; each next doubles, to [`MAX_WAIT_MINUTES`].
pub const FIRST_WAIT_MINUTES: i64 = 5;
pub const MAX_WAIT_MINUTES: i64 = 30;
/// After this long waiting since its column started, verify is staff's.
pub const HOLD_AFTER_HOURS: i64 = 6;

/// The timeline's kinds: verify queued again for a deploy, and the wait given up.
pub const EVENT_WAITING: &str = "deploy_waiting";
pub const EVENT_STOPPED: &str = "deploy_wait_stopped";

/// One repository's doctor (docs/api.md `DoctorSetting`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    /// The address that answers JSON with the commit stage runs.
    pub url: String,
    /// The JSON pointer to it: `/git_sha`.
    pub pointer: String,
    /// What it is called in "stage runs 372c9eb".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// A project's doctor: per repository name.
pub type Settings = BTreeMap<String, Setting>;

/// Every problem with staff's change of a project's doctor (`{ name: Setting | null }`), whose
/// repositories are `names`.
pub fn check_patch(patch: &BTreeMap<String, Option<Setting>>, names: &[String]) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, setting) in patch {
        if !names.contains(name) {
            problems.push(format!(
                "doctor names {name}, which is no repository of the project"
            ));
        }
        let Some(s) = setting else { continue };
        let url_ok = url::Url::parse(&s.url)
            .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some());
        if !url_ok || s.url.chars().count() > DOCTOR_URL_MAX {
            problems.push(format!(
                "doctor of {name}: {:?} is not an http(s) address of at most {DOCTOR_URL_MAX} characters",
                s.url
            ));
        }
        if !is_pointer(&s.pointer) {
            problems.push(format!(
                "doctor of {name}: {:?} is not a JSON pointer (`/git_sha`)",
                s.pointer
            ));
        }
        if let Some(l) = &s.label {
            if l.trim().is_empty() || l.chars().count() > DOCTOR_LABEL_MAX {
                problems.push(format!(
                    "doctor of {name}: a label is 1 to {DOCTOR_LABEL_MAX} characters"
                ));
            }
        }
    }
    problems
}

/// `current` with `patch` applied: a `null` removes a repository's doctor.
pub fn patched(mut current: Settings, patch: BTreeMap<String, Option<Setting>>) -> Settings {
    for (name, setting) in patch {
        match setting {
            Some(s) => {
                current.insert(name, s);
            }
            None => {
                current.remove(&name);
            }
        }
    }
    current
}

/// The doctor a verify job of `item` carries: each repository of its project's setting with a
/// merged pull request of the item or of its parts whose merge commit the board knows. `None`
/// for another station, or when nothing is to check.
pub async fn for_job(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<Option<JobDoctor>> {
    if station != StationKind::Verify {
        return Ok(None);
    }
    let project = db::project_by_id(conn, item.project_id).await?;
    if project.doctor.0.is_empty() {
        return Ok(None);
    }
    let repos: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT name, github_full_name FROM repositories WHERE project_id = $1 ORDER BY name",
    )
    .bind(item.project_id)
    .fetch_all(&mut *conn)
    .await?;
    let merged: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT m.url, m.merge_sha FROM item_links l \
         JOIN items i ON i.id = l.item_id \
         JOIN forge_merges m ON m.org_id = i.org_id AND m.url = l.url \
         WHERE l.kind = 'pull_request' AND m.merge_sha IS NOT NULL \
           AND (i.id = $1 OR i.parent_id = $1) ORDER BY m.url",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut checks = Vec::new();
    for (name, setting) in &project.doctor.0 {
        let Some(full) = repos
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, f)| f.as_deref())
        else {
            continue;
        };
        let merges: Vec<DoctorMerge> = merged
            .iter()
            .filter_map(|(url, sha)| {
                let (repository, number) = crate::integrations::forge::pull_of(url)?;
                repository.eq_ignore_ascii_case(full).then(|| DoctorMerge {
                    pull: url.clone(),
                    name: format!("{name}#{number}"),
                    sha: sha.clone(),
                })
            })
            .collect();
        if merges.is_empty() {
            continue;
        }
        checks.push(DoctorCheck {
            repository: name.clone(),
            url: setting.url.clone(),
            pointer: setting.pointer.clone(),
            label: setting
                .label
                .clone()
                .unwrap_or_else(|| DEFAULT_LABEL.to_owned()),
            merges,
        });
    }
    Ok((!checks.is_empty()).then_some(JobDoctor { checks }))
}

/// What an item's verify waits for (docs/api.md `DeployWait`): staff only.
#[derive(Debug, Clone, Serialize)]
pub struct DeployWait {
    /// `waiting` (queued again for `next_at`) or `held` (given up after 6 hours: staff's).
    pub state: &'static str,
    /// `waiting for deploy of api#12 (stage runs 372c9eb)`.
    pub text: String,
    pub waiting: Vec<String>,
    pub since: DateTime<Utc>,
    pub next_at: Option<DateTime<Utc>>,
    pub attempts: i64,
}

/// The events of the item's verify since its column started (or a person ran it).
const SINCE_COLUMN: &str = "id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 \
     AND (kind IN ('filed', 'moved', 'restarted') \
          OR (kind = 'sent_back' AND data ->> 'station' = 'verify')))";

/// What `item`'s verify waits for now, if it waits for a deploy.
pub async fn wait_of(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Option<DeployWait>> {
    let sql = format!(
        "SELECT kind, data, created_at FROM events WHERE item_id = $1 \
         AND kind IN ('{EVENT_WAITING}', '{EVENT_STOPPED}') AND {SINCE_COLUMN} \
         ORDER BY id DESC LIMIT 1"
    );
    let last: Option<(String, sqlx::types::Json<Value>, DateTime<Utc>)> = sqlx::query_as(&sql)
        .bind(item_id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((kind, data, _)) = last else {
        return Ok(None);
    };
    let data = data.0;
    let waiting: Vec<String> = data["waiting"]
        .as_array()
        .map(|w| {
            w.iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    // A verify that ran since (its job no longer waits) ends the wait.
    let queued: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE id = $1 AND status = 'queued')",
    )
    .bind(data["job_id"].as_str().and_then(|j| j.parse::<Uuid>().ok()))
    .fetch_one(&mut *conn)
    .await?;
    let state = match kind.as_str() {
        EVENT_STOPPED => "held",
        _ if queued => "waiting",
        _ => return Ok(None),
    };
    Ok(Some(DeployWait {
        state,
        text: format!("waiting for deploy of {}", waiting.join(", ")),
        waiting,
        since: data["since"]
            .as_str()
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(Utc::now),
        next_at: data["next_at"].as_str().and_then(|t| t.parse().ok()),
        attempts: data["attempt"].as_i64().unwrap_or(1),
    }))
}

/// How long the `n`th wait (from 0) lasts: 5 minutes, doubling, at most 30.
pub fn delay(n: i64) -> Duration {
    let minutes = FIRST_WAIT_MINUTES
        .saturating_mul(1i64 << n.clamp(0, 10))
        .min(MAX_WAIT_MINUTES);
    Duration::minutes(minutes)
}

/// What a waiting verify's `doctor.json` says waits, else its body's line.
async fn waiting_in(files: &FileStore, artifact: &Artifact) -> Vec<String> {
    if let Some(file) = artifact.files.iter().find(|f| f.name == DOCTOR_FILE) {
        if let Ok(bytes) = files.get(&file.sha256).await {
            if let Ok(report) = serde_json::from_slice::<DoctorReport>(&bytes) {
                let w = report.waiting();
                if !w.is_empty() {
                    return w;
                }
            }
        }
    }
    vec!["the item's merged pull requests".to_owned()]
}

/// A verify whose doctor found the item's merges not deployed yet: queue it again
/// after a while, or, after [`HOLD_AFTER_HOURS`] of waiting, leave its held artifact to staff.
pub async fn after_artifact(
    conn: &mut PgConnection,
    files: &FileStore,
    job_row: &JobRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.cause != Some(Cause::NotDeployed)
        || job_row.payload.station.kind != StationKind::Verify
    {
        return Ok(());
    }
    let org = db::org_by_id(conn, job_row.org_id).await?;
    let item = db::item_by_id(conn, job_row.item_id, false).await?;
    let job = &job_row.payload.0;
    let waiting = waiting_in(files, artifact).await;
    let sql = format!(
        "SELECT count(*), min(created_at) FROM events WHERE item_id = $1 AND kind = '{EVENT_WAITING}' \
         AND {SINCE_COLUMN}"
    );
    let (times, first): (i64, Option<DateTime<Utc>>) = sqlx::query_as(&sql)
        .bind(item.id)
        .fetch_one(&mut *conn)
        .await?;
    let now = Utc::now();
    let since = first.unwrap_or(now);
    if now - since >= Duration::hours(HOLD_AFTER_HOURS) {
        return engine::system_event(
            conn,
            item.id,
            EVENT_STOPPED,
            json!({ "station": StationKind::Verify, "artifact_id": artifact.id,
                    "waiting": waiting, "since": since, "attempt": times + 1,
                    "hours": HOLD_AFTER_HOURS }),
        )
        .await;
    }
    let Some((place, step)) = crate::healing::runs_again(conn, &org, &item, job).await? else {
        return Ok(());
    };
    let next_at = now + delay(times);
    let queued = engine::queue_job_with(
        conn,
        &org,
        item.id,
        job.column,
        place,
        &step,
        job.feedback.as_deref(),
        engine::Queue {
            budget: Some(job.budget),
            continues: None,
            not_before: Some(next_at),
        },
    )
    .await?;
    if let Some(id) = queued {
        engine::system_event(
            conn,
            item.id,
            EVENT_WAITING,
            json!({ "station": StationKind::Verify, "job_id": id, "artifact_id": artifact.id,
                    "waiting": waiting, "since": since, "next_at": next_at,
                    "attempt": times + 1 }),
        )
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_doubles_from_five_minutes_to_thirty() {
        let minutes: Vec<i64> = (0..6).map(|n| delay(n).num_minutes()).collect();
        assert_eq!(minutes, [5, 10, 20, 30, 30, 30]);
    }

    #[test]
    fn staffs_change_is_checked_and_merged() {
        let ok = Setting {
            url: "https://api.stage.example.com/version".into(),
            pointer: "/git_sha".into(),
            label: None,
        };
        let bad = Setting {
            url: "ftp://x".into(),
            pointer: "git_sha".into(),
            label: Some(" ".into()),
        };
        let names = vec!["api".to_owned()];
        let patch = BTreeMap::from([("api".to_owned(), Some(ok.clone()))]);
        assert!(check_patch(&patch, &names).is_empty());
        let wrong = BTreeMap::from([("web".to_owned(), Some(bad))]);
        assert_eq!(
            check_patch(&wrong, &names),
            [
                "doctor names web, which is no repository of the project",
                "doctor of web: \"ftp://x\" is not an http(s) address of at most 500 characters",
                "doctor of web: \"git_sha\" is not a JSON pointer (`/git_sha`)",
                "doctor of web: a label is 1 to 40 characters",
            ]
        );
        let set = patched(Settings::new(), patch);
        assert_eq!(set.len(), 1);
        let cleared = patched(set, BTreeMap::from([("api".to_owned(), None)]));
        assert!(cleared.is_empty());
    }
}
