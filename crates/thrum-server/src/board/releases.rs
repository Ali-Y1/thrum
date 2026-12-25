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
//! - **Ship catches up** every hour ([`catch_up`]): what the board missed of the
//!   pull requests its items in Ship link, their merges and the releases already matched that
//!   hold them, is asked of GitHub, and what is released everywhere closes.

use std::collections::HashMap;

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
/// GitHub calls one org's catch-up on Ship makes in a pass; the rest wait for the next.
pub const MAX_CATCH_UP_CALLS: usize = 50;
/// How often the board catches up on Ship.
pub const CATCH_UP_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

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
    let matched = mark_released(&mut tx, org_id, release, &pulls).await?;
    let org = db::org_by_id(&mut tx, org_id).await.map_err(api)?;
    let mut items = Vec::new();
    for (id, key, _) in &matched {
        let why_not = close_if_released(&mut tx, &org, *id).await.map_err(api)?;
        items.push(json!({ "key": key, "closed": why_not.is_none(), "ignored": why_not }));
    }
    tx.commit().await?;
    Ok(json!({ "items": items }))
}

/// What a release does to the items that link `pulls`, which it contains: a `release` link,
/// their released version, and a `released` event naming the pull requests of theirs it holds.
/// The items, with those pull requests.
async fn mark_released(
    conn: &mut PgConnection,
    org_id: Uuid,
    release: &Release,
    pulls: &[String],
) -> anyhow::Result<Vec<(Uuid, String, Vec<String>)>> {
    let matched: Vec<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT i.id, i.key, array_agg(l.url ORDER BY l.url) FROM item_links l \
         JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND l.url = ANY($2) AND i.org_id = $1 \
         GROUP BY i.id, i.key, i.number ORDER BY i.number, i.key",
    )
    .bind(org_id)
    .bind(pulls)
    .fetch_all(&mut *conn)
    .await?;
    for (id, _, urls) in &matched {
        engine::link(
            &mut *conn,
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
            .execute(&mut *conn)
            .await?;
        engine::event(
            &mut *conn,
            *id,
            "released",
            Actor::forge(),
            json!({ "url": release.url, "tag": release.tag, "pull_requests": urls }),
        )
        .await
        .map_err(api)?;
    }
    Ok(matched)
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

/// The board's readers of GitHub for one org during one pass: each repository is read with its
/// own credential, looked up once, and the pass makes at most `calls` calls.
struct Readers<'a> {
    state: &'a AppState,
    org_id: Uuid,
    by_repository: HashMap<String, Option<GitHub<'a>>>,
    calls: usize,
}

impl<'a> Readers<'a> {
    fn new(state: &'a AppState, org_id: Uuid, calls: usize) -> Readers<'a> {
        Readers {
            state,
            org_id,
            by_repository: HashMap::new(),
            calls,
        }
    }

    fn spent(&self) -> bool {
        self.calls == 0
    }

    /// GitHub's answer to `path` about `repository`. `None`: the pass has no call left, or the
    /// board has no credential for it (both quietly); a failure is logged.
    async fn get<T: for<'de> Deserialize<'de>>(
        &mut self,
        repository: &str,
        path: &str,
    ) -> Option<T> {
        if self.spent() {
            return None;
        }
        let key = repository.to_lowercase();
        if !self.by_repository.contains_key(&key) {
            let reader = match crate::integrations::github_app::for_repository(
                self.state,
                self.org_id,
                repository,
                &[TOKEN_ENV],
            )
            .await
            {
                Ok(credential) => credential.map(|c| GitHub {
                    state: self.state,
                    token: c.token().to_owned(),
                }),
                Err(e) => {
                    tracing::warn!(%repository, error = %e, "no credential for a repository");
                    None
                }
            };
            self.by_repository.insert(key.clone(), reader);
        }
        let github = self.by_repository.get(&key).and_then(Option::as_ref)?;
        self.calls -= 1;
        match github.get(path).await {
            Ok(answer) => Some(answer),
            Err(e) => {
                tracing::warn!(%repository, %path, error = %e, "reading GitHub failed");
                None
            }
        }
    }
}

/// Ask GitHub how the pull requests linked to open items ended when the board does not know:
/// merged before the board kept merge commits, or while its webhooks could not reach it.
async fn learn_merges(state: &AppState, org_id: Uuid) -> anyhow::Result<()> {
    let unknown: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT l.url FROM item_links l JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND i.org_id = $1 AND i.state IS DISTINCT FROM 'close' \
           AND NOT EXISTS (SELECT 1 FROM forge_merges m WHERE m.org_id = $1 AND m.url = l.url) \
         ORDER BY l.url LIMIT $2",
    )
    .bind(org_id)
    .bind(MAX_LOOKUPS)
    .fetch_all(&state.db)
    .await?;
    let mut readers = Readers::new(state, org_id, unknown.len());
    learn(&mut readers, &unknown).await?;
    Ok(())
}

