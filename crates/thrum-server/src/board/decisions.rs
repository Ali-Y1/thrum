//! Decisions: what a station asks staff to choose, kept per accepted artifact.
//!
//! - A `needs_human` artifact's decisions **block**: the item waits for them, and answering
//!   the last one runs the station again at once, with the answers as its feedback (the
//!   send-back path, [`engine::rerun`]).
//! - A passing plan's or spec's decisions are **open**: approving that plan or spec waits
//!   until they are answered ([`open_on`]).
//! - A passing sort's decisions are open too, and wait for nothing: answering one
//!   sets the label it asks about, as staff ([`crate::triage::sort::answered`]). Nobody answering one
//!   within the sort file's `settle_after_hours`, the board takes its likeliest option
//!   ([`settle_due`]).
//! - The board asks staff open decisions of its own on a triage's artifact: an item
//!   outside the item's space that may be the same problem. They block nothing; answering
//!   "Same problem" rules the item a duplicate ([`crate::triage::duplicates::answered`]).
//! - A new run of the same station on the item drops that station's open decisions
//!   ([`drop_open`]); every later job carries the item's answered ones ([`made`]).
//! - An open decision does not outlive the column it was asked in: an item that
//!   leaves a column drops the open decisions of that column's stations that do not run in the
//!   column it enters, and an item that closes drops all of its own ([`left_column`]). Each
//!   drop is on the timeline (`decisions_dropped`, staff only) with its reason.
//! - Only staff see and answer them. A reporter's or tester's view has none.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{State, StationKind};
use thrum_protocol::{Artifact, Decision, DecisionMade, DecisionOption};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::db::{ItemRow, OrgRow, from_text};
use crate::error::{AppError, AppResult};
use crate::{board::lessons, board::parts};

/// The most decisions `GET /orgs/{key}/decisions` answers with.
pub const LIST_LIMIT: i64 = 200;

/// Where a decision stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Asked, not answered yet.
    #[default]
    Open,
    Answered,
    /// A new run of its station made it moot.
    Dropped,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Answered => "answered",
            Status::Dropped => "dropped",
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct Row {
    id: Uuid,
    artifact_id: Uuid,
    station: String,
    key: String,
    question: String,
    why: Option<String>,
    options: Json<Vec<DecisionOption>>,
    other: bool,
    blocking: bool,
    status: String,
    choice: Option<i32>,
    other_text: Option<String>,
    note: Option<String>,
    answered_by: Option<String>,
    answered_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    settled: bool,
}

const COLUMNS: &str = "d.id, d.artifact_id, d.station, d.key, d.question, d.why, \
     d.options, d.other, d.blocking, d.status, d.choice, d.other_text, d.note, \
     u.name AS answered_by, d.answered_at, d.created_at, d.settled";
const FROM: &str = "FROM decisions d LEFT JOIN users u ON u.id = d.answered_by";

impl Row {
    /// The answer as people read it: the chosen option's label, or the person's own text.
    fn answer_text(&self) -> Option<String> {
        match (self.choice, &self.other_text) {
            (Some(c), _) => usize::try_from(c)
                .ok()
                .and_then(|c| self.options.0.get(c))
                .map(|o| o.label.clone()),
            (None, Some(text)) => Some(text.clone()),
            (None, None) => None,
        }
    }
}

