//! What the forge's news does beyond moving an item, for the webhook and for the
//! history sync alike:
//!
//! - **A part is merged**: the open pull request of the part stacked on it in its repository
//!   targets the default branch from now on (GitHub retargets it on its own only when the
//!   merged branch is deleted).
//! - **A part got new commits**: the parts stacked on it that were built are behind it.
//! - **The sync saw a pull request change**: a board GitHub's webhooks cannot reach (a
//!   laptop) applies what the webhook would have, from the pull requests the sync reads.
//! - **A build passed** in a project with `ready_after_build`: the board marks the
//!   draft pull requests it linked ready for review, and applies that as the webhook would; when
//!   every one of them is ready already (staff sent the item back to Build), no webhook comes,
//!   and the board moves the item to Review itself.
//! - **Staff move work built elsewhere into Review**: the board reads the pull
//!   requests the move names on GitHub first (state, draft, branches), outside the move's
//!   transaction, and marks the drafts ready afterwards in a project with `ready_after_build`.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgConnection;
use thrum_lifecycle::{State, StationKind, Verdict};
use thrum_protocol::{Artifact, LinkKind};
use uuid::Uuid;

use crate::AppState;
use crate::board::engine::{self, Actor, ForgeAsk};
use crate::board::parts;
use crate::db::{self, ItemRow, JobRow};
use crate::error::AppResult;

/// The variable that holds a GitHub token allowed to edit pull requests. The board's read
/// token ([`crate::integrations::history::TOKEN_ENV`]) is used when it is not set.
pub const WRITE_TOKEN_ENV: &str = "THRUM_GITHUB_WRITE_TOKEN";

/// The org's GitHub App installation on the repository's owner, else the write
/// token, else the read token: org secrets first, then the host's environment.
pub(crate) async fn write_token(
    state: &AppState,
    org_id: Uuid,
    repository: &str,
) -> anyhow::Result<Option<String>> {
    Ok(crate::integrations::github_app::for_repository(
        state,
        org_id,
        repository,
        &[WRITE_TOKEN_ENV, crate::integrations::history::TOKEN_ENV],
    )
    .await?
    .map(|c| c.token().to_owned()))
}

/// `https://github.com/owner/name/pull/12` as `("owner/name", 12)`.
pub fn pull_of(url: &str) -> Option<(String, u64)> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))?;
    let mut segments = rest.trim_end_matches('/').split('/');
    let (owner, name, pull, number) = (
        segments.next()?,
        segments.next()?,
        segments.next()?,
        segments.next()?,
    );
    if segments.next().is_some() || pull != "pull" || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some((format!("{owner}/{name}"), number.parse().ok()?))
}

/// The pull requests `text` names, as GitHub links, each once, in the order named:
/// a link (`https://github.com/owner/name/pull/12`), `owner/name#12`, or `repo#12`, where `repo`
/// is the name of one of `repositories` (`(name, "owner/name")`) or the name in its
/// `owner/name`. A `repo#12` of no repository listed names nothing.
pub fn pulls_named(text: &str, repositories: &[(String, String)]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')')) {
        let token = raw.trim_matches(|c: char| {
            matches!(c, '.' | ':' | '"' | '\'' | '[' | ']' | '<' | '>' | '`')
        });
        let pull = pull_of(token).or_else(|| {
            let (repo, number) = token.split_once('#')?;
            let number: u64 = number.parse().ok().filter(|n| *n > 0)?;
            let full = if is_owner_and_name(repo) {
                repo.to_owned()
            } else {
                repositories
                    .iter()
                    .find(|(name, full)| {
                        name.eq_ignore_ascii_case(repo)
                            || full
                                .rsplit_once('/')
                                .is_some_and(|(_, n)| n.eq_ignore_ascii_case(repo))
                    })?
                    .1
                    .clone()
            };
            Some((full, number))
        });
        if let Some((full, number)) = pull {
            let url = format!("https://github.com/{full}/pull/{number}");
            if !found.contains(&url) {
                found.push(url);
            }
        }
    }
    found
}

#[derive(Debug, Deserialize)]
struct PullBase {
    #[serde(rename = "ref")]
    git_ref: String,
    repo: PullRepo,
}

#[derive(Debug, Deserialize)]
struct PullRepo {
    default_branch: String,
}

