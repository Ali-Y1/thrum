//! The board merges the pull requests that need no person.
//!
//! In a project with `merge_after_review`, an item (or a part) that waits in Review for staff's
//! merge is merged by the board itself when every one of these holds:
//!
//! - no open blocking decision and no unmet "blocked by" link;
//! - its latest check and review passed, as artifacts (a skip is staff's), and both read each of
//!   its pull requests at the same head and base ([`thrum_protocol::PullRead`]); the board knows
//!   of no newer head;
//! - the review found that each pull request touches no contract file (`.thrum/contract-paths`):
//!   the runner's own finding, the one behind `## Read before merging`. A repository
//!   without a list, a list the runner could not read, or a review that names none (a person's
//!   session) keeps the merge for staff;
//! - CI did not fail again on its head after the board's rerun;
//! - for a part stacked on another in its repository: the part below is merged, and the check
//!   and the review ran again once its pull request targets the default branch;
//! - on GitHub: open, not a draft, at the approved head, targeting the default branch, and
//!   mergeable (`mergeable_state` `clean`, or `has_hooks`).
//!
//! It merges with a merge commit (`merge_method: merge`) and `sha` set to the approved head, so
//! a push in between is refused rather than merged, with the org's GitHub App installation
//! token, else the board's write token, else its read token. A pull request in a GitHub stack
//! (GitHub's stacked pull requests, which the plain merge refuses) is merged through GitHub's
//! asynchronous merge instead: `PUT …/merge-async` with the same method and `sha`, a
//! direct merge; GitHub merges it in the background, the board keeps the request in
//! `board_merges` (`merging`, `github_request`) and finishes when GitHub says it merged (the
//! `closed` webhook, [`landed`]) or when a later look at the request does. An item with several
//! pull requests merges them all, in the order its review read them, or none: one that does not
//! qualify holds them all, and one GitHub still merges holds the rest. Each merge is on the
//! timeline (`merged_by_board`) and is then applied as GitHub's `closed` with `merged` would be
//! (`forge`, `via: board`): the item moves to Test, and the part stacked on it is retargeted and
//! checked again.
//!
//! What GitHub does not allow yet (required checks pending, a failing check, still computing)
//! is looked at again; what it refuses (a conflict, a branch behind its base, a race, missing
//! permission) is recorded once for that head (`merge_refused`) and the item waits for a person.
//! Missing permission is also said once in the org's events (`merge_unavailable`).
//!
//! It runs in the background tick, after a check or a review is accepted, and on the webhooks
//! that may change the answer (a pull request's push or readiness, a finished check run or
//! workflow run). Every run is idempotent: a merge under way is claimed in `board_merges`.
//!
//! A passing check or review written before the board recorded pull requests (an older
//! runner's, with no `pull_requests`) can never let the board merge, so the board runs it again:
//! the check and the review after it when the check is the one, else the review;
//! once per item, set of heads and station (`review_rerun` on the timeline). A check that handed
//! over or broke while CI was still running on its head runs again once GitHub says every check
//! run there finished (`check_rerun`, once per heads). On the same looks that may merge (after a check or a review is
//! accepted, on the webhooks), and in a sweep every [`RERUN_EVERY`] that queues at most
//! [`MAX_RERUNS`] of an org's at a time.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{State, StationKind};
use thrum_protocol::{Artifact, ContractRead, PullRead, RunnerKind};
use uuid::Uuid;

use crate::AppState;
use crate::board::engine;
use crate::board::parts;
use crate::db::{self, ItemRow, OrgRow, ProjectRow};
use crate::error::AppResult;
use crate::integrations::forge::{self, PullChange, PullState};
use crate::vault::{self, By};

/// How long a look at GitHub that found it cannot merge yet holds before the tick looks again.
const LOOK_AGAIN_SECONDS: i64 = 60;

/// How long a merge under way is held before another run may take it over.
const CLAIM_SECONDS: i64 = 600;

/// One pull request the board would merge, as its check and review read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approved {
    pub url: String,
    /// `owner/name` on GitHub.
    pub github: String,
    pub number: u64,
    /// `repo#12`, as staff read it.
    pub short: String,
    /// The head the check and the review read: the only one the board merges.
    pub head_sha: String,
    /// The branch they read it against.
    pub base: String,
}

/// What the board does about an item's merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// The board merges it. `ready`: it may try now (GitHub decides the rest); else `when`
    /// says what it waits for first.
    Board {
        when: String,
        ready: bool,
        pulls: Vec<Approved>,
        check: Uuid,
        review: Uuid,
    },
    /// Staff merge it: why.
    Staff {
        because: String,
        /// The contract files its pull requests touch, when they are why.
        contract_files: Option<u32>,
    },
    /// Its latest passing check or review was written before the board recorded pull requests: the
    /// board runs it again from `from` (the check, and the review after it, when
    /// the check is the one; else the review), once for these heads; then it merges as above. `queue`: it may queue the
    /// run now; else `when` says what it waits for first.
    Rerun {
        from: StationKind,
        heads: Vec<Head>,
        /// Which of the two is older than the record, for the timeline.
        why: String,
        when: String,
        queue: bool,
    },
}

/// One open pull request of an item at the head the board knows of it: what a re-run review is
/// recorded against.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Head {
    pub url: String,
    pub head_sha: String,
}

impl Plan {
    fn staff(because: impl Into<String>) -> Plan {
        Plan::Staff {
            because: because.into(),
            contract_files: None,
        }
    }

    /// What staff read on the item's merge wait.
    pub fn view(&self) -> BoardMerge {
        match self {
            Plan::Board { when, .. } | Plan::Rerun { when, .. } => BoardMerge {
                merges: true,
                because: when.clone(),
                contract_files: None,
            },
            Plan::Staff {
                because,
                contract_files,
            } => BoardMerge {
                merges: false,
                because: because.clone(),
                contract_files: *contract_files,
            },
        }
    }
}

/// The board's merge, as an item's merge wait carries it (`Waiting::Merge.board`), staff only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BoardMerge {
    /// The board merges it; else it waits for staff.
    pub merges: bool,
    /// With `merges`, what the board merges it once ("GitHub says it can be merged"); without,
    /// why staff merge it.
    pub because: String,
    /// The contract files its pull requests touch, when they keep the merge for staff.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract_files: Option<u32>,
}

/// The latest result of `station` since the item entered its column (or the column started
/// again): an artifact's id, `None` for a skip or an expired run, nothing when it has none.
async fn latest_in_column(
    conn: &mut PgConnection,
    item_id: Uuid,
    station: StationKind,
) -> AppResult<Option<Option<Uuid>>> {
    let row: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT kind, data ->> 'artifact_id' FROM events WHERE item_id = $1 \
           AND id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 \
                     AND kind IN ('filed', 'moved', 'restarted')) \
           AND kind IN ('artifact', 'job_expired', 'skipped') AND data ->> 'station' = $2 \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(item_id)
    .bind(station.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(kind, id)| {
        id.filter(|_| kind == "artifact")
            .and_then(|i| i.parse().ok())
    }))
}