/// Ask GitHub how each of `urls` ended and record what it says: merged, or closed without
/// merging. One still open stays unknown. How many merges were learnt.
async fn learn(readers: &mut Readers<'_>, urls: &[String]) -> anyhow::Result<usize> {
    let mut learnt = 0;
    for url in urls {
        if readers.spent() {
            break;
        }
        let Some((repository, number)) = pull_of(url) else {
            continue;
        };
        let Some(pull) = readers
            .get::<PullMerge>(&repository, &format!("/repos/{repository}/pulls/{number}"))
            .await
        else {
            continue;
        };
        let sha = match (pull.merged_at, pull.state.as_str()) {
            (Some(_), _) => pull.merge_commit_sha,
            (None, "closed") => None,
            _ => continue,
        };
        let mut conn = readers.state.db.acquire().await?;
        record_merge(&mut conn, readers.org_id, url, sha.as_deref())
            .await
            .map_err(api)?;
        learnt += 1;
    }
    Ok(learnt)
}

// ---------------------------------------------------------------------------------------
// Catching up

/// What one org's catch-up did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CaughtUp {
    /// Pull requests whose end the board learnt from GitHub.
    pub learnt: usize,
    /// Merged pull requests it found in a release the board had matched before.
    pub released: Vec<String>,
    /// Items it closed, by key.
    pub closed: Vec<String>,
    /// GitHub calls it made.
    pub calls: usize,
}

#[derive(Debug, Deserialize)]
struct Status {
    status: String,
}

/// Catch up on every org with items standing in Ship ([`catch_up`]); one org failing does
/// not stop the others. The background's hourly part.
pub async fn catch_up_due(state: &AppState) -> anyhow::Result<()> {
    let orgs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT org_id FROM items WHERE state = 'ship' AND kind <> 'epic' ORDER BY org_id",
    )
    .fetch_all(&state.db)
    .await?;
    for org_id in orgs {
        match catch_up(state, org_id).await {
            Ok(done) if done != CaughtUp::default() => {
                tracing::info!(%org_id, ?done, "caught up on Ship");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(%org_id, error = %e, "catching up on Ship failed"),
        }
    }
    Ok(())
}

