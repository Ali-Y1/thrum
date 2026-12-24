//! CI failures get one rerun.
//!
//! GitHub's `workflow_run` webhook says a workflow finished. When it failed (`failure` or
//! `timed_out`) on the head commit of a pull request an open item links, the board reruns its
//! failed jobs once for that head and workflow (`rerun-failed-jobs`, with the org's GitHub App
//! installation token, else `THRUM_GITHUB_TOKEN`). A second failure of that workflow on that
//! head is said on the item's timeline with the jobs that failed (`ci_failed`) and, while the
//! item waits for staff's merge, on its wait (`Waiting::Merge.ci_failed`). A credential that may
//! not rerun (the app lacks Actions: write) is said once, in the org's events, and nothing else
//! happens.

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::AppState;
use crate::board::engine;
use crate::db::OrgRow;
use crate::error::AppResult;
use crate::integrations::github_app::{self, Credential};
use crate::vault::{self, By};

/// A finished workflow run, as the webhook describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finished {
    /// `owner/name`.
    pub repository: String,
    /// The repository's page, which its pull requests' URLs start with.
    pub repository_url: String,
    pub run_id: i64,
    pub workflow_id: i64,
    pub workflow: String,
    pub head_sha: String,
    pub conclusion: String,
    pub run_attempt: i64,
    pub run_url: String,
    /// The pull requests it ran for, by number, with the head each one had.
    pub pulls: Vec<(u64, String)>,
}

impl Finished {
    /// It failed in a way a rerun may mend.
    pub fn failed(&self) -> bool {
        matches!(self.conclusion.as_str(), "failure" | "timed_out")
    }
}

#[derive(Deserialize)]
struct RunPayload {
    action: String,
    workflow_run: Run,
    repository: Repo,
}

#[derive(Deserialize)]
struct Run {
    id: i64,
    #[serde(default)]
    workflow_id: i64,
    #[serde(default)]
    name: Option<String>,
    head_sha: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default = "first_attempt")]
    run_attempt: i64,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    pull_requests: Vec<RunPull>,
}

fn first_attempt() -> i64 {
    1
}

#[derive(Deserialize)]
struct RunPull {
    number: u64,
    head: RunHead,
}

#[derive(Deserialize)]
struct RunHead {
    sha: String,
}

#[derive(Deserialize)]
struct Repo {
    full_name: String,
    html_url: String,
}

/// A `workflow_run` webhook that says a run finished; `None` for any other.
pub fn read(payload: &Value) -> Option<Finished> {
    let p: RunPayload = serde_json::from_value(payload.clone()).ok()?;
    if p.action != "completed" {
        return None;
    }
    let r = p.workflow_run;
    Some(Finished {
        repository: p.repository.full_name,
        repository_url: p.repository.html_url,
        run_id: r.id,
        workflow_id: r.workflow_id,
        workflow: r.name.unwrap_or_else(|| "workflow".to_owned()),
        head_sha: r.head_sha,
        conclusion: r.conclusion.unwrap_or_default(),
        run_attempt: r.run_attempt,
        run_url: r.html_url,
        pulls: r
            .pull_requests
            .into_iter()
            .map(|p| (p.number, p.head.sha))
            .collect(),
    })
}

/// The pull requests `run` ran on the head of: those it names whose head is its commit, else
/// the ones the board knows at that head in its repository.
async fn pulls_at_head(
    conn: &mut PgConnection,
    org_id: Uuid,
    run: &Finished,
) -> AppResult<Vec<String>> {
    let base = run.repository_url.trim_end_matches('/');
    let named: Vec<String> = run
        .pulls
        .iter()
        .filter(|(_, head)| *head == run.head_sha)
        .map(|(n, _)| format!("{base}/pull/{n}"))
        .collect();
    if !named.is_empty() || !run.pulls.is_empty() {
        return Ok(named);
    }
    // A pull request from a fork is not named: the board's own record of its head is.
    Ok(sqlx::query_scalar(
        "SELECT url FROM forge_pull_requests WHERE org_id = $1 AND head_sha = $2 \
           AND state = 'open' AND url LIKE $3 ORDER BY url",
    )
    .bind(org_id)
    .bind(&run.head_sha)
    .bind(format!("{base}/pull/%"))
    .fetch_all(conn)
    .await?)
}