#[derive(Debug, Deserialize)]
struct PullNow {
    state: String,
    base: PullBase,
}

/// `merged` is merged: point the open pull requests of the parts stacked on it in its
/// repository at the default branch. Each change, or why it was not made, is on the stacked
/// part's timeline; a pull request that targets another branch already is left alone.
pub async fn after_merge(
    state: &AppState,
    conn: &mut PgConnection,
    merged: &ItemRow,
) -> AppResult<()> {
    if !merged.is_part() {
        return Ok(());
    }
    for upper in parts::stacked_on(conn, merged.id).await? {
        let urls: Vec<String> = sqlx::query_scalar(
            "SELECT url FROM item_links WHERE item_id = $1 AND kind = 'pull_request' ORDER BY url",
        )
        .bind(upper.id)
        .fetch_all(&mut *conn)
        .await?;
        for url in urls {
            retarget(state, conn, &upper, merged, &url).await?;
        }
        // In a project where the board merges, the part above is checked and
        // reviewed again on its new base before the board merges it: what passed was read
        // against the part below's branch.
        let project = db::project_by_id(conn, upper.project_id).await?;
        if project.merge_after_review && upper.column()? == State::Review {
            let org = db::org_by_id(conn, upper.org_id).await?;
            let upper = db::item_by_id(conn, upper.id, true).await?;
            engine::restart_column(conn, &org, &upper, State::Review, "new_base").await?;
        }
    }
    Ok(())
}

async fn retarget(
    state: &AppState,
    conn: &mut PgConnection,
    upper: &ItemRow,
    merged: &ItemRow,
    url: &str,
) -> AppResult<()> {
    let Some((repository, number)) = pull_of(url) else {
        return Ok(());
    };
    let lower = merged.branch();
    let outcome = match write_token(state, upper.org_id, &repository).await {
        Err(e) => Some((
            "retarget_failed",
            json!({ "url": url, "by": merged.key, "error": e.to_string() }),
        )),
        Ok(None) => Some((
            "retarget_skipped",
            json!({
                "url": url, "by": merged.key,
                "reason": format!(
                    "the board has neither a GitHub App installation on this repository's owner \
                     nor a GitHub token ({WRITE_TOKEN_ENV}); point it at the default branch by hand"
                ),
            }),
        )),
        Ok(Some(token)) => {
            match retarget_on_github(state, &token, &repository, number, &lower).await {
                Ok(Some(to)) => Some((
                    "retargeted",
                    json!({ "url": url, "by": merged.key, "from": lower, "to": to }),
                )),
                Ok(None) => None,
                Err(e) => Some((
                    "retarget_failed",
                    json!({ "url": url, "by": merged.key, "error": e.to_string() }),
                )),
            }
        }
    };
    if let Some((kind, data)) = outcome {
        engine::system_event(conn, upper.id, kind, data).await?;
    }
    Ok(())
}

/// Point pull request `number` of `repository` at its default branch when it is open and
/// targets `lower`. The default branch it now targets, or `None` when nothing was to do.
async fn retarget_on_github(
    state: &AppState,
    token: &str,
    repository: &str,
    number: u64,
    lower: &str,
) -> anyhow::Result<Option<String>> {
    let url = format!(
        "{}/repos/{repository}/pulls/{number}",
        state.config.github_api.trim_end_matches('/')
    );
    let send = |req: reqwest::RequestBuilder| {
        req.bearer_auth(token)
            .header("accept", "application/vnd.github+json")
            .header("x-github-api-version", "2022-11-28")
            .send()
    };
    let res = send(state.http.get(&url)).await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} reading the pull request",
        res.status()
    );
    let now: PullNow = res.json().await?;
    if now.state != "open" || now.base.git_ref != lower {
        return Ok(None);
    }
    let to = now.base.repo.default_branch;
    let res = send(state.http.patch(&url).json(&json!({ "base": to }))).await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} retargeting the pull request",
        res.status()
    );
    Ok(Some(to))
}

// ---------------------------------------------------------------------------------------
// The sync as a webhook

/// A pull request as the sync stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullState {
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    pub head_sha: Option<String>,
}

/// What the sync saw of one pull request: how it was at the last read (`None`: first read),
/// and how it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullChange {
    pub url: String,
    pub was: Option<PullState>,
    pub now: PullState,
}