/// Close what the org's items in Ship wait for though it happened: ask GitHub how
/// the pull requests they link ended when the board does not know, find each merge that is in
/// no release yet in the earliest release of its repository the board matched that contains
/// it, and close each item in Ship released everywhere. At most [`MAX_CATCH_UP_CALLS`] calls
/// to GitHub; what has no credential is skipped.
pub async fn catch_up(state: &AppState, org_id: Uuid) -> anyhow::Result<CaughtUp> {
    let in_ship: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM items WHERE org_id = $1 AND state = 'ship' AND kind <> 'epic' \
         ORDER BY number, key",
    )
    .bind(org_id)
    .fetch_all(&state.db)
    .await?;
    let mut done = CaughtUp::default();
    if in_ship.is_empty() {
        return Ok(done);
    }
    let mut readers = Readers::new(state, org_id, MAX_CATCH_UP_CALLS);

    let unknown: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT l.url FROM item_links l \
         WHERE l.kind = 'pull_request' AND l.item_id = ANY($2) \
           AND NOT EXISTS (SELECT 1 FROM forge_merges m WHERE m.org_id = $1 AND m.url = l.url) \
         ORDER BY l.url",
    )
    .bind(org_id)
    .bind(&in_ship)
    .fetch_all(&state.db)
    .await?;
    done.learnt = learn(&mut readers, &unknown).await?;

    // The merge time GitHub gave the history sync, when it did: a release published before it
    // cannot hold the merge.
    let unreleased: Vec<(String, String, String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT DISTINCT m.url, m.repository, m.merge_sha, p.merged_at FROM item_links l \
         JOIN forge_merges m ON m.org_id = $1 AND m.url = l.url \
         LEFT JOIN forge_pull_requests p ON p.org_id = $1 AND p.url = m.url \
         WHERE l.kind = 'pull_request' AND l.item_id = ANY($2) \
           AND m.merge_sha IS NOT NULL AND m.release_url IS NULL \
         ORDER BY m.url",
    )
    .bind(org_id)
    .bind(&in_ship)
    .fetch_all(&state.db)
    .await?;
    for (url, repository, sha, merged_at) in unreleased {
        if readers.spent() {
            break;
        }
        let candidates: Vec<(String, String, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT tag, url, published_at FROM forge_releases \
             WHERE org_id = $1 AND lower(repository) = lower($2) \
               AND ($3::timestamptz IS NULL OR published_at IS NULL OR published_at >= $3) \
             ORDER BY coalesce(published_at, matched_at), tag",
        )
        .bind(org_id)
        .bind(&repository)
        .bind(merged_at)
        .fetch_all(&state.db)
        .await?;
        let candidates: Vec<Release> = candidates
            .into_iter()
            .map(|(tag, url, published_at)| Release {
                repository: repository.clone(),
                tag,
                url,
                published_at,
            })
            .collect();
        let Some(release) = earliest_holding(&mut readers, &candidates, &sha).await else {
            continue;
        };
        let mut tx = state.db.begin().await?;
        let pulls: Vec<String> = sqlx::query_scalar(
            "UPDATE forge_merges SET release_url = $3, release_tag = $4 \
             WHERE org_id = $1 AND url = $2 AND release_url IS NULL RETURNING url",
        )
        .bind(org_id)
        .bind(&url)
        .bind(&release.url)
        .bind(&release.tag)
        .fetch_all(&mut *tx)
        .await?;
        mark_released(&mut tx, org_id, release, &pulls).await?;
        tx.commit().await?;
        done.released.extend(pulls);
    }
    done.calls = MAX_CATCH_UP_CALLS - readers.calls;

    for id in in_ship {
        match close_one(state, org_id, id).await {
            Ok(Some(key)) => done.closed.push(key),
            Ok(None) => {}
            Err(e) => tracing::warn!(item_id = %id, error = %e, "closing a released item failed"),
        }
    }
    Ok(done)
}

/// The earliest of `releases` (oldest first) whose tag contains commit `sha`, by GitHub's
/// compare: the tag is `behind` the commit or `identical` to it. The newest is asked first:
/// releases are cut from one line, so when it does not hold the commit none does, and a merge
/// no release holds yet costs one call a pass. `None` too when a call could not be made.
async fn earliest_holding<'r>(
    readers: &mut Readers<'_>,
    releases: &'r [Release],
    sha: &str,
) -> Option<&'r Release> {
    let (newest, older) = releases.split_last()?;
    if !holds(readers, newest, sha).await? {
        return None;
    }
    for release in older {
        if holds(readers, release, sha).await? {
            return Some(release);
        }
    }
    Some(newest)
}

/// Whether the tag of `release` contains commit `sha`; `None` when GitHub was not asked or did
/// not answer.
async fn holds(readers: &mut Readers<'_>, release: &Release, sha: &str) -> Option<bool> {
    let repository = &release.repository;
    let compared: Status = readers
        .get(
            repository,
            &format!(
                "/repos/{repository}/compare/{}...{sha}?per_page=1",
                release.tag
            ),
        )
        .await?;
    Some(matches!(compared.status.as_str(), "behind" | "identical"))
}

/// Close `item_id` if it is released everywhere, in a transaction of its own. Its key when it
/// closed.
async fn close_one(
    state: &AppState,
    org_id: Uuid,
    item_id: Uuid,
) -> anyhow::Result<Option<String>> {
    let mut tx = state.db.begin().await?;
    let org = db::org_by_id(&mut tx, org_id).await.map_err(api)?;
    let why_not = close_if_released(&mut tx, &org, item_id)
        .await
        .map_err(api)?;
    let key = match why_not {
        Some(_) => None,
        None => Some(
            db::item_by_id(&mut tx, item_id, false)
                .await
                .map_err(api)?
                .key,
        ),
    };
    tx.commit().await?;
    Ok(key)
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