async fn artifact(conn: &mut PgConnection, id: Uuid) -> AppResult<Artifact> {
    let Json(a): Json<Artifact> = sqlx::query_scalar("SELECT payload FROM artifacts WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await?;
    Ok(a)
}

/// `repo#12`, by the org's name of its repository.
fn short_of(read: &PullRead) -> String {
    let number = forge::pull_of(read.url.as_str()).map_or(0, |(_, n)| n);
    format!("{}#{number}", read.repository)
}

/// What the board does about `item`'s merge, when the item waits for staff's merge in a
/// project with `merge_after_review`; `None` otherwise. Reads the board's own records only:
/// GitHub is asked when the board goes to merge.
pub async fn plan(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    item: &ItemRow,
) -> AppResult<Option<Plan>> {
    if !project.merge_after_review || item.is_epic() || item.column()? != State::Review {
        return Ok(None);
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = 'review' \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if open
        || engine::held(conn, org, item).await?.is_some()
        || !engine::waits_for_merge(conn, org, item).await?
    {
        return Ok(None);
    }
    Ok(Some(waiting_plan(conn, item).await?))
}

/// [`plan`] for an item that waits for its merge.
pub async fn waiting_plan(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Plan> {
    let decided: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM decisions WHERE item_id = $1 AND status = 'open' \
                        AND blocking)",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if decided {
        return Ok(Plan::staff("a decision is open: answer it"));
    }
    if let Some(why) = parts::held_by(conn, item.id).await? {
        return Ok(Plan::staff(why));
    }
    let mut ran = Vec::new();
    for station in [StationKind::Check, StationKind::Review] {
        match latest_in_column(conn, item.id, station).await? {
            Some(Some(id)) => ran.push(id),
            Some(None) => {
                return Ok(Plan::staff(format!(
                    "the {station} did not pass here (skipped): the board merges only what a \
                     check and a review passed"
                )));
            }
            None => {
                return Ok(Plan::staff(format!(
                    "no {station} ran in Review: the board merges only what a check and a \
                     review passed"
                )));
            }
        }
    }
    let (check_id, review_id) = (ran[0], ran[1]);
    let check = artifact(conn, check_id).await?;
    let review = artifact(conn, review_id).await?;
    // The item's pull requests that are still open, as far as the board knows.
    let links: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT l.url, f.state, f.head_sha FROM item_links l \
         LEFT JOIN forge_pull_requests f ON f.url = l.url AND f.org_id = $2 \
         WHERE l.item_id = $1 AND l.kind = 'pull_request' ORDER BY l.url",
    )
    .bind(item.id)
    .bind(item.org_id)
    .fetch_all(&mut *conn)
    .await?;
    let open: Vec<&(String, Option<String>, Option<String>)> = links
        .iter()
        .filter(|(_, state, _)| !matches!(state.as_deref(), Some("merged" | "closed")))
        .collect();
    if open.is_empty() {
        return Ok(Plan::staff("it links no open pull request"));
    }
    // In the order the review read them.
    let mut reads: Vec<&PullRead> = Vec::new();
    for (url, _, _) in &open {
        let Some(read) = review.pull_requests.iter().find(|r| r.url.as_str() == url) else {
            // A review older than the record: the board runs it again, when it may.
            return stale_plan(conn, item, &check, &review, &open).await;
        };
        reads.push(read);
    }
    reads.sort_by_key(|r| {
        review
            .pull_requests
            .iter()
            .position(|o| o.url == r.url)
            .unwrap_or(usize::MAX)
    });
    // Contract files first: they are why a person reads the code.
    let mut touched = 0u32;
    for read in &reads {
        let short = short_of(read);
        match &read.contract_files {
            None => {
                return Ok(Plan::staff(format!(
                    "the review did not say which contract files {short} touches"
                )));
            }
            Some(ContractRead::NoList {}) => {
                return Ok(Plan::staff(format!(
                    "{} names no contract files (no `.thrum/contract-paths`)",
                    read.repository
                )));
            }
            Some(ContractRead::Unknown { reason }) => {
                return Ok(Plan::staff(format!(
                    "the runner could not tell which contract files {short} touches: {reason}"
                )));
            }
            Some(ContractRead::Touched { files }) => {
                touched += u32::try_from(files.len()).unwrap_or(u32::MAX);
            }
        }
    }
    if touched > 0 {
        return Ok(Plan::Staff {
            because: format!(
                "touches {touched} contract file{}",
                if touched == 1 { "" } else { "s" }
            ),
            contract_files: Some(touched),
        });
    }
    // What a person's session checked or reviewed, itself or in a fresh one, they merge.
    for (station, a) in [("check", &check), ("review", &review)] {
        if a.runner.kind == RunnerKind::Session {
            return Ok(Plan::staff(format!(
                "the {station} ran from a person's session"
            )));
        }
    }
    let failed = crate::ci::failed_on_head(conn, item.id).await?;
    if !failed.is_empty() {
        return Ok(Plan::staff(format!(
            "CI failed again on its head: {}",
            failed.join(", ")
        )));
    }
    let lower = parts::waits(conn, item.id).await?;
    let mut pulls = Vec::new();
    let mut when: Option<String> = None;
    let mut ready = true;
    for read in &reads {
        let short = short_of(read);
        let Some(checked) = check.pull_requests.iter().find(|c| c.url == read.url) else {
            // A check older than the record: the board runs it again, when it may.
            return stale_plan(conn, item, &check, &review, &open).await;
        };
        if checked.head_sha != read.head_sha || checked.base != read.base {
            return Ok(Plan::staff(format!(
                "the check and the review read different commits of {short}: run them again"
            )));
        }
        let refused: Option<String> = sqlx::query_scalar(
            "SELECT reason FROM board_merges WHERE item_id = $1 AND url = $2 AND head_sha = $3 \
               AND state = 'refused'",
        )
        .bind(item.id)
        .bind(read.url.as_str())
        .bind(&read.head_sha)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(reason) = refused {
            return Ok(Plan::staff(format!(
                "the board could not merge {short}: {reason}"
            )));
        }
        let known = open
            .iter()
            .find(|(u, _, _)| u == read.url.as_str())
            .and_then(|(_, _, head)| head.as_deref());
        if known.is_some_and(|h| h != read.head_sha) {
            ready = false;
            when.get_or_insert_with(|| {
                "its check and its review pass on the new commits".to_owned()
            });
        }
        let Some((github, number)) = forge::pull_of(read.url.as_str()) else {
            return Ok(Plan::staff(format!(
                "{short} is not a pull request on GitHub"
            )));
        };
        pulls.push(Approved {
            url: read.url.to_string(),
            github,
            number,
            short,
            head_sha: read.head_sha.clone(),
            base: read.base.clone(),
        });
    }
    // A stack merges bottom up: never a part above one that is not merged.
    for w in &lower {
        if !w.stacks_here()? {
            continue;
        }
        let at = w.standing()?;
        if at.is_wont_do() {
            continue;
        }
        if !at.is_merged() {
            ready = false;
            when = Some(format!(
                "{} below it is merged, and its check and review pass again on the default \
                 branch",
                w.key
            ));
            break;
        }
        if reads.iter().any(|r| r.base == w.branch()) {
            ready = false;
            when.get_or_insert_with(|| {
                format!(
                    "its check and review pass again now that it targets the default branch \
                     ({} below it is merged)",
                    w.key
                )
            });
        }
    }
    let heads: Vec<String> = pulls.iter().map(|p| p.head_sha.clone()).collect();
    let under_way: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM board_merges WHERE item_id = $1 AND state = 'merging' \
                        AND github_request IS NOT NULL AND head_sha = ANY($2))",
    )
    .bind(item.id)
    .bind(&heads)
    .fetch_one(&mut *conn)
    .await?;
    if ready && under_way {
        // GitHub merges a stacked pull request in the background.
        when = Some("GitHub finishes merging it with its stack merge".to_owned());
    } else if ready {
        let waiting: Option<String> = sqlx::query_scalar(
            "SELECT string_agg(reason, '; ' ORDER BY url) FROM board_merges \
             WHERE item_id = $1 AND state IN ('waiting', 'merging') AND reason <> '' \
               AND head_sha = ANY($2)",
        )
        .bind(item.id)
        .bind(&heads)
        .fetch_one(&mut *conn)
        .await?;
        when = Some(match waiting {
            Some(why) => format!("GitHub lets it ({why})"),
            None => "GitHub says it can be merged".to_owned(),
        });
    }
    Ok(Plan::Board {
        when: when.unwrap_or_default(),
        ready,
        pulls,
        check: check_id,
        review: review_id,
    })
}

/// Whether `artifact` records the head it read of each of `open`'s pull requests.
fn records_all(artifact: &Artifact, open: &[&(String, Option<String>, Option<String>)]) -> bool {
    open.iter()
        .all(|(url, _, _)| artifact.pull_requests.iter().any(|r| r.url.as_str() == url))
}

