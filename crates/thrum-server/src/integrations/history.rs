//! The org's repositories as GitHub tells it: pull requests and the commits on each default
//! branch, read every few minutes for insights, each repository with its own credential: the
//! org's GitHub App installation on its owner, else the board's token (`THRUM_GITHUB_TOKEN`). GitHub logins are kept, never emails. A repository that cannot be read is
//! recorded on its row for staff, and the others are still read.
//!
//! A pull request that changed since the last read and is linked to an item or a part moves
//! it as GitHub's webhook would ([`crate::integrations::forge::apply_sync`]): a board the webhooks cannot
//! reach still sees merges, drafts and pushes. Its releases are matched to what
//! they contain as the webhook's are ([`crate::board::releases::published`]).

use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::integrations::forge::{PullChange, PullState};

/// The variable that holds the board's GitHub token.
pub const TOKEN_ENV: &str = "THRUM_GITHUB_TOKEN";
/// How far back the first read goes.
const FIRST_DAYS: i64 = 90;
/// How often a repository is read again.
pub const EVERY_MINUTES: i64 = 10;
const MAX_PULL_PAGES: u32 = 5;
const MAX_COMMIT_PAGES: u32 = 10;
/// Pull requests whose size is fetched in one read; the rest wait for the next.
const MAX_DETAILS: usize = 60;
const PAGE: usize = 100;

#[derive(Debug, Deserialize)]
struct User {
    login: String,
}

#[derive(Debug, Deserialize)]
struct Head {
    sha: String,
}

#[derive(Debug, Deserialize)]
struct Pull {
    number: i32,
    #[serde(default)]
    head: Option<Head>,
    html_url: String,
    title: String,
    user: Option<User>,
    state: String,
    #[serde(default)]
    draft: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    merged_at: Option<DateTime<Utc>>,
    closed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    merge_commit_sha: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PullSize {
    commits: i32,
    additions: i32,
    deletions: i32,
}

#[derive(Debug, Deserialize)]
struct Signature {
    date: DateTime<Utc>,
}

#[derive(Debug, Deserialize)]
struct CommitBody {
    message: String,
    committer: Option<Signature>,
    author: Option<Signature>,
}

#[derive(Debug, Deserialize)]
struct Commit {
    sha: String,
    commit: CommitBody,
    author: Option<User>,
}

/// The kind of a commit by its header: a Conventional Commit type, `merge`, or `None`.
pub fn kind_of(header: &str) -> Option<String> {
    let header = header.trim();
    if header.starts_with("Merge pull request") || header.starts_with("Merge branch") {
        return Some("merge".to_owned());
    }
    let end = header.find([':', '(', '!'])?;
    let kind = &header[..end];
    let well_formed = !kind.is_empty()
        && kind.len() <= 12
        && kind.bytes().all(|b| b.is_ascii_lowercase())
        && header[end..].contains(':');
    well_formed.then(|| kind.to_owned())
}

/// Whether a commit message names Claude as a co-author.
pub fn by_claude(message: &str) -> bool {
    message.lines().any(|l| {
        let l = l.trim().to_lowercase();
        l.starts_with("co-authored-by:") && l.contains("claude")
    })
}

pub(crate) struct GitHub<'a> {
    pub(crate) state: &'a AppState,
    pub(crate) token: String,
}

impl GitHub<'_> {
    pub(crate) async fn get<T: for<'de> Deserialize<'de>>(&self, path: &str) -> anyhow::Result<T> {
        let url = format!(
            "{}{path}",
            self.state.config.github_api.trim_end_matches('/')
        );
        let res = self
            .state
            .http
            .get(&url)
            .bearer_auth(&self.token)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .send()
            .await?;
        anyhow::ensure!(
            res.status().is_success(),
            "GitHub answered {} for {path}",
            res.status()
        );
        Ok(res.json().await?)
    }
}

/// What one read of an org's repositories did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Synced {
    /// Repositories read.
    pub read: usize,
    /// Repositories GitHub would not let the board read, as `(owner/name, error)`.
    pub failed: Vec<(String, String)>,
    /// Repositories with neither an app installation nor a token.
    pub without_credentials: Vec<String>,
}

