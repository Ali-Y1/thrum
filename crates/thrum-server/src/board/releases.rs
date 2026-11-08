//! A published release closes what it contains, for the webhook and for the history
//! sync alike:
//!
//! - **What it contains** is the commits between the previous release's tag and its own
//!   (GitHub's compare), matched against the merge commits of the pull requests items and
//!   parts link. Keys in the release's notes are not read: the commits say what shipped.
//! - **Every matched item and part** gets a `release` link and a `released` event, whatever
//!   column it is in.
//! - **An item in Ship closes as done** once each merged pull request it links is in a
//!   release, so an item that touches two repositories waits for both. A parent follows its
//!   parts. An item elsewhere is linked only; it closes when it reaches Ship.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use thrum_lifecycle::State;
use thrum_protocol::LinkKind;
use uuid::Uuid;

use crate::AppState;
use crate::board::engine::{self, Actor, ForgeAsk};
use crate::board::parts;
use crate::db::{self, OrgRow};
use crate::error::{AppError, AppResult};
use crate::integrations::forge::pull_of;
use crate::integrations::history::{GitHub, TOKEN_ENV};

/// A release GitHub published.
#[derive(Debug, Clone)]
pub struct Release {
    /// `owner/name`.
    pub repository: String,
    pub tag: String,
    pub url: String,
    pub published_at: Option<DateTime<Utc>>,
}

fn api(e: AppError) -> anyhow::Error {
    anyhow::anyhow!("{}: {}", e.code, e.message)
}

const PAGE: usize = 100;
const MAX_PAGES: u32 = 10;
/// Pull requests whose merge commit one release looks up on GitHub; the rest wait for the next.
const MAX_LOOKUPS: i64 = 100;

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
}

#[derive(Debug, Deserialize)]
struct Compare {
    commits: Vec<Sha>,
}

/// A release as GitHub lists it.
#[derive(Debug, Deserialize)]
pub(crate) struct Listed {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    pub published_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Deserialize)]
struct PullMerge {
    state: String,
    merged_at: Option<DateTime<Utc>>,
    merge_commit_sha: Option<String>,
}

/// What GitHub says of pull request `url` once it is closed: merged as `merge_sha`, or closed
/// without merging (`None`). The release it is in, if any, stays.
pub async fn record_merge(
    conn: &mut PgConnection,
    org_id: Uuid,
    url: &str,
    merge_sha: Option<&str>,
) -> AppResult<()> {
    let Some((repository, _)) = pull_of(url) else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO forge_merges (org_id, url, repository, merge_sha) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (org_id, url) DO UPDATE SET merge_sha = EXCLUDED.merge_sha",
    )
    .bind(org_id)
    .bind(url)
    .bind(repository)
    .bind(merge_sha.filter(|s| !s.is_empty()))
    .execute(conn)
    .await?;
    Ok(())
}

