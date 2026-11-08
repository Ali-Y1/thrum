//! Related items tune themselves. Nobody marks related items by hand any more: a
//! run has a text model judge the candidates of a sample of items, scores every setting on
//! those marks with the eval, and proposes the best one when it beats the
//! current one by [`MARGIN`]; staff accept or reject it. The judge runs only inside a run.
//!
//! - **When.** Once embeddings are on, at most once every [`EVERY_DAYS`] days per org, when
//!   [`CHANGED`] items changed since the last run ([`run_due`], from the background tick), or
//!   when staff start one (`POST /orgs/{key}/related/tune`). One run per org at a time.
//! - **Judging, on a runner**. [`SAMPLE`] items with a vector, the never judged
//!   first, then the latest changed. Each item's candidates ([`related::candidates`]: the
//!   nearest by meaning with no floor, the best by words, those sharing an identifier) that no
//!   one marked yet go into one `related_judge` board task ([`crate::automation::board_tasks`]). A runner
//!   that takes tasks judges them with Claude Code a few items at a time and sends the verdicts
//!   as it goes ([`record`]); each is a `judge` mark, and the run's progress is the items
//!   judged. The board never calls a model for it.
//! - **Ending.** Once the task is done the background tick scores ([`finish_due`]); a task that
//!   failed or that no runner took ends the run `failed` with why (its marks stay).
//! - **Scoring.** Every floor of [`FLOORS`] (and the current one), with and without shared
//!   identifiers first, scored on all the org's marks; ranked by the balance of right among
//!   those given and found ([`eval::Score::f1`]).
//! - **Proposing.** With at least [`MIN_RELATED`] related pairs, a best setting other than the
//!   current one and better by [`MARGIN`]: `proposed` (an earlier open proposal goes stale);
//!   otherwise `no_better`, with why. Accepting writes `related_settings`, which every search
//!   of the org reads from then on ([`related::tuned`]).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use uuid::Uuid;

use crate::automation::board_tasks::{self, Kind, NewTask};
use crate::error::{AppError, AppResult};
use crate::triage::eval::{self, Score};
use crate::triage::related::{self, MarkSource, MarkVerdict, Tuned};
use crate::vault::{self, By};
use crate::{AppState, db, triage::embeddings};

/// The org event of every run that ends.
pub const EVENT: &str = "related_tuned";
/// The judge's Claude Code model and effort, unless `THRUM_RELATED_JUDGE_MODEL` and
/// `THRUM_RELATED_JUDGE_EFFORT` name others.
pub const MODEL_NAME: &str = "THRUM_RELATED_JUDGE_MODEL";
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";
pub const EFFORT_NAME: &str = "THRUM_RELATED_JUDGE_EFFORT";
pub const DEFAULT_EFFORT: &str = "low";
/// The labels a runner needs to take the judge (comma-separated); any runner that takes tasks
/// when none.
pub const LABELS_NAME: &str = "THRUM_RELATED_JUDGE_LABELS";
/// The most one judge may spend, in micro-dollars, across its runs.
pub const MAX_USD_MICROS: i64 = 2_000_000;
/// How long the judge waits for a runner before the run fails.
pub const QUEUE_SECONDS: i32 = 6 * 3600;
/// The most items one run judges.
pub const SAMPLE: i64 = 40;
/// The nearest items by meaning, with no floor, among an item's candidates.
pub const NEAREST: i64 = 8;
/// A run by itself at most this often, and only once this many items changed since the last.
pub const EVERY_DAYS: i32 = 7;
pub const CHANGED: i64 = 20;
/// The floors a run scores, with and without identifiers first.
pub const FLOORS: [f64; 8] = [0.50, 0.55, 0.60, 0.65, 0.70, 0.75, 0.80, 0.85];
/// How much better (in F1) the best setting must score than the current one to be proposed.
pub const MARGIN: f64 = 0.02;
/// The fewest related pairs among the marks a proposal rests on.
pub const MIN_RELATED: u32 = 10;
/// How much of an item the judge reads.
const JUDGE_CHARS: usize = 1_200;
/// A running tuning that has not moved for this long was stopped (the board restarted).
const STOPPED_AFTER_MINUTES: i32 = 15;

