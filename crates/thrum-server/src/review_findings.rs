//! What became of each review finding: one row per finding of a review artifact,
//! recorded when the board accepts it, judged once its pull request ends, and marked wrong by
//! staff at any time.
//!
//! - [`record`]: the rows of one artifact, in the transaction that accepts it.
//! - [`pull_ended`] / [`pull_reopened`]: a pull request's end, noted where the forge's news is
//!   applied; its reopening undoes the judgment.
//! - [`run_due`]: the background pass, outside any transaction: the reviews not recorded yet
//!   ([`backfill`]), then the ended pull requests judged against GitHub ([`settle`]).
//! - [`judge`] and [`judge_places`]: the rule, pure.

use std::collections::HashMap;

use base64::Engine as _;
use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};

/// Review artifacts one pass records.
const BACKFILL_BATCH: i64 = 50;
/// Ended pull requests one pass reads from GitHub.
const SETTLE_BATCH: usize = 20;
/// Failed reads of a pull request before its findings are `unknown`.
const MAX_ATTEMPTS: i32 = 5;
/// The largest file whose lines are compared.
const MAX_FILE_BYTES: u64 = 1_000_000;
/// The longest reason a wrong mark keeps.
pub const MAX_REASON_CHARS: usize = 1_000;
const MAX_ERROR_CHARS: usize = 500;
/// Lines either side of a finding's line that must survive for it to count as kept.
const WINDOW: usize = 2;

/// How the pull request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Merged,
    Closed,
}

impl End {
    fn from_text(text: &str) -> Option<End> {
        match text {
            "merged" => Some(End::Merged),
            "closed" => Some(End::Closed),
            _ => None,
        }
    }
}

/// The board's judgment of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Fixed,
    Ignored,
    Dropped,
    Unknown,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Fixed => "fixed",
            Outcome::Ignored => "ignored",
            Outcome::Dropped => "dropped",
            Outcome::Unknown => "unknown",
        }
    }
}

/// Why the board judged it so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    WindowChanged,
    WindowKept,
    FileChanged,
    FileKept,
    FileGone,
    Unreadable,
    NoPullRequest,
}

impl Basis {
    pub fn as_str(self) -> &'static str {
        match self {
            Basis::WindowChanged => "window_changed",
            Basis::WindowKept => "window_kept",
            Basis::FileChanged => "file_changed",
            Basis::FileKept => "file_kept",
            Basis::FileGone => "file_gone",
            Basis::Unreadable => "unreadable",
            Basis::NoPullRequest => "no_pull_request",
        }
    }
}

/// A file at one commit: its blob, and its text unless it is binary or too large to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAt {
    pub blob: String,
    pub text: Option<String>,
}

/// Judge a finding on `line` (none: the whole file) from its file at the reviewed head and at
/// the final head (`None`: not there).
pub fn judge(
    line: Option<u32>,
    reviewed: Option<&FileAt>,
    last: Option<&FileAt>,
    end: End,
) -> (Outcome, Basis) {
    let kept = |basis| match end {
        End::Merged => (Outcome::Ignored, basis),
        End::Closed => (Outcome::Dropped, basis),
    };
    let Some(reviewed) = reviewed else {
        return (Outcome::Unknown, Basis::Unreadable);
    };
    let Some(last) = last else {
        return (Outcome::Fixed, Basis::FileGone);
    };
    let Some(line) = line else {
        return if reviewed.blob == last.blob {
            kept(Basis::FileKept)
        } else {
            (Outcome::Fixed, Basis::FileChanged)
        };
    };
    let (Some(before), Some(after)) = (reviewed.text.as_deref(), last.text.as_deref()) else {
        return (Outcome::Unknown, Basis::Unreadable);
    };
    let before = lines(before);
    let at = line as usize;
    if at == 0 || at > before.len() {
        return (Outcome::Unknown, Basis::Unreadable);
    }
    let window = &before[at.saturating_sub(WINDOW + 1)..(at + WINDOW).min(before.len())];
    let after = lines(after);
    if after.windows(window.len()).any(|w| w == window) {
        kept(Basis::WindowKept)
    } else {
        (Outcome::Fixed, Basis::WindowChanged)
    }
}

/// A finding with several places from each place's judgment, in order: fixed only
/// when every place changed, with the first place's basis; else kept, with the first kept
/// place's basis; else unknown. A sweep finding is one problem, so a fix at one place leaves it.
pub fn judge_places(judged: impl IntoIterator<Item = (Outcome, Basis)>) -> (Outcome, Basis) {
    let judged: Vec<(Outcome, Basis)> = judged.into_iter().collect();
    let kept = judged
        .iter()
        .find(|(o, _)| matches!(o, Outcome::Ignored | Outcome::Dropped));
    let unknown = judged.iter().find(|(o, _)| *o == Outcome::Unknown);
    kept.or(unknown)
        .or(judged.first())
        .copied()
        .unwrap_or((Outcome::Unknown, Basis::Unreadable))
}