/// One option as the API shows it, every field present.
#[derive(Debug, Clone, Serialize)]
pub struct OptionView {
    pub label: String,
    pub effect: Option<String>,
    pub recommended: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ByView {
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnswerView {
    /// The chosen option's index, from 0.
    pub choice: Option<i32>,
    /// The person's own answer, when they chose none of the options.
    pub other: Option<String>,
    pub note: Option<String>,
    pub by: ByView,
    pub at: DateTime<Utc>,
    /// The board took the likeliest option after nobody answered; `by.name` is null.
    pub settled: bool,
}

/// A decision as `GET /items/{key}` and `GET /orgs/{key}/decisions` show it (docs/api.md).
#[derive(Debug, Clone, Serialize)]
pub struct DecisionView {
    pub id: Uuid,
    /// The artifact's id for it: `adr-number`.
    pub key: String,
    pub station: StationKind,
    pub artifact_id: Uuid,
    pub question: String,
    pub why: Option<String>,
    pub options: Vec<OptionView>,
    pub other: bool,
    pub blocking: bool,
    pub status: Status,
    pub answer: Option<AnswerView>,
    pub asked_at: DateTime<Utc>,
    /// When the board takes its likeliest option unless staff answer first: an open
    /// label decision of the sort in an org whose sort file settles them. `null` otherwise.
    pub settles_at: Option<DateTime<Utc>>,
}

impl TryFrom<Row> for DecisionView {
    type Error = AppError;

    fn try_from(r: Row) -> AppResult<DecisionView> {
        let answer = match (r.status.as_str(), r.answered_at) {
            ("answered", Some(at)) => Some(AnswerView {
                choice: r.choice,
                other: r.other_text.clone(),
                note: r.note.clone(),
                by: ByView {
                    name: r.answered_by.clone(),
                },
                at,
                settled: r.settled,
            }),
            _ => None,
        };
        Ok(DecisionView {
            id: r.id,
            key: r.key,
            station: from_text(&r.station)?,
            artifact_id: r.artifact_id,
            question: r.question,
            why: r.why,
            options: r
                .options
                .0
                .into_iter()
                .map(|o| OptionView {
                    label: o.label,
                    effect: o.effect,
                    recommended: o.recommended,
                })
                .collect(),
            other: r.other,
            blocking: r.blocking,
            status: from_text(&r.status)?,
            answer,
            asked_at: r.created_at,
            settles_at: None,
        })
    }
}

/// The item a listed decision belongs to.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct ItemRef {
    pub key: String,
    pub title: String,
    pub state: State,
}

/// A decision in the org's list, with its item.
#[derive(Debug, Clone, Serialize)]
pub struct Listed {
    #[serde(flatten)]
    pub decision: DecisionView,
    pub item: ItemRef,
}

/// Keep the decisions an accepted artifact asks, in its order, and say so on the timeline.
/// Those `session` (the person whose session held the job) answered there are kept answered.
pub async fn record(
    conn: &mut PgConnection,
    item_id: Uuid,
    artifact: &Artifact,
    session: Option<Uuid>,
) -> AppResult<()> {
    let blocking = artifact.decisions_block();
    // The board asks a sort's itself; an agent asks every other station's.
    let asker = (artifact.station.kind != StationKind::Sort).then(Actor::agent);
    for d in &artifact.decisions {
        if d.answered.is_some() {
            let user_id = session.ok_or_else(|| {
                AppError::internal("a decision answered in a session reached the board without one")
            })?;
            answered_in_session(conn, item_id, artifact, d, user_id).await?;
            continue;
        }
        ask(
            conn,
            item_id,
            artifact.id,
            artifact.station.kind,
            d,
            blocking,
            asker,
        )
        .await?;
    }
    Ok(())
}

/// Keep one decision of artifact `artifact_id` and say so on the timeline: asked by `asker`,
/// or by the board itself (`None`; a sort's, or a match outside the item's space). A key the artifact already asks is not asked twice.
pub async fn ask(
    conn: &mut PgConnection,
    item_id: Uuid,
    artifact_id: Uuid,
    station: StationKind,
    d: &Decision,
    blocking: bool,
    asker: Option<Actor>,
) -> AppResult<()> {
    // clock_timestamp: an artifact's decisions keep its order.
    let asked = sqlx::query(
        "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, why, options, \
         other, blocking, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, clock_timestamp()) \
         ON CONFLICT (artifact_id, key) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(item_id)
    .bind(artifact_id)
    .bind(station.as_str())
    .bind(&d.id)
    .bind(d.question.trim())
    .bind(d.why.as_deref().map(str::trim))
    .bind(Json(&d.options))
    .bind(d.other)
    .bind(blocking)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if asked == 0 {
        return Ok(());
    }
    let data = json!({
        "key": d.id, "question": d.question.trim(), "blocking": blocking,
        "station": station,
    });
    match asker {
        Some(actor) => engine::event(conn, item_id, "decision_asked", actor, data).await,
        None => engine::system_event(conn, item_id, "decision_asked", data).await,
    }
}

/// Keep decision `d` of `artifact` as `user_id` answered it in the session that asked it: answered
/// from the start, with the option its answer names or the person's own
/// text, and say so on the timeline as an answer of theirs.
async fn answered_in_session(
    conn: &mut PgConnection,
    item_id: Uuid,
    artifact: &Artifact,
    d: &Decision,
    user_id: Uuid,
) -> AppResult<()> {
    let Some(answered) = &d.answered else {
        return Ok(());
    };
    let choice = d.chosen().map(|c| i32::try_from(c).unwrap_or(i32::MAX));
    let answer = answered.answer.trim();
    let other = choice.is_none().then_some(answer);
    let note = answered
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    // clock_timestamp: an artifact's decisions keep its order.
    let kept = sqlx::query(
        "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, why, options, \
         other, blocking, status, choice, other_text, note, answered_by, answered_at, in_session, \
         created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, false, 'answered', $10, $11, $12, $13, \
                 clock_timestamp(), true, clock_timestamp()) \
         ON CONFLICT (artifact_id, key) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(item_id)
    .bind(artifact.id)
    .bind(artifact.station.kind.as_str())
    .bind(&d.id)
    .bind(d.question.trim())
    .bind(d.why.as_deref().map(str::trim))
    .bind(Json(&d.options))
    .bind(d.other)
    .bind(choice)
    .bind(other)
    .bind(note)
    .bind(user_id)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if kept == 0 {
        return Ok(());
    }
    let by: Option<String> = sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(&mut *conn)
        .await?;
    engine::event(
        conn,
        item_id,
        "decision_answered",
        Actor::person(thrum_lifecycle::ActorKind::Staff, user_id),
        json!({
            "key": d.id, "question": d.question.trim(), "answer": answer,
            "by": { "name": by }, "station": artifact.station.kind, "in_session": true,
        }),
    )
    .await
}

/// A new run of `station` is queued on the item: its open decisions are moot.
pub async fn drop_open(
    conn: &mut PgConnection,
    item_id: Uuid,
    station: StationKind,
) -> AppResult<()> {
    drop_moot(
        conn,
        item_id,
        Some(&[station]),
        &format!("a new run of the {station}"),
    )
    .await
}

/// The item moved from `from` to `to`: to Close, every open decision of it is moot
/// ("the item closed"); else those of the stations of `from` that do not run in `to` ("the
/// item left <column>"). A station placed in no column (the sort) keeps its decisions until the
/// item closes.
pub async fn left_column(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    from: State,
    to: State,
) -> AppResult<()> {
    if to == State::Close {
        return drop_moot(conn, item_id, None, "the item closed").await;
    }
    let entered: Vec<StationKind> = org
        .workflow
        .stations_in(to)
        .iter()
        .map(|s| s.station)
        .collect();
    let mut left: Vec<StationKind> = org
        .workflow
        .stations_in(from)
        .iter()
        .map(|s| s.station)
        .filter(|s| !entered.contains(s))
        .collect();
    left.dedup();
    if left.is_empty() {
        return Ok(());
    }
    drop_moot(conn, item_id, Some(&left), &format!("the item left {from}")).await
}

/// Drop the item's open decisions of `stations` (all of them for `None`), saying `reason` on
/// its timeline when any was open: the one way a decision becomes `dropped`.
async fn drop_moot(
    conn: &mut PgConnection,
    item_id: Uuid,
    stations: Option<&[StationKind]>,
    reason: &str,
) -> AppResult<()> {
    let stations: Option<Vec<&str>> = stations.map(|s| s.iter().map(|k| k.as_str()).collect());
    let dropped: Vec<(String, String, String)> = sqlx::query_as(
        "UPDATE decisions SET status = 'dropped' \
         WHERE item_id = $1 AND status = 'open' AND ($2::text[] IS NULL OR station = ANY($2)) \
         RETURNING key, station, question",
    )
    .bind(item_id)
    .bind(stations)
    .fetch_all(&mut *conn)
    .await?;
    if dropped.is_empty() {
        return Ok(());
    }
    let decisions: Vec<_> = dropped
        .iter()
        .map(|(key, station, question)| {
            json!({ "key": key, "station": station, "question": question })
        })
        .collect();
    engine::system_event(
        conn,
        item_id,
        "decisions_dropped",
        json!({ "reason": reason, "decisions": decisions }),
    )
    .await
}

/// What staff decided on `item` and, for a part, on its parent: the answered decisions,
/// oldest answer first, as a job carries them.
pub async fn made(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Vec<DecisionMade>> {
    let sql = format!(
        "SELECT {COLUMNS} {FROM} WHERE d.item_id = ANY($1) AND d.status = 'answered' \
         ORDER BY d.answered_at, d.created_at, d.id"
    );
    let ids: Vec<Uuid> = std::iter::once(item.id).chain(item.parent_id).collect();
    let rows: Vec<Row> = sqlx::query_as(&sql).bind(&ids).fetch_all(conn).await?;
    rows.into_iter()
        .filter_map(|r| {
            let answer = r.answer_text()?;
            Some(from_text(&r.station).map(|station| DecisionMade {
                station,
                question: r.question.clone(),
                answer,
                note: r.note.clone(),
            }))
        })
        .collect()
}

/// How many decisions of `artifact_id` are still open.
pub async fn open_on(conn: &mut PgConnection, artifact_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM decisions WHERE artifact_id = $1 AND status = 'open'",
    )
    .bind(artifact_id)
    .fetch_one(conn)
    .await?)
}

/// How many blocking decisions of `artifact_id` are still open: the station runs again once
/// none is (the board's open ones block nothing).
async fn blocking_open_on(conn: &mut PgConnection, artifact_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM decisions WHERE artifact_id = $1 AND status = 'open' AND blocking",
    )
    .bind(artifact_id)
    .fetch_one(conn)
    .await?)
}