/// What a repository with neither an installation nor a token shows staff.
pub const NO_CREDENTIALS: &str = "the board cannot read GitHub here: connect the org's GitHub \
     account (the GitHub App), or set THRUM_GITHUB_TOKEN";

/// The longest error a repository keeps.
const MAX_ERROR_CHARS: usize = 500;

/// Read every repository of the org that has a GitHub name, each with its own credential
/// ([`crate::integrations::github_app::for_repository`]). One that fails is recorded on its row and the
/// rest are still read.
pub async fn sync_org(state: &AppState, org_id: Uuid) -> anyhow::Result<Synced> {
    let repos: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT id, github_full_name FROM repositories \
         WHERE org_id = $1 AND github_full_name IS NOT NULL ORDER BY name, id",
    )
    .bind(org_id)
    .fetch_all(&state.db)
    .await?;
    let mut synced = Synced::default();
    for (id, repo) in &repos {
        let outcome = match crate::integrations::github_app::for_repository(
            state,
            org_id,
            repo,
            &[TOKEN_ENV],
        )
        .await
        {
            Ok(None) => {
                synced.without_credentials.push(repo.clone());
                Err(NO_CREDENTIALS.to_owned())
            }
            Ok(Some(credential)) => {
                let github = GitHub {
                    state,
                    token: credential.token().to_owned(),
                };
                let read = sync_repo(&github, org_id, repo)
                    .await
                    .map_err(|e| format!("{e:#}"));
                if let (
                    Err(e),
                    crate::integrations::github_app::Credential::App {
                        installation_id, ..
                    },
                ) = (&read, &credential)
                {
                    // A token GitHub no longer takes is minted again on the next read.
                    if e.contains(" 401 ") {
                        state.github_tokens.forget(*installation_id);
                    }
                }
                read
            }
            Err(e) => Err(format!("{e:#}")),
        };
        match outcome {
            Ok(()) => {
                synced.read += 1;
                sqlx::query(
                    "UPDATE repositories SET sync_error = NULL, sync_error_at = NULL WHERE id = $1",
                )
                .bind(id)
                .execute(&state.db)
                .await?;
            }
            Err(error) => {
                let error: String = error.chars().take(MAX_ERROR_CHARS).collect();
                let was: Option<String> = sqlx::query_scalar(
                    "WITH old AS (SELECT sync_error FROM repositories WHERE id = $1) \
                     UPDATE repositories SET sync_error = $2, sync_error_at = now() WHERE id = $1 \
                     RETURNING (SELECT sync_error FROM old)",
                )
                .bind(id)
                .bind(&error)
                .fetch_one(&state.db)
                .await?;
                if error != NO_CREDENTIALS {
                    // Once per change, not every read.
                    if was.as_deref() != Some(error.as_str()) {
                        tracing::warn!(%org_id, repository = %repo, %error, "reading a repository from GitHub failed");
                    }
                    synced.failed.push((repo.clone(), error));
                }
            }
        }
    }
    warn_without_credentials(state, org_id, &synced.without_credentials);
    Ok(synced)
}

/// Say once per process which org reads GitHub with neither the app nor a token, and once
/// more when it can again.
fn warn_without_credentials(state: &AppState, org_id: Uuid, without: &[String]) {
    let mut warned = state
        .github_warned
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if without.is_empty() {
        if warned.remove(&org_id) {
            tracing::info!(%org_id, "every repository can be read from GitHub again");
        }
    } else if warned.insert(org_id) {
        tracing::warn!(
            %org_id,
            repositories = %without.join(", "),
            "{NO_CREDENTIALS}"
        );
    }
}