/// The open items (and parts) that link `url`.
async fn items_linking(
    conn: &mut PgConnection,
    org_id: Uuid,
    url: &str,
) -> AppResult<Vec<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT i.id, i.key FROM item_links l JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND l.url = $1 AND i.org_id = $2 \
           AND i.kind <> 'epic' AND i.state IS DISTINCT FROM 'close' ORDER BY i.number, i.key",
    )
    .bind(url)
    .bind(org_id)
    .fetch_all(conn)
    .await?)
}

/// What the board did with one finished run.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// The first failure on this head: rerun its failed jobs.
    Rerun,
    /// A failure after the rerun: say which jobs failed.
    FailedAgain,
    /// It passed: a failure said before no longer stands.
    Passed,
}

/// Apply a `workflow_run` webhook to the org's items.
pub async fn workflow_run(state: &AppState, org: &OrgRow, payload: &Value) -> AppResult<Value> {
    let Some(run) = read(payload) else {
        return Ok(json!({ "event": "workflow_run", "items": [] }));
    };
    let mut conn = state.db.acquire().await?;
    let mut answers = Vec::new();
    for url in pulls_at_head(&mut conn, org.id, &run).await? {
        let items = items_linking(&mut conn, org.id, &url).await?;
        if items.is_empty() {
            continue;
        }
        let step = if run.failed() {
            let claimed: Option<i32> = sqlx::query_scalar(
                "INSERT INTO ci_reruns (org_id, pull_url, head_sha, workflow_id, workflow, run_id, \
                   attempt) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING RETURNING 1",
            )
            .bind(org.id)
            .bind(&url)
            .bind(&run.head_sha)
            .bind(run.workflow_id)
            .bind(&run.workflow)
            .bind(run.run_id)
            .bind(run.run_attempt)
            .fetch_optional(&mut *conn)
            .await?;
            if claimed.is_some() {
                Step::Rerun
            } else if seen(&mut conn, org.id, &url, &run).await? {
                // GitHub delivered the same failure again.
                continue;
            } else {
                Step::FailedAgain
            }
        } else if run.conclusion == "success" {
            Step::Passed
        } else {
            continue;
        };
        let keys: Vec<&String> = items.iter().map(|(_, k)| k).collect();
        answers.push(json!({ "url": url, "items": keys, "step": format!("{step:?}") }));
        match step {
            Step::Rerun => rerun(state, &mut conn, org, &run, &url, &items).await?,
            Step::FailedAgain => failed_again(state, &mut conn, org, &run, &url, &items).await?,
            Step::Passed => {
                sqlx::query(
                    "UPDATE ci_reruns SET failed_again_at = NULL, jobs = '{}' \
                     WHERE org_id = $1 AND pull_url = $2 AND head_sha = $3 AND workflow_id = $4",
                )
                .bind(org.id)
                .bind(&url)
                .bind(&run.head_sha)
                .bind(run.workflow_id)
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(json!({ "event": "workflow_run.completed", "items": answers }))
}

/// Whether the board already saw this attempt of `run` for `url`.
async fn seen(conn: &mut PgConnection, org_id: Uuid, url: &str, run: &Finished) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM ci_reruns WHERE org_id = $1 AND pull_url = $2 \
           AND head_sha = $3 AND workflow_id = $4 AND run_id = $5 AND attempt = $6)",
    )
    .bind(org_id)
    .bind(url)
    .bind(&run.head_sha)
    .bind(run.workflow_id)
    .bind(run.run_id)
    .bind(run.run_attempt)
    .fetch_one(conn)
    .await?)
}

/// Why GitHub did not rerun.
enum Refused {
    /// The credential may not: say so once.
    Unavailable(String),
    /// Anything else, on the item's timeline.
    Failed(String),
}