/// How many decisions of the item wait for staff: the open ones, but for the sort's label
/// decisions in an org whose sort file settles them.
pub async fn open_count(conn: &mut PgConnection, item: &ItemRow) -> AppResult<i64> {
    let settles = crate::triage::sort::settle_after_for(conn, item.org_id)
        .await?
        .is_some();
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM decisions WHERE item_id = $1 AND status = 'open' \
           AND NOT (station = 'sort' AND $2)",
    )
    .bind(item.id)
    .bind(settles)
    .fetch_one(conn)
    .await?)
}

/// When the board settles each open decision of the sort in `views`, by the org's
/// sort file.
async fn with_settles_at(
    conn: &mut PgConnection,
    org_id: Uuid,
    views: &mut [&mut DecisionView],
) -> AppResult<()> {
    if !views
        .iter()
        .any(|v| v.status == Status::Open && v.station == StationKind::Sort)
    {
        return Ok(());
    }
    let Some(after) = crate::triage::sort::settle_after_for(conn, org_id).await? else {
        return Ok(());
    };
    for v in views.iter_mut() {
        if v.status == Status::Open && v.station == StationKind::Sort {
            v.settles_at = Some(v.asked_at + after);
        }
    }
    Ok(())
}

/// The item's decisions: the open ones first, then the others, newest first.
pub async fn of_item(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Vec<DecisionView>> {
    let sql = format!(
        "SELECT {COLUMNS} {FROM} WHERE d.item_id = $1 \
         ORDER BY d.status <> 'open', d.created_at DESC, d.id"
    );
    let rows: Vec<Row> = sqlx::query_as(&sql)
        .bind(item.id)
        .fetch_all(&mut *conn)
        .await?;
    let mut views: Vec<DecisionView> = rows
        .into_iter()
        .map(TryInto::try_into)
        .collect::<AppResult<_>>()?;
    let mut refs: Vec<&mut DecisionView> = views.iter_mut().collect();
    with_settles_at(conn, item.org_id, &mut refs).await?;
    Ok(views)
}

/// The org's decisions in `status`, newest first (answered ones by when they were answered),
/// at most [`LIST_LIMIT`].
pub async fn list(conn: &mut PgConnection, org_id: Uuid, status: Status) -> AppResult<Vec<Listed>> {
    let sql = format!(
        "SELECT {COLUMNS}, i.key AS item_key, i.title AS item_title, i.state AS item_state {FROM} \
         JOIN items i ON i.id = d.item_id \
         WHERE i.org_id = $1 AND d.status = $2 \
         ORDER BY coalesce(d.answered_at, d.created_at) DESC, d.created_at DESC, d.id \
         LIMIT $3"
    );
    #[derive(sqlx::FromRow)]
    struct ListedRow {
        #[sqlx(flatten)]
        row: Row,
        item_key: String,
        item_title: String,
        item_state: String,
    }
    let rows: Vec<ListedRow> = sqlx::query_as(&sql)
        .bind(org_id)
        .bind(status.as_str())
        .bind(LIST_LIMIT)
        .fetch_all(&mut *conn)
        .await?;
    let mut listed: Vec<Listed> = rows
        .into_iter()
        .map(|r| {
            Ok(Listed {
                item: ItemRef {
                    key: r.item_key,
                    title: r.item_title,
                    state: from_text(&r.item_state)?,
                },
                decision: r.row.try_into()?,
            })
        })
        .collect::<AppResult<_>>()?;
    let mut refs: Vec<&mut DecisionView> = listed.iter_mut().map(|l| &mut l.decision).collect();
    with_settles_at(conn, org_id, &mut refs).await?;
    Ok(listed)
}

/// Answer, as the board, every open label decision of the sort that waited longer than its
/// org's sort file lets it: its recommended option, the likeliest. The label is set
/// by the board, so the group stays open to a later sort or to staff, and no example is kept
/// for tuning. How many were settled.
pub async fn settle_due(state: &crate::AppState) -> anyhow::Result<usize> {
    let mut tx = state.db.begin().await?;
    #[derive(sqlx::FromRow)]
    struct Due {
        #[sqlx(flatten)]
        row: Row,
        item_id: Uuid,
        org_id: Uuid,
    }
    // The shortest wait is an hour: younger decisions are never due.
    let sql = format!(
        "SELECT {COLUMNS}, d.item_id, i.org_id {FROM} JOIN items i ON i.id = d.item_id \
         WHERE d.status = 'open' AND d.station = 'sort' AND d.created_at < now() - interval '1 hour' \
         ORDER BY d.created_at, d.id LIMIT 100 FOR UPDATE OF d SKIP LOCKED"
    );
    let due: Vec<Due> = sqlx::query_as(&sql).fetch_all(&mut *tx).await?;
    let now = Utc::now();
    let mut files: std::collections::HashMap<Uuid, Option<chrono::Duration>> =
        std::collections::HashMap::new();
    let mut settled = 0;
    for d in due {
        let after = match files.get(&d.org_id) {
            Some(after) => *after,
            None => {
                let after = crate::triage::sort::settle_after_for(&mut tx, d.org_id)
                    .await
                    .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
                files.insert(d.org_id, after);
                after
            }
        };
        if after.is_none_or(|a| d.row.created_at + a > now) {
            continue;
        }
        settle(&mut tx, d.item_id, &d.row)
            .await
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
        settled += 1;
    }
    tx.commit().await?;
    Ok(settled)
}

/// The board answers the sort's open decision `row` on item `item_id` with its likeliest option
/// and sets that label, as the board.
async fn settle(conn: &mut PgConnection, item_id: Uuid, row: &Row) -> AppResult<()> {
    let choice = row
        .options
        .0
        .iter()
        .position(|o| o.recommended)
        .unwrap_or(0);
    let Some(option) = row.options.0.get(choice) else {
        return Ok(());
    };
    let label = crate::triage::sort::answer_label(&option.label)?;
    sqlx::query(
        "UPDATE decisions SET status = 'answered', choice = $2, answered_at = now(), \
         settled = true WHERE id = $1 AND status = 'open'",
    )
    .bind(row.id)
    .bind(i32::try_from(choice).unwrap_or(0))
    .execute(&mut *conn)
    .await?;
    engine::system_event(
        conn,
        item_id,
        "decision_answered",
        json!({
            "key": row.key, "question": row.question, "answer": option.label,
            "by": { "name": null }, "settled": true,
        }),
    )
    .await?;
    let item = crate::db::item_by_id(conn, item_id, false).await?;
    let offered: Vec<String> = row.options.0.iter().map(|o| o.label.clone()).collect();
    crate::triage::sort::settled(conn, &item, &row.key, &label, &offered).await
}

/// What staff answer: exactly one of `choice` (an option's index, from 0) and `other` (their
/// own text, when the decision allows it), a note, and whether to propose a lesson.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnswerBody {
    #[serde(default)]
    pub choice: Option<i64>,
    #[serde(default)]
    pub other: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// "Apply to future items": propose a lesson for the station that asked.
    #[serde(default)]
    pub lesson: bool,
}