/// [`waiting_plan`] for an item whose latest passing check or review does not record the head
/// it read of one of its open pull requests: written by an older runner,
/// or answered in a person's session. The board runs the check again when it is the one (the
/// review follows it, as the column runs), else the review, unless a person answered it, a
/// decision is open, CI failed on its head, the board does not know a head, the check passed on
/// another head, or it ran that station again on these heads already.
async fn stale_plan(
    conn: &mut PgConnection,
    item: &ItemRow,
    check: &Artifact,
    review: &Artifact,
    open: &[&(String, Option<String>, Option<String>)],
) -> AppResult<Plan> {
    let review_stale = !records_all(review, open);
    let check_stale = !records_all(check, open);
    let missing = |a: &Artifact| {
        open.iter()
            .find(|(url, _, _)| !a.pull_requests.iter().any(|r| r.url.as_str() == url))
            .map_or(String::new(), |(url, _, _)| url.clone())
    };
    // A person's answer stands: staff merge what they checked or reviewed.
    if review_stale && review.runner.kind == RunnerKind::Session {
        return Ok(Plan::staff(format!(
            "the review did not record the head it read of {}",
            missing(review)
        )));
    }
    if check_stale && check.runner.kind == RunnerKind::Session {
        return Ok(Plan::staff(format!(
            "the check did not record the head it read of {}",
            missing(check)
        )));
    }
    let older = match (check_stale, review_stale) {
        (true, true) => {
            "the check and the review were written before the board recorded pull \
                         requests"
        }
        (true, false) => "the check was written before the board recorded pull requests",
        _ => "the review was written before the board recorded pull requests",
    };
    // A new run makes its station's open decisions moot: staff answer them first.
    let decided: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM decisions WHERE item_id = $1 AND status = 'open')",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if decided {
        return Ok(Plan::staff(format!(
            "{older}, and a decision is open: answer it, and the board runs them again"
        )));
    }
    let failed = crate::ci::failed_on_head(conn, item.id).await?;
    if !failed.is_empty() {
        return Ok(Plan::staff(format!(
            "CI failed again on its head: {}",
            failed.join(", ")
        )));
    }
    let mut heads = Vec::new();
    for (url, _, head) in open {
        let Some(head) = head else {
            return Ok(Plan::staff(format!(
                "{older}, and the board does not know the head of {url} yet to run them again \
                 on"
            )));
        };
        heads.push(Head {
            url: url.clone(),
            head_sha: head.clone(),
        });
    }
    // The check runs again when it is older than the record (the review follows it, as the
    // column runs); else it must have passed on the current heads (the column restarts on new
    // commits, so an older one passed on the head the board knew).
    let from = if check_stale {
        StationKind::Check
    } else {
        for h in &heads {
            let on_head = check
                .pull_requests
                .iter()
                .any(|c| c.url.as_str() == h.url && c.head_sha == h.head_sha);
            if !on_head {
                return Ok(Plan::staff(format!(
                    "the check did not pass on the current head of {}: run it again",
                    h.url
                )));
            }
        }
        StationKind::Review
    };
    let stations = if from == StationKind::Check {
        "check and review"
    } else {
        "review"
    };
    // Once per item, heads and station: a run that comes back without the record again (an
    // older runner took it) is not run a third time.
    let ran: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events WHERE item_id = $1 AND kind = 'review_rerun' \
                        AND data -> 'heads' = $2 AND data -> 'stations' ? $3)",
    )
    .bind(item.id)
    .bind(Json(&heads))
    .bind(from.as_str())
    .fetch_one(&mut *conn)
    .await?;
    if ran {
        return Ok(Plan::staff(format!(
            "its {stations} ran again on this head and still recorded no pull requests (a \
             older runner took them): upgrade the runners, or merge it yourself"
        )));
    }
    // A part above one that is not merged runs them again when its base changes anyway.
    for w in parts::waits(conn, item.id).await? {
        if !w.stacks_here()? {
            continue;
        }
        let at = w.standing()?;
        if !at.is_wont_do() && !at.is_merged() {
            return Ok(Plan::Rerun {
                from,
                heads,
                why: older.to_owned(),
                when: format!(
                    "{} below it is merged, and its check and review pass again ({older})",
                    w.key
                ),
                queue: false,
            });
        }
    }
    Ok(Plan::Rerun {
        from,
        heads,
        why: older.to_owned(),
        when: format!("its {stations} re-run and pass: {older}"),
        queue: true,
    })
}

// ---------------------------------------------------------------------------------------
// Re-running a review older than the record

/// How often the board looks for checks and reviews older than the record, and for checks that
/// ran before CI finished.
pub const RERUN_EVERY: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// At most this many of an org's re-runs are queued or running at once: a deploy
/// does not flood its runners; the rest go at the next sweep.
pub const MAX_RERUNS: usize = 10;

/// Queue the run `plan` asks for, once for its heads, and say why on the timeline. Nothing when
/// the org's monthly cap is spent (the next look tries again).
async fn queue_rerun(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    from: StationKind,
    heads: &[Head],
    why: &str,
) -> AppResult<Option<Uuid>> {
    if org.monthly_cap_usd_micros > 0
        && db::month_spend(conn, org.id).await? >= org.monthly_cap_usd_micros
    {
        return Ok(None);
    }
    let (place, step) = engine::station_here(org, State::Review, from)?;
    let Some(job) =
        engine::queue_job(conn, org, item.id, State::Review, place, &step, None).await?
    else {
        return Ok(None);
    };
    let stations: Vec<StationKind> = if from == StationKind::Check {
        vec![StationKind::Check, StationKind::Review]
    } else {
        vec![StationKind::Review]
    };
    engine::system_event(
        conn,
        item.id,
        "review_rerun",
        json!({
            "stations": stations, "heads": heads, "job_id": job,
            "why": format!(
                "{why}: without the heads they read and the contract files the review \
                 found, the board cannot merge it"
            ),
        }),
    )
    .await?;
    Ok(Some(job))
}

/// Re-run what [`plan`] finds older than the record for `item_id`, in one transaction: whether
/// it queued a run.
async fn rerun_one(state: &AppState, item_id: Uuid) -> AppResult<bool> {
    let mut tx = state.db.begin().await?;
    let item = db::item_by_id(&mut tx, item_id, true).await?;
    let org = db::org_by_id(&mut tx, item.org_id).await?;
    let project = db::project_by_id(&mut tx, item.project_id).await?;
    let Some(Plan::Rerun {
        from,
        heads,
        why,
        queue: true,
        ..
    }) = plan(&mut tx, &org, &project, &item).await?
    else {
        return Ok(false);
    };
    let queued = queue_rerun(&mut tx, &org, &item, from, &heads, &why).await?;
    tx.commit().await?;
    Ok(queued.is_some())
}

/// The sweep: every org's items whose review is older than the record, a few at a
/// time.
pub async fn rerun_due(state: &AppState) -> anyhow::Result<()> {
    let orgs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT i.org_id FROM items i JOIN projects p ON p.id = i.project_id \
         WHERE p.merge_after_review AND i.state = 'review' AND i.kind <> 'epic' ORDER BY 1",
    )
    .fetch_all(&state.db)
    .await?;
    for org_id in orgs {
        match rerun_stale(state, org_id, MAX_RERUNS).await {
            Ok(0) => {}
            Ok(queued) => tracing::info!(%org_id, queued, "re-ran reviews older than the record"),
            Err(e) => tracing::warn!(%org_id, error = %e, "re-running older reviews failed"),
        }
    }
    Ok(())
}