impl PullChange {
    /// What GitHub's webhook would have asked for this change, named as its event.
    pub fn asks(&self) -> Vec<(&'static str, ForgeAsk)> {
        let now = &self.now;
        let was = self.was.as_ref();
        let mut asks = Vec::new();
        let same = was.is_some_and(|w| w.state == now.state && w.draft == now.draft);
        if !same {
            match (now.state.as_str(), now.draft) {
                ("merged", _) => asks.push(("pull_request.merged", ForgeAsk::Reach(State::Test))),
                ("closed", _) => asks.push(("pull_request.closed", ForgeAsk::BackToWork)),
                ("open", false) => asks.push((
                    "pull_request.ready_for_review",
                    ForgeAsk::Reach(State::Review),
                )),
                ("open", true) if was.is_some_and(|w| w.state == "open" && !w.draft) => {
                    asks.push(("pull_request.converted_to_draft", ForgeAsk::BackToWork));
                }
                _ => {}
            }
        }
        if self.pushed() && !now.draft {
            asks.push(("pull_request.synchronize", ForgeAsk::Rerun));
        }
        asks
    }

    /// New commits on the open pull request since the last read.
    pub fn pushed(&self) -> bool {
        let was = self.was.as_ref().and_then(|w| w.head_sha.as_deref());
        self.now.state == "open"
            && was.is_some()
            && self.now.head_sha.is_some()
            && was != self.now.head_sha.as_deref()
    }
}

/// Apply what the sync saw of a pull request to the items and parts that link it, as the
/// webhook would, in one transaction. Only what moved something is on their timelines
/// (`forge`, with `via: sync`), so reading the same state again records nothing.
pub async fn apply_sync(state: &AppState, org_id: Uuid, change: &PullChange) -> AppResult<()> {
    apply_seen(state, org_id, change, "sync").await
}

