//! Features: what each project repository defines in `.thrum/features/` on its
//! default branch, as the board last read it, and what verify proved of each sub-feature.
//!
//! - **Reading** ([`refresh_project`], [`refresh_repository`]): through the org's GitHub App on
//!   the repository's owner, else the board's token, the default branch's commit, then the
//!   directory and each file at that commit. On a push to the default branch ([`on_push`]), on
//!   staff's refresh, and lazily when staff read the features and the last read is older than
//!   [`STALE_MINUTES`]. A read that fails keeps the last good features and says why on the
//!   repository's source.
//! - **Keeping** ([`store`]): per repository, its source (commit, index, problems) and one row
//!   per file, with its text, the parsed sections and its problems; a file gone from the
//!   branch goes from the board. Results stay, keyed by repository and slug.
//! - **Showing** ([`view`], [`feature_view`]): staff only, under the project's feature map.

use std::collections::BTreeMap;

use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_protocol::{FEATURES_DIR, Feature, FeatureProblem, FeatureSet, read_features};
use uuid::Uuid;

use crate::AppState;
use crate::db::ProjectRow;
use crate::error::{AppError, AppResult};

/// How old the last read may be before staff's read reads again.
pub const STALE_MINUTES: i64 = 60;
/// The largest file the board reads; a feature file is far smaller.
const MAX_FILE_BYTES: u64 = 200_000;
/// The most files of one directory the board reads.
const MAX_FILES: usize = thrum_protocol::feature::MAX_FEATURES + 1;
/// The most results of one sub-feature a feature's page lists.
const HISTORY: i64 = 10;
/// The longest error a source keeps.
const ERROR_MAX: usize = 500;

/// What started a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Push,
    Refresh,
    Lazy,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Trigger::Push => "push",
            Trigger::Refresh => "refresh",
            Trigger::Lazy => "lazy",
        }
    }
}

/// A repository of a project the board may read features of.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Repo {
    pub id: Uuid,
    pub org_id: Uuid,
    pub project_id: Uuid,
    pub name: String,
    pub github_full_name: Option<String>,
}

const REPO_COLUMNS: &str = "r.id, p.org_id, r.project_id, r.name, r.github_full_name";

/// The project's repositories, by name.
pub async fn repos_of(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Vec<Repo>> {
    let sql = format!(
        "SELECT {REPO_COLUMNS} FROM repositories r JOIN projects p ON p.id = r.project_id \
         WHERE r.project_id = $1 ORDER BY r.name"
    );
    Ok(sqlx::query_as(&sql)
        .bind(project_id)
        .fetch_all(conn)
        .await?)
}

// ---------------------------------------------------------------------------------------
// Reading from GitHub

/// One GET against GitHub's API: the answer, `None` for a 404, an error for anything else.
pub(crate) async fn fetch(
    state: &AppState,
    token: &str,
    path: &str,
) -> Result<Option<Value>, String> {
    let url = format!("{}{path}", state.config.github_api.trim_end_matches('/'));
    let res = state
        .http
        .get(&url)
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("GitHub did not answer for {path}: {e}"))?;
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !res.status().is_success() {
        return Err(format!("GitHub answered {} for {path}", res.status()));
    }
    res.json()
        .await
        .map(Some)
        .map_err(|e| format!("GitHub's answer for {path} is not JSON: {e}"))
}

/// What one read of a repository found.
#[derive(Debug, Clone)]
pub struct Read {
    pub branch: String,
    pub sha: String,
    pub set: FeatureSet,
}

/// Read `full` (`owner/name`) with `token`: its default branch, the commit it stands at, and
/// `.thrum/features/` at that commit (none when the directory is absent). `known`: the commit
/// the board read last; when the branch still stands there, `Ok(None)`.
async fn read_github(
    state: &AppState,
    token: &str,
    full: &str,
    known: Option<&str>,
) -> Result<Option<Read>, String> {
    let repo = fetch(state, token, &format!("/repos/{full}"))
        .await?
        .ok_or_else(|| format!("GitHub has no repository {full} the board may read"))?;
    let branch = repo["default_branch"]
        .as_str()
        .filter(|b| !b.is_empty())
        .ok_or_else(|| format!("GitHub names no default branch of {full}"))?
        .to_owned();
    let commit = fetch(state, token, &format!("/repos/{full}/commits/{branch}"))
        .await?
        .ok_or_else(|| format!("{full} has no branch {branch}"))?;
    let sha = commit["sha"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("GitHub names no commit of {full}'s {branch}"))?
        .to_owned();
    if known == Some(sha.as_str()) {
        return Ok(None);
    }
    let listing = fetch(
        state,
        token,
        &format!("/repos/{full}/contents/{FEATURES_DIR}?ref={sha}"),
    )
    .await?;
    let mut files = Vec::new();
    let mut ignored = Vec::new();
    if let Some(listing) = listing {
        let entries = listing
            .as_array()
            .ok_or_else(|| format!("{FEATURES_DIR} of {full} is not a directory"))?;
        for e in entries.iter().take(MAX_FILES) {
            let name = e["name"].as_str().unwrap_or_default().to_owned();
            if e["type"] != "file" {
                ignored.push(format!("{name} is not a file"));
                continue;
            }
            if !name.ends_with(".md") {
                ignored.push(format!("{name} is not a Markdown file"));
                continue;
            }
            if e["size"].as_u64().unwrap_or(0) > MAX_FILE_BYTES {
                ignored.push(format!("{name} is larger than {MAX_FILE_BYTES} bytes"));
                continue;
            }
            let path = e["path"]
                .as_str()
                .map_or_else(|| format!("{FEATURES_DIR}/{name}"), str::to_owned);
            let file = fetch(
                state,
                token,
                &format!("/repos/{full}/contents/{path}?ref={sha}"),
            )
            .await?
            .ok_or_else(|| format!("{path} of {full} went away while it was read"))?;
            let text = decode(&file).map_err(|e| format!("{path} of {full}: {e}"))?;
            files.push((name, text));
        }
        if entries.len() > MAX_FILES {
            ignored.push(format!(
                "more than {MAX_FILES} files: the rest were not read"
            ));
        }
    }
    let mut set = read_features(&files);
    set.ignored.splice(0..0, ignored);
    Ok(Some(Read { branch, sha, set }))
}