/// Re-run the reviews of `org_id` older than the record, oldest item first, until `most` of the
/// re-runs the board queued are open at once: how many it queued.
pub async fn rerun_stale(state: &AppState, org_id: Uuid, most: usize) -> anyhow::Result<usize> {
    let running: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM jobs j WHERE j.org_id = $1 AND j.status IN ('queued', 'leased') \
           AND EXISTS (SELECT 1 FROM events e WHERE e.item_id = j.item_id \
                       AND e.kind IN ('review_rerun', 'check_rerun') \
                       AND e.data ->> 'job_id' = j.id::text)",
    )
    .bind(org_id)
    .fetch_one(&state.db)
    .await?;
    let room = most.saturating_sub(usize::try_from(running).unwrap_or(usize::MAX));
    if room == 0 {
        return Ok(0);
    }
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id FROM items i JOIN projects p ON p.id = i.project_id \
         WHERE i.org_id = $1 AND p.merge_after_review AND i.state = 'review' \
           AND i.kind <> 'epic' \
           AND EXISTS (SELECT 1 FROM item_links l WHERE l.item_id = i.id \
                       AND l.kind = 'pull_request') \
         ORDER BY i.number, i.key",
    )
    .bind(org_id)
    .fetch_all(&state.db)
    .await?;
    let mut queued = 0;
    let mut looks = 0;
    for id in ids {
        if queued == room {
            break;
        }
        match rerun_one(state, id).await {
            Ok(true) => {
                queued += 1;
                continue;
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(item_id = %id, error = %e.message, cause = ?e.cause, "re-running an older review failed");
            }
        }
        // A check that ran before CI finished: GitHub is asked about a few items a pass.
        if looks == MAX_CI_LOOKS {
            continue;
        }
        match check_after_ci(state, id).await {
            Ok(None) => {}
            Ok(Some(rerun)) => {
                looks += 1;
                queued += usize::from(rerun);
            }
            Err(e) => {
                tracing::warn!(item_id = %id, error = %e.message, cause = ?e.cause, "running a check again after CI failed");
            }
        }
    }
    Ok(queued)
}

// ---------------------------------------------------------------------------------------
// A check that ran before CI finished

/// The most items of an org one sweep asks GitHub about for a check that ran before CI
/// finished.
const MAX_CI_LOOKS: usize = 20;

/// An item held by a check that did not pass and ended a person's (`needs_human`) or broke
/// (`error`), as the board's records have it: what GitHub is then asked about.
struct HeldCheck {
    /// The check's artifact, and when its run started.
    artifact: Uuid,
    started_at: chrono::DateTime<chrono::Utc>,
    /// Each open pull request at the head the board knows, with its `owner/name` on GitHub.
    heads: Vec<(Head, String)>,
}

/// [`HeldCheck`] for `item`, when it may be run again once CI finished: its project has
/// `merge_after_review`, it stands in Review held by the check (`needs_human` or `error`, as
/// an artifact), no decision but the check's is open, the board knows each open pull request's
/// head on GitHub, and the board did not run the check again for these heads before.
async fn held_check(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    item: &ItemRow,
) -> AppResult<Option<HeldCheck>> {
    if !project.merge_after_review || item.is_epic() || item.column()? != State::Review {
        return Ok(None);
    }
    if !matches!(
        engine::held(conn, org, item).await?,
        Some((
            StationKind::Check,
            thrum_lifecycle::Verdict::NeedsHuman | thrum_lifecycle::Verdict::Error
        ))
    ) {
        return Ok(None);
    }
    let Some(Some(artifact_id)) = latest_in_column(conn, item.id, StationKind::Check).await? else {
        return Ok(None);
    };
    let other: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM decisions WHERE item_id = $1 AND status = 'open' \
                        AND station <> 'check')",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if other {
        return Ok(None);
    }
    let links: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT l.url, f.state, f.head_sha FROM item_links l \
         LEFT JOIN forge_pull_requests f ON f.url = l.url AND f.org_id = $2 \
         WHERE l.item_id = $1 AND l.kind = 'pull_request' ORDER BY l.url",
    )
    .bind(item.id)
    .bind(item.org_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut heads = Vec::new();
    for (url, state, head) in links {
        if matches!(state.as_deref(), Some("merged" | "closed")) {
            continue;
        }
        let (Some(head), Some((github, _))) = (head, forge::pull_of(&url)) else {
            return Ok(None);
        };
        heads.push((
            Head {
                url,
                head_sha: head,
            },
            github,
        ));
    }
    if heads.is_empty() {
        return Ok(None);
    }
    let keyed: Vec<&Head> = heads.iter().map(|(h, _)| h).collect();
    let ran: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events WHERE item_id = $1 AND kind = 'check_rerun' \
                        AND data -> 'heads' = $2)",
    )
    .bind(item.id)
    .bind(Json(&keyed))
    .fetch_one(&mut *conn)
    .await?;
    if ran {
        return Ok(None);
    }
    let started_at = artifact(conn, artifact_id).await?.started_at;
    Ok(Some(HeldCheck {
        artifact: artifact_id,
        started_at,
        heads,
    }))
}

#[derive(Debug, Deserialize)]
struct CheckRuns {
    total_count: usize,
    check_runs: Vec<CheckRun>,
}

#[derive(Debug, Deserialize)]
struct CheckRun {
    status: String,
    #[serde(default)]
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// Whether CI on `sha` of `github` has finished, every check run on it completed, and one of
/// them finished after `since`: it was still running when the check read it. `None` when GitHub
/// could not be asked.
async fn ci_finished_since(
    state: &AppState,
    org_id: Uuid,
    github_repo: &str,
    sha: &str,
    since: chrono::DateTime<chrono::Utc>,
) -> Option<bool> {
    let token = forge::write_token(state, org_id, github_repo)
        .await
        .ok()??;
    let url = format!(
        "{}/repos/{github_repo}/commits/{sha}/check-runs?per_page=100",
        state.config.github_api.trim_end_matches('/'),
    );
    let res = github(state.http.get(&url), &token).send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    let runs: CheckRuns = res.json().await.ok()?;
    if runs.total_count == 0 || runs.total_count > runs.check_runs.len() {
        return None;
    }
    let done = runs.check_runs.iter().all(|r| r.status == "completed");
    let after = runs
        .check_runs
        .iter()
        .any(|r| r.completed_at.is_some_and(|at| at > since));
    Some(done && after)
}

/// Run `item_id`'s check again when it ended a person's or broke before CI finished on its
/// head and CI has finished since: whether it queued it, `None` when the board's
/// records rule it out (GitHub was not asked). Once per item and heads.
async fn check_after_ci(state: &AppState, item_id: Uuid) -> AppResult<Option<bool>> {
    let held = {
        let mut conn = state.db.acquire().await?;
        let item = db::item_by_id(&mut conn, item_id, false).await?;
        let org = db::org_by_id(&mut conn, item.org_id).await?;
        let project = db::project_by_id(&mut conn, item.project_id).await?;
        let Some(held) = held_check(&mut conn, &org, &project, &item).await? else {
            return Ok(None);
        };
        (held, org.id)
    };
    let (held, org_id) = held;
    // GitHub, outside any transaction.
    for (h, github_repo) in &held.heads {
        if ci_finished_since(state, org_id, github_repo, &h.head_sha, held.started_at).await
            != Some(true)
        {
            return Ok(Some(false));
        }
    }
    let mut tx = state.db.begin().await?;
    let item = db::item_by_id(&mut tx, item_id, true).await?;
    let org = db::org_by_id(&mut tx, item.org_id).await?;
    let project = db::project_by_id(&mut tx, item.project_id).await?;
    // Still the same: nothing ran, moved or pushed in between.
    let Some(now) = held_check(&mut tx, &org, &project, &item).await? else {
        return Ok(Some(false));
    };
    let same = now.artifact == held.artifact
        && now
            .heads
            .iter()
            .map(|(h, _)| h)
            .eq(held.heads.iter().map(|(h, _)| h));
    if !same
        || (org.monthly_cap_usd_micros > 0
            && db::month_spend(&mut tx, org.id).await? >= org.monthly_cap_usd_micros)
    {
        return Ok(Some(false));
    }
    let (place, step) = engine::station_here(&org, State::Review, StationKind::Check)?;
    let Some(job) =
        engine::queue_job(&mut tx, &org, item.id, State::Review, place, &step, None).await?
    else {
        return Ok(Some(false));
    };
    let heads: Vec<&Head> = now.heads.iter().map(|(h, _)| h).collect();
    engine::system_event(
        &mut tx,
        item.id,
        "check_rerun",
        json!({
            "heads": heads, "job_id": job, "check": now.artifact,
            "why": "its check ran while CI was still running on its head, and every check run \
                    there has finished since",
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(true))
}

// ---------------------------------------------------------------------------------------
// Merging

/// The items that wait for the board's merge, and are due a look: the background tick's part.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id FROM items i JOIN projects p ON p.id = i.project_id \
         WHERE p.merge_after_review AND i.state = 'review' AND i.kind <> 'epic' \
           AND EXISTS (SELECT 1 FROM item_links l WHERE l.item_id = i.id \
                       AND l.kind = 'pull_request') \
         ORDER BY i.number, i.key",
    )
    .fetch_all(&state.db)
    .await?;
    for id in ids {
        if let Err(e) = attempt(state, id, false).await {
            tracing::warn!(item_id = %id, error = %e.message, cause = ?e.cause, "the board's merge failed");
        }
    }
    Ok(())
}

/// Look at the items that link `url` now, outside the caller's work: a webhook's part.
pub fn soon_for_pull(state: &AppState, org_id: Uuid, urls: Vec<String>) {
    let state = state.clone();
    tokio::spawn(async move {
        for url in urls {
            let ids: Vec<Uuid> = match sqlx::query_scalar(
                "SELECT i.id FROM item_links l JOIN items i ON i.id = l.item_id \
                 JOIN projects p ON p.id = i.project_id \
                 WHERE l.kind = 'pull_request' AND l.url = $1 AND i.org_id = $2 \
                   AND p.merge_after_review AND i.state = 'review' ORDER BY i.number",
            )
            .bind(&url)
            .bind(org_id)
            .fetch_all(&state.db)
            .await
            {
                Ok(ids) => ids,
                Err(e) => {
                    tracing::warn!(error = %e, "reading the items of a pull request failed");
                    continue;
                }
            };
            for id in ids {
                if let Err(e) = attempt(&state, id, true).await {
                    tracing::warn!(item_id = %id, error = %e.message, cause = ?e.cause, "the board's merge failed");
                }
                // CI that finished may be what a check held by it waited for.
                if let Err(e) = check_after_ci(&state, id).await {
                    tracing::warn!(item_id = %id, error = %e.message, cause = ?e.cause, "running a check again after CI failed");
                }
            }
        }
    });
}

/// Look at `item_id` now, outside the caller's work: after a check or a review is accepted.
pub fn soon(state: &AppState, item_id: Uuid) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = attempt(&state, item_id, true).await {
            tracing::warn!(%item_id, error = %e.message, cause = ?e.cause, "the board's merge failed");
        }
    });
}