/// What the judge is told.
const INSTRUCTIONS: &str = "You judge which work items of a software team's board are related \
to one item. Related means an agent working on the item would be helped by knowing the other: \
the same defect or request, a duplicate, the same feature or change, a precedent that decided \
how this kind of thing is done, or one blocks or follows from the other. Sharing a module, a \
screen or a word is not enough on its own. Judge each candidate on its own; none, some or all \
may be related.";

/// One run, as staff see it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Tuning {
    pub id: Uuid,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub to_judge: i32,
    pub judged: i32,
    pub cost_usd_micros: i64,
    pub base_min_similarity: f64,
    pub base_identifiers: bool,
    pub min_similarity: Option<f64>,
    pub identifiers_first: Option<bool>,
    pub scores: Json<Value>,
    pub cause: Option<String>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    /// The judge's task while the run waits on it: `queued` (no runner took it yet) or
    /// `leased` (a runner is judging).
    pub judge: Option<String>,
}

const COLUMNS: &str = "t.id, t.status, t.started_at, t.finished_at, t.to_judge, t.judged, \
    t.cost_usd_micros, t.base_min_similarity, t.base_identifiers, t.min_similarity, \
    t.identifiers_first, t.scores, t.cause, u.name AS decided_by, t.decided_at, \
    CASE WHEN t.status = 'running' AND bt.status IN ('queued', 'leased') THEN bt.status END \
        AS judge";

/// The org's runs, newest first, at most 20.
pub async fn list(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<Tuning>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM related_tunings t LEFT JOIN users u ON u.id = t.decided_by \
         LEFT JOIN board_tasks bt ON bt.id = t.task_id \
         WHERE t.org_id = $1 ORDER BY t.started_at DESC LIMIT 20"
    ))
    .bind(org_id)
    .fetch_all(conn)
    .await?)
}

async fn one(conn: &mut PgConnection, id: Uuid) -> AppResult<Tuning> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM related_tunings t LEFT JOIN users u ON u.id = t.decided_by \
         LEFT JOIN board_tasks bt ON bt.id = t.task_id \
         WHERE t.id = $1"
    ))
    .bind(id)
    .fetch_one(conn)
    .await?)
}

/// Accept or reject a proposed setting. Accepting makes it the org's; a proposal made against
/// another setting than the current one is stale.
pub async fn decide(
    conn: &mut PgConnection,
    org_id: Uuid,
    id: Uuid,
    accept: bool,
    default_floor: f64,
    by: Uuid,
) -> AppResult<Tuning> {
    type Row = (String, f64, bool, Option<f64>, Option<bool>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT status, base_min_similarity, base_identifiers, min_similarity, \
                identifiers_first FROM related_tunings WHERE id = $1 AND org_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((status, base_floor, base_identifiers, floor, identifiers)) = row else {
        return Err(AppError::not_found(format!("no related tuning {id}")));
    };
    if status != "proposed" {
        return Err(AppError::conflict(format!(
            "the tuning is {status}; only a proposed one is decided"
        )));
    }
    let current = related::tuned(conn, org_id, default_floor).await?;
    if !same(current.min_similarity, base_floor) || current.identifiers_first != base_identifiers {
        sqlx::query("UPDATE related_tunings SET status = 'stale' WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        return Err(AppError::conflict(
            "the org's setting changed since this was proposed; it is stale",
        ));
    }
    if accept {
        let (Some(floor), Some(identifiers)) = (floor, identifiers) else {
            return Err(AppError::conflict("the tuning proposes no setting"));
        };
        sqlx::query(
            "INSERT INTO related_settings (org_id, min_similarity, identifiers_first, updated_by) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (org_id) DO UPDATE SET \
                 min_similarity = EXCLUDED.min_similarity, \
                 identifiers_first = EXCLUDED.identifiers_first, \
                 updated_by = EXCLUDED.updated_by, updated_at = now()",
        )
        .bind(org_id)
        .bind(floor)
        .bind(identifiers)
        .bind(by)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(
        "UPDATE related_tunings SET status = $2, decided_by = $3, decided_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(if accept { "accepted" } else { "rejected" })
    .bind(by)
    .execute(&mut *conn)
    .await?;
    one(conn, id).await
}

/// Two floors as the same setting: they differ by less than a hundredth of a step.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-4
}

// ---------------------------------------------------------------------------------------
// The run

/// Start a run for `org_id`: its id. A conflict when one is running; embeddings must be on.
pub async fn start(state: &AppState, org_id: Uuid, by: By) -> AppResult<Uuid> {
    if embeddings::Settings::of(&state.config).is_none() {
        return Err(AppError::conflict(
            "embeddings are off on this board; related items have no floor to tune",
        ));
    }
    let mut conn = state.db.acquire().await?;
    stop_stopped(&mut conn).await?;
    let base = related::tuned(&mut conn, org_id, embeddings::min_similarity(&state.config)).await?;
    let id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO related_tunings (id, org_id, base_min_similarity, base_identifiers, \
         started_by) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (org_id) WHERE status = 'running' DO NOTHING",
    )
    .bind(id)
    .bind(org_id)
    .bind(base.min_similarity)
    .bind(base.identifiers_first)
    .bind(match by {
        By::Staff(user) => Some(user),
        By::Board => None,
    })
    .execute(&mut *conn)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(AppError::conflict("a related tuning is running"));
    }
    Ok(id)
}