/// Match `release` to the items and parts it contains, link them, and close those in Ship
/// that are released everywhere. A release matched before matches nothing again. The answer
/// lists each item matched (`key`, `closed`, and why not when it was not), or why nothing was.
pub async fn published(state: &AppState, org_id: Uuid, release: &Release) -> anyhow::Result<Value> {
    let seen: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM forge_releases \
                        WHERE org_id = $1 AND lower(repository) = lower($2) AND tag = $3)",
    )
    .bind(org_id)
    .bind(&release.repository)
    .bind(&release.tag)
    .fetch_one(&state.db)
    .await?;
    if seen {
        return Ok(json!({ "items": [], "ignored": "matched already" }));
    }
    let credential = crate::integrations::github_app::for_repository(
        state,
        org_id,
        &release.repository,
        &[TOKEN_ENV],
    )
    .await?;
    let Some(credential) = credential else {
        return Ok(json!({
            "items": [],
            "ignored": format!(
                "the board cannot read {} on GitHub (no GitHub App installation on its owner, \
                 no {TOKEN_ENV}) to see what the release contains",
                release.repository
            ),
        }));
    };
    let github = GitHub {
        state,
        token: credential.token().to_owned(),
    };
    let shas = contents(&github, release).await?;
    learn_merges(state, org_id).await?;

    let mut tx = state.db.begin().await?;
    let fresh = sqlx::query(
        "INSERT INTO forge_releases (org_id, repository, tag, url, published_at) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
    )
    .bind(org_id)
    .bind(&release.repository)
    .bind(&release.tag)
    .bind(&release.url)
    .bind(release.published_at)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if fresh == 0 {
        return Ok(json!({ "items": [], "ignored": "matched already" }));
    }
    let pulls: Vec<String> = sqlx::query_scalar(
        "UPDATE forge_merges SET release_url = $3, release_tag = $4 \
         WHERE org_id = $1 AND lower(repository) = lower($2) AND merge_sha = ANY($5) \
           AND release_url IS NULL RETURNING url",
    )
    .bind(org_id)
    .bind(&release.repository)
    .bind(&release.url)
    .bind(&release.tag)
    .bind(&shas)
    .fetch_all(&mut *tx)
    .await?;
    let matched: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT i.id, i.key, array_agg(l.url ORDER BY l.url) FROM item_links l \
         JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND l.url = ANY($2) AND i.org_id = $1 \
         GROUP BY i.id, i.key, i.number ORDER BY i.number, i.key",
    )
    .bind(org_id)
    .bind(&pulls)
    .fetch_all(&mut *tx)
    .await?;
    for (id, _, urls) in &matched {
        engine::link(
            &mut tx,
            *id,
            LinkKind::Release,
            &release.url,
            Some(&release.tag),
        )
        .await
        .map_err(api)?;
        sqlx::query("UPDATE items SET released_version = $2 WHERE id = $1")
            .bind(id)
            .bind(&release.tag)
            .execute(&mut *tx)
            .await?;
        engine::event(
            &mut tx,
            *id,
            "released",
            Actor::forge(),
            json!({ "url": release.url, "tag": release.tag, "pull_requests": urls }),
        )
        .await
        .map_err(api)?;
    }
    let org = db::org_by_id(&mut tx, org_id).await.map_err(api)?;
    let mut items = Vec::new();
    for (id, key, _) in &matched {
        let why_not = close_if_released(&mut tx, &org, *id).await.map_err(api)?;
        items.push(json!({ "key": key, "closed": why_not.is_none(), "ignored": why_not }));
    }
    tx.commit().await?;
    Ok(json!({ "items": items }))
}

/// The commits `release` adds to the previous release of its repository, or every commit of
/// its tag for a first release (at most [`MAX_PAGES`] pages either way).
async fn contents(github: &GitHub<'_>, release: &Release) -> anyhow::Result<Vec<String>> {
    let repo = &release.repository;
    let listed: Vec<Listed> = github
        .get(&format!("/repos/{repo}/releases?per_page={PAGE}"))
        .await?;
    let at = release.published_at.or_else(|| {
        listed
            .iter()
            .find(|r| r.tag_name == release.tag)
            .and_then(|r| r.published_at)
    });
    let previous = listed
        .iter()
        .filter(|r| !r.draft && r.tag_name != release.tag)
        .filter_map(|r| Some((r.published_at?, r)))
        .filter(|(p, _)| at.is_none_or(|at| *p < at))
        .max_by_key(|(p, _)| *p)
        .map(|(_, r)| r.tag_name.clone());
    let mut shas = Vec::new();
    for page in 1..=MAX_PAGES {
        let commits: Vec<Sha> = match &previous {
            Some(base) => {
                let compare: Compare = github
                    .get(&format!(
                        "/repos/{repo}/compare/{base}...{}?per_page={PAGE}&page={page}",
                        release.tag
                    ))
                    .await?;
                compare.commits
            }
            None => {
                github
                    .get(&format!(
                        "/repos/{repo}/commits?sha={}&per_page={PAGE}&page={page}",
                        release.tag
                    ))
                    .await?
            }
        };
        let full = commits.len() == PAGE;
        shas.extend(commits.into_iter().map(|c| c.sha));
        if !full {
            break;
        }
    }
    Ok(shas)
}