/// What GitHub said of one pull request the board went to merge.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Look {
    /// It may be merged now. `stacked`: it is part of a GitHub stack, which GitHub merges only
    /// through its asynchronous merge.
    Mergeable { stacked: bool },
    /// Merged already (a person was quicker): nothing to do.
    Merged,
    /// The stack merge the board asked for landed, as this merge commit.
    Landed(String),
    /// GitHub still merges it in the background: this stack merge request.
    UnderWay(String),
    /// Not yet: looked at again.
    Waiting(String),
    /// Refused for this head: a person takes it.
    Refused(String),
    /// The board may not read or merge it: a person takes it, and the org hears of it once.
    Unavailable(String),
}

/// Merge `item_id`'s pull requests when it qualifies. `now`: look at GitHub even when
/// it was looked at a moment ago (a webhook or a new artifact may have changed its answer).
pub async fn attempt(state: &AppState, item_id: Uuid, now: bool) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    let item = db::item_by_id(&mut tx, item_id, true).await?;
    let org = db::org_by_id(&mut tx, item.org_id).await?;
    let project = db::project_by_id(&mut tx, item.project_id).await?;
    let (pulls, check, review) = match plan(&mut tx, &org, &project, &item).await? {
        Some(Plan::Board {
            ready: true,
            pulls,
            check,
            review,
            ..
        }) => (pulls, check, review),
        // A look that something happened asked for re-runs at once; the tick's
        // leaves them to the sweep, which bounds them.
        Some(Plan::Rerun {
            from,
            heads,
            why,
            queue: true,
            ..
        }) if now => {
            queue_rerun(&mut tx, &org, &item, from, &heads, &why).await?;
            tx.commit().await?;
            return Ok(());
        }
        _ => return Ok(()),
    };
    // Claim each pull request at its head, unless a merge is under way, done, refused, or a
    // look found it waiting a moment ago for this same review. A stack merge GitHub runs in the
    // background is followed: on a look after an event at once, else a minute after
    // the last look.
    let mut requests: Vec<Option<String>> = Vec::new();
    for p in &pulls {
        let claimed: Option<Option<String>> = sqlx::query_scalar(
            "INSERT INTO board_merges (item_id, url, head_sha, state, review_id) \
             VALUES ($1, $2, $3, 'merging', $4) \
             ON CONFLICT (item_id, url, head_sha) DO UPDATE \
               SET state = 'merging', review_id = EXCLUDED.review_id, updated_at = now() \
             WHERE (board_merges.state = 'waiting' \
                    AND ($5 OR board_merges.review_id IS DISTINCT FROM EXCLUDED.review_id \
                         OR board_merges.updated_at < now() - make_interval(secs => $6))) \
                OR (board_merges.state = 'merging' AND board_merges.github_request IS NOT NULL \
                    AND ($5 OR board_merges.updated_at < now() - make_interval(secs => $6))) \
                OR (board_merges.state = 'merging' \
                    AND board_merges.updated_at < now() - make_interval(secs => $7)) \
             RETURNING github_request",
        )
        .bind(item.id)
        .bind(&p.url)
        .bind(&p.head_sha)
        .bind(review)
        .bind(now)
        .bind(LOOK_AGAIN_SECONDS as f64)
        .bind(CLAIM_SECONDS as f64)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(request) = claimed else {
            return Ok(());
        };
        requests.push(request);
    }
    tx.commit().await?;

    // GitHub, outside any transaction.
    let mut tokens = Vec::new();
    let mut looks = Vec::new();
    for (p, request) in pulls.iter().zip(&requests) {
        let token = forge::write_token(state, org.id, &p.github).await;
        let look = match &token {
            Err(e) => Look::Unavailable(format!("{e:#}")),
            Ok(None) => Look::Unavailable(format!(
                "the board has neither a GitHub App installation on {}'s owner nor a GitHub \
                 token ({})",
                p.github,
                forge::WRITE_TOKEN_ENV
            )),
            // A stack merge under way: how GitHub's background merge ended, if it has.
            Ok(Some(t)) => match request {
                Some(uuid) => follow(state, t, p, uuid).await,
                None => look(state, t, p).await,
            },
        };
        tokens.push(token.ok().flatten());
        looks.push(look);
    }
    // What GitHub finished merging for the board since it last looked.
    let mut merged: Vec<Landed> = Vec::new();
    for (i, l) in looks.iter_mut().enumerate() {
        if let Look::Landed(sha) = l {
            merged.push(Landed {
                index: i,
                merge_sha: std::mem::take(sha),
                stacked: true,
            });
            *l = Look::Merged;
        }
    }
    let under_way = looks.iter().position(|l| matches!(l, Look::UnderWay(_)));
    let all = looks
        .iter()
        .all(|l| matches!(l, Look::Mergeable { .. } | Look::Merged));
    let mut outcomes: Vec<(usize, Look)> = Vec::new();
    if let Some(u) = under_way {
        // One part at a time: the rest wait for GitHub to finish the one under way.
        for (i, l) in looks.into_iter().enumerate() {
            let l = match l {
                Look::Mergeable { .. } => Look::Waiting(format!(
                    "waits for GitHub to finish merging {}",
                    pulls[u].short
                )),
                other => other,
            };
            outcomes.push((i, l));
        }
    } else if all {
        for (i, p) in pulls.iter().enumerate() {
            let stacked = match &looks[i] {
                Look::Mergeable { stacked } => *stacked,
                _ => {
                    outcomes.push((i, Look::Merged));
                    continue;
                }
            };
            let Some(token) = tokens[i].as_deref() else {
                continue;
            };
            let stopped = match merge_on_github(state, token, p, stacked).await {
                Ok(Merge::Done { sha, stacked }) => {
                    merged.push(Landed {
                        index: i,
                        merge_sha: sha,
                        stacked,
                    });
                    outcomes.push((i, Look::Merged));
                    None
                }
                Ok(Merge::UnderWay(uuid)) => {
                    outcomes.push((i, Look::UnderWay(uuid)));
                    Some(format!(
                        "waits for GitHub to finish merging {}",
                        pulls[i].short
                    ))
                }
                Err(refused) => {
                    outcomes.push((i, refused));
                    Some(format!("the board stopped at {}", pulls[i].short))
                }
            };
            // One refused, or one GitHub still merges, holds the rest: they wait for it, not
            // merged without it.
            if let Some(why) = stopped {
                for j in i + 1..pulls.len() {
                    outcomes.push((j, Look::Waiting(why.clone())));
                }
                break;
            }
        }
    } else {
        for (i, l) in looks.into_iter().enumerate() {
            let l = match l {
                // Held by another pull request of the item.
                Look::Mergeable { .. } => {
                    Look::Waiting("waits for the item's other pull requests".to_owned())
                }
                other => other,
            };
            outcomes.push((i, l));
        }
    }

    let mut tx = state.db.begin().await?;
    // The item first, as every run takes it: a run that holds it and waits for these rows must
    // not be waited for in turn.
    db::item_by_id(&mut tx, item.id, true).await?;
    for (i, outcome) in &outcomes {
        let p = &pulls[*i];
        let (state_text, reason, request) = match outcome {
            Look::Mergeable { .. } => ("waiting", String::new(), None),
            Look::Merged | Look::Landed(_) => ("merged", String::new(), None),
            Look::UnderWay(uuid) => ("merging", UNDER_WAY.to_owned(), Some(uuid.as_str())),
            Look::Waiting(why) => ("waiting", why.clone(), None),
            Look::Refused(why) | Look::Unavailable(why) => ("refused", why.clone(), None),
        };
        sqlx::query(
            "UPDATE board_merges SET state = $4, reason = $5, github_request = $6, \
                                     updated_at = now() \
             WHERE item_id = $1 AND url = $2 AND head_sha = $3",
        )
        .bind(item.id)
        .bind(&p.url)
        .bind(&p.head_sha)
        .bind(state_text)
        .bind(&reason)
        .bind(request)
        .execute(&mut *tx)
        .await?;
        if let Look::UnderWay(_) = outcome {
            // GitHub's `closed` webhook may have come between the request and this write, and
            // found no request to finish: the merge it recorded finishes it here.
            let recorded: Option<Option<String>> = sqlx::query_scalar(
                "SELECT merge_sha FROM forge_merges WHERE org_id = $1 AND url = $2",
            )
            .bind(org.id)
            .bind(&p.url)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(sha) = recorded {
                sqlx::query(
                    "UPDATE board_merges SET state = 'merged', reason = '', updated_at = now() \
                     WHERE item_id = $1 AND url = $2 AND head_sha = $3",
                )
                .bind(item.id)
                .bind(&p.url)
                .bind(&p.head_sha)
                .execute(&mut *tx)
                .await?;
                merged.push(Landed {
                    index: *i,
                    merge_sha: sha.unwrap_or_default(),
                    stacked: true,
                });
            }
        }
        if let Look::Refused(why) | Look::Unavailable(why) = outcome {
            engine::system_event(
                &mut tx,
                item.id,
                "merge_refused",
                json!({ "url": p.url, "head_sha": p.head_sha, "reason": why }),
            )
            .await?;
        }
        if let Look::Unavailable(why) = outcome {
            let said: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM org_events WHERE org_id = $1 \
                                AND kind = 'merge_unavailable' AND data ->> 'repository' = $2)",
            )
            .bind(org.id)
            .bind(&p.github)
            .fetch_one(&mut *tx)
            .await?;
            if !said {
                vault::org_event(
                    &mut tx,
                    org.id,
                    "merge_unavailable",
                    By::Board,
                    json!({ "repository": p.github, "reason": why }),
                )
                .await?;
            }
        }
    }
    merged.sort_by_key(|m| m.index);
    for m in &merged {
        let p = &pulls[m.index];
        let why = format!(
            "the check and the review passed on {} against {}, it touches no contract file, and \
             {}",
            &p.head_sha[..p.head_sha.len().min(12)],
            p.base,
            if m.stacked {
                "GitHub merged it with its stack merge"
            } else {
                "GitHub said it can be merged"
            }
        );
        engine::system_event(
            &mut tx,
            item.id,
            "merged_by_board",
            json!({
                "url": p.url, "head_sha": p.head_sha, "merge_sha": m.merge_sha,
                "check": check, "review": review, "why": why,
            }),
        )
        .await?;
    }
    tx.commit().await?;
    // As GitHub's `closed` with `merged`: the item moves to Test, a part's upper is retargeted.
    for m in &merged {
        let change = PullChange {
            url: pulls[m.index].url.clone(),
            was: Some(PullState {
                state: "open".to_owned(),
                draft: false,
                head_sha: None,
            }),
            now: PullState {
                state: "merged".to_owned(),
                draft: false,
                head_sha: None,
            },
        };
        forge::apply_seen(state, org.id, &change, "board").await?;
    }
    Ok(())
}