/// The token that reaches `repository`'s Actions for the org; `None` when the board holds none.
async fn token(state: &AppState, org_id: Uuid, repository: &str) -> Result<String, Refused> {
    match github_app::for_repository(
        state,
        org_id,
        repository,
        &[crate::integrations::history::TOKEN_ENV],
    )
    .await
    {
        Ok(Some(Credential::App { token, .. } | Credential::Token { token, .. })) => Ok(token),
        Ok(None) => Err(Refused::Unavailable(format!(
            "the board holds no credential for {repository}: connect the org's GitHub App or \
             set THRUM_GITHUB_TOKEN"
        ))),
        Err(e) => Err(Refused::Failed(format!("{e:#}"))),
    }
}

fn actions_url(state: &AppState, run: &Finished, tail: &str) -> String {
    format!(
        "{}/repos/{}/actions/runs/{}{tail}",
        state.config.github_api.trim_end_matches('/'),
        run.repository,
        run.run_id
    )
}

fn github(req: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    req.bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
}

/// Ask GitHub to rerun the failed jobs of `run`.
async fn rerun_on_github(state: &AppState, org_id: Uuid, run: &Finished) -> Result<(), Refused> {
    let token = token(state, org_id, &run.repository).await?;
    let res = github(
        state
            .http
            .post(actions_url(state, run, "/rerun-failed-jobs")),
        &token,
    )
    .send()
    .await
    .map_err(|e| Refused::Failed(e.to_string()))?;
    let status = res.status();
    if status.is_success() {
        return Ok(());
    }
    let text: String = res
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect();
    let why = format!("GitHub answered {status}: {text}");
    // 403: the app lacks Actions: write (or the token its scope); 404: it cannot see Actions.
    if matches!(status.as_u16(), 403 | 404) {
        Err(Refused::Unavailable(why))
    } else {
        Err(Refused::Failed(why))
    }
}

/// The names of `run`'s jobs that failed in its latest attempt; none when GitHub does not say.
async fn failed_jobs(state: &AppState, org_id: Uuid, run: &Finished) -> Vec<String> {
    let Ok(token) = token(state, org_id, &run.repository).await else {
        return Vec::new();
    };
    #[derive(Deserialize)]
    struct Jobs {
        #[serde(default)]
        jobs: Vec<Job>,
    }
    #[derive(Deserialize)]
    struct Job {
        name: String,
        #[serde(default)]
        conclusion: Option<String>,
    }
    let req = github(
        state
            .http
            .get(actions_url(state, run, "/jobs?filter=latest&per_page=100")),
        &token,
    );
    let Ok(res) = req.send().await else {
        return Vec::new();
    };
    if !res.status().is_success() {
        return Vec::new();
    }
    let Ok(jobs) = res.json::<Jobs>().await else {
        return Vec::new();
    };
    jobs.jobs
        .into_iter()
        .filter(|j| matches!(j.conclusion.as_deref(), Some("failure" | "timed_out")))
        .map(|j| j.name)
        .collect()
}