/// Apply a change of a pull request the board learnt of without a webhook, `via` the history
/// sync (`sync`) or its own write on GitHub (`board`), as [`apply_sync`] says.
pub(crate) async fn apply_seen(
    state: &AppState,
    org_id: Uuid,
    change: &PullChange,
    via: &str,
) -> AppResult<()> {
    let asks = change.asks();
    let was = change.was.as_ref().map(|w| w.state.as_str());
    let ended = matches!(change.now.state.as_str(), "merged" | "closed")
        && was != Some(change.now.state.as_str());
    let reopened = was == Some("closed") && change.now.state == "open";
    if asks.is_empty() && !change.pushed() && !ended && !reopened {
        return Ok(());
    }
    let mut tx = state.db.begin().await?;
    // What became of its review findings is judged once it ends.
    if ended {
        let merged = change.now.state == "merged";
        crate::review_findings::pull_ended(&mut tx, org_id, &change.url, merged).await?;
    } else if reopened {
        crate::review_findings::pull_reopened(&mut tx, org_id, &change.url).await?;
    }
    let linked: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id FROM item_links l JOIN items i ON i.id = l.item_id \
         WHERE l.kind = 'pull_request' AND l.url = $1 AND i.org_id = $2 \
         ORDER BY i.number, i.key",
    )
    .bind(&change.url)
    .bind(org_id)
    .fetch_all(&mut *tx)
    .await?;
    if linked.is_empty() {
        tx.commit().await?;
        return Ok(());
    }
    let org = db::org_by_id(&mut tx, org_id).await?;
    // The sync saw a merge: a stack merge the board asked for has landed. The board's
    // own merge has recorded it already.
    if via != "board" && change.now.state == "merged" {
        crate::merge::landed(&mut tx, org_id, &change.url, None).await?;
    }
    for id in linked {
        for (event, ask) in &asks {
            let item = db::item_by_id(&mut tx, id, true).await?;
            let ignored = engine::forge_apply(&mut tx, &org, &item, *ask).await?;
            if ignored.is_none() {
                engine::event(
                    &mut tx,
                    id,
                    "forge",
                    Actor::forge(),
                    json!({ "event": event, "url": change.url, "ignored": null, "via": via }),
                )
                .await?;
            }
            if *ask == ForgeAsk::Reach(State::Test) {
                let item = db::item_by_id(&mut tx, id, false).await?;
                after_merge(state, &mut tx, &item).await?;
            }
        }
        if change.pushed() {
            let item = db::item_by_id(&mut tx, id, false).await?;
            parts::lower_changed(&mut tx, &item, Some(&change.url)).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Ready after build

/// The pull requests a passing build linked that the board marks ready for review itself: those of
/// `artifact` and those its item (a part: its own) links, when its project
/// has `ready_after_build` and the item still stands in Build with nothing else running there.
/// None once the review's fix loop took the item back to Review: its pull request is ready
/// already.
pub async fn to_mark_ready(
    conn: &mut PgConnection,
    job: &JobRow,
    artifact: &Artifact,
) -> AppResult<Vec<String>> {
    if artifact.station.kind != StationKind::Build || artifact.verdict != Verdict::Pass {
        return Ok(Vec::new());
    }
    let item = db::item_by_id(conn, job.item_id, false).await?;
    let project = db::project_by_id(conn, item.project_id).await?;
    if !project.ready_after_build || item.column()? != State::Build {
        return Ok(Vec::new());
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = 'build' \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Ok(Vec::new());
    }
    let mut urls: Vec<String> = Vec::new();
    for l in &artifact.links {
        let url = l.url.as_str().to_owned();
        if l.kind == LinkKind::PullRequest && !urls.contains(&url) {
            urls.push(url);
        }
    }
    let linked: Vec<String> = sqlx::query_scalar(
        "SELECT url FROM item_links WHERE item_id = $1 AND kind = 'pull_request' ORDER BY url",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    for url in linked {
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    Ok(urls)
}

/// What marking one pull request found.
struct MarkOutcome {
    /// What the timeline says of it: `marked_ready`, or why not; `None` when it was not an open
    /// draft.
    event: Option<(&'static str, Value)>,
    /// It is open and ready for review now: the board marked it, or it was ready already.
    ready: bool,
    /// It is merged or closed: it does not hold the item.
    done: bool,
}

/// Mark `urls`, the pull requests item `item_id`'s build linked, ready for review on GitHub,
/// outside any transaction. What happened to each is on the item's timeline:
/// `marked_ready`, or why not (`mark_ready_skipped`, `mark_ready_failed`); a pull request that
/// is no longer an open draft records nothing. Each one marked is then applied as GitHub's
/// `ready_for_review` would be (`forge`, `via: board`), so the item moves to Review at once;
/// the webhook's event, when it comes, finds it there.
///
/// When none was marked because every open one is ready already (staff sent the item back to
/// Build from Review), GitHub sends no `ready_for_review`: the board moves the item to Review
/// itself, as that event would (`already_ready`, then the forge's move), if it still stands in
/// Build. A draft it could not mark, or one it could not read, keeps the item in Build.
pub async fn mark_ready(
    state: &AppState,
    org_id: Uuid,
    item_id: Uuid,
    urls: &[String],
) -> AppResult<()> {
    let mut outcomes = Vec::new();
    let (mut ready_urls, mut held) = (Vec::new(), false);
    for url in urls {
        let found = mark_one(state, org_id, url).await;
        if found.ready {
            ready_urls.push(url.clone());
        } else if !found.done {
            held = true;
        }
        if let Some(outcome) = found.event {
            outcomes.push(outcome);
        }
    }
    let all_ready = !held && !ready_urls.is_empty();
    if outcomes.is_empty() {
        if all_ready {
            already_ready(state, item_id, &ready_urls).await?;
        }
        return Ok(());
    }
    let mut tx = state.db.begin().await?;
    for (kind, data) in &outcomes {
        engine::system_event(&mut tx, item_id, kind, data.clone()).await?;
    }
    tx.commit().await?;
    let ready = PullState {
        state: "open".to_owned(),
        draft: false,
        head_sha: None,
    };
    for (kind, data) in outcomes {
        let Some(url) = data["url"].as_str().filter(|_| kind == "marked_ready") else {
            continue;
        };
        let change = PullChange {
            url: url.to_owned(),
            was: Some(PullState {
                draft: true,
                ..ready.clone()
            }),
            now: ready.clone(),
        };
        apply_seen(state, org_id, &change, "board").await?;
    }
    if all_ready {
        already_ready(state, item_id, &ready_urls).await?;
    }
    Ok(())
}

/// Every open pull request of `item_id`'s passing build is ready for review already, so no
/// `ready_for_review` will come: move the item to Review as that event would (the forge's
/// move, its column's first station queued), when it still stands in Build. The timeline says
/// `already_ready { urls }` first. Nothing when the item left Build (a pull request the board
/// marked moved it, the fix loop took it back, staff moved it).
async fn already_ready(state: &AppState, item_id: Uuid, urls: &[String]) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    let item = db::item_by_id(&mut tx, item_id, true).await?;
    if item.column()? != State::Build {
        return Ok(());
    }
    let org = db::org_by_id(&mut tx, item.org_id).await?;
    engine::system_event(&mut tx, item_id, "already_ready", json!({ "urls": urls })).await?;
    // Ignored (no forge move leads there), nothing is kept: the item waits for staff.
    if engine::forge_apply(&mut tx, &org, &item, ForgeAsk::Reach(State::Review))
        .await?
        .is_some()
    {
        return Ok(());
    }
    tx.commit().await?;
    Ok(())
}

/// What GitHub said of a pull request the board went to mark ready.
enum Readiness {
    /// It was an open draft, and is ready now.
    Marked,
    /// Open, and ready for review already.
    Ready,
    /// Merged or closed.
    Done,
}

/// Mark one pull request ready: the event that says so, or why not; none when it is not an
/// open draft (any more).
async fn mark_one(state: &AppState, org_id: Uuid, url: &str) -> MarkOutcome {
    let problem = |event: (&'static str, Value)| MarkOutcome {
        event: Some(event),
        ready: false,
        done: false,
    };
    let Some((repository, number)) = pull_of(url) else {
        return problem((
            "mark_ready_skipped",
            json!({ "url": url, "reason": "not a pull request on GitHub; mark it ready by hand" }),
        ));
    };
    match write_token(state, org_id, &repository).await {
        Err(e) => problem((
            "mark_ready_failed",
            json!({ "url": url, "error": e.to_string() }),
        )),
        Ok(None) => problem((
            "mark_ready_skipped",
            json!({
                "url": url,
                "reason": format!(
                    "the board has neither a GitHub App installation on this repository's owner \
                     nor a GitHub token ({WRITE_TOKEN_ENV}); mark it ready by hand"
                ),
            }),
        )),
        Ok(Some(token)) => match ready_on_github(state, &token, &repository, number).await {
            Ok(Readiness::Marked) => MarkOutcome {
                event: Some(("marked_ready", json!({ "url": url }))),
                ready: true,
                done: false,
            },
            Ok(Readiness::Ready) => MarkOutcome {
                event: None,
                ready: true,
                done: false,
            },
            Ok(Readiness::Done) => MarkOutcome {
                event: None,
                ready: false,
                done: true,
            },
            Err(e) => problem((
                "mark_ready_failed",
                json!({ "url": url, "error": e.to_string() }),
            )),
        },
    }
}

#[derive(Debug, Deserialize)]
struct PullDraft {
    state: String,
    #[serde(default)]
    draft: bool,
    node_id: String,
}

/// Mark pull request `number` of `repository` ready for review when it is an open draft:
/// GitHub's GraphQL `markPullRequestReadyForReview`, as its REST API cannot take a pull request
/// out of draft. What it found, and did.
async fn ready_on_github(
    state: &AppState,
    token: &str,
    repository: &str,
    number: u64,
) -> anyhow::Result<Readiness> {
    let api = state.config.github_api.trim_end_matches('/');
    let res = state
        .http
        .get(format!("{api}/repos/{repository}/pulls/{number}"))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} reading the pull request",
        res.status()
    );
    let now: PullDraft = res.json().await?;
    if now.state != "open" {
        return Ok(Readiness::Done);
    }
    if !now.draft {
        return Ok(Readiness::Ready);
    }
    let res = state
        .http
        .post(graphql_url(api))
        .bearer_auth(token)
        .json(&json!({
            "query": "mutation($id: ID!) { markPullRequestReadyForReview(input: \
                      {pullRequestId: $id}) { pullRequest { isDraft } } }",
            "variables": { "id": now.node_id },
        }))
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} marking the pull request ready",
        res.status()
    );
    let body: Value = res.json().await?;
    if let Some(errors) = body["errors"].as_array().filter(|e| !e.is_empty()) {
        let said: Vec<&str> = errors
            .iter()
            .map(|e| e["message"].as_str().unwrap_or("an error"))
            .collect();
        anyhow::bail!("GitHub refused to mark it ready: {}", said.join("; "));
    }
    Ok(Readiness::Marked)
}