/// What staff read on the merge wait while GitHub merges a stacked pull request.
const UNDER_WAY: &str = "GitHub is merging it with its stack merge";

/// A pull request the board merged: where it stands in the item's list, its merge commit, and
/// whether GitHub's stack merge did it.
struct Landed {
    index: usize,
    merge_sha: String,
    stacked: bool,
}

/// What GitHub did with a merge the board asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Merge {
    /// Merged, as `sha`; `stacked`: by GitHub's stack merge.
    Done { sha: String, stacked: bool },
    /// GitHub merges it in the background: the stack merge request to follow.
    UnderWay(String),
}

/// GitHub says the pull request at `url` is merged (its `closed` webhook, or the history sync):
/// finish the stack merges the board asked for of it, in the caller's transaction,
/// before the forge applies the merge. Each is `merged` in `board_merges` and on its item's
/// timeline (`merged_by_board`). A merge under way whose request the board has not recorded yet
/// is left to the run that asked for it: that run finds the merge recorded (`forge_merges`).
pub async fn landed(
    conn: &mut PgConnection,
    org_id: Uuid,
    url: &str,
    merge_sha: Option<&str>,
) -> AppResult<()> {
    let items: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT DISTINCT b.item_id, i.number FROM board_merges b \
         JOIN items i ON i.id = b.item_id \
         WHERE b.url = $1 AND i.org_id = $2 AND b.state = 'merging' ORDER BY i.number",
    )
    .bind(url)
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    if items.is_empty() {
        return Ok(());
    }
    let merge_sha: String = match merge_sha.filter(|s| !s.is_empty()) {
        Some(sha) => sha.to_owned(),
        None => sqlx::query_scalar::<_, Option<String>>(
            "SELECT merge_sha FROM forge_merges WHERE org_id = $1 AND url = $2",
        )
        .bind(org_id)
        .bind(url)
        .fetch_optional(&mut *conn)
        .await?
        .flatten()
        .unwrap_or_default(),
    };
    for (item_id, _) in items {
        // The item first, as every run takes it.
        db::item_by_id(conn, item_id, true).await?;
        let rows: Vec<(String, Option<Uuid>)> = sqlx::query_as(
            "UPDATE board_merges SET state = 'merged', reason = '', updated_at = now() \
             WHERE item_id = $1 AND url = $2 AND state = 'merging' \
               AND github_request IS NOT NULL \
             RETURNING head_sha, review_id",
        )
        .bind(item_id)
        .bind(url)
        .fetch_all(&mut *conn)
        .await?;
        for (head_sha, review) in rows {
            let check = latest_in_column(conn, item_id, StationKind::Check)
                .await?
                .flatten();
            let why = format!(
                "the check and the review passed on {}, it touches no contract file, and GitHub \
                 merged it with its stack merge",
                &head_sha[..head_sha.len().min(12)]
            );
            engine::system_event(
                conn,
                item_id,
                "merged_by_board",
                json!({
                    "url": url, "head_sha": head_sha, "merge_sha": merge_sha,
                    "check": check, "review": review, "why": why,
                }),
            )
            .await?;
        }
    }
    Ok(())
}