/// A file's text from GitHub's contents answer: base64 of UTF-8.
fn decode(file: &Value) -> Result<String, String> {
    if file["encoding"] != "base64" {
        return Err("GitHub did not send its content".to_owned());
    }
    let packed: String = file["content"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(packed)
        .map_err(|e| format!("its content is not base64: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "it is not UTF-8 text".to_owned())
}

/// What a refresh did, per repository.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Refreshed {
    pub repository: String,
    /// `read`, `unchanged`, `failed`, `skipped` (no GitHub name).
    pub outcome: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    pub features: usize,
}

/// Read `repo`'s features from GitHub and keep them; a failure is kept on its source.
pub async fn refresh_repository(state: &AppState, repo: &Repo, trigger: Trigger) -> Refreshed {
    let mut done = Refreshed {
        repository: repo.name.clone(),
        outcome: "skipped",
        error: None,
        sha: None,
        features: 0,
    };
    let Some(full) = repo.github_full_name.as_deref() else {
        return done;
    };
    let known: Option<String> = if trigger == Trigger::Refresh {
        None
    } else {
        sqlx::query_scalar("SELECT sha FROM feature_sources WHERE repository_id = $1")
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten()
            .flatten()
    };
    let read = match crate::integrations::github_app::for_repository(
        state,
        repo.org_id,
        full,
        &[crate::integrations::history::TOKEN_ENV],
    )
    .await
    {
        Ok(Some(credential)) => {
            read_github(state, credential.token(), full, known.as_deref()).await
        }
        Ok(None) => Err(crate::integrations::history::NO_CREDENTIALS.to_owned()),
        Err(e) => Err(format!("{e:#}")),
    };
    let kept = match read {
        Ok(Some(read)) => {
            done.outcome = "read";
            done.sha = Some(read.sha.clone());
            done.features = read.set.features.len();
            store(state, repo, trigger, &read).await
        }
        Ok(None) => {
            done.outcome = "unchanged";
            done.sha = known;
            touch(state, repo, trigger).await
        }
        Err(e) => {
            done.outcome = "failed";
            done.error = Some(e.chars().take(ERROR_MAX).collect());
            failed(
                state,
                repo,
                trigger,
                done.error.as_deref().unwrap_or_default(),
            )
            .await
        }
    };
    if let Err(e) = kept {
        tracing::warn!(repository = %repo.name, error = %e.message, "keeping features failed");
        done.outcome = "failed";
        done.error = Some(e.message);
    }
    done
}

/// Read every repository of `project` that has a GitHub name.
pub async fn refresh_project(
    state: &AppState,
    project_id: Uuid,
    trigger: Trigger,
) -> AppResult<Vec<Refreshed>> {
    let repos = {
        let mut conn = state.db.acquire().await?;
        repos_of(&mut conn, project_id).await?
    };
    let mut out = Vec::new();
    for repo in repos.iter().filter(|r| r.github_full_name.is_some()) {
        out.push(refresh_repository(state, repo, trigger).await);
    }
    Ok(out)
}

/// Whether a repository of `project_id` with a GitHub name was never read, or not within
/// [`STALE_MINUTES`].
pub async fn is_stale(conn: &mut PgConnection, project_id: Uuid) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM repositories r \
                        LEFT JOIN feature_sources s ON s.repository_id = r.id \
                        WHERE r.project_id = $1 AND r.github_full_name IS NOT NULL \
                          AND (s.updated_at IS NULL OR s.updated_at < now() - make_interval(mins => $2)))",
    )
    .bind(project_id)
    .bind(i32::try_from(STALE_MINUTES).unwrap_or(60))
    .fetch_one(conn)
    .await?)
}

/// A push to the default branch of one of the org's repositories (the org's webhook or the
/// app's): read its features again. Other branches, tags and repositories the board does not
/// know change nothing.
pub async fn on_push(state: &AppState, org_id: Uuid, payload: &Value) -> Value {
    let full = payload["repository"]["full_name"]
        .as_str()
        .unwrap_or_default();
    let default = payload["repository"]["default_branch"]
        .as_str()
        .unwrap_or_default();
    let pushed = payload["ref"].as_str().unwrap_or_default();
    if full.is_empty() || default.is_empty() || pushed != format!("refs/heads/{default}") {
        return json!({ "features": "not the default branch" });
    }
    let repos: Vec<Repo> = {
        let sql = format!(
            "SELECT {REPO_COLUMNS} FROM repositories r JOIN projects p ON p.id = r.project_id \
             WHERE p.org_id = $1 AND lower(r.github_full_name) = lower($2) ORDER BY r.name"
        );
        match sqlx::query_as(&sql)
            .bind(org_id)
            .bind(full)
            .fetch_all(&state.db)
            .await
        {
            Ok(r) => r,
            Err(e) => return json!({ "features": format!("not read: {e}") }),
        }
    };
    let mut done = Vec::new();
    for repo in &repos {
        done.push(refresh_repository(state, repo, Trigger::Push).await);
    }
    json!({ "features": done })
}

// ---------------------------------------------------------------------------------------
// Keeping

fn problems_json(problems: &[FeatureProblem]) -> Value {
    json!(problems)
}