/// The first failure of `run`'s workflow on this head: rerun its failed jobs once.
async fn rerun(
    state: &AppState,
    conn: &mut PgConnection,
    org: &OrgRow,
    run: &Finished,
    url: &str,
    items: &[(Uuid, String)],
) -> AppResult<()> {
    match rerun_on_github(state, org.id, run).await {
        Ok(()) => {
            sqlx::query(
                "UPDATE ci_reruns SET rerun_at = now() \
                 WHERE org_id = $1 AND pull_url = $2 AND head_sha = $3 AND workflow_id = $4",
            )
            .bind(org.id)
            .bind(url)
            .bind(&run.head_sha)
            .bind(run.workflow_id)
            .execute(&mut *conn)
            .await?;
            for (id, _) in items {
                engine::system_event(
                    conn,
                    *id,
                    "ci_rerun",
                    json!({ "url": url, "workflow": run.workflow, "run_url": run.run_url,
                            "head_sha": run.head_sha }),
                )
                .await?;
            }
        }
        Err(Refused::Unavailable(why)) => {
            // Said once: the board does nothing else until staff grant it.
            let said: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM org_events WHERE org_id = $1 \
                                AND kind = 'ci_rerun_unavailable')",
            )
            .bind(org.id)
            .fetch_one(&mut *conn)
            .await?;
            if !said {
                vault::org_event(
                    conn,
                    org.id,
                    "ci_rerun_unavailable",
                    By::Board,
                    json!({ "repository": run.repository, "reason": why }),
                )
                .await?;
            }
            tracing::info!(repository = %run.repository, %why, "the board may not rerun CI");
        }
        Err(Refused::Failed(why)) => {
            for (id, _) in items {
                engine::system_event(
                    conn,
                    *id,
                    "ci_rerun_failed",
                    json!({ "url": url, "workflow": run.workflow, "run_url": run.run_url,
                            "error": why }),
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// The workflow failed again on a head whose failure the board reran: the timeline says which
/// jobs, once, and the item's wait for a merge carries them.
async fn failed_again(
    state: &AppState,
    conn: &mut PgConnection,
    org: &OrgRow,
    run: &Finished,
    url: &str,
    items: &[(Uuid, String)],
) -> AppResult<()> {
    let mut jobs = failed_jobs(state, org.id, run).await;
    if jobs.is_empty() {
        jobs.push(run.workflow.clone());
    }
    let first: Option<i32> = sqlx::query_scalar(
        "UPDATE ci_reruns SET failed_again_at = now(), jobs = $5, run_id = $6, attempt = $7 \
         WHERE org_id = $1 AND pull_url = $2 AND head_sha = $3 AND workflow_id = $4 \
           AND failed_again_at IS NULL RETURNING 1",
    )
    .bind(org.id)
    .bind(url)
    .bind(&run.head_sha)
    .bind(run.workflow_id)
    .bind(&jobs)
    .bind(run.run_id)
    .bind(run.run_attempt)
    .fetch_optional(&mut *conn)
    .await?;
    if first.is_none() {
        return Ok(());
    }
    for (id, _) in items {
        engine::system_event(
            conn,
            *id,
            "ci_failed",
            json!({ "url": url, "workflow": run.workflow, "jobs": jobs, "head_sha": run.head_sha,
                    "run_url": run.run_url, "attempt": run.run_attempt }),
        )
        .await?;
    }
    Ok(())
}

/// The CI jobs that failed again on the current head of the pull requests `item_id` links, by name,
/// sorted; empty when none did.
pub async fn failed_on_head(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Vec<String>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT j FROM ci_reruns c \
         JOIN item_links l ON l.url = c.pull_url AND l.kind = 'pull_request' \
         JOIN items i ON i.id = l.item_id AND i.org_id = c.org_id \
         LEFT JOIN forge_pull_requests f ON f.url = c.pull_url AND f.org_id = c.org_id, \
         unnest(c.jobs) AS j \
         WHERE l.item_id = $1 AND c.failed_again_at IS NOT NULL \
           AND (f.head_sha IS NULL OR f.head_sha = c.head_sha) \
         ORDER BY j",
    )
    .bind(item_id)
    .fetch_all(conn)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(action: &str, conclusion: &str, attempt: i64) -> Value {
        json!({
            "action": action,
            "workflow_run": {
                "id": 77, "workflow_id": 5, "name": "CI", "head_sha": "abc123",
                "conclusion": conclusion, "run_attempt": attempt,
                "html_url": "https://github.com/example/app/actions/runs/77",
                "pull_requests": [{ "number": 3, "head": { "ref": "thrum/ac-1", "sha": "abc123" },
                                    "base": { "ref": "main", "sha": "000" } }],
            },
            "repository": { "full_name": "example/app",
                            "html_url": "https://github.com/example/app" },
        })
    }

    #[test]
    fn a_completed_run_is_read_and_anything_else_is_not() {
        let run = read(&payload("completed", "failure", 1)).unwrap();
        assert_eq!(run.repository, "example/app");
        assert_eq!((run.run_id, run.workflow_id, run.run_attempt), (77, 5, 1));
        assert_eq!(run.pulls, [(3, "abc123".to_owned())]);
        assert!(run.failed());
        assert!(
            read(&payload("completed", "timed_out", 2))
                .unwrap()
                .failed()
        );
        assert!(
            !read(&payload("completed", "cancelled", 1))
                .unwrap()
                .failed()
        );
        assert!(!read(&payload("completed", "success", 1)).unwrap().failed());
        assert_eq!(read(&payload("requested", "", 1)), None);
        assert_eq!(read(&json!({ "action": "completed" })), None);
    }
}