/// The places of a stored finding after its first (`file`, `line`): its `locations`, read as
/// JSON like the rest of the row's finding.
fn more_places(finding: &Value) -> Vec<(String, Option<u32>)> {
    finding["locations"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|l| {
                    let line = l["line"].as_u64().and_then(|n| u32::try_from(n).ok());
                    Some((l["file"].as_str()?.to_owned(), line))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim_end).collect()
}

// ---------------------------------------------------------------------------------------
// Recording

/// The findings of review artifact `artifact_id`, one row each, unless recorded already. The
/// payload is read as JSON, so an older artifact or a later field never stops it.
pub async fn record(conn: &mut PgConnection, artifact_id: Uuid) -> AppResult<()> {
    let row: Option<(Uuid, Uuid, Uuid, DateTime<Utc>, Value)> = sqlx::query_as(
        "SELECT a.org_id, i.project_id, a.item_id, a.created_at, a.payload \
         FROM artifacts a JOIN items i ON i.id = a.item_id \
         WHERE a.id = $1 AND a.station = 'review' AND a.verdict <> 'error'",
    )
    .bind(artifact_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((org_id, project_id, item_id, reviewed_at, payload)) = row else {
        return Ok(());
    };
    let findings = payload["findings"].as_array().cloned().unwrap_or_default();
    if findings.is_empty() {
        return Ok(());
    }
    let reads: Vec<(String, String, String)> = payload["pull_requests"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|r| {
                    Some((
                        r["url"].as_str()?.to_owned(),
                        r["repository"].as_str()?.to_owned(),
                        r["head_sha"].as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let links: Vec<String> = sqlx::query_scalar(
        "SELECT url FROM item_links WHERE item_id = $1 AND kind = 'pull_request' ORDER BY url",
    )
    .bind(item_id)
    .fetch_all(&mut *conn)
    .await?;
    for (n, finding) in findings.iter().enumerate() {
        let (Some(severity), Some(file)) = (finding["severity"].as_str(), finding["file"].as_str())
        else {
            continue;
        };
        let repository = finding["repository"].as_str();
        let line = finding["line"].as_i64().and_then(|l| i32::try_from(l).ok());
        let read = match repository {
            Some(repo) => reads.iter().find(|(_, r, _)| r == repo),
            None => None,
        }
        .or(if reads.len() == 1 {
            reads.first()
        } else {
            None
        });
        let (pull_url, reviewed_head) = match read {
            Some((url, _, head)) => (Some(url.clone()), Some(head.clone())),
            None => (
                linked_pull(conn, project_id, &links, repository).await?,
                None,
            ),
        };
        let unknown = pull_url.is_none();
        sqlx::query(
            "INSERT INTO review_findings (id, org_id, project_id, item_id, artifact_id, ordinal, \
                reviewed_at, severity, repository, file, line, finding, pull_url, reviewed_head, \
                outcome, basis, settled_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, \
                CASE WHEN $15 THEN 'unknown' END, CASE WHEN $15 THEN 'no_pull_request' END, \
                CASE WHEN $15 THEN now() END) \
             ON CONFLICT (artifact_id, ordinal) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(org_id)
        .bind(project_id)
        .bind(item_id)
        .bind(artifact_id)
        .bind(i32::try_from(n + 1).unwrap_or(i32::MAX))
        .bind(reviewed_at)
        .bind(severity)
        .bind(repository)
        .bind(file)
        .bind(line)
        .bind(finding)
        .bind(&pull_url)
        .bind(&reviewed_head)
        .bind(unknown)
        .execute(&mut *conn)
        .await?;
    }
    ends_from_forge(conn, Some(artifact_id)).await
}

/// The item's pull request in `repository` (by its GitHub name in the project), else its only
/// one.
async fn linked_pull(
    conn: &mut PgConnection,
    project_id: Uuid,
    links: &[String],
    repository: Option<&str>,
) -> AppResult<Option<String>> {
    if let Some(repo) = repository {
        let full: Option<String> = sqlx::query_scalar(
            "SELECT github_full_name FROM repositories WHERE project_id = $1 AND name = $2",
        )
        .bind(project_id)
        .bind(repo)
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
        if let Some(full) = full {
            let found = links.iter().find(|url| {
                crate::integrations::forge::pull_of(url)
                    .is_some_and(|(of, _)| of.eq_ignore_ascii_case(&full))
            });
            if let Some(url) = found {
                return Ok(Some(url.clone()));
            }
        }
    }
    Ok(match links {
        [only] => Some(only.clone()),
        _ => None,
    })
}

/// The open rows (of one artifact, or all) whose pull request the history sync saw end.
async fn ends_from_forge(conn: &mut PgConnection, artifact_id: Option<Uuid>) -> AppResult<()> {
    sqlx::query(
        "UPDATE review_findings r SET \
            pull_end = CASE WHEN p.state = 'merged' THEN 'merged' ELSE 'closed' END, \
            pull_ended_at = coalesce(p.merged_at, p.closed_at, now()) \
         FROM forge_pull_requests p \
         WHERE p.org_id = r.org_id AND p.url = r.pull_url AND p.state IN ('merged', 'closed') \
           AND r.outcome IS NULL AND r.pull_end IS NULL \
           AND ($1::uuid IS NULL OR r.artifact_id = $1)",
    )
    .bind(artifact_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Record the review artifacts whose findings have no rows yet, oldest first, a batch at a
/// time; then the ends the history sync saw.
pub async fn backfill(state: &AppState) -> AppResult<usize> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.id FROM artifacts a \
         WHERE a.station = 'review' AND a.verdict <> 'error' \
           AND jsonb_typeof(a.payload -> 'findings') = 'array' \
           AND jsonb_array_length(a.payload -> 'findings') > \
               (SELECT count(*) FROM review_findings r WHERE r.artifact_id = a.id) \
         ORDER BY a.created_at, a.id LIMIT $1",
    )
    .bind(BACKFILL_BATCH)
    .fetch_all(&state.db)
    .await?;
    for id in &due {
        let mut tx = state.db.begin().await?;
        record(&mut tx, *id).await?;
        tx.commit().await?;
    }
    let mut conn = state.db.acquire().await?;
    ends_from_forge(&mut conn, None).await?;
    Ok(due.len())
}

/// Pull request `url` was merged or closed: its open findings are judged at the next pass.
pub async fn pull_ended(
    conn: &mut PgConnection,
    org_id: Uuid,
    url: &str,
    merged: bool,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE review_findings SET pull_end = $3, pull_ended_at = now() \
         WHERE org_id = $1 AND pull_url = $2 AND outcome IS NULL AND pull_end IS NULL",
    )
    .bind(org_id)
    .bind(url)
    .bind(if merged { "merged" } else { "closed" })
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Pull request `url` was reopened: what its end decided is undone, a wrong mark kept. The
/// history sync's copy reads open too, so it does not end the findings again before its next
/// read.
pub async fn pull_reopened(conn: &mut PgConnection, org_id: Uuid, url: &str) -> AppResult<()> {
    sqlx::query(
        "UPDATE review_findings SET pull_end = NULL, pull_ended_at = NULL, final_head = NULL, \
            outcome = NULL, basis = NULL, settled_at = NULL, settle_attempts = 0, \
            settle_error = NULL \
         WHERE org_id = $1 AND pull_url = $2 AND pull_end IS NOT NULL",
    )
    .bind(org_id)
    .bind(url)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE forge_pull_requests SET state = 'open', closed_at = NULL \
         WHERE org_id = $1 AND url = $2 AND state = 'closed'",
    )
    .bind(org_id)
    .bind(url)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Settling

/// The background pass: [`backfill`], then [`settle`]. A failure is logged; the next pass
/// tries again.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    if let Err(e) = backfill(state).await {
        tracing::warn!(error = %e.message, "recording review findings failed");
    }
    settle(state).await?;
    Ok(())
}

type Cache = HashMap<(String, String, String), Option<FileAt>>;

/// Judge the findings of ended pull requests, at most [`SETTLE_BATCH`] read from GitHub per
/// pass; one without a credential waits, uncounted. Returns the pull requests read.
pub async fn settle(state: &AppState) -> anyhow::Result<usize> {
    let groups: Vec<(Uuid, String, String)> = sqlx::query_as(
        "SELECT org_id, pull_url, pull_end FROM review_findings \
         WHERE outcome IS NULL AND pull_end IS NOT NULL AND pull_url IS NOT NULL \
         GROUP BY org_id, pull_url, pull_end ORDER BY min(pull_ended_at), pull_url LIMIT 200",
    )
    .fetch_all(&state.db)
    .await?;
    let mut cache = Cache::new();
    let mut read = 0;
    for (org_id, url, end) in groups {
        if read >= SETTLE_BATCH {
            break;
        }
        let (Some((repo, number)), Some(end)) = (
            crate::integrations::forge::pull_of(&url),
            End::from_text(&end),
        ) else {
            failed(state, org_id, &url, None, "not a GitHub pull request", true).await?;
            continue;
        };
        let token = match crate::integrations::github_app::for_repository(
            state,
            org_id,
            &repo,
            &[crate::integrations::history::TOKEN_ENV],
        )
        .await
        {
            Ok(None) => continue,
            Ok(Some(credential)) => credential.token().to_owned(),
            Err(e) => {
                read += 1;
                failed(state, org_id, &url, None, &format!("{e:#}"), false).await?;
                continue;
            }
        };
        read += 1;
        let pull = Pull {
            org_id,
            url: &url,
            repo: &repo,
            number,
            end,
        };
        if let Err(e) = settle_pull(state, &token, &pull, &mut cache).await {
            failed(state, org_id, &url, None, &e, false).await?;
        }
    }
    Ok(read)
}

struct Pull<'a> {
    org_id: Uuid,
    url: &'a str,
    repo: &'a str,
    number: u64,
    end: End,
}

#[derive(sqlx::FromRow)]
struct OpenRow {
    id: Uuid,
    file: String,
    line: Option<i32>,
    finding: Value,
    reviewed_head: Option<String>,
    reviewed_at: DateTime<Utc>,
}

async fn settle_pull(
    state: &AppState,
    token: &str,
    pull: &Pull<'_>,
    cache: &mut Cache,
) -> Result<(), String> {
    let (repo, number) = (pull.repo, pull.number);
    let read = crate::features::fetch(state, token, &format!("/repos/{repo}/pulls/{number}"))
        .await?
        .ok_or_else(|| format!("GitHub has no pull request {repo}#{number} the board may read"))?;
    let last = read["head"]["sha"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("GitHub names no head of {repo}#{number}"))?
        .to_owned();
    let rows: Vec<OpenRow> = sqlx::query_as(
        "SELECT id, file, line, finding, reviewed_head, reviewed_at FROM review_findings \
         WHERE org_id = $1 AND pull_url = $2 AND outcome IS NULL AND pull_end IS NOT NULL \
         ORDER BY reviewed_at, ordinal",
    )
    .bind(pull.org_id)
    .bind(pull.url)
    .fetch_all(&state.db)
    .await
    .map_err(|e| e.to_string())?;
    let mut commits: Option<Vec<(String, DateTime<Utc>)>> = None;
    for row in rows {
        let head = match row.reviewed_head.clone() {
            Some(head) => Some(head),
            None => {
                if commits.is_none() {
                    commits = Some(pull_commits(state, token, repo, number).await?);
                }
                commits
                    .iter()
                    .flatten()
                    .rfind(|(_, at)| *at <= row.reviewed_at)
                    .map(|(sha, _)| sha.clone())
            }
        };
        let judged = match &head {
            None => Ok((Outcome::Unknown, Basis::Unreadable)),
            Some(head) => {
                let first = (
                    row.file.clone(),
                    row.line.and_then(|l| u32::try_from(l).ok()),
                );
                let mut places = Vec::new();
                let mut error = None;
                for (file, line) in std::iter::once(first).chain(more_places(&row.finding)) {
                    match (
                        file_at(state, token, repo, head, &file, cache).await,
                        file_at(state, token, repo, &last, &file, cache).await,
                    ) {
                        (Ok(before), Ok(after)) => {
                            places.push(judge(line, before.as_ref(), after.as_ref(), pull.end));
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            error = Some(e);
                            break;
                        }
                    }
                }
                match error {
                    Some(e) => Err(e),
                    None => Ok(judge_places(places)),
                }
            }
        };
        match judged {
            Ok((outcome, basis)) => {
                sqlx::query(
                    "UPDATE review_findings SET outcome = $2, basis = $3, final_head = $4, \
                        reviewed_head = coalesce(reviewed_head, $5), settled_at = now(), \
                        settle_error = NULL \
                     WHERE id = $1 AND outcome IS NULL AND pull_end = $6",
                )
                .bind(row.id)
                .bind(outcome.as_str())
                .bind(basis.as_str())
                .bind(&last)
                .bind(&head)
                .bind(match pull.end {
                    End::Merged => "merged",
                    End::Closed => "closed",
                })
                .execute(&state.db)
                .await
                .map_err(|e| e.to_string())?;
            }
            Err(e) => failed(state, pull.org_id, pull.url, Some(row.id), &e, false)
                .await
                .map_err(|e| e.to_string())?,
        }
    }
    Ok(())
}

/// The pull request's commits, oldest first, each with when it was committed.
async fn pull_commits(
    state: &AppState,
    token: &str,
    repo: &str,
    number: u64,
) -> Result<Vec<(String, DateTime<Utc>)>, String> {
    let mut all = Vec::new();
    for page in 1..=3 {
        let list = crate::features::fetch(
            state,
            token,
            &format!("/repos/{repo}/pulls/{number}/commits?per_page=100&page={page}"),
        )
        .await?
        .unwrap_or(Value::Null);
        let list = list.as_array().cloned().unwrap_or_default();
        let full = list.len() == 100;
        for c in list {
            let at = c["commit"]["committer"]["date"]
                .as_str()
                .or(c["commit"]["author"]["date"].as_str())
                .and_then(|t| t.parse::<DateTime<Utc>>().ok());
            if let (Some(sha), Some(at)) = (c["sha"].as_str(), at) {
                all.push((sha.to_owned(), at));
            }
        }
        if !full {
            break;
        }
    }
    Ok(all)
}

/// `path` of `repo` at commit `sha`, read once per pass: `None` when it is not there.
async fn file_at(
    state: &AppState,
    token: &str,
    repo: &str,
    sha: &str,
    path: &str,
    cache: &mut Cache,
) -> Result<Option<FileAt>, String> {
    let key = (repo.to_owned(), sha.to_owned(), path.to_owned());
    if let Some(found) = cache.get(&key) {
        return Ok(found.clone());
    }
    let read = crate::features::fetch(
        state,
        token,
        &format!("/repos/{repo}/contents/{}?ref={sha}", encode_path(path)),
    )
    .await?;
    let found = read.map(|file| file_from(&file));
    cache.insert(key, found.clone());
    Ok(found)
}

/// GitHub's contents answer as a [`FileAt`]: a directory, a binary file or one over
/// [`MAX_FILE_BYTES`] has no text.
fn file_from(file: &Value) -> FileAt {
    let blob = file["sha"].as_str().unwrap_or_default().to_owned();
    let small = file["size"].as_u64().is_some_and(|s| s <= MAX_FILE_BYTES);
    let text = (file["type"] == "file" && small && file["encoding"] == "base64")
        .then(|| {
            let packed: String = file["content"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            base64::engine::general_purpose::STANDARD
                .decode(packed)
                .ok()
                .filter(|bytes| !bytes.contains(&0))
                .and_then(|bytes| String::from_utf8(bytes).ok())
        })
        .flatten();
    FileAt { blob, text }
}

/// A repository path with each segment percent-encoded, slashes kept.
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.trim_start_matches('/').bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A read failed: the attempt counts, and after [`MAX_ATTEMPTS`] (or at once when `final_`)
/// the rows are `unknown`. `row`: that row alone, else every open row of the pull request.
async fn failed(
    state: &AppState,
    org_id: Uuid,
    url: &str,
    row: Option<Uuid>,
    error: &str,
    final_: bool,
) -> sqlx::Result<()> {
    let error: String = error.chars().take(MAX_ERROR_CHARS).collect();
    tracing::warn!(%url, %error, "judging review findings failed");
    sqlx::query(
        "UPDATE review_findings SET settle_attempts = settle_attempts + 1, settle_error = $4, \
            outcome = CASE WHEN $5 OR settle_attempts + 1 >= $6 THEN 'unknown' END, \
            basis = CASE WHEN $5 OR settle_attempts + 1 >= $6 THEN 'unreadable' END, \
            settled_at = CASE WHEN $5 OR settle_attempts + 1 >= $6 THEN now() END \
         WHERE org_id = $1 AND pull_url = $2 AND ($3::uuid IS NULL OR id = $3) \
           AND outcome IS NULL AND pull_end IS NOT NULL",
    )
    .bind(org_id)
    .bind(url)
    .bind(row)
    .bind(&error)
    .bind(final_)
    .bind(MAX_ATTEMPTS)
    .execute(&state.db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Staff's view and wrong marks

/// docs/api.md `ReviewFinding`.
#[derive(Debug, Serialize)]
pub struct ReviewFindingView {
    pub id: Uuid,
    pub item: String,
    pub artifact_id: Uuid,
    pub round: i64,
    pub ordinal: i32,
    pub reviewed_at: DateTime<Utc>,
    pub severity: String,
    pub repository: Option<String>,
    pub file: String,
    pub line: Option<i32>,
    pub problem: String,
    pub fix: String,
    pub verification: Option<String>,
    pub pull_url: Option<String>,
    pub pull_end: Option<String>,
    pub outcome: String,
    pub computed: Option<String>,
    pub basis: Option<String>,
    pub wrong_by: Option<String>,
    pub wrong_at: Option<DateTime<Utc>>,
    pub wrong_reason: Option<String>,
}

#[derive(sqlx::FromRow)]
struct ViewRow {
    id: Uuid,
    item: String,
    artifact_id: Uuid,
    round: i64,
    ordinal: i32,
    reviewed_at: DateTime<Utc>,
    severity: String,
    repository: Option<String>,
    file: String,
    line: Option<i32>,
    problem: String,
    fix: String,
    verification: Option<String>,
    pull_url: Option<String>,
    pull_end: Option<String>,
    outcome: Option<String>,
    basis: Option<String>,
    wrong_by: Option<String>,
    wrong_at: Option<DateTime<Utc>>,
    wrong_reason: Option<String>,
}

impl From<ViewRow> for ReviewFindingView {
    fn from(r: ViewRow) -> ReviewFindingView {
        let outcome = if r.wrong_at.is_some() {
            "wrong".to_owned()
        } else {
            r.outcome.clone().unwrap_or_else(|| "open".to_owned())
        };
        ReviewFindingView {
            id: r.id,
            item: r.item,
            artifact_id: r.artifact_id,
            round: r.round,
            ordinal: r.ordinal,
            reviewed_at: r.reviewed_at,
            severity: r.severity,
            repository: r.repository,
            file: r.file,
            line: r.line,
            problem: r.problem,
            fix: r.fix,
            verification: r.verification,
            pull_url: r.pull_url,
            pull_end: r.pull_end,
            outcome,
            computed: r.outcome,
            basis: r.basis,
            wrong_by: r.wrong_by,
            wrong_at: r.wrong_at,
            wrong_reason: r.wrong_reason,
        }
    }
}

const VIEW_SQL: &str = "SELECT r.id, i.key AS item, r.artifact_id, \
       (SELECT count(*) FROM artifacts a2, artifacts a \
         WHERE a.id = r.artifact_id AND a2.item_id = r.item_id AND a2.station = 'review' \
           AND a2.verdict <> 'error' AND (a2.created_at, a2.id) <= (a.created_at, a.id)) AS round, \
       r.ordinal, r.reviewed_at, r.severity, r.repository, r.file, r.line, \
       coalesce(r.finding ->> 'problem', '') AS problem, coalesce(r.finding ->> 'fix', '') AS fix, \
       r.verification, r.pull_url, r.pull_end, r.outcome, r.basis, u.name AS wrong_by, \
       r.wrong_at, r.wrong_reason \
     FROM review_findings r JOIN items i ON i.id = r.item_id \
     LEFT JOIN users u ON u.id = r.wrong_by";

/// The findings of `item_id` and its parts, newest review first, in the review's order.
pub async fn list(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Vec<ReviewFindingView>> {
    let rows: Vec<ViewRow> = sqlx::query_as(&format!(
        "{VIEW_SQL} WHERE r.item_id = $1 OR i.parent_id = $1 \
         ORDER BY r.reviewed_at DESC, r.artifact_id, r.ordinal"
    ))
    .bind(item_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn view(conn: &mut PgConnection, id: Uuid) -> AppResult<ReviewFindingView> {
    let row: ViewRow = sqlx::query_as(&format!("{VIEW_SQL} WHERE r.id = $1"))
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(row.into())
}

/// Finding `id`, locked, for staff of its org: 404 for anyone else, as for a hidden item.
/// Returns whether it is marked wrong.
pub async fn finding_for_staff(
    conn: &mut PgConnection,
    user: &db::UserRow,
    id: Uuid,
) -> AppResult<(Access, bool)> {
    let missing = || AppError::not_found("finding not found");
    let (org_id, wrong): (Uuid, bool) = sqlx::query_as(
        "SELECT org_id, wrong_at IS NOT NULL FROM review_findings WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(missing)?;
    let org = db::org_by_id(conn, org_id).await?;
    let access = db::access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        return Err(missing());
    }
    Ok((access, wrong))
}

/// Staff mark finding `id` wrong, with an optional reason (trimmed; blank is none).
pub async fn mark_wrong(
    conn: &mut PgConnection,
    access: &Access,
    id: Uuid,
    wrong: bool,
    reason: Option<&str>,
) -> AppResult<()> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    if reason.is_some_and(|r| r.chars().count() > MAX_REASON_CHARS) {
        return Err(AppError::invalid(
            "the mark was refused",
            vec![format!(
                "reason is longer than {MAX_REASON_CHARS} characters"
            )],
        ));
    }
    if wrong {
        return Err(AppError::conflict("the finding is marked wrong already"));
    }
    sqlx::query(
        "UPDATE review_findings SET wrong_by = $2, wrong_at = now(), wrong_reason = $3 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(access.user.id)
    .bind(reason)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Staff clear a wrong mark: the computed outcome counts again.
pub async fn restore(conn: &mut PgConnection, id: Uuid, wrong: bool) -> AppResult<()> {
    if !wrong {
        return Err(AppError::conflict("the finding is not marked wrong"));
    }
    sqlx::query(
        "UPDATE review_findings SET wrong_by = NULL, wrong_at = NULL, wrong_reason = NULL \
         WHERE id = $1",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(blob: &str, text: &str) -> FileAt {
        FileAt {
            blob: blob.to_owned(),
            text: Some(text.to_owned()),
        }
    }

    const BEFORE: &str = "a\nb\nc\nd\ne\nf\ng\n";

    #[test]
    fn a_window_left_as_it_was_is_ignored_once_merged() {
        let before = at("1", BEFORE);
        let after = at("2", "a\nb\nc\nd\ne\nf\ng\nh\n");
        assert_eq!(
            judge(Some(4), Some(&before), Some(&after), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
    }

    #[test]
    fn a_line_changed_inside_the_window_is_fixed() {
        let before = at("1", BEFORE);
        let after = at("2", "a\nb\nc\nD\ne\nf\ng\n");
        assert_eq!(
            judge(Some(4), Some(&before), Some(&after), End::Merged),
            (Outcome::Fixed, Basis::WindowChanged)
        );
        let edge = at("3", "a\nb\nc\nd\ne\nF\ng\n");
        assert_eq!(
            judge(Some(4), Some(&before), Some(&edge), End::Merged),
            (Outcome::Fixed, Basis::WindowChanged)
        );
    }

    #[test]
    fn a_change_outside_the_window_keeps_it() {
        let before = at("1", BEFORE);
        let after = at("2", "A\nb\nc\nd\ne\nf\nG\n");
        assert_eq!(
            judge(Some(4), Some(&before), Some(&after), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
    }

    #[test]
    fn a_block_moved_down_by_new_code_above_is_still_kept() {
        let before = at("1", BEFORE);
        let after = at("2", "new\nlines\nhere\na\nb\nc\nd\ne\nf\ng\n");
        assert_eq!(
            judge(Some(4), Some(&before), Some(&after), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
    }

    #[test]
    fn the_window_is_clipped_at_the_start_and_the_end_of_the_file() {
        let before = at("1", BEFORE);
        let start = at("2", "a\nb\nc\nX\n");
        assert_eq!(
            judge(Some(1), Some(&before), Some(&start), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
        let end = at("3", "X\ne\nf\ng\n");
        assert_eq!(
            judge(Some(7), Some(&before), Some(&end), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
        let cut = at("4", "X\nf\ng\n");
        assert_eq!(
            judge(Some(7), Some(&before), Some(&cut), End::Merged),
            (Outcome::Fixed, Basis::WindowChanged)
        );
    }

    #[test]
    fn a_finding_without_a_line_follows_the_files_blob() {
        let before = at("1", BEFORE);
        assert_eq!(
            judge(None, Some(&before), Some(&at("1", BEFORE)), End::Merged),
            (Outcome::Ignored, Basis::FileKept)
        );
        assert_eq!(
            judge(None, Some(&before), Some(&at("2", "x\n")), End::Merged),
            (Outcome::Fixed, Basis::FileChanged)
        );
        let binary = FileAt {
            blob: "1".to_owned(),
            text: None,
        };
        assert_eq!(
            judge(None, Some(&binary), Some(&binary), End::Closed),
            (Outcome::Dropped, Basis::FileKept)
        );
    }

    #[test]
    fn a_file_gone_at_the_final_head_is_fixed() {
        assert_eq!(
            judge(Some(2), Some(&at("1", BEFORE)), None, End::Merged),
            (Outcome::Fixed, Basis::FileGone)
        );
        assert_eq!(
            judge(None, Some(&at("1", BEFORE)), None, End::Closed),
            (Outcome::Fixed, Basis::FileGone)
        );
    }

    #[test]
    fn a_file_or_line_missing_at_the_reviewed_head_is_unknown() {
        let after = at("2", BEFORE);
        assert_eq!(
            judge(Some(2), None, Some(&after), End::Merged),
            (Outcome::Unknown, Basis::Unreadable)
        );
        assert_eq!(
            judge(Some(8), Some(&at("1", BEFORE)), Some(&after), End::Merged),
            (Outcome::Unknown, Basis::Unreadable)
        );
        assert_eq!(
            judge(Some(1), Some(&at("1", "")), Some(&after), End::Merged),
            (Outcome::Unknown, Basis::Unreadable)
        );
    }

    #[test]
    fn a_binary_or_large_file_with_a_line_is_unknown() {
        let unreadable = FileAt {
            blob: "1".to_owned(),
            text: None,
        };
        assert_eq!(
            judge(
                Some(2),
                Some(&unreadable),
                Some(&at("2", BEFORE)),
                End::Merged
            ),
            (Outcome::Unknown, Basis::Unreadable)
        );
        let big = serde_json::json!({ "type": "file", "sha": "9", "size": 2_000_000,
                                      "encoding": "none", "content": "" });
        assert_eq!(file_from(&big).text, None);
        let zero = serde_json::json!({ "type": "file", "sha": "9", "size": 3,
                                       "encoding": "base64", "content": "YQBi" });
        assert_eq!(file_from(&zero).text, None);
    }

    #[test]
    fn closed_without_merging_kept_is_dropped_and_changed_is_fixed() {
        let before = at("1", BEFORE);
        assert_eq!(
            judge(Some(4), Some(&before), Some(&at("1", BEFORE)), End::Closed),
            (Outcome::Dropped, Basis::WindowKept)
        );
        assert_eq!(
            judge(Some(4), Some(&before), Some(&at("2", "a\n")), End::Closed),
            (Outcome::Fixed, Basis::WindowChanged)
        );
    }

    #[test]
    fn line_endings_and_trailing_spaces_do_not_count_as_changes() {
        let before = at("1", "a\nb  \nc\nd\ne\n");
        let after = at("2", "a\r\nb\r\nc\t\r\nd\r\ne\r\n");
        assert_eq!(
            judge(Some(3), Some(&before), Some(&after), End::Merged),
            (Outcome::Ignored, Basis::WindowKept)
        );
        let indented = at("3", "a\n  b\nc\nd\ne\n");
        assert_eq!(
            judge(Some(3), Some(&before), Some(&indented), End::Merged),
            (Outcome::Fixed, Basis::WindowChanged)
        );
    }

    #[test]
    fn a_finding_with_several_places_is_fixed_only_when_every_place_changed() {
        let before = at("1", BEFORE);
        let changed = at("2", "a\nb\nc\nD\ne\nf\ng\n");
        let fixed_here = judge(Some(4), Some(&before), Some(&changed), End::Merged);
        let kept_there = judge(Some(4), Some(&before), Some(&before), End::Merged);
        let gone = judge(Some(2), Some(&before), None, End::Merged);
        let unreadable = judge(Some(2), None, Some(&before), End::Merged);
        assert_eq!(
            judge_places([fixed_here, kept_there]),
            (Outcome::Ignored, Basis::WindowKept),
            "fixed at its first place only"
        );
        assert_eq!(
            judge_places([fixed_here, gone]),
            (Outcome::Fixed, Basis::WindowChanged),
            "fixed at every place, the first place's basis"
        );
        assert_eq!(
            judge_places([fixed_here, unreadable, kept_there]),
            (Outcome::Ignored, Basis::WindowKept),
            "one place kept settles it"
        );
        assert_eq!(
            judge_places([fixed_here, unreadable]),
            (Outcome::Unknown, Basis::Unreadable)
        );
        let closed = judge(None, Some(&before), Some(&before), End::Closed);
        assert_eq!(
            judge_places([gone, closed]),
            (Outcome::Dropped, Basis::FileKept)
        );
        assert_eq!(
            judge_places([kept_there]),
            kept_there,
            "one place as before"
        );
    }

    #[test]
    fn a_stored_findings_other_places_are_read_from_its_locations() {
        let finding = serde_json::json!({ "file": "a.rs", "line": 1, "locations": [
            { "file": "b.rs", "line": 4 }, { "file": "c.rs" }, { "line": 2 },
        ] });
        assert_eq!(
            more_places(&finding),
            [("b.rs".to_owned(), Some(4)), ("c.rs".to_owned(), None)]
        );
        assert!(more_places(&serde_json::json!({ "file": "a.rs" })).is_empty());
    }

    #[test]
    fn contents_answers_decode_and_paths_are_encoded() {
        let file = serde_json::json!({ "type": "file", "sha": "abc", "size": 6,
                                       "encoding": "base64", "content": "YQpi\nCg==\n" });
        assert_eq!(file_from(&file), at("abc", "a\nb\n"));
        let dir = serde_json::json!([]);
        assert_eq!(file_from(&dir).text, None);
        assert_eq!(encode_path("src/a b/ü.rs"), "src/a%20b/%C3%BC.rs");
        assert_eq!(encode_path("/x#y?.rs"), "x%23y%3F.rs");
    }
}