/// Keep what one read found: the source, and the files as they are now. A file gone from the
/// branch goes; results stay.
async fn store(state: &AppState, repo: &Repo, trigger: Trigger, read: &Read) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO feature_sources (repository_id, org_id, project_id, branch, sha, read_at, \
                                      trigger, error, error_at, readme, readme_problems, ignored, \
                                      updated_at) \
         VALUES ($1, $2, $3, $4, $5, now(), $6, NULL, NULL, $7, $8, $9, now()) \
         ON CONFLICT (repository_id) DO UPDATE SET branch = $4, sha = $5, read_at = now(), \
             trigger = $6, error = NULL, error_at = NULL, readme = $7, readme_problems = $8, \
             ignored = $9, updated_at = now()",
    )
    .bind(repo.id)
    .bind(repo.org_id)
    .bind(repo.project_id)
    .bind(&read.branch)
    .bind(&read.sha)
    .bind(trigger.as_str())
    .bind(read.set.index.as_deref())
    .bind(Json(problems_json(&read.set.index_problems)))
    .bind(Json(json!(read.set.ignored)))
    .execute(&mut *tx)
    .await?;
    let slugs: Vec<String> = read.set.features.iter().map(|f| f.slug.clone()).collect();
    sqlx::query("DELETE FROM features WHERE repository_id = $1 AND NOT (slug = ANY($2))")
        .bind(repo.id)
        .bind(&slugs)
        .execute(&mut *tx)
        .await?;
    for f in &read.set.features {
        if !thrum_protocol::is_slug(&f.slug) {
            continue;
        }
        sqlx::query(
            "INSERT INTO features (id, org_id, project_id, repository_id, slug, path, text, \
                                   parsed, problems, warnings, source_sha, read_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now()) \
             ON CONFLICT (repository_id, slug) DO UPDATE SET path = $6, text = $7, parsed = $8, \
                 problems = $9, warnings = $10, source_sha = $11, read_at = now(), \
                 updated_at = now()",
        )
        .bind(Uuid::new_v4())
        .bind(repo.org_id)
        .bind(repo.project_id)
        .bind(repo.id)
        .bind(&f.slug)
        .bind(format!("{FEATURES_DIR}/{}", f.file))
        .bind(&f.text)
        .bind(f.feature.as_ref().map(Json))
        .bind(Json(problems_json(&f.problems)))
        .bind(Json(json!(f.warnings)))
        .bind(&read.sha)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A read that found the branch where the board read it last.
async fn touch(state: &AppState, repo: &Repo, trigger: Trigger) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_sources SET trigger = $2, error = NULL, error_at = NULL, \
                                    updated_at = now() WHERE repository_id = $1",
    )
    .bind(repo.id)
    .bind(trigger.as_str())
    .execute(&state.db)
    .await?;
    Ok(())
}

/// A read that failed: why, on the source; the features read before stand.
async fn failed(state: &AppState, repo: &Repo, trigger: Trigger, error: &str) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO feature_sources (repository_id, org_id, project_id, trigger, error, \
                                      error_at, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now(), now()) \
         ON CONFLICT (repository_id) DO UPDATE SET trigger = $4, error = $5, error_at = now(), \
             updated_at = now()",
    )
    .bind(repo.id)
    .bind(repo.org_id)
    .bind(repo.project_id)
    .bind(trigger.as_str())
    .bind(error)
    .execute(&state.db)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Showing

/// A feature file's row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct FeatureRow {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub repository: String,
    pub github_full_name: Option<String>,
    pub slug: String,
    pub path: String,
    pub text: String,
    pub parsed: Option<Json<Feature>>,
    pub problems: Json<Vec<FeatureProblem>>,
    pub warnings: Json<Vec<String>>,
    pub source_sha: String,
    pub read_at: DateTime<Utc>,
}

pub const FEATURE_COLUMNS: &str = "f.id, f.repository_id, r.name AS repository, \
     r.github_full_name, f.slug, f.path, f.text, f.parsed, f.problems, f.warnings, f.source_sha, \
     f.read_at";
pub const FEATURE_FROM: &str = "features f JOIN repositories r ON r.id = f.repository_id";

/// The project's feature files, by repository and slug.
pub async fn rows(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Vec<FeatureRow>> {
    let sql = format!(
        "SELECT {FEATURE_COLUMNS} FROM {FEATURE_FROM} WHERE f.project_id = $1 \
         ORDER BY r.name, f.slug"
    );
    Ok(sqlx::query_as(&sql)
        .bind(project_id)
        .fetch_all(conn)
        .await?)
}

/// One evidence file of a result: an artifact's file (`/artifacts/{id}/files/{name}` serves
/// it).
#[derive(Debug, Clone, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Evidence {
    pub name: String,
    pub media_type: String,
    pub bytes: i64,
}