// ---------------------------------------------------------------------------------------
// Built elsewhere

/// What the board read on GitHub of a pull request a move into Review named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullFacts {
    /// `open`, `closed` or `merged`.
    pub state: String,
    pub draft: bool,
    /// Its branch, when that is in the repository itself (not a fork's).
    pub head: Option<String>,
    /// The branch it targets.
    pub base: String,
    pub title: String,
}

/// The pull requests a move named, by URL: what GitHub said of each, or why it could not be
/// read. One the board did not try to read is absent.
pub type PullReads = BTreeMap<String, Result<PullFacts, String>>;

/// Read each of `urls` on GitHub, with the token that retargets a stack (the org's GitHub App
/// installation on its owner, else the write token, else the read token). Called before the
/// move's transaction, so GitHub never holds one.
pub async fn read_pulls(state: &AppState, org_id: Uuid, urls: &[String]) -> PullReads {
    let mut reads = PullReads::new();
    for url in urls {
        let read = match pull_of(url) {
            None => Err("not a pull request on GitHub".to_owned()),
            Some((repository, number)) => match write_token(state, org_id, &repository).await {
                Err(e) => Err(e.to_string()),
                Ok(None) => Err(format!(
                    "the board has neither a GitHub App installation on this repository's owner \
                     nor a GitHub token ({WRITE_TOKEN_ENV})"
                )),
                Ok(Some(token)) => read_pull(state, &token, &repository, number)
                    .await
                    .map_err(|e| format!("{e:#}")),
            },
        };
        reads.insert(url.clone(), read);
    }
    reads
}