/// Ask GitHub how the pull requests linked to open items ended when the board does not know:
/// merged before the board kept merge commits, or while its webhooks could not reach it. Each
/// repository is read with its own credential.
async fn learn_merges(state: &AppState, org_id: Uuid) -> anyhow::Result<()> {
    let db = &state.db;
    let mut readers: std::collections::HashMap<String, Option<GitHub<'_>>> = Default::default();
    let unknown: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT l.url FROM item_links l JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND i.org_id = $1 AND i.state IS DISTINCT FROM 'close' \
           AND NOT EXISTS (SELECT 1 FROM forge_merges m WHERE m.org_id = $1 AND m.url = l.url) \
         ORDER BY l.url LIMIT $2",
    )
    .bind(org_id)
    .bind(MAX_LOOKUPS)
    .fetch_all(db)
    .await?;
    for url in unknown {
        let Some((repository, number)) = pull_of(&url) else {
            continue;
        };
        let key = repository.to_lowercase();
        if !readers.contains_key(&key) {
            let reader = match crate::integrations::github_app::for_repository(
                state,
                org_id,
                &repository,
                &[TOKEN_ENV],
            )
            .await
            {
                Ok(credential) => credential.map(|c| GitHub {
                    state,
                    token: c.token().to_owned(),
                }),
                Err(e) => {
                    tracing::warn!(%repository, error = %e, "no credential for a repository");
                    None
                }
            };
            readers.insert(key.clone(), reader);
        }
        let Some(github) = readers.get(&key).and_then(Option::as_ref) else {
            continue;
        };
        let pull: PullMerge = match github
            .get(&format!("/repos/{repository}/pulls/{number}"))
            .await
        {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(%url, error = %e, "reading a pull request's merge failed");
                continue;
            }
        };
        let sha = match (pull.merged_at, pull.state.as_str()) {
            (Some(_), _) => pull.merge_commit_sha,
            (None, "closed") => None,
            _ => continue,
        };
        let mut conn = db.acquire().await?;
        record_merge(&mut conn, org_id, &url, sha.as_deref())
            .await
            .map_err(api)?;
    }
    Ok(())
}

/// Close `item_id` as done when it stands in Ship and each merged pull request it links is in
/// a release. Why it stays, otherwise.
pub async fn close_if_released(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
) -> AppResult<Option<String>> {
    let item = db::item_by_id(conn, item_id, true).await?;
    if item.is_epic() {
        return Ok(Some("an epic runs no stations; its members do".to_owned()));
    }
    let column = item.column()?;
    if column != State::Ship {
        return Ok(Some(format!(
            "linked only: it is in {column}, and only Ship closes on a release"
        )));
    }
    if parts::has_parts(conn, item.id).await? {
        return Ok(Some("its parts carry the work; it follows them".to_owned()));
    }
    let pulls: Vec<(String, bool, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT l.url, m.url IS NOT NULL, m.merge_sha, m.release_url FROM item_links l \
         LEFT JOIN forge_merges m ON m.org_id = $2 AND m.url = l.url \
         WHERE l.item_id = $1 AND l.kind = 'pull_request' ORDER BY l.url",
    )
    .bind(item.id)
    .bind(org.id)
    .fetch_all(&mut *conn)
    .await?;
    if let Some((url, ..)) = pulls.iter().find(|p| !p.1) {
        return Ok(Some(format!(
            "the board does not know whether {url} was merged"
        )));
    }
    let merged: Vec<_> = pulls.iter().filter(|p| p.2.is_some()).collect();
    if merged.is_empty() {
        return Ok(Some("it links no merged pull request".to_owned()));
    }
    if let Some((url, ..)) = merged.iter().find(|p| p.3.is_none()) {
        return Ok(Some(format!("{url} is in no release yet")));
    }
    engine::forge_apply(conn, org, &item, ForgeAsk::Reach(State::Close)).await
}

/// `item_id` entered Ship, and its parts with it: close what a release already contains.
pub async fn entered_ship(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<()> {
    let mut ids = vec![item_id];
    ids.extend(parts::parts_of(conn, item_id).await?.iter().map(|p| p.id));
    for id in ids {
        close_if_released(conn, org, id).await?;
    }
    Ok(())
}

/// The releases of `repository` the sync reads: published, not drafts, oldest first.
pub(crate) fn to_match(
    listed: Vec<Listed>,
    repository: &str,
    since: DateTime<Utc>,
) -> Vec<Release> {
    let mut out: Vec<Release> = listed
        .into_iter()
        .filter(|r| !r.draft && r.published_at.is_some_and(|p| p >= since))
        .map(|r| Release {
            repository: repository.to_owned(),
            tag: r.tag_name,
            url: r.html_url,
            published_at: r.published_at,
        })
        .collect();
    out.sort_by_key(|r| r.published_at);
    out
}