/// Staff answer decision `id` of `item`. The last open blocking decision of an artifact runs
/// its station again at once, with every answer of that artifact as the feedback.
pub async fn answer(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    id: Uuid,
    body: &AnswerBody,
    actor: Actor,
) -> AppResult<()> {
    let sql = format!("SELECT {COLUMNS} {FROM} WHERE d.id = $1 AND d.item_id = $2 FOR UPDATE OF d");
    let row: Row = sqlx::query_as(&sql)
        .bind(id)
        .bind(item.id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| AppError::not_found(format!("no decision {id} on {}", item.key)))?;
    if row.status != Status::Open.as_str() {
        return Err(AppError::conflict(format!(
            "the decision {:?} is {}; only an open decision is answered",
            row.key, row.status
        )));
    }
    let (choice, other) = checked(&row, body)?;
    let station: StationKind = from_text(&row.station)?;
    // A sort's decision asks for a label: the answer must be one, and there is no
    // station to teach.
    let label = if station == StationKind::Sort {
        if body.lesson {
            return Err(AppError::invalid(
                "a sort's decision proposes no lesson: its answer is kept as an example that \
                 tunes the org's sort file",
                Vec::new(),
            ));
        }
        let text = match choice {
            Some(c) => row.options.0[c as usize].label.clone(),
            None => other.unwrap_or_default().to_owned(),
        };
        Some(crate::triage::sort::answer_label(&text)?)
    } else {
        None
    };
    // A board decision about a match outside the item's space, or about a second
    // budget stop: no station to teach.
    let duplicate = crate::triage::duplicates::asked_about(station, &row.key);
    let budget = crate::healing::is_budget_decision(conn, &row.key, row.artifact_id).await?;
    if (duplicate.is_some() || budget) && body.lesson {
        return Err(AppError::invalid(
            "the board asked this decision; it proposes no lesson",
            Vec::new(),
        ));
    }
    let note = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    sqlx::query(
        "UPDATE decisions SET status = 'answered', choice = $2, other_text = $3, note = $4, \
         answered_by = $5, answered_at = now() WHERE id = $1",
    )
    .bind(row.id)
    .bind(choice)
    .bind(other)
    .bind(note)
    .bind(actor.user_id)
    .execute(&mut *conn)
    .await?;
    let answer = match choice {
        Some(c) => row.options.0[c as usize].label.clone(),
        None => other.unwrap_or_default().to_owned(),
    };
    let by: Option<String> = match actor.user_id {
        Some(user) => {
            sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                .bind(user)
                .fetch_optional(&mut *conn)
                .await?
        }
        None => None,
    };
    engine::event(
        conn,
        item.id,
        "decision_answered",
        actor,
        json!({
            "key": row.key, "question": row.question, "answer": answer,
            "by": { "name": by },
        }),
    )
    .await?;
    if let Some(label) = label {
        let offered: Vec<String> = row.options.0.iter().map(|o| o.label.clone()).collect();
        crate::triage::sort::answered(
            conn,
            item,
            &row.key,
            &label,
            &offered,
            row.artifact_id,
            actor,
        )
        .await?;
    }
    if body.lesson {
        let text = lesson_text(&row.question, &answer, note);
        let lesson =
            lessons::propose(conn, org.id, station, &text, item.id, row.artifact_id, None).await?;
        sqlx::query("UPDATE decisions SET lesson_id = $2 WHERE id = $1")
            .bind(row.id)
            .bind(lesson)
            .execute(&mut *conn)
            .await?;
        engine::event(
            conn,
            item.id,
            "lesson_proposed",
            actor,
            json!({ "lesson_id": lesson, "station": station, "text": text }),
        )
        .await?;
    }
    if let Some(original) = &duplicate {
        crate::triage::duplicates::answered(conn, org, item, original, choice, actor).await?;
    }
    if budget {
        crate::healing::budget_answered(conn, org, item, row.artifact_id, choice, actor).await?;
    }
    if row.blocking && blocking_open_on(conn, row.artifact_id).await? == 0 {
        rerun_with_answers(conn, org, item, station, row.artifact_id, actor).await?;
    }
    Ok(())
}