#[derive(Debug, Deserialize)]
struct PullRead {
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    title: String,
    head: PullHead,
    base: PullRef,
}

#[derive(Debug, Deserialize)]
struct PullHead {
    #[serde(rename = "ref")]
    git_ref: String,
    #[serde(default)]
    repo: Option<PullRepoName>,
}

#[derive(Debug, Deserialize)]
struct PullRepoName {
    full_name: String,
}

#[derive(Debug, Deserialize)]
struct PullRef {
    #[serde(rename = "ref")]
    git_ref: String,
}

async fn read_pull(
    state: &AppState,
    token: &str,
    repository: &str,
    number: u64,
) -> anyhow::Result<PullFacts> {
    let api = state.config.github_api.trim_end_matches('/');
    let res = state
        .http
        .get(format!("{api}/repos/{repository}/pulls/{number}"))
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} reading the pull request",
        res.status()
    );
    let pull: PullRead = res.json().await?;
    let merged = pull.merged || pull.merged_at.is_some();
    let in_repository = pull
        .head
        .repo
        .as_ref()
        .is_some_and(|r| r.full_name.eq_ignore_ascii_case(repository));
    Ok(PullFacts {
        state: if merged {
            "merged".to_owned()
        } else {
            pull.state
        },
        draft: pull.draft,
        head: in_repository.then_some(pull.head.git_ref),
        base: pull.base.git_ref,
        title: pull.title,
    })
}

/// GitHub's GraphQL endpoint beside its REST API: `https://api.github.com/graphql`, and
/// `https://host/api/graphql` beside a GitHub Enterprise Server's `https://host/api/v3`.
fn graphql_url(api: &str) -> String {
    match api.strip_suffix("/api/v3") {
        Some(host) => format!("{host}/api/graphql"),
        None => format!("{api}/graphql"),
    }
}

/// `owner/name` of a github.com URL (`https://github.com/owner/name(.git)`).
pub fn github_name_of(url: &url::Url) -> Option<String> {
    if url.host_str() != Some("github.com") {
        return None;
    }
    let path = url.path().trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    is_owner_and_name(path).then(|| path.to_owned())
}