/// Read the orgs whose repositories were last read more than [`EVERY_MINUTES`] ago. A
/// repository that failed waits as long before it is tried again; one org failing does not
/// stop the others.
pub async fn sync_due(state: &AppState) -> anyhow::Result<()> {
    let due: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT r.org_id FROM repositories r \
         LEFT JOIN forge_syncs s ON s.org_id = r.org_id AND s.repository = r.github_full_name \
         WHERE r.github_full_name IS NOT NULL \
           AND (s.synced_at IS NULL OR s.synced_at < now() - make_interval(mins => $1)) \
           AND (r.sync_error_at IS NULL OR r.sync_error_at < now() - make_interval(mins => $1))",
    )
    .bind(EVERY_MINUTES as i32)
    .fetch_all(&state.db)
    .await?;
    for org in due {
        if let Err(e) = sync_org(state, org).await {
            tracing::warn!(org_id = %org, error = %e, "reading an org's repositories failed");
        }
    }
    Ok(())
}

async fn sync_repo(github: &GitHub<'_>, org_id: Uuid, repo: &str) -> anyhow::Result<()> {
    let db = &github.state.db;
    let started = Utc::now();
    let last: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT synced_at FROM forge_syncs WHERE org_id = $1 AND repository = $2",
    )
    .bind(org_id)
    .bind(repo)
    .fetch_optional(db)
    .await?;
    // An hour of overlap: GitHub's clocks and ours need not agree.
    let since = last.map_or(started - Duration::days(FIRST_DAYS), |l| {
        l - Duration::hours(1)
    });

    let mut changed = Vec::new();
    let mut moves = Vec::new();
    'pages: for page in 1..=MAX_PULL_PAGES {
        let pulls: Vec<Pull> = github
            .get(&format!(
                "/repos/{repo}/pulls?state=all&sort=updated&direction=desc&per_page={PAGE}&page={page}"
            ))
            .await?;
        let full = pulls.len() == PAGE;
        for p in pulls {
            if p.updated_at < since {
                break 'pages;
            }
            let state = if p.merged_at.is_some() {
                "merged"
            } else if p.state == "open" {
                "open"
            } else {
                "closed"
            };
            let head = p.head.as_ref().map(|h| h.sha.clone());
            // The row as it was, for what changed since the last read.
            let was: (Option<String>, Option<bool>, Option<String>) = sqlx::query_as(
                "WITH old AS (SELECT state, draft, head_sha FROM forge_pull_requests \
                              WHERE org_id = $1 AND repository = $2 AND number = $3) \
                 INSERT INTO forge_pull_requests (org_id, repository, number, url, title, author, state, \
                    draft, created_at, updated_at, merged_at, closed_at, head_sha) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
                 ON CONFLICT (org_id, repository, number) DO UPDATE SET url = EXCLUDED.url, \
                    title = EXCLUDED.title, author = EXCLUDED.author, state = EXCLUDED.state, \
                    draft = EXCLUDED.draft, updated_at = EXCLUDED.updated_at, \
                    merged_at = EXCLUDED.merged_at, closed_at = EXCLUDED.closed_at, \
                    head_sha = coalesce(EXCLUDED.head_sha, forge_pull_requests.head_sha) \
                 RETURNING (SELECT state FROM old), (SELECT draft FROM old), (SELECT head_sha FROM old)",
            )
            .bind(org_id)
            .bind(repo)
            .bind(p.number)
            .bind(&p.html_url)
            .bind(&p.title)
            .bind(p.user.as_ref().map(|u| u.login.as_str()))
            .bind(state)
            .bind(p.draft)
            .bind(p.created_at)
            .bind(p.updated_at)
            .bind(p.merged_at)
            .bind(p.closed_at)
            .bind(&head)
            .fetch_one(db)
            .await?;
            let now = PullState {
                state: state.to_owned(),
                draft: p.draft,
                head_sha: head,
            };
            let was = was.0.map(|state| PullState {
                state,
                draft: was.1.unwrap_or(false),
                head_sha: was.2,
            });
            if was.as_ref() != Some(&now) && state != "open" {
                let merge = p.merge_commit_sha.as_deref().filter(|_| state == "merged");
                let mut conn = db.acquire().await?;
                crate::board::releases::record_merge(&mut conn, org_id, &p.html_url, merge)
                    .await
                    .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
            }
            if was.as_ref() != Some(&now) {
                moves.push(PullChange {
                    url: p.html_url.clone(),
                    was,
                    now,
                });
            }
            changed.push(p.number);
        }
        if !full {
            break;
        }
    }
    // Oldest change first, as the webhooks would have come.
    for change in moves.iter().rev() {
        if let Err(e) = crate::integrations::forge::apply_sync(github.state, org_id, change).await {
            tracing::warn!(url = %change.url, error = %e.message, "applying a pull request change failed");
        }
    }
    for number in changed.into_iter().take(MAX_DETAILS) {
        let size: PullSize = github.get(&format!("/repos/{repo}/pulls/{number}")).await?;
        sqlx::query(
            "UPDATE forge_pull_requests SET commits = $4, additions = $5, deletions = $6 \
             WHERE org_id = $1 AND repository = $2 AND number = $3",
        )
        .bind(org_id)
        .bind(repo)
        .bind(number)
        .bind(size.commits)
        .bind(size.additions)
        .bind(size.deletions)
        .execute(db)
        .await?;
    }

    let since_text = since.format("%Y-%m-%dT%H:%M:%SZ");
    for page in 1..=MAX_COMMIT_PAGES {
        let commits: Vec<Commit> = github
            .get(&format!(
                "/repos/{repo}/commits?since={since_text}&per_page={PAGE}&page={page}"
            ))
            .await?;
        let full = commits.len() == PAGE;
        for c in commits {
            let Some(at) = c
                .commit
                .committer
                .as_ref()
                .or(c.commit.author.as_ref())
                .map(|s| s.date)
            else {
                continue;
            };
            let header = c.commit.message.lines().next().unwrap_or("").trim();
            sqlx::query(
                "INSERT INTO forge_commits (org_id, repository, sha, committed_at, author, header, kind, ai) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8) ON CONFLICT DO NOTHING",
            )
            .bind(org_id)
            .bind(repo)
            .bind(&c.sha)
            .bind(at)
            .bind(c.author.as_ref().map(|u| u.login.as_str()))
            .bind(header.chars().take(300).collect::<String>())
            .bind(kind_of(header))
            .bind(by_claude(&c.commit.message))
            .execute(db)
            .await?;
        }
        if !full {
            break;
        }
    }

    // Releases of the last FIRST_DAYS the board has not matched, oldest first. A
    // failure leaves them for the next read.
    match github
        .get::<Vec<crate::board::releases::Listed>>(&format!("/repos/{repo}/releases?per_page=30"))
        .await
    {
        Ok(listed) => {
            for release in
                crate::board::releases::to_match(listed, repo, started - Duration::days(FIRST_DAYS))
            {
                if let Err(e) =
                    crate::board::releases::published(github.state, org_id, &release).await
                {
                    tracing::warn!(url = %release.url, error = %e, "matching a release failed");
                }
            }
        }
        Err(e) => tracing::warn!(%repo, error = %e, "reading the releases failed"),
    }

    sqlx::query(
        "INSERT INTO forge_syncs (org_id, repository, synced_at) VALUES ($1, $2, $3) \
         ON CONFLICT (org_id, repository) DO UPDATE SET synced_at = EXCLUDED.synced_at",
    )
    .bind(org_id)
    .bind(repo)
    .bind(started)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_kinds_from_headers() {
        let k = |h| kind_of(h);
        assert_eq!(k("feat(app): add light mode"), Some("feat".to_owned()));
        assert_eq!(k("fix!: drop the old field"), Some("fix".to_owned()));
        assert_eq!(k("chore(release): 1.2.0"), Some("chore".to_owned()));
        assert_eq!(
            k("Merge pull request #316 from x/y"),
            Some("merge".to_owned())
        );
        assert_eq!(k("Update README.md"), None);
        assert_eq!(k("WIP: something"), None);
        assert_eq!(k("feat add things"), None);
    }

    #[test]
    fn claude_co_authored() {
        assert!(by_claude(
            "feat: x\n\nbody\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
        ));
        assert!(!by_claude(
            "feat: x\n\nCo-Authored-By: Ana <ana@example.com>"
        ));
        assert!(!by_claude("feat: claude support"));
    }
}