/// End the run `id` of `org_id` as `ended`, with an [`EVENT`] by whoever started it.
async fn end(state: &AppState, org_id: Uuid, id: Uuid, ended: Ended) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    let (status, data) = match &ended {
        Ended::Proposed(best) => (
            "proposed",
            json!({ "outcome": "proposed", "tuning_id": id, "min_similarity": best.floor,
                    "identifiers_first": best.identifiers_first, "f1": best.f1() }),
        ),
        Ended::NoBetter(cause) => (
            "no_better",
            json!({ "outcome": "no_better", "tuning_id": id, "cause": cause }),
        ),
        Ended::Failed(cause) => (
            "failed",
            json!({ "outcome": "failed", "tuning_id": id, "cause": cause }),
        ),
    };
    if status == "proposed" {
        sqlx::query(
            "UPDATE related_tunings SET status = 'stale' \
             WHERE org_id = $1 AND status = 'proposed' AND id <> $2",
        )
        .bind(org_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    let cause = match &ended {
        Ended::Proposed(_) => None,
        Ended::NoBetter(c) | Ended::Failed(c) => Some(c.as_str()),
    };
    sqlx::query(
        "UPDATE related_tunings SET status = $2, cause = $3, finished_at = now(), \
         beat_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(cause)
    .execute(&mut *tx)
    .await?;
    let (cost, started_by): (i64, Option<Uuid>) =
        sqlx::query_as("SELECT cost_usd_micros, started_by FROM related_tunings WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    let mut data = data;
    data["cost_usd_micros"] = json!(cost);
    let by = started_by.map_or(By::Board, By::Staff);
    vault::org_event(&mut tx, org_id, EVENT, by, data).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug)]
enum Ended {
    Proposed(Score),
    NoBetter(String),
    Failed(String),
}

/// Pick the items and their unmarked candidates and queue the judge for them on a runner; a
/// run with nothing to judge is scored at once.
async fn prepare(state: &AppState, org_id: Uuid, id: Uuid) -> AppResult<()> {
    let mut conn = state.db.acquire().await?;
    let mut items = Vec::new();
    for item_id in sample(&mut conn, org_id).await? {
        let item = db::item_by_id(&mut conn, item_id, false).await?;
        let found = related::candidates(&mut conn, &item, NEAREST).await?;
        let candidates = unmarked(&mut conn, item_id, found).await?;
        if !candidates.is_empty() {
            items.push(ask(&mut conn, &item, &candidates).await?);
        }
    }
    // One connection at a time: what follows takes its own.
    drop(conn);
    if items.is_empty() {
        let ended = score(state, org_id, id).await?;
        return end(state, org_id, id, ended).await;
    }
    let labels: Vec<String> = state
        .config
        .var(LABELS_NAME)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect();
    let to_judge = i32::try_from(items.len()).unwrap_or(i32::MAX);
    let task = NewTask {
        org_id,
        kind: Kind::RelatedJudge,
        needs_commands: false,
        payload: json!({ "instructions": INSTRUCTIONS, "items": items }),
        model: state
            .config
            .var(MODEL_NAME)
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned()),
        effort: state
            .config
            .var(EFFORT_NAME)
            .unwrap_or_else(|| DEFAULT_EFFORT.to_owned()),
        max_usd_micros: MAX_USD_MICROS,
        runner_labels: labels,
        queue_seconds: QUEUE_SECONDS,
    };
    let mut tx = state.db.begin().await?;
    let task_id = board_tasks::queue(&mut tx, &task).await?;
    sqlx::query(
        "UPDATE related_tunings SET task_id = $2, to_judge = $3, beat_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(task_id)
    .bind(to_judge)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// One item's verdict as the judge's runner sends it: the keys of its related candidates.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verdict {
    pub item: String,
    pub related: Vec<String>,
}

/// Keep the verdicts the judge's task `task` sent: for each item of the task, every candidate is
/// a `judge` mark, related when named, else not. An item outside the task is refused; a named
/// key that was not one of its candidates is left out. The run's progress counts each item once.
pub async fn record(
    conn: &mut PgConnection,
    task: &board_tasks::TaskRow,
    verdicts: &[Verdict],
) -> AppResult<i32> {
    let tuning: (Uuid, i32) = sqlx::query_as(
        "SELECT id, judged FROM related_tunings WHERE task_id = $1 AND status = 'running' \
         FOR UPDATE",
    )
    .bind(task.id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| AppError::conflict("the tuning this judge was for has ended"))?;
    let items = task.payload.0["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut refused = Vec::new();
    let mut judged = 0;
    for v in verdicts {
        let key = v.item.trim().to_uppercase();
        let Some(asked) = items
            .iter()
            .find(|i| i["key"].as_str() == Some(key.as_str()))
        else {
            refused.push(format!("{key} is not an item of this task"));
            continue;
        };
        let named: Vec<String> = v.related.iter().map(|k| k.trim().to_uppercase()).collect();
        let keys: Vec<String> = asked["candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["key"].as_str().map(str::to_owned))
            .collect();
        let mut all = keys.clone();
        all.push(key.clone());
        let ids: Vec<(String, Uuid)> =
            sqlx::query_as("SELECT key, id FROM items WHERE org_id = $1 AND key = ANY($2)")
                .bind(task.org_id)
                .bind(&all)
                .fetch_all(&mut *conn)
                .await?;
        let id_of = |k: &str| ids.iter().find(|(x, _)| x == k).map(|(_, id)| *id);
        let Some(item_id) = id_of(&key) else {
            continue;
        };
        let fresh: bool = sqlx::query_scalar(
            "SELECT NOT EXISTS (SELECT 1 FROM related_marks WHERE item_id = $1 \
             AND source = 'judge' AND related_id = ANY($2))",
        )
        .bind(item_id)
        .bind(keys.iter().filter_map(|k| id_of(k)).collect::<Vec<_>>())
        .fetch_one(&mut *conn)
        .await?;
        for cand in &keys {
            let Some(cand_id) = id_of(cand) else {
                continue;
            };
            let verdict = if named.contains(cand) {
                MarkVerdict::Related
            } else {
                MarkVerdict::NotRelated
            };
            related::mark(
                conn,
                task.org_id,
                item_id,
                cand_id,
                Some(verdict),
                MarkSource::Judge,
                None,
            )
            .await?;
        }
        if fresh {
            judged += 1;
        }
    }
    if !refused.is_empty() {
        return Err(AppError::invalid("verdicts outside the task", refused));
    }
    let judged: i32 = sqlx::query_scalar(
        "UPDATE related_tunings SET judged = least(judged + $2, to_judge), beat_at = now() \
         WHERE id = $1 RETURNING judged",
    )
    .bind(tuning.0)
    .bind(judged)
    .fetch_one(conn)
    .await?;
    Ok(judged)
}

/// Score every setting on the org's marks and choose: what the run `id` ends as.
async fn score(state: &AppState, org_id: Uuid, id: Uuid) -> AppResult<Ended> {
    let mut conn = state.db.acquire().await?;
    let base: (f64, bool) = sqlx::query_as(
        "SELECT base_min_similarity, base_identifiers FROM related_tunings WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    let base = Tuned {
        min_similarity: base.0,
        identifiers_first: base.1,
        tuned: false,
    };
    let scored = eval::run(&mut conn, org_id, &settings(base)).await?;
    let (ended, scores) = choose(base, scored.related_pairs, scored.scores);
    let (floor, identifiers) = match &ended {
        Ended::Proposed(best) => (best.floor, Some(best.identifiers_first)),
        _ => (None, None),
    };
    sqlx::query(
        "UPDATE related_tunings SET scores = $2, min_similarity = $3, identifiers_first = $4 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(Json(scores))
    .bind(floor)
    .bind(identifiers)
    .execute(&mut *conn)
    .await?;
    Ok(ended)
}

/// End the runs whose judge's task ended: scored when it is done, failed with its cause when it
/// failed or no runner took it. Each run is taken once (`scoring_at`).
pub async fn finish_due(state: &AppState) -> AppResult<()> {
    let mut conn = state.db.acquire().await?;
    let due: Vec<(Uuid, Uuid, Uuid)> = sqlx::query_as(
        "UPDATE related_tunings t SET scoring_at = now(), beat_at = now() FROM board_tasks bt \
         WHERE bt.id = t.task_id AND t.status = 'running' AND t.scoring_at IS NULL \
           AND bt.status IN ('done', 'failed', 'expired') \
         RETURNING t.id, t.org_id, bt.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (id, org_id, task_id) in due {
        let Some((status, cost, cause)) = board_tasks::ended(&mut conn, task_id).await? else {
            continue;
        };
        sqlx::query("UPDATE related_tunings SET cost_usd_micros = $2 WHERE id = $1")
            .bind(id)
            .bind(cost)
            .execute(&mut *conn)
            .await?;
        let state = state.clone();
        tokio::spawn(async move {
            let ended = if status == "done" {
                match score(&state, org_id, id).await {
                    Ok(ended) => ended,
                    Err(e) => Ended::Failed(format!("{}: {}", e.code, e.message)),
                }
            } else {
                Ended::Failed(format!(
                    "the judge {}: {}",
                    if status == "expired" {
                        "waited for a runner in vain"
                    } else {
                        "failed"
                    },
                    cause.unwrap_or_default()
                ))
            };
            if let Err(e) = end(&state, org_id, id, ended).await {
                tracing::warn!(%org_id, error = %e.message, "a related tuning did not end");
            }
        });
    }
    Ok(())
}

/// Every setting a run scores: each of [`FLOORS`] and `base`'s floor, with and without
/// identifiers first.
fn settings(base: Tuned) -> Vec<(Option<f64>, bool)> {
    let mut floors: Vec<f64> = FLOORS.to_vec();
    if !floors.iter().any(|f| same(*f, base.min_similarity)) {
        floors.push(base.min_similarity);
    }
    floors
        .into_iter()
        .flat_map(|f| [(Some(f), true), (Some(f), false)])
        .collect()
}

/// What a run ends as, and the scores it keeps: `base`, `best` and `all` (best first).
fn choose(base: Tuned, related_pairs: u32, mut scores: Vec<Score>) -> (Ended, Value) {
    let f1 = |s: &Score| s.f1().unwrap_or(0.0);
    scores.sort_by(|a, b| {
        f1(b)
            .total_cmp(&f1(a))
            .then_with(|| {
                b.right_among_given
                    .unwrap_or(0.0)
                    .total_cmp(&a.right_among_given.unwrap_or(0.0))
            })
            // Ties go to the setting as it is, then to the identifier rule as it is, then to
            // the higher floor (fewer items given).
            .then_with(|| is_base(b, base).cmp(&is_base(a, base)))
            .then_with(|| {
                let kept = |s: &Score| s.identifiers_first == base.identifiers_first;
                kept(b).cmp(&kept(a))
            })
            .then_with(|| b.floor.unwrap_or(0.0).total_cmp(&a.floor.unwrap_or(0.0)))
    });
    let base_score = scores.iter().find(|s| is_base(s, base)).cloned();
    let best = scores.first().cloned();
    let kept = json!({ "base": base_score, "best": best, "all": scores });
    let ended = match (best, base_score) {
        _ if related_pairs < MIN_RELATED => Ended::NoBetter(format!(
            "only {related_pairs} related pairs are marked; a proposal rests on at least \
             {MIN_RELATED}"
        )),
        (Some(best), _) if is_base(&best, base) => {
            Ended::NoBetter("the current setting scores best".to_owned())
        }
        (Some(best), Some(b)) if f1(&best) < f1(&b) + MARGIN => Ended::NoBetter(format!(
            "the best setting scores {:.2} against {:.2} now; a proposal needs {MARGIN} more",
            f1(&best),
            f1(&b)
        )),
        (Some(best), _) => Ended::Proposed(best),
        (None, _) => Ended::NoBetter("nothing was scored".to_owned()),
    };
    (ended, kept)
}

fn is_base(s: &Score, base: Tuned) -> bool {
    s.identifiers_first == base.identifiers_first
        && s.floor.is_some_and(|f| same(f, base.min_similarity))
}

/// The items a run judges: with a vector, in scope for related items, the never judged first,
/// then the latest changed.
async fn sample(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT i.id FROM items i JOIN item_embeddings e ON e.item_id = i.id \
         WHERE i.org_id = $1 AND i.parent_id IS NULL AND i.kind <> 'epic' \
           AND i.duplicate_of_id IS NULL \
         ORDER BY EXISTS (SELECT 1 FROM related_marks m WHERE m.item_id = i.id \
                          AND m.source = 'judge'), i.updated_at DESC \
         LIMIT $2",
    )
    .bind(org_id)
    .bind(SAMPLE)
    .fetch_all(conn)
    .await?)
}

/// Of `candidates`, those nobody marked for `item_id` yet, with their keys.
async fn unmarked(
    conn: &mut PgConnection,
    item_id: Uuid,
    candidates: Vec<Uuid>,
) -> AppResult<Vec<(Uuid, String)>> {
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT i.id, i.key FROM items i WHERE i.id = ANY($2) AND NOT EXISTS \
             (SELECT 1 FROM related_marks m WHERE m.item_id = $1 AND m.related_id = i.id)",
    )
    .bind(item_id)
    .bind(&candidates)
    .fetch_all(conn)
    .await?;
    // In the candidates' order.
    Ok(candidates
        .into_iter()
        .filter_map(|id| rows.iter().find(|(r, _)| *r == id).cloned())
        .collect())
}

/// What the judge reads of an item: its key, state and opening text, and its candidates, each
/// the same.
async fn ask(
    conn: &mut PgConnection,
    item: &db::ItemRow,
    candidates: &[(Uuid, String)],
) -> AppResult<Value> {
    let ids: Vec<Uuid> = candidates.iter().map(|(id, _)| *id).collect();
    let rows: Vec<(Uuid, String, String, String, Option<String>)> =
        sqlx::query_as("SELECT id, key, title, body, state FROM items WHERE id = ANY($1)")
            .bind(&ids)
            .fetch_all(conn)
            .await?;
    let text = |title: &str, body: &str| -> String {
        format!("{title}\n\n{body}")
            .chars()
            .take(JUDGE_CHARS)
            .collect()
    };
    Ok(json!({
        "key": item.key,
        "state": item.state,
        "text": text(&item.title, &item.body),
        "candidates": ids.iter().filter_map(|id| rows.iter().find(|r| r.0 == *id)).map(
            |(_, key, title, body, state)| json!({ "key": key, "state": state,
                                                    "text": text(title, body) })
        ).collect::<Vec<_>>(),
    }))
}

/// Fail the runs that stopped moving while the board prepared or scored them: it restarted
/// under them. A run waiting on its judge's task waits on the task's own limits instead.
async fn stop_stopped(conn: &mut PgConnection) -> AppResult<()> {
    sqlx::query(
        "UPDATE related_tunings SET status = 'failed', finished_at = now(), \
         cause = 'the run stopped moving; the board restarted during it' \
         WHERE status = 'running' AND beat_at < now() - make_interval(mins => $1) \
           AND (task_id IS NULL OR scoring_at IS NOT NULL)",
    )
    .bind(STOPPED_AFTER_MINUTES)
    .execute(conn)
    .await?;
    Ok(())
}

/// The orgs due a run by themselves: some item has a vector, no run in [`EVERY_DAYS`] days or
/// running, and [`CHANGED`] items changed since the last run started (or ever, before the first).
pub async fn due(conn: &mut PgConnection) -> AppResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT o.id FROM orgs o \
         WHERE EXISTS (SELECT 1 FROM item_embeddings e WHERE e.org_id = o.id) \
           AND NOT EXISTS (SELECT 1 FROM related_tunings t WHERE t.org_id = o.id \
               AND (t.status = 'running' \
                    OR t.started_at > now() - make_interval(days => $1))) \
           AND (SELECT count(*) FROM items i WHERE i.org_id = o.id AND i.updated_at > \
                  coalesce((SELECT max(started_at) FROM related_tunings t \
                            WHERE t.org_id = o.id), '-infinity')) >= $2",
    )
    .bind(EVERY_DAYS)
    .bind(CHANGED)
    .fetch_all(conn)
    .await?)
}