/// The answer's choice or text, or why it is refused.
fn checked<'a>(row: &Row, body: &'a AnswerBody) -> AppResult<(Option<i32>, Option<&'a str>)> {
    let refuse = |message: String| Err(AppError::invalid(message, Vec::new()));
    match (body.choice, body.other.as_deref()) {
        (Some(c), None) => {
            let count = row.options.0.len();
            match usize::try_from(c) {
                Ok(i) if i < count => Ok((Some(i as i32), None)),
                _ => refuse(format!(
                    "choice {c} is not an option of {:?}: 0 to {}",
                    row.key,
                    count.saturating_sub(1)
                )),
            }
        }
        (None, Some(text)) if text.trim().is_empty() => {
            refuse("an answer of your own needs its text".to_owned())
        }
        (None, Some(_)) if !row.other => refuse(format!(
            "{:?} takes one of its options, not an answer of your own",
            row.key
        )),
        (None, Some(text)) => Ok((None, Some(text.trim()))),
        _ => refuse("answer with exactly one of choice and other".to_owned()),
    }
}

/// The lesson an answer proposes: `When asked "…", choose: ….` and the note.
pub fn lesson_text(question: &str, answer: &str, note: Option<&str>) -> String {
    let answer = answer.trim();
    let answer = answer.strip_suffix('.').unwrap_or(answer);
    let mut text = format!("When asked \"{}\", choose: {answer}.", question.trim());
    if let Some(note) = note {
        text.push(' ');
        text.push_str(note.trim());
    }
    text
}