pub fn is_owner_and_name(text: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(text.split_once('/'), Some((owner, name)) if part(owner) && part(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_names_from_urls() {
        let name = |u: &str| github_name_of(&url::Url::parse(u).unwrap());
        assert_eq!(
            name("https://github.com/acme/acme-api.git").as_deref(),
            Some("acme/acme-api")
        );
        assert_eq!(name("https://github.com/a/b/").as_deref(), Some("a/b"));
        assert_eq!(name("https://github.com/a"), None);
        assert_eq!(name("https://gitlab.com/a/b"), None);
        assert_eq!(name("file:///tmp/app.git"), None);
        assert!(!is_owner_and_name("a/b/c"));
    }

    fn at(state: &str, draft: bool, head: &str) -> PullState {
        PullState {
            state: state.to_owned(),
            draft,
            head_sha: Some(head.to_owned()),
        }
    }

    fn change(was: Option<PullState>, now: PullState) -> PullChange {
        PullChange {
            url: "https://github.com/o/api/pull/5".to_owned(),
            was,
            now,
        }
    }

    fn events(c: &PullChange) -> Vec<&'static str> {
        c.asks().into_iter().map(|(e, _)| e).collect()
    }

    #[test]
    fn graphql_beside_rest() {
        assert_eq!(
            graphql_url("https://api.github.com"),
            "https://api.github.com/graphql"
        );
        assert_eq!(
            graphql_url("https://git.example.com/api/v3"),
            "https://git.example.com/api/graphql"
        );
    }

    #[test]
    fn pull_request_urls() {
        assert_eq!(
            pull_of("https://github.com/o/api/pull/5"),
            Some(("o/api".to_owned(), 5))
        );
        assert_eq!(pull_of("https://github.com/o/api/issues/5"), None);
        assert_eq!(pull_of("https://example.com/o/api/pull/5"), None);
        assert_eq!(pull_of("https://github.com/o/api/pull/x"), None);
    }

    #[test]
    fn a_reason_names_pull_requests_by_link_full_name_or_repository() {
        let repos = [
            ("api".to_owned(), "acme/acme-api".to_owned()),
            ("web".to_owned(), "acme/acme-web".to_owned()),
        ];
        assert_eq!(
            pulls_named(
                "Built in a session: api#344 → api#353 (stack), web#240, \
                 acme-web#241; https://github.com/o/other/pull/7. Again: API#344, \
                 o/x#2 and ops#5, issue #9, api#0, api#x.",
                &repos
            ),
            [
                "https://github.com/acme/acme-api/pull/344",
                "https://github.com/acme/acme-api/pull/353",
                "https://github.com/acme/acme-web/pull/240",
                "https://github.com/acme/acme-web/pull/241",
                "https://github.com/o/other/pull/7",
                "https://github.com/o/x/pull/2",
            ]
        );
        assert!(pulls_named("shipped by hand, no pull request", &repos).is_empty());
    }

    #[test]
    fn what_the_webhook_would_have_asked() {
        let open = at("open", false, "a");
        assert_eq!(
            events(&change(Some(open.clone()), at("merged", false, "a"))),
            ["pull_request.merged"]
        );
        assert_eq!(
            events(&change(None, at("merged", false, "a"))),
            ["pull_request.merged"]
        );
        assert_eq!(
            events(&change(Some(at("open", true, "a")), open.clone())),
            ["pull_request.ready_for_review"]
        );
        assert_eq!(
            events(&change(Some(open.clone()), at("open", true, "a"))),
            ["pull_request.converted_to_draft"]
        );
        assert_eq!(
            events(&change(Some(open.clone()), at("closed", false, "a"))),
            ["pull_request.closed"]
        );
        assert!(events(&change(None, at("open", true, "a"))).is_empty());
        // The same state read again asks nothing; a new head is a push.
        assert!(events(&change(Some(open.clone()), open.clone())).is_empty());
        let pushed = change(Some(open.clone()), at("open", false, "b"));
        assert!(pushed.pushed());
        assert_eq!(events(&pushed), ["pull_request.synchronize"]);
        let draft_push = change(Some(at("open", true, "a")), at("open", true, "b"));
        assert!(draft_push.pushed());
        assert!(events(&draft_push).is_empty());
        let first_head = change(
            Some(PullState {
                head_sha: None,
                ..open.clone()
            }),
            open,
        );
        assert!(!first_head.pushed(), "a head first read is no push");
    }
}