/// One sub-feature result, as staff read it.
#[derive(Debug, Clone, Serialize)]
pub struct ResultView {
    pub sub_feature: String,
    pub status: String,
    pub at: DateTime<Utc>,
    /// The item whose verify reported it.
    pub item: Option<String>,
    pub artifact_id: Option<Uuid>,
    pub entry_points: Vec<String>,
    pub evidence: Vec<Evidence>,
    pub requests: Vec<String>,
    pub second_view: Option<String>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct ResultRow {
    repository_id: Uuid,
    feature: String,
    sub_feature: String,
    status: String,
    created_at: DateTime<Utc>,
    item: Option<String>,
    artifact_id: Option<Uuid>,
    entry_points: Vec<String>,
    evidence: Json<Vec<Evidence>>,
    requests: Vec<String>,
    second_view: Option<String>,
    reason: Option<String>,
}

const RESULT_COLUMNS: &str = "x.repository_id, x.feature, x.sub_feature, x.status, x.created_at, \
     i.key AS item, x.artifact_id, x.entry_points, x.evidence, x.requests, x.second_view, x.reason";

impl From<ResultRow> for ResultView {
    fn from(r: ResultRow) -> ResultView {
        ResultView {
            sub_feature: r.sub_feature,
            status: r.status,
            at: r.created_at,
            item: r.item,
            artifact_id: r.artifact_id,
            entry_points: r.entry_points,
            evidence: r.evidence.0,
            requests: r.requests,
            second_view: r.second_view,
            reason: r.reason,
        }
    }
}

/// A sub-feature's last proof: its repository, feature, sub-feature, when, by which item.
type ProvedRow = (Uuid, String, String, DateTime<Utc>, Option<String>);

/// The last result of each sub-feature of the project, and the last that proved it, by
/// (repository, feature, sub-feature).
async fn last_results(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<BTreeMap<(Uuid, String, String), (ResultView, Option<ProvedView>)>> {
    let sql = format!(
        "SELECT DISTINCT ON (x.repository_id, x.feature, x.sub_feature) {RESULT_COLUMNS} \
         FROM feature_results x LEFT JOIN items i ON i.id = x.item_id \
         WHERE x.project_id = $1 \
         ORDER BY x.repository_id, x.feature, x.sub_feature, x.created_at DESC, x.id DESC"
    );
    let last: Vec<ResultRow> = sqlx::query_as(&sql)
        .bind(project_id)
        .fetch_all(&mut *conn)
        .await?;
    let proved: Vec<ProvedRow> = sqlx::query_as(
        "SELECT DISTINCT ON (x.repository_id, x.feature, x.sub_feature) \
                x.repository_id, x.feature, x.sub_feature, x.created_at, i.key \
         FROM feature_results x LEFT JOIN items i ON i.id = x.item_id \
         WHERE x.project_id = $1 AND x.status = 'proved' \
         ORDER BY x.repository_id, x.feature, x.sub_feature, x.created_at DESC, x.id DESC",
    )
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut proved: BTreeMap<(Uuid, String, String), ProvedView> = proved
        .into_iter()
        .map(|(r, f, s, at, item)| ((r, f, s), ProvedView { at, item }))
        .collect();
    Ok(last
        .into_iter()
        .map(|r| {
            let key = (r.repository_id, r.feature.clone(), r.sub_feature.clone());
            let p = proved.remove(&key);
            (key, (ResultView::from(r), p))
        })
        .collect())
}

/// When a sub-feature was last proved, and by which item's verify.
#[derive(Debug, Clone, Serialize)]
pub struct ProvedView {
    pub at: DateTime<Utc>,
    pub item: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubFeatureView {
    pub id: String,
    pub text: String,
    /// Its last result; null: no verify reported one.
    pub last: Option<ResultView>,
    pub last_proved: Option<ProvedView>,
    /// Its latest results, newest first (only from `GET …/features/{id}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history: Option<Vec<ResultView>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenRef {
    pub slug: String,
    /// The map entry's title; null: the map has no such entry (a warning on the feature).
    pub title: Option<String>,
}

/// A gotcha or a drift a verify proposed for a feature.
#[derive(Debug, Clone, Serialize)]
pub struct NoteView {
    pub kind: String,
    pub text: String,
    pub item: Option<String>,
    pub at: DateTime<Utc>,
}

/// docs/api.md `Feature`.
#[derive(Debug, Clone, Serialize)]
pub struct FeatureView {
    pub repository: String,
    pub id: String,
    pub path: String,
    /// The file on GitHub at the commit the board read.
    pub url: Option<String>,
    pub title: String,
    pub area: Option<String>,
    pub summary: Option<String>,
    pub screens: Vec<ScreenRef>,
    pub sub_features: Vec<SubFeatureView>,
    pub entry_points: Vec<String>,
    /// Its problems: a file with any is not used.
    pub problems: Vec<FeatureProblem>,
    pub warnings: Vec<String>,
    pub sha: String,
    pub read_at: DateTime<Utc>,
    /// The file's text and the parsed sections (only from `GET …/features/{id}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parsed: Option<Feature>,
    /// The notes verify runs proposed, newest first (only from `GET …/features/{id}`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<Vec<NoteView>>,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SourceView {
    pub repository: String,
    pub github_full_name: Option<String>,
    pub branch: Option<String>,
    pub sha: Option<String>,
    pub read_at: Option<DateTime<Utc>>,
    pub trigger: Option<String>,
    pub error: Option<String>,
    pub error_at: Option<DateTime<Utc>>,
    pub readme_problems: Json<Vec<FeatureProblem>>,
    pub ignored: Json<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub features: usize,
    /// Files with problems, not used.
    pub with_problems: usize,
    /// Sub-features by their last result.
    pub proved: usize,
    pub failed: usize,
    pub unreachable: usize,
    pub not_run: usize,
    /// Sub-features no verify reported on yet.
    pub untested: usize,
}

/// docs/api.md `Features`.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectFeatures {
    pub project: String,
    pub project_name: String,
    pub sources: Vec<SourceView>,
    pub features: Vec<FeatureView>,
    pub counts: Counts,
    /// The upkeep that keeps the files honest.
    pub upkeep: crate::upkeep::UpkeepView,
}

fn blob_url(full: Option<&str>, sha: &str, path: &str) -> Option<String> {
    full.map(|f| format!("https://github.com/{f}/blob/{sha}/{path}"))
}

async fn map_titles(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<BTreeMap<String, String>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT slug, title FROM feature_map_entries WHERE project_id = $1")
            .bind(project_id)
            .fetch_all(conn)
            .await?;
    Ok(rows.into_iter().collect())
}

fn feature_of(
    row: FeatureRow,
    titles: &BTreeMap<String, String>,
    last: &mut BTreeMap<(Uuid, String, String), (ResultView, Option<ProvedView>)>,
    full: bool,
) -> FeatureView {
    let parsed = row.parsed.map(|p| p.0);
    let mut warnings = row.warnings.0;
    let screens: Vec<ScreenRef> = parsed
        .as_ref()
        .map(|p| p.screens.clone())
        .unwrap_or_default()
        .into_iter()
        .map(|slug| {
            let title = titles.get(&slug).cloned();
            if title.is_none() {
                warnings.push(format!("the feature map has no screen {slug}"));
            }
            ScreenRef { slug, title }
        })
        .collect();
    let sub_features = parsed
        .as_ref()
        .map(|p| p.sub_features.clone())
        .unwrap_or_default()
        .into_iter()
        .map(|s| {
            let (last, last_proved) = last
                .remove(&(row.repository_id, row.slug.clone(), s.id.clone()))
                .map_or((None, None), |(l, p)| (Some(l), p));
            SubFeatureView {
                id: s.id,
                text: s.text,
                last,
                last_proved,
                history: None,
            }
        })
        .collect();
    FeatureView {
        url: blob_url(row.github_full_name.as_deref(), &row.source_sha, &row.path),
        repository: row.repository,
        title: parsed
            .as_ref()
            .map_or_else(|| row.slug.clone(), |p| p.title.clone()),
        id: row.slug,
        path: row.path,
        area: parsed.as_ref().map(|p| p.area.clone()),
        summary: parsed.as_ref().map(|p| p.summary.clone()),
        screens,
        sub_features,
        entry_points: parsed
            .as_ref()
            .map(|p| p.entry_points.clone())
            .unwrap_or_default(),
        problems: row.problems.0,
        warnings,
        sha: row.source_sha,
        read_at: row.read_at,
        text: full.then_some(row.text),
        parsed: if full { parsed } else { None },
        notes: None,
    }
}

/// The project's features as staff read them (docs/api.md `Features`).
pub async fn view(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<ProjectFeatures> {
    let sources: Vec<SourceView> = sqlx::query_as(
        "SELECT r.name AS repository, r.github_full_name, s.branch, s.sha, s.read_at, s.trigger, \
                s.error, s.error_at, coalesce(s.readme_problems, '[]') AS readme_problems, \
                coalesce(s.ignored, '[]') AS ignored \
         FROM repositories r LEFT JOIN feature_sources s ON s.repository_id = r.id \
         WHERE r.project_id = $1 ORDER BY r.name",
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;
    let titles = map_titles(conn, project.id).await?;
    let mut last = last_results(conn, project.id).await?;
    let mut features: Vec<FeatureView> = rows(conn, project.id)
        .await?
        .into_iter()
        .map(|r| feature_of(r, &titles, &mut last, false))
        .collect();
    features.sort_by(|a, b| {
        (a.area.as_deref().unwrap_or("~"), &a.title, &a.repository).cmp(&(
            b.area.as_deref().unwrap_or("~"),
            &b.title,
            &b.repository,
        ))
    });
    let mut counts = Counts {
        features: features.len(),
        ..Counts::default()
    };
    for f in &features {
        if !f.problems.is_empty() {
            counts.with_problems += 1;
        }
        for s in &f.sub_features {
            match s.last.as_ref().map(|l| l.status.as_str()) {
                Some("proved") => counts.proved += 1,
                Some("failed") => counts.failed += 1,
                Some("unreachable") => counts.unreachable += 1,
                Some(_) => counts.not_run += 1,
                None => counts.untested += 1,
            }
        }
    }
    Ok(ProjectFeatures {
        project: project.slug.clone(),
        project_name: project.name.clone(),
        sources,
        features,
        counts,
        upkeep: crate::upkeep::view(conn, project).await?,
    })
}

/// One feature with its text, each sub-feature's latest results and the notes runs proposed;
/// `repository` picks one when two repositories define `id`.
pub async fn feature_view(
    conn: &mut PgConnection,
    project: &ProjectRow,
    id: &str,
    repository: Option<&str>,
) -> AppResult<FeatureView> {
    let mut found: Vec<FeatureRow> = rows(conn, project.id)
        .await?
        .into_iter()
        .filter(|r| r.slug == id && repository.is_none_or(|n| r.repository == n))
        .collect();
    let row = match found.len() {
        0 => return Err(AppError::not_found(format!("no feature {id}"))),
        1 => found.remove(0),
        _ => {
            return Err(AppError::conflict(format!(
                "{} repositories define {id}: name one with ?repository=",
                found.len()
            )));
        }
    };
    let repository_id = row.repository_id;
    let titles = map_titles(conn, project.id).await?;
    let mut last = last_results(conn, project.id).await?;
    let mut view = feature_of(row, &titles, &mut last, true);
    for s in &mut view.sub_features {
        let sql = format!(
            "SELECT {RESULT_COLUMNS} FROM feature_results x LEFT JOIN items i ON i.id = x.item_id \
             WHERE x.repository_id = $1 AND x.feature = $2 AND x.sub_feature = $3 \
             ORDER BY x.created_at DESC, x.id DESC LIMIT $4"
        );
        let history: Vec<ResultRow> = sqlx::query_as(&sql)
            .bind(repository_id)
            .bind(&view.id)
            .bind(&s.id)
            .bind(HISTORY)
            .fetch_all(&mut *conn)
            .await?;
        s.history = Some(history.into_iter().map(ResultView::from).collect());
    }
    let notes: Vec<(Json<Value>, Option<String>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT r.notes, i.key, r.created_at FROM feature_runs r JOIN items i ON i.id = r.item_id \
         WHERE r.project_id = $1 AND jsonb_array_length(r.notes) > 0 \
         ORDER BY r.created_at DESC LIMIT 30",
    )
    .bind(project.id)
    .fetch_all(&mut *conn)
    .await?;
    let repo_name = view.repository.clone();
    view.notes = Some(
        notes
            .into_iter()
            .flat_map(|(n, item, at)| {
                let id = view.id.clone();
                let repo_name = repo_name.clone();
                n.0.as_array()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(move |n| {
                        n["feature"] == id.as_str()
                            && n["repository"]
                                .as_str()
                                .is_none_or(|r| r == repo_name.as_str())
                    })
                    .map(move |n| NoteView {
                        kind: n["kind"].as_str().unwrap_or("drift").to_owned(),
                        text: n["text"].as_str().unwrap_or_default().to_owned(),
                        item: item.clone(),
                        at,
                    })
            })
            .collect(),
    );
    Ok(view)
}

/// When staff's read finds a repository not read lately, read it first (a lazy read).
pub async fn read_if_stale(state: &AppState, project_id: Uuid) -> AppResult<()> {
    let stale = {
        let mut conn = state.db.acquire().await?;
        is_stale(&mut conn, project_id).await?
    };
    if stale {
        let since = Utc::now() - Duration::minutes(STALE_MINUTES);
        let repos = {
            let mut conn = state.db.acquire().await?;
            repos_of(&mut conn, project_id).await?
        };
        for repo in repos.iter().filter(|r| r.github_full_name.is_some()) {
            let read_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT updated_at FROM feature_sources WHERE repository_id = $1",
            )
            .bind(repo.id)
            .fetch_optional(&state.db)
            .await?;
            if read_at.is_none_or(|t| t < since) {
                refresh_repository(state, repo, Trigger::Lazy).await;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_from_githubs_base64_lines() {
        let file = json!({ "encoding": "base64", "content": "IyBG\nZWF0\ndXJl\n" });
        assert_eq!(decode(&file).unwrap(), "# Feature");
        assert!(decode(&json!({ "encoding": "none" })).is_err());
        assert_eq!(
            blob_url(Some("o/r"), "abc", ".thrum/features/x.md").unwrap(),
            "https://github.com/o/r/blob/abc/.thrum/features/x.md"
        );
    }
}

// ---------------------------------------------------------------------------------------
// One item's features

/// The features the approved spec of `item` (a part's item's for a part) names.
pub async fn spec_features(
    conn: &mut PgConnection,
    item: &crate::db::ItemRow,
) -> AppResult<Vec<thrum_protocol::FeatureChange>> {
    let mut spec = item
        .approved
        .0
        .get(&thrum_lifecycle::StationKind::Spec)
        .copied();
    if spec.is_none() {
        if let Some(parent) = item.parent_id {
            let parent = crate::db::item_by_id(conn, parent, false).await?;
            spec = parent
                .approved
                .0
                .get(&thrum_lifecycle::StationKind::Spec)
                .copied();
        }
    }
    let Some(spec) = spec else {
        return Ok(Vec::new());
    };
    let payload: Option<Json<thrum_protocol::Artifact>> =
        sqlx::query_scalar("SELECT payload FROM artifacts WHERE id = $1")
            .bind(spec)
            .fetch_optional(conn)
            .await?;
    Ok(payload.map(|a| a.0.features).unwrap_or_default())
}

/// A feature the item's approved spec names, as the item shows it.
#[derive(Debug, Clone, Serialize)]
pub struct NamedView {
    pub id: String,
    /// Its repository: the spec's, else the one that defines it; null when none does.
    pub repository: Option<String>,
    pub change: thrum_protocol::FeatureChangeKind,
    /// The sub-features the spec names; empty: all.
    pub sub_features: Vec<String>,
    /// The feature's title, when a repository defines it.
    pub title: Option<String>,
}

/// One sub-feature's result of one verify run.
#[derive(Debug, Clone, Serialize)]
pub struct RunResult {
    pub feature: String,
    pub repository: String,
    #[serde(flatten)]
    pub result: ResultView,
}

/// What one verify run of the item reported of its features.
#[derive(Debug, Clone, Serialize)]
pub struct RunView {
    pub artifact_id: Uuid,
    pub at: DateTime<Utc>,
    pub results: Vec<RunResult>,
    pub notes: Value,
    pub left_out: Value,
}

/// A verify run's row: its artifact, when, its notes, what of it did not hold.
type RunRow = (Uuid, DateTime<Utc>, Json<Value>, Json<Value>);

/// docs/api.md `ItemFeatures`.
#[derive(Debug, Clone, Serialize)]
pub struct ItemFeatures {
    pub named: Vec<NamedView>,
    /// Newest first.
    pub runs: Vec<RunView>,
    pub deploy: Option<crate::doctor::DeployWait>,
}

/// What `item`'s spec named of the project's features, what its verify runs reported, and
/// what its verify waits for.
pub async fn item_features(
    conn: &mut PgConnection,
    item: &crate::db::ItemRow,
) -> AppResult<ItemFeatures> {
    let rows = rows(conn, item.project_id).await?;
    let named = spec_features(conn, item)
        .await?
        .into_iter()
        .map(|c| {
            let found = rows.iter().find(|r| {
                r.slug == c.id && c.repository.as_deref().is_none_or(|n| r.repository == n)
            });
            NamedView {
                repository: c
                    .repository
                    .clone()
                    .or_else(|| found.map(|r| r.repository.clone())),
                title: found.and_then(|r| r.parsed.as_ref().map(|p| p.0.title.clone())),
                id: c.id,
                change: c.change,
                sub_features: c.sub_features,
            }
        })
        .collect();
    let runs: Vec<RunRow> = sqlx::query_as(
        "SELECT artifact_id, created_at, notes, left_out FROM feature_runs \
         WHERE item_id = $1 OR item_id IN (SELECT id FROM items WHERE parent_id = $1) \
         ORDER BY created_at DESC LIMIT 20",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for (artifact_id, at, notes, left_out) in runs {
        let sql = format!(
            "SELECT {RESULT_COLUMNS}, r.name AS repository FROM feature_results x \
             LEFT JOIN items i ON i.id = x.item_id JOIN repositories r ON r.id = x.repository_id \
             WHERE x.artifact_id = $1 ORDER BY x.id"
        );
        let results: Vec<(ResultRow, String)> = sqlx::query(&sql)
            .bind(artifact_id)
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .map(|row| {
                use sqlx::{FromRow, Row};
                let repository: String = row.get("repository");
                ResultRow::from_row(&row).map(|r| (r, repository))
            })
            .collect::<Result<_, _>>()?;
        out.push(RunView {
            artifact_id,
            at,
            results: results
                .into_iter()
                .map(|(r, repository)| RunResult {
                    feature: r.feature.clone(),
                    repository,
                    result: ResultView::from(r),
                })
                .collect(),
            notes: notes.0,
            left_out: left_out.0,
        });
    }
    Ok(ItemFeatures {
        named,
        runs: out,
        deploy: crate::doctor::wait_of(conn, item.id).await?,
    })
}

// ---------------------------------------------------------------------------------------
// What a job carries

/// Room the lines of the features not carried in full keep, out of
/// [`thrum_protocol::FEATURES_MAX_CHARS`].
const INDEX_RESERVE: usize = 2_000;
/// The most features like the item a plan or spec gets in full.
const LIKE_ITEM: usize = 3;

fn words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .collect()
}

/// How much `feature` is like `item`: the words they share.
fn likeness(item: &crate::db::ItemRow, feature: &Feature) -> usize {
    let mine = words(&format!("{} {}", item.title, item.body));
    let theirs = words(&format!(
        "{} {} {} {} {}",
        feature.id.replace('-', " "),
        feature.title,
        feature.area,
        feature.summary,
        feature
            .sub_features
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    ));
    mine.intersection(&theirs).count()
}

/// The project's features as a job of `station` on `item` carries them: for verify,
/// spec, plan and build, the ones the item's approved spec names in full (with what it said and
/// the sub-features to prove, and each one's last result); before a spec, for plan and spec,
/// the ones most like the item; a line for each other feature; for verify, the repositories'
/// indexes; all within [`thrum_protocol::FEATURES_MAX_CHARS`]. A file with problems is not
/// used. `None` when no repository defines a feature that holds.
pub async fn for_job(
    conn: &mut PgConnection,
    item: &crate::db::ItemRow,
    station: thrum_lifecycle::StationKind,
) -> AppResult<Option<thrum_protocol::JobFeatures>> {
    use thrum_lifecycle::StationKind as K;
    use thrum_protocol::{
        FEATURES_MAX_CHARS, FeatureChangeKind, FeatureIndexText, FeatureLine, JobFeature,
        JobFeatures, SubFeatureLast, SubFeatureStatus,
    };
    if !matches!(station, K::Verify | K::Spec | K::Plan | K::Build) {
        return Ok(None);
    }
    let usable: Vec<(FeatureRow, Feature)> = rows(conn, item.project_id)
        .await?
        .into_iter()
        .filter_map(|r| {
            let f = r.parsed.as_ref()?.0.clone();
            r.problems.0.is_empty().then_some((r, f))
        })
        .collect();
    if usable.is_empty() {
        return Ok(None);
    }
    let named = spec_features(conn, item).await?;
    let mut last = last_results(conn, item.project_id).await?;
    // The features carried in full, in order: the spec's, else (plan, spec) the likest.
    let mut full: Vec<(usize, Option<&thrum_protocol::FeatureChange>)> = Vec::new();
    for c in &named {
        let found = usable.iter().position(|(r, _)| {
            r.slug == c.id && c.repository.as_deref().is_none_or(|n| r.repository == n)
        });
        if let Some(i) = found {
            if !full.iter().any(|(j, _)| *j == i) {
                full.push((i, Some(c)));
            }
        }
    }
    if named.is_empty() && matches!(station, K::Plan | K::Spec) {
        let mut scored: Vec<(usize, usize)> = usable
            .iter()
            .enumerate()
            .map(|(i, (_, f))| (likeness(item, f), i))
            .filter(|(score, _)| *score > 0)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        full.extend(scored.into_iter().take(LIKE_ITEM).map(|(_, i)| (i, None)));
    }
    let mut out = JobFeatures {
        named: Vec::new(),
        index: Vec::new(),
        readme: Vec::new(),
        omitted: 0,
    };
    let room = FEATURES_MAX_CHARS.saturating_sub(INDEX_RESERVE);
    for (i, change) in &full {
        let (row, f) = &usable[*i];
        let ids = f.sub_feature_ids();
        let prove: Vec<String> = match change {
            None => Vec::new(),
            Some(c) if c.change == FeatureChangeKind::Remove => Vec::new(),
            Some(c) if c.sub_features.is_empty() => ids.clone(),
            Some(c) => c
                .sub_features
                .iter()
                .filter(|s| ids.contains(s))
                .cloned()
                .collect(),
        };
        let feature = JobFeature {
            repository: row.repository.clone(),
            id: row.slug.clone(),
            title: f.title.clone(),
            area: f.area.clone(),
            path: row.path.clone(),
            sha: row.source_sha.clone(),
            text: row.text.clone(),
            change: change.map(|c| c.change),
            prove,
            last: ids
                .iter()
                .filter_map(|s| {
                    let (l, _) = last.remove(&(row.repository_id, row.slug.clone(), s.clone()))?;
                    Some(SubFeatureLast {
                        id: s.clone(),
                        status: SubFeatureStatus::parse(&l.status)?,
                        at: l.at,
                        item: l.item,
                    })
                })
                .collect(),
        };
        let mut with = out.clone();
        with.named.push(feature);
        if with.chars() <= room {
            out = with;
        }
    }
    for (row, f) in &usable {
        if out
            .named
            .iter()
            .any(|n| n.repository == row.repository && n.id == row.slug)
        {
            continue;
        }
        let line = FeatureLine {
            repository: row.repository.clone(),
            id: row.slug.clone(),
            title: f.title.clone(),
            area: f.area.clone(),
        };
        if out.chars() + line.chars() <= FEATURES_MAX_CHARS {
            out.index.push(line);
        } else {
            out.omitted += 1;
        }
    }
    if station == K::Verify {
        let readmes: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT r.name, s.readme FROM feature_sources s JOIN repositories r \
             ON r.id = s.repository_id WHERE s.project_id = $1 ORDER BY r.name",
        )
        .bind(item.project_id)
        .fetch_all(&mut *conn)
        .await?;
        for (repository, text) in readmes {
            let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            let readme = FeatureIndexText { repository, text };
            if out.chars() + readme.text.chars().count() <= FEATURES_MAX_CHARS {
                out.readme.push(readme);
            }
        }
    }
    Ok((!out.is_empty()).then_some(out))
}

// ---------------------------------------------------------------------------------------
// What verify proved

/// Keep what a verify artifact's `feature-results.json` says of the features its job named, in the
/// artifact's transaction: one row per sub-feature result, its evidence the
/// artifact's files it names, and the run's notes. A result for a feature the job did not name,
/// or evidence that is no file of the run, is left out and said.
pub async fn from_artifact(
    conn: &mut PgConnection,
    files: &crate::files::FileStore,
    job: &crate::db::JobRow,
    artifact: &thrum_protocol::Artifact,
) -> AppResult<()> {
    use thrum_protocol::{FEATURE_RESULTS_FILE, FeatureResults};
    if job.payload.station.kind != thrum_lifecycle::StationKind::Verify {
        return Ok(());
    }
    let Some(file) = artifact
        .files
        .iter()
        .find(|f| f.name == FEATURE_RESULTS_FILE)
    else {
        return Ok(());
    };
    let item = crate::db::item_by_id(conn, job.item_id, false).await?;
    let mut left_out = Vec::new();
    let value: Option<Value> = match files.get(&file.sha256).await {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(v) if v["schema"] == "feature-results/v1" => Some(v),
            Ok(_) => {
                left_out.push("the file is not feature-results/v1".to_owned());
                None
            }
            Err(e) => {
                left_out.push(format!("the file is not JSON: {e}"));
                None
            }
        },
        Err(e) => {
            left_out.push(format!("the file could not be read: {e}"));
            None
        }
    };
    let (results, said) = value
        .as_ref()
        .map_or((None, Vec::new()), FeatureResults::salvage);
    left_out.extend(said);
    let named: Vec<(String, String)> = job
        .payload
        .features
        .as_ref()
        .map(|f| {
            f.named
                .iter()
                .map(|n| (n.repository.clone(), n.id.clone()))
                .collect()
        })
        .unwrap_or_default();
    let repos = repos_of(conn, item.project_id).await?;
    let mut notes = Vec::new();
    if let Some(results) = &results {
        for f in &results.features {
            let target = named
                .iter()
                .find(|(r, id)| *id == f.id && f.repository.as_deref().is_none_or(|n| n == r));
            let Some((repository, _)) = target else {
                left_out.push(format!("{}: the job named no such feature", f.id));
                continue;
            };
            let Some(repo) = repos.iter().find(|r| &r.name == repository) else {
                continue;
            };
            for s in &f.sub_features {
                let mut evidence = Vec::new();
                for name in &s.evidence {
                    match artifact.files.iter().find(|x| &x.name == name) {
                        Some(x) => evidence.push(Evidence {
                            name: x.name.clone(),
                            media_type: x.media_type.clone(),
                            bytes: i64::try_from(x.bytes).unwrap_or(i64::MAX),
                        }),
                        None => left_out.push(format!(
                            "{} › {}: evidence {name} is no file of the run",
                            f.id, s.id
                        )),
                    }
                }
                sqlx::query(
                    "INSERT INTO feature_results (org_id, project_id, repository_id, feature, \
                         sub_feature, status, item_id, job_id, artifact_id, entry_points, \
                         evidence, requests, second_view, reason) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
                )
                .bind(job.org_id)
                .bind(item.project_id)
                .bind(repo.id)
                .bind(&f.id)
                .bind(&s.id)
                .bind(s.status.as_str())
                .bind(item.id)
                .bind(job.id)
                .bind(artifact.id)
                .bind(&s.entry_points)
                .bind(Json(&evidence))
                .bind(&s.requests)
                .bind(s.second_view.as_deref())
                .bind(s.reason.as_deref())
                .execute(&mut *conn)
                .await?;
            }
        }
        notes = results.notes.clone();
    }
    sqlx::query(
        "INSERT INTO feature_runs (artifact_id, org_id, project_id, item_id, job_id, notes, \
                                   left_out) VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (artifact_id) DO NOTHING",
    )
    .bind(artifact.id)
    .bind(job.org_id)
    .bind(item.project_id)
    .bind(item.id)
    .bind(job.id)
    .bind(Json(&notes))
    .bind(Json(&left_out))
    .execute(&mut *conn)
    .await?;
    Ok(())
}
