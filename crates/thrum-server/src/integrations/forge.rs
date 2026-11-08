//! What the forge's news does beyond moving an item, for the webhook and for the
//! history sync alike:
//!
//! - **A part is merged**: the open pull request of the part stacked on it in its repository
//!   targets the default branch from now on (GitHub retargets it on its own only when the
//!   merged branch is deleted).
//! - **A part got new commits**: the parts stacked on it that were built are behind it.
//! - **The sync saw a pull request change**: a board GitHub's webhooks cannot reach (a
//!   laptop) applies what the webhook would have, from the pull requests the sync reads.

use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use thrum_lifecycle::State;
use uuid::Uuid;

use crate::AppState;
use crate::board::engine::{self, Actor, ForgeAsk};
use crate::board::parts;
use crate::db::{self, ItemRow};
use crate::error::AppResult;

/// The variable that holds a GitHub token allowed to edit pull requests. The board's read
/// token ([`crate::integrations::history::TOKEN_ENV`]) is used when it is not set.
pub const WRITE_TOKEN_ENV: &str = "THRUM_GITHUB_WRITE_TOKEN";

/// The org's GitHub App installation on the repository's owner, else the write
/// token, else the read token: org secrets first, then the host's environment.
async fn write_token(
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
    let asks = change.asks();
    if asks.is_empty() && !change.pushed() {
        return Ok(());
    }
    let mut tx = state.db.begin().await?;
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
        return Ok(());
    }
    let org = db::org_by_id(&mut tx, org_id).await?;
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
                    json!({ "event": event, "url": change.url, "ignored": null, "via": "sync" }),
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

#[cfg(test)]
mod tests {
    use super::*;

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