fn github(req: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    req.bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
}

#[derive(Debug, Deserialize)]
struct PullNow {
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    mergeable: Option<bool>,
    #[serde(default)]
    mergeable_state: Option<String>,
    /// The merge commit, once merged.
    #[serde(default)]
    merge_commit_sha: Option<String>,
    /// The GitHub stack it belongs to (stacked pull requests): `null` or absent for
    /// a pull request in none.
    #[serde(default)]
    stack: Option<Value>,
    head: Sha,
    base: Base,
}

#[derive(Debug, Deserialize)]
struct Sha {
    sha: String,
}

#[derive(Debug, Deserialize)]
struct Base {
    #[serde(rename = "ref")]
    git_ref: String,
    repo: BaseRepo,
}

#[derive(Debug, Deserialize)]
struct BaseRepo {
    default_branch: String,
}

/// Why GitHub answered `status`, in a line: its `message`, else the status.
async fn said(res: reqwest::Response) -> String {
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    match body["message"].as_str() {
        Some(m) => format!("GitHub answered {status}: {m}"),
        None => format!("GitHub answered {status}"),
    }
}

/// Read the pull request on GitHub, and say whether the board may merge it now.
async fn look(state: &AppState, token: &str, p: &Approved) -> Look {
    match read_pull(state, token, p).await {
        Ok(now) => judge(&now, p),
        Err(look) => look,
    }
}

/// The pull request as GitHub has it now, or what to do when it cannot be read.
async fn read_pull(state: &AppState, token: &str, p: &Approved) -> Result<PullNow, Look> {
    let url = format!(
        "{}/repos/{}/pulls/{}",
        state.config.github_api.trim_end_matches('/'),
        p.github,
        p.number
    );
    let res = github(state.http.get(&url), token)
        .send()
        .await
        .map_err(|e| Look::Waiting(format!("GitHub could not be reached: {e}")))?;
    if matches!(res.status().as_u16(), 401 | 403 | 404) {
        return Err(Look::Unavailable(said(res).await));
    }
    if !res.status().is_success() {
        return Err(Look::Waiting(said(res).await));
    }
    res.json()
        .await
        .map_err(|e| Look::Waiting(format!("GitHub's answer could not be read: {e}")))
}

/// What a pull request as GitHub has it lets the board do.
fn judge(now: &PullNow, p: &Approved) -> Look {
    if now.merged {
        return Look::Merged;
    }
    if now.state != "open" {
        return Look::Refused("it is closed".to_owned());
    }
    if now.draft {
        return Look::Refused("it is a draft".to_owned());
    }
    if now.head.sha != p.head_sha {
        return Look::Waiting(
            "new commits since its review: the check and the review run again".to_owned(),
        );
    }
    let default = &now.base.repo.default_branch;
    if &now.base.git_ref != default {
        return Look::Refused(format!(
            "it targets {}, not the default branch {default}: the board merges into the \
             default branch only",
            now.base.git_ref
        ));
    }
    if now.base.git_ref != p.base {
        return Look::Waiting(format!(
            "it targets {} now, and its review read it against {}: they run again",
            now.base.git_ref, p.base
        ));
    }
    match (now.mergeable, now.mergeable_state.as_deref()) {
        (Some(true), Some("clean" | "has_hooks")) => Look::Mergeable {
            stacked: now.stack.as_ref().is_some_and(|s| !s.is_null()),
        },
        (_, Some("dirty")) => Look::Refused(format!("it conflicts with {default}")),
        (_, Some("behind")) => Look::Refused(format!(
            "its branch is behind {default}, and the repository requires it up to date: \
             update the branch"
        )),
        (_, Some("blocked")) => Look::Waiting(
            "GitHub says blocked: a required check or review has not passed yet".to_owned(),
        ),
        (_, Some("unstable")) => {
            Look::Waiting("GitHub says unstable: a check failed on its head".to_owned())
        }
        (Some(false), state) => Look::Refused(format!(
            "GitHub says it cannot be merged ({})",
            state.unwrap_or("no reason given")
        )),
        (_, state) => Look::Waiting(format!(
            "GitHub is still working out whether it can be merged ({})",
            state.unwrap_or("unknown")
        )),
    }
}

/// Merge one pull request with a merge commit at its approved head: the merge commit's sha, the
/// stack merge GitHub runs in the background, or why not. A pull request in a GitHub stack goes
/// through the stack merge, as does one the plain merge says is stacked.
async fn merge_on_github(
    state: &AppState,
    token: &str,
    p: &Approved,
    stacked: bool,
) -> Result<Merge, Look> {
    if stacked {
        return merge_stacked(state, token, p).await;
    }
    let url = format!(
        "{}/repos/{}/pulls/{}/merge",
        state.config.github_api.trim_end_matches('/'),
        p.github,
        p.number
    );
    let res = github(state.http.put(&url), token)
        .json(&json!({ "merge_method": "merge", "sha": p.head_sha }))
        .send()
        .await
        .map_err(|e| Look::Waiting(format!("GitHub could not be reached: {e}")))?;
    let status = res.status();
    if status.is_success() {
        let body: Value = res.json().await.unwrap_or(Value::Null);
        return Ok(Merge::Done {
            sha: body["sha"].as_str().unwrap_or_default().to_owned(),
            stacked: false,
        });
    }
    let why = said(res).await;
    if status.as_u16() == 403 && refused_as_stacked(&why) {
        return merge_stacked(state, token, p).await;
    }
    Err(match status.as_u16() {
        401 | 403 | 404 => Look::Unavailable(why),
        _ => Look::Refused(why),
    })
}

/// Whether the plain merge's refusal says the pull request is stacked: GitHub answers `403`
/// "Merging stacked PRs via this endpoint is not supported. Use the asynchronous merge endpoint
/// instead." (seen on acme-api#455, 2026-11-23).
fn refused_as_stacked(why: &str) -> bool {
    let why = why.to_ascii_lowercase();
    why.contains("stacked") && why.contains("asynchronous merge")
}

/// The answer of GitHub's asynchronous merge, to a request and to a look at it: a
/// `status` (`pending`, `merged`, `enqueued`, `failed`) and its `details`.
#[derive(Debug, Default, Deserialize)]
struct StackMerge {
    #[serde(default)]
    status: String,
    #[serde(default)]
    details: StackMergeDetails,
}

#[derive(Debug, Default, Deserialize)]
struct StackMergeDetails {
    #[serde(default)]
    message: String,
    #[serde(default)]
    uuid: String,
    #[serde(default)]
    merge_method: String,
    #[serde(default)]
    expected_head_sha: String,
    #[serde(default)]
    sha: String,
}