/// Start the runs that are due, in the background.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    if embeddings::Settings::of(&state.config).is_none() {
        return Ok(());
    }
    let mut conn = state.db.acquire().await?;
    let err = |e: AppError| anyhow::anyhow!("{}: {}", e.code, e.message);
    board_tasks::expire(&mut conn).await.map_err(err)?;
    stop_stopped(&mut conn).await.map_err(err)?;
    finish_due(state).await.map_err(err)?;
    let orgs = due(&mut conn).await.map_err(err)?;
    drop(conn);
    for org_id in orgs {
        if let Err(e) = spawn(state, org_id, By::Board).await {
            tracing::warn!(%org_id, error = %e.message, "a related tuning did not start");
        }
    }
    Ok(())
}

/// Start a run for `org_id` and queue its judge in the background: its id, or why it did not
/// start.
pub async fn spawn(state: &AppState, org_id: Uuid, by: By) -> AppResult<Uuid> {
    let id = start(state, org_id, by).await?;
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = prepare(&state, org_id, id).await {
            let cause = format!("{}: {}", e.code, e.message);
            if let Err(e) = end(&state, org_id, id, Ended::Failed(cause)).await {
                tracing::warn!(%org_id, error = %e.message, "a related tuning did not end");
            }
        }
    });
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score(floor: f64, identifiers: bool, right: f64, found: f64) -> Score {
        Score {
            search: "meaning",
            floor: Some(floor),
            identifiers_first: identifiers,
            given: 10,
            judged_given: 10,
            right: 5,
            right_among_given: Some(right),
            related_pairs: 10,
            found_share: Some(found),
            none_related: 0,
            left_empty: 0,
        }
    }

    const BASE: Tuned = Tuned {
        min_similarity: 0.70,
        identifiers_first: true,
        tuned: false,
    };

    #[test]
    fn a_better_setting_is_proposed() {
        let scores = vec![
            score(0.70, true, 0.45, 0.45),
            score(0.60, true, 0.40, 0.70),
            score(0.60, false, 0.40, 0.60),
        ];
        let (ended, kept) = choose(BASE, 20, scores);
        let Ended::Proposed(best) = ended else {
            panic!("{ended:?}");
        };
        assert_eq!((best.floor, best.identifiers_first), (Some(0.60), true));
        assert_eq!(kept["base"]["floor"], 0.70);
        assert_eq!(kept["all"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn a_small_gain_or_few_marks_propose_nothing() {
        let close = vec![score(0.70, true, 0.45, 0.45), score(0.65, true, 0.45, 0.46)];
        assert!(matches!(choose(BASE, 20, close).0, Ended::NoBetter(_)));
        let better = vec![score(0.70, true, 0.45, 0.45), score(0.60, true, 0.40, 0.70)];
        let (ended, _) = choose(BASE, MIN_RELATED - 1, better);
        let Ended::NoBetter(cause) = ended else {
            panic!("{ended:?}");
        };
        assert!(cause.contains("related pairs"), "{cause}");
        // A tie keeps the setting as it is.
        let tie = vec![score(0.75, true, 0.45, 0.45), score(0.70, true, 0.45, 0.45)];
        assert!(matches!(choose(BASE, 20, tie).0, Ended::NoBetter(_)));
    }

    #[test]
    fn every_floor_and_the_current_one_are_scored_both_ways() {
        let s = settings(Tuned {
            min_similarity: 0.72,
            ..BASE
        });
        assert_eq!(s.len(), (FLOORS.len() + 1) * 2);
        assert!(s.contains(&(Some(0.72), false)));
        assert_eq!(settings(BASE).len(), FLOORS.len() * 2);
    }
}