/// Every answered decision of `artifact_id` was blocking and is now answered: run its station
/// again where the item stands, through the send-back path. Nothing runs when the station no
/// longer runs there (the item moved on) or a link holds its build; the answers stand, and
/// staff run it when they choose.
async fn rerun_with_answers(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    station: StationKind,
    artifact_id: Uuid,
    actor: Actor,
) -> AppResult<()> {
    let column: State = item.column()?;
    if org.workflow.step(column, station).is_none() {
        return Ok(());
    }
    let split = parts::has_parts(conn, item.id).await?;
    if !parts::station_runs(item, split, station) {
        return Ok(());
    }
    if station == StationKind::Build && parts::held_by(conn, item.id).await?.is_some() {
        return Ok(());
    }
    let sql = format!(
        "SELECT {COLUMNS} {FROM} WHERE d.artifact_id = $1 AND d.status = 'answered' \
         ORDER BY d.created_at, d.id"
    );
    let rows: Vec<Row> = sqlx::query_as(&sql)
        .bind(artifact_id)
        .fetch_all(&mut *conn)
        .await?;
    let feedback = feedback(&rows);
    engine::rerun(conn, org, item, station, Some(&feedback), actor).await
}

/// "Decisions:" and one line per answered decision: `- question → answer (note)`.
fn feedback(rows: &[Row]) -> String {
    let mut text = String::from("Decisions:");
    for r in rows {
        text.push_str(&format!(
            "\n- {} → {}",
            r.question,
            r.answer_text().unwrap_or_default()
        ));
        if let Some(note) = &r.note {
            text.push_str(&format!(" ({note})"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lesson_an_answer_proposes() {
        assert_eq!(
            lesson_text("ADR-0037 is taken: which number?", "Take ADR-0040.", None),
            "When asked \"ADR-0037 is taken: which number?\", choose: Take ADR-0040."
        );
        assert_eq!(
            lesson_text(" Which? ", "the next free one", Some("Check open PRs too.")),
            "When asked \"Which?\", choose: the next free one. Check open PRs too."
        );
    }
}
