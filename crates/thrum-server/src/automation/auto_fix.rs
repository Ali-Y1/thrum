//! The review's fix loop. In a project with `auto_fix`, a review that finds a
//! blocking or major problem sends the item (or part) back to Build by itself, with those
//! findings as the build's feedback (those the runner's verifier confirmed or never verified); the
//! build fixes them on the same branch, and its pass
//! brings the item back to Review, where the check and the review run again. After
//! `auto_fix_max_rounds` such rounds a review that still finds them answers `needs_human`, and
//! the item stays in Review for staff.
//!
//! A round is a `moved` event of the board's (actor `system`) from Review to Build carrying
//! `auto_fix`. They count since a person or the forge last moved the item, or staff last sent
//! a station back: either starts the count again.

use serde_json::{Value, json};
use sqlx::PgConnection;
use thrum_lifecycle::{State, StationKind, Verdict};
use thrum_protocol::{
    Artifact, AutoFix, LastReview, LinkKind, ReviewedHead, VerifyResult, section_text,
};
use uuid::Uuid;

use crate::board::engine;
use crate::db::{self, ItemRow, OrgRow};
use crate::error::AppResult;

/// The loop's limit in `project_id`, when its project runs the loop.
pub async fn setting(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Option<u32>> {
    let (on, max): (bool, i32) =
        sqlx::query_as("SELECT auto_fix, auto_fix_max_rounds FROM projects WHERE id = $1")
            .bind(project_id)
            .fetch_one(conn)
            .await?;
    Ok(on.then(|| u32::try_from(max).unwrap_or(1).max(1)))
}

/// The events of item `$1` that count as rounds: the board's moves to Build with `auto_fix`
/// since a person or the forge last moved it, or staff last sent a station back.
const ROUNDS_SINCE_RESET: &str = "FROM events WHERE item_id = $1 AND kind = 'moved' \
       AND actor_kind = 'system' AND data ? 'auto_fix' AND data ->> 'to' = 'build' \
       AND id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 \
                 AND ((kind = 'moved' AND actor_kind <> 'system') OR kind = 'sent_back'))";

/// The rounds `item_id` went back to Build since a person or the forge last moved it, or staff
/// last sent a station back.
pub async fn rounds(conn: &mut PgConnection, item_id: Uuid) -> AppResult<u32> {
    let n: i64 = sqlx::query_scalar(&format!("SELECT count(*) {ROUNDS_SINCE_RESET}"))
        .bind(item_id)
        .fetch_one(conn)
        .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// What a review job on `item` carries: where it stands in the loop, in a project with
/// `auto_fix` only.
pub async fn of_job(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<Option<AutoFix>> {
    if station != StationKind::Review {
        return Ok(None);
    }
    let Some(max_rounds) = setting(conn, item.project_id).await? else {
        return Ok(None);
    };
    let rounds = rounds(conn, item.id).await?.min(max_rounds);
    Ok(Some(AutoFix { rounds, max_rounds }))
}

/// What the review that sent `item` back to Build found and read, for the review job
/// of a fix round (`fix.rounds` 1 or more): the artifact the latest counted round names, its
/// findings without those its verifier rejected, and its `pull_requests` as the heads. None
/// when it has neither, or when its payload no longer reads as an artifact.
pub async fn last_review(
    conn: &mut PgConnection,
    item: &ItemRow,
    fix: Option<AutoFix>,
) -> AppResult<Option<LastReview>> {
    if fix.is_none_or(|f| f.rounds == 0) {
        return Ok(None);
    }
    let named: Option<Option<String>> = sqlx::query_scalar(&format!(
        "SELECT data -> 'auto_fix' ->> 'artifact_id' {ROUNDS_SINCE_RESET} ORDER BY id DESC LIMIT 1"
    ))
    .bind(item.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(artifact_id) = named.flatten().and_then(|id| id.parse::<Uuid>().ok()) else {
        return Ok(None);
    };
    let payload: Option<Value> =
        sqlx::query_scalar("SELECT payload FROM artifacts WHERE id = $1 AND item_id = $2")
            .bind(artifact_id)
            .bind(item.id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(payload) = payload else {
        return Ok(None);
    };
    let review: Artifact = match serde_json::from_value(payload) {
        Ok(review) => review,
        Err(e) => {
            tracing::warn!(item = %item.key, %artifact_id, error = %e,
                "the last review's artifact does not read; the fix round carries no last review");
            return Ok(None);
        }
    };
    let findings: Vec<_> = review
        .findings
        .into_iter()
        .filter(|f| {
            f.verification
                .as_ref()
                .is_none_or(|v| v.result != VerifyResult::Rejected)
        })
        .collect();
    let heads: Vec<ReviewedHead> = review
        .pull_requests
        .into_iter()
        .map(|r| ReviewedHead {
            url: r.url,
            repository: r.repository,
            head_sha: r.head_sha,
        })
        .collect();
    if findings.is_empty() && heads.is_empty() {
        return Ok(None);
    }
    Ok(Some(LastReview {
        artifact_id,
        findings,
        heads,
    }))
}

/// Whether the org's workflow lets the loop run: the review runs in Review, and the item may
/// go from Review to Build and back.
fn loop_fits(org: &OrgRow) -> bool {
    let moves = |from: State, to: State| {
        org.workflow
            .moves
            .iter()
            .any(|m| m.from == from && m.to == to)
    };
    org.workflow
        .step(State::Review, StationKind::Review)
        .is_some()
        && moves(State::Review, State::Build)
        && moves(State::Build, State::Review)
}

/// The review on GitHub the runner posted is a link of the item, one per run.
pub async fn link_reviews(
    conn: &mut PgConnection,
    item_id: Uuid,
    artifact: &Artifact,
) -> AppResult<()> {
    for l in &artifact.links {
        if l.kind == LinkKind::Other && l.url.fragment().is_some_and(is_review_fragment) {
            engine::link(conn, item_id, l.kind, l.url.as_str(), l.title.as_deref()).await?;
        }
    }
    Ok(())
}

/// `pullrequestreview-123`: GitHub's anchor of one pull request review.
fn is_review_fragment(fragment: &str) -> bool {
    fragment
        .strip_prefix("pullrequestreview-")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// A review of `item_id` in Review was accepted. A failing one in a project with `auto_fix`
/// sends the item back to Build with its blocking and major findings that count, while rounds
/// are left;
/// past the last, the item stays held in Review and its open findings are put on the
/// timeline for staff.
pub async fn after_review(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    artifact: &Artifact,
) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, true).await?;
    if item.column()? != State::Review || !loop_fits(org) {
        return Ok(());
    }
    let Some(max_rounds) = setting(conn, item.project_id).await? else {
        return Ok(());
    };
    let done = rounds(conn, item.id).await?;
    let blocking = artifact.blocking_findings().count();
    match artifact.verdict {
        Verdict::Fail if done < max_rounds => {
            let round = done + 1;
            let feedback = feedback(artifact, round, max_rounds);
            engine::system_move(
                conn,
                org,
                item.id,
                State::Review,
                State::Build,
                json!({ "auto_fix": {
                    "round": round, "max_rounds": max_rounds, "artifact_id": artifact.id,
                    "findings": blocking,
                } }),
                Some(&feedback),
            )
            .await
        }
        // The last review still finds them: staff take over. A runner answers needs_human
        // (the job said the loop was spent); a fail from elsewhere holds the item the same.
        Verdict::Fail | Verdict::NeedsHuman
            if done >= max_rounds && (blocking > 0 || artifact.verdict == Verdict::Fail) =>
        {
            let open: Vec<Value> = artifact
                .blocking_findings()
                .map(|f| serde_json::to_value(f).unwrap_or(Value::Null))
                .collect();
            engine::system_event(
                conn,
                item.id,
                "auto_fix_exhausted",
                json!({
                    "station": StationKind::Review, "artifact_id": artifact.id,
                    "rounds": done, "max_rounds": max_rounds, "findings": open,
                }),
            )
            .await
        }
        _ => Ok(()),
    }
}

/// The build's feedback from a failing review: each blocking and major finding that counts
/// (confirmed or unverified), or the review's Findings section when it listed none in
/// its fields.
fn feedback(artifact: &Artifact, round: u32, max_rounds: u32) -> String {
    let listed: Vec<String> = artifact
        .blocking_findings()
        .map(|f| format!("- {}", f.line_text()))
        .collect();
    let findings = if listed.is_empty() {
        section_text(&artifact.body, "Findings")
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| artifact.summary.trim().to_owned())
    } else {
        listed.join("\n")
    };
    let reviews: Vec<String> = artifact
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Other && l.url.fragment().is_some_and(is_review_fragment))
        .map(|l| format!("- {}", l.url))
        .collect();
    let mut text = format!(
        "The review found blocking or major problems on the pull request (fix round {round} of \
         {max_rounds}). Fix each one on the same branch, with new commits on top: never rebase, \
         amend or force-push. The review's minor and nit findings are advice; leave them unless \
         a fix here touches them.\n\n{findings}\n"
    );
    if !reviews.is_empty() {
        text.push_str(&format!(
            "\nThe review on GitHub:\n\n{}\n",
            reviews.join("\n")
        ));
    }
    text
}

/// A build passed in Build. When the loop brought the item there (its last move was the
/// board's from Review, with `auto_fix`) and nothing else runs in Build, it goes back to
/// Review by itself: its pull request is already ready for review, so GitHub sends no
/// `ready_for_review`.
pub async fn after_build(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, true).await?;
    if item.column()? != State::Build || !loop_fits(org) {
        return Ok(());
    }
    let last: Option<(String, Value)> = sqlx::query_as(
        "SELECT actor_kind, data FROM events WHERE item_id = $1 AND kind IN ('moved', 'filed') \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(item.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((actor, data)) = last else {
        return Ok(());
    };
    let came_back = actor == "system"
        && data["to"] == json!(State::Build)
        && data.get("auto_fix").is_some_and(Value::is_object);
    if !came_back {
        return Ok(());
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = 'build' \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Ok(());
    }
    let round = data["auto_fix"]["round"].clone();
    engine::system_move(
        conn,
        org,
        item.id,
        State::Build,
        State::Review,
        json!({ "auto_fix": { "round": round } }),
        None,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_anchor_is_one_review() {
        assert!(is_review_fragment("pullrequestreview-2918"));
        for f in [
            "pullrequestreview-",
            "issuecomment-1",
            "pullrequestreview-12a",
        ] {
            assert!(!is_review_fragment(f), "{f}");
        }
    }
}