/// Ask GitHub to merge a stacked pull request: `PUT …/pulls/{n}/merge-async` with a
/// merge commit, a direct merge (never the merge queue: the board merges as the plain merge
/// does) and `sha` the approved head, so a push in between is refused rather than merged. The
/// board only merges a pull request that targets the default branch, the lowest unmerged part
/// of its stack, so this merges that one part.
async fn merge_stacked(state: &AppState, token: &str, p: &Approved) -> Result<Merge, Look> {
    let url = format!(
        "{}/repos/{}/pulls/{}/merge-async",
        state.config.github_api.trim_end_matches('/'),
        p.github,
        p.number
    );
    let res = github(state.http.put(&url), token)
        .json(&json!({
            "merge_method": "merge", "merge_action": "direct_merge", "sha": p.head_sha,
        }))
        .send()
        .await
        .map_err(|e| Look::Waiting(format!("GitHub could not be reached: {e}")))?;
    let status = res.status().as_u16();
    if matches!(status, 401 | 403 | 404) {
        return Err(Look::Unavailable(said(res).await));
    }
    if status == 422 {
        return Err(Look::Refused(said(res).await));
    }
    if status >= 500 {
        return Err(Look::Waiting(said(res).await));
    }
    let answer: StackMerge = res.json().await.unwrap_or_default();
    let d = &answer.details;
    match (status, answer.status.as_str()) {
        (200 | 202, "merged") => Ok(Merge::Done {
            sha: d.sha.clone(),
            stacked: true,
        }),
        (200 | 202, "pending") if !d.uuid.is_empty() => Ok(Merge::UnderWay(d.uuid.clone())),
        // A request someone else made: followed when it is the board's merge, at its head.
        (409, _)
            if !d.uuid.is_empty()
                && matches!(d.merge_method.as_str(), "" | "merge")
                && (d.expected_head_sha.is_empty() || d.expected_head_sha == p.head_sha) =>
        {
            Ok(Merge::UnderWay(d.uuid.clone()))
        }
        (409, _) => Err(Look::Waiting(format!(
            "GitHub already runs another merge of it ({}{})",
            if d.merge_method.is_empty() {
                "unknown method"
            } else {
                d.merge_method.as_str()
            },
            if d.expected_head_sha.is_empty() {
                String::new()
            } else {
                format!(
                    " at {}",
                    &d.expected_head_sha[..d.expected_head_sha.len().min(12)]
                )
            }
        ))),
        (_, "enqueued") => Err(Look::Refused(
            "GitHub put it in the base branch's merge queue instead of merging it: a person \
             follows the queue"
                .to_owned(),
        )),
        (_, status_text) => Err(Look::Refused(stack_merge_said(status, status_text, d))),
    }
}

/// Why a stack merge did not land, in a line.
fn stack_merge_said(status: u16, status_text: &str, d: &StackMergeDetails) -> String {
    let message = if d.message.is_empty() {
        "no reason given"
    } else {
        d.message.as_str()
    };
    match status_text {
        "failed" => format!("GitHub's stack merge failed: {message}"),
        "" => format!("GitHub answered {status} to the stack merge: {message}"),
        other => format!("GitHub answered {status} ({other}) to the stack merge: {message}"),
    }
}

/// How the stack merge `uuid` the board asked for of `p` stands: `GET
/// …/pulls/{n}/merge-async/{uuid}`. Still running (or added to a queue) is under way; merged is
/// landed; failed is refused. GitHub keeps a result 24 hours: one it no longer knows is read
/// from the pull request itself, merged or asked for again.
async fn follow(state: &AppState, token: &str, p: &Approved, uuid: &str) -> Look {
    let url = format!(
        "{}/repos/{}/pulls/{}/merge-async/{uuid}",
        state.config.github_api.trim_end_matches('/'),
        p.github,
        p.number
    );
    let res = match github(state.http.get(&url), token).send().await {
        Ok(res) => res,
        // Not known yet: still under way, looked at again.
        Err(_) => return Look::UnderWay(uuid.to_owned()),
    };
    let status = res.status().as_u16();
    if status == 404 {
        return match read_pull(state, token, p).await {
            Ok(now) if now.merged => Look::Landed(now.merge_commit_sha.unwrap_or_default()),
            Ok(_) => Look::Waiting(
                "GitHub no longer knows the stack merge the board asked for: it asks again"
                    .to_owned(),
            ),
            Err(look) => look,
        };
    }
    if matches!(status, 401 | 403) {
        return Look::Unavailable(said(res).await);
    }
    if !res.status().is_success() {
        return Look::UnderWay(uuid.to_owned());
    }
    let answer: StackMerge = match res.json().await {
        Ok(a) => a,
        Err(_) => return Look::UnderWay(uuid.to_owned()),
    };
    match answer.status.as_str() {
        "merged" => Look::Landed(answer.details.sha),
        "failed" => Look::Refused(stack_merge_said(status, "failed", &answer.details)),
        _ => Look::UnderWay(uuid.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn approved() -> Approved {
        Approved {
            url: "https://github.com/o/api/pull/5".to_owned(),
            github: "o/api".to_owned(),
            number: 5,
            short: "api#5".to_owned(),
            head_sha: SHA.to_owned(),
            base: "main".to_owned(),
        }
    }

    fn pull(mergeable: Option<bool>, state: &str) -> PullNow {
        PullNow {
            state: "open".to_owned(),
            draft: false,
            merged: false,
            mergeable,
            mergeable_state: Some(state.to_owned()),
            merge_commit_sha: None,
            stack: None,
            head: Sha {
                sha: SHA.to_owned(),
            },
            base: Base {
                git_ref: "main".to_owned(),
                repo: BaseRepo {
                    default_branch: "main".to_owned(),
                },
            },
        }
    }

    #[test]
    fn only_a_clean_open_pull_request_at_the_approved_head_is_merged() {
        let p = approved();
        assert_eq!(
            judge(&pull(Some(true), "clean"), &p),
            Look::Mergeable { stacked: false }
        );
        assert_eq!(
            judge(&pull(Some(true), "has_hooks"), &p),
            Look::Mergeable { stacked: false }
        );
        assert!(matches!(
            judge(&pull(Some(true), "blocked"), &p),
            Look::Waiting(_)
        ));
        assert!(matches!(
            judge(&pull(Some(true), "unstable"), &p),
            Look::Waiting(_)
        ));
        assert!(matches!(
            judge(&pull(None, "unknown"), &p),
            Look::Waiting(_)
        ));
        assert!(matches!(
            judge(&pull(Some(false), "dirty"), &p),
            Look::Refused(_)
        ));
        assert!(matches!(
            judge(&pull(Some(true), "behind"), &p),
            Look::Refused(_)
        ));
        let mut moved = pull(Some(true), "clean");
        moved.head.sha = "f".repeat(40);
        assert!(matches!(judge(&moved, &p), Look::Waiting(_)));
        let mut draft = pull(Some(true), "clean");
        draft.draft = true;
        assert_eq!(judge(&draft, &p), Look::Refused("it is a draft".to_owned()));
        let mut stacked = pull(Some(true), "clean");
        stacked.base.git_ref = "thrum/ac-1.1".to_owned();
        assert!(matches!(judge(&stacked, &p), Look::Refused(_)));
        let mut merged = pull(Some(false), "unknown");
        merged.merged = true;
        assert_eq!(judge(&merged, &p), Look::Merged);
    }

    #[test]
    fn a_pull_request_in_a_github_stack_goes_to_the_stack_merge() {
        let p = approved();
        let mut stacked = pull(Some(true), "clean");
        stacked.stack = Some(json!({ "number": 50, "size": 3, "position": 1 }));
        assert_eq!(judge(&stacked, &p), Look::Mergeable { stacked: true });
        stacked.stack = Some(Value::Null);
        assert_eq!(judge(&stacked, &p), Look::Mergeable { stacked: false });
        // What the plain merge answered on acme-api#455; any other 403 stays a refusal.
        assert!(refused_as_stacked(
            "GitHub answered 403 Forbidden: Merging stacked PRs via this endpoint is not \
             supported. Use the asynchronous merge endpoint instead."
        ));
        assert!(!refused_as_stacked(
            "GitHub answered 403 Forbidden: Resource not accessible by integration"
        ));
    }
}
