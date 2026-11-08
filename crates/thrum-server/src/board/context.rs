//! Root context: what staff keep for every station of an org, the org's and each
//! project's, lean Markdown every job carries ([`for_job`]).
//!
//! - **Versions.** Each save is a new version ([`save`]); a `None` body clears it. Org and
//!   project contexts are versioned apart.
//! - **Proposals.** Once an org keeps a context, the board drafts its next version at most once a
//!   day, when [`TRIGGER`] things happened since the last version or proposal: items closed,
//!   decisions answered, lessons accepted ([`run_due`], [`run`]). A text model on OpenRouter
//!   revises the current version with them; staff accept (edited or not), reject, or let it go
//!   stale by saving another version. Nothing reaches a station unreviewed.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_protocol::{CONTEXT_MAX_CHARS, RootContext};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::vault::{self, By};
use crate::{AppState, triage::sort};

/// The org event of every proposer run.
pub const EVENT: &str = "context_proposed";
/// How many things that happened since the last version or proposal start a run by itself.
pub const TRIGGER: i64 = 5;
/// The model that drafts, unless `THRUM_CONTEXT_MODEL` names another.
pub const MODEL_NAME: &str = "THRUM_CONTEXT_MODEL";
pub const DEFAULT_MODEL: &str = crate::triage::tuning::DEFAULT_TUNER_MODEL;
/// The longest a draft takes.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// The most of each kind of thing a draft reads.
const READS: i64 = 40;

/// The orgs a proposer run is going for.
pub type Running = Arc<Mutex<HashSet<Uuid>>>;

/// One version of a context.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Document {
    /// `None` before the first save.
    pub version: Option<i32>,
    /// `None` when there is none, or it was cleared.
    pub body: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    pub created_by: Option<String>,
}

/// A version: its number, body, when and by whom.
type VersionRow = (i32, Option<String>, DateTime<Utc>, Option<String>);

/// An answered decision: its item, question, options, choice or own words.
type DecisionRow = (String, String, Value, Option<i32>, Option<String>);

/// The latest version of `org_id`'s context, or of its project `project_id`'s.
pub async fn latest(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Option<Uuid>,
) -> AppResult<Document> {
    let row: Option<VersionRow> = sqlx::query_as(
        "SELECT d.version, d.body, d.created_at, u.name FROM context_documents d \
         LEFT JOIN users u ON u.id = d.created_by \
         WHERE d.org_id = $1 AND d.project_id IS NOT DISTINCT FROM $2 \
         ORDER BY d.version DESC LIMIT 1",
    )
    .bind(org_id)
    .bind(project_id)
    .fetch_optional(conn)
    .await?;
    Ok(match row {
        Some((version, body, at, by)) => Document {
            version: Some(version),
            body,
            created_at: Some(at),
            created_by: by,
        },
        None => Document {
            version: None,
            body: None,
            created_at: None,
            created_by: None,
        },
    })
}

/// Save `body` as the next version of `org_id`'s context (or its project's); `None` clears
/// it. Open proposals of the org context go stale. The version written.
pub async fn save(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Option<Uuid>,
    body: Option<&str>,
    by: Option<Uuid>,
) -> AppResult<i32> {
    let body = body.map(str::trim).filter(|b| !b.is_empty());
    if let Some(b) = body {
        let chars = b.chars().count();
        if chars > CONTEXT_MAX_CHARS {
            return Err(AppError::invalid(
                format!("the context is {chars} characters; at most {CONTEXT_MAX_CHARS}"),
                Vec::new(),
            ));
        }
    }
    let version: i32 = sqlx::query_scalar(
        "INSERT INTO context_documents (org_id, project_id, version, body, created_by) \
         SELECT $1, $2, coalesce(max(version), 0) + 1, $3, $4 FROM context_documents \
         WHERE org_id = $1 AND project_id IS NOT DISTINCT FROM $2 RETURNING version",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(body)
    .bind(by)
    .fetch_one(&mut *conn)
    .await?;
    if project_id.is_none() {
        sqlx::query(
            "UPDATE context_proposals SET status = 'stale' WHERE org_id = $1 AND status = 'proposed'",
        )
        .bind(org_id)
        .execute(conn)
        .await?;
    }
    Ok(version)
}

/// What a job of an item of `project_id` in `org_id` carries: the two latest bodies, `None`
/// when neither is kept.
pub async fn for_job(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Uuid,
) -> AppResult<Option<RootContext>> {
    let org = latest(conn, org_id, None).await?.body;
    let project = latest(conn, org_id, Some(project_id)).await?.body;
    Ok((org.is_some() || project.is_some()).then_some(RootContext { org, project }))
}

// ---------------------------------------------------------------------------------------
// Proposals

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Proposal {
    pub id: Uuid,
    pub status: String,
    pub base_version: i32,
    pub body: String,
    pub reasons: Json<Value>,
    pub cost_usd_micros: i64,
    pub created_at: DateTime<Utc>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    pub edited: bool,
    pub accepted_version: Option<i32>,
}

const PROPOSAL_COLUMNS: &str = "p.id, p.status, p.base_version, p.body, p.reasons, \
    p.cost_usd_micros, p.created_at, u.name AS decided_by, p.decided_at, p.note, p.edited, \
    p.accepted_version";

/// The org's proposals, newest first, at most 50.
pub async fn proposals(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<Proposal>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {PROPOSAL_COLUMNS} FROM context_proposals p \
         LEFT JOIN users u ON u.id = p.decided_by \
         WHERE p.org_id = $1 ORDER BY p.created_at DESC LIMIT 50"
    ))
    .bind(org_id)
    .fetch_all(conn)
    .await?)
}

/// Accept (with staff's `edit` instead of the draft, when given) or reject a proposal.
pub async fn decide(
    conn: &mut PgConnection,
    org_id: Uuid,
    id: Uuid,
    accept: bool,
    edit: Option<&str>,
    note: Option<&str>,
    by: Uuid,
) -> AppResult<Proposal> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT status, body FROM context_proposals WHERE id = $1 AND org_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((status, draft)) = row else {
        return Err(AppError::not_found(format!("no context proposal {id}")));
    };
    match status.as_str() {
        "proposed" => {}
        "stale" => {
            return Err(AppError::conflict(
                "the org's context changed since this was drafted; it is stale",
            ));
        }
        other => {
            return Err(AppError::conflict(format!(
                "the proposal is already {other}"
            )));
        }
    }
    if !accept && edit.is_some() {
        return Err(AppError::invalid(
            "an edit goes with accepting, not rejecting",
            Vec::new(),
        ));
    }
    let (accepted_version, edited) = if accept {
        let body = edit.unwrap_or(&draft);
        let edited = body.trim() != draft.trim();
        let version = save(conn, org_id, None, Some(body), Some(by)).await?;
        (Some(version), edited)
    } else {
        (None, false)
    };
    sqlx::query(
        "UPDATE context_proposals SET status = $2, decided_by = $3, decided_at = now(), \
         note = $4, edited = $5, accepted_version = $6 WHERE id = $1",
    )
    .bind(id)
    .bind(if accept { "accepted" } else { "rejected" })
    .bind(by)
    .bind(note.map(str::trim).filter(|n| !n.is_empty()))
    .bind(edited)
    .bind(accepted_version)
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query_as(&format!(
        "SELECT {PROPOSAL_COLUMNS} FROM context_proposals p \
         LEFT JOIN users u ON u.id = p.decided_by WHERE p.id = $1"
    ))
    .bind(id)
    .fetch_one(conn)
    .await?)
}

// ---------------------------------------------------------------------------------------
// The proposer

/// What a draft reads: the current org context and what happened since.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Material {
    pub current: Option<String>,
    pub closed_items: Vec<Value>,
    pub decisions: Vec<Value>,
    pub lessons: Vec<Value>,
}

impl Material {
    fn happened(&self) -> usize {
        self.closed_items.len() + self.decisions.len() + self.lessons.len()
    }
}

/// The moment a run reads from: the last version or proposal of the org context.
async fn since(conn: &mut PgConnection, org_id: Uuid) -> AppResult<DateTime<Utc>> {
    Ok(sqlx::query_scalar(
        "SELECT greatest( \
             (SELECT max(created_at) FROM context_documents WHERE org_id = $1 AND project_id IS NULL), \
             (SELECT max(created_at) FROM context_proposals WHERE org_id = $1), \
             '-infinity'::timestamptz)",
    )
    .bind(org_id)
    .fetch_one(conn)
    .await?)
}

/// What happened in `org_id` since the last version or proposal.
pub async fn material(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Material> {
    let current = latest(conn, org_id, None).await?.body;
    let since = since(conn, org_id).await?;
    let closed: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT i.key, i.title, i.outcome, \
                (SELECT a.payload ->> 'summary' FROM artifacts a WHERE a.item_id = i.id \
                   AND a.verdict = 'pass' AND a.station IN ('close', 'spec', 'plan') \
                 ORDER BY CASE a.station WHEN 'close' THEN 0 WHEN 'spec' THEN 1 ELSE 2 END, \
                          a.created_at DESC LIMIT 1) \
         FROM items i WHERE i.org_id = $1 AND i.state = 'close' AND i.updated_at > $2 \
           AND i.parent_id IS NULL ORDER BY i.updated_at DESC LIMIT $3",
    )
    .bind(org_id)
    .bind(since)
    .bind(READS)
    .fetch_all(&mut *conn)
    .await?;
    let decisions: Vec<DecisionRow> = sqlx::query_as(
        "SELECT i.key, d.question, d.options, d.choice, d.other_text FROM decisions d \
         JOIN items i ON i.id = d.item_id WHERE i.org_id = $1 AND d.status = 'answered' \
           AND d.answered_at > $2 ORDER BY d.answered_at DESC LIMIT $3",
    )
    .bind(org_id)
    .bind(since)
    .bind(READS)
    .fetch_all(&mut *conn)
    .await?;
    let lessons: Vec<(String, String)> = sqlx::query_as(
        "SELECT station, text FROM station_lessons WHERE org_id = $1 AND status = 'active' \
           AND decided_at > $2 ORDER BY decided_at DESC LIMIT $3",
    )
    .bind(org_id)
    .bind(since)
    .bind(READS)
    .fetch_all(&mut *conn)
    .await?;
    Ok(Material {
        current,
        closed_items: closed
            .into_iter()
            .map(|(key, title, outcome, summary)| {
                json!({ "key": key, "title": title, "outcome": outcome, "summary": summary })
            })
            .collect(),
        decisions: decisions
            .into_iter()
            .map(|(item, question, options, choice, other)| {
                let answer = other.or_else(|| {
                    choice.and_then(|c| {
                        options
                            .get(usize::try_from(c).ok()?)?
                            .get("label")?
                            .as_str()
                            .map(str::to_owned)
                    })
                });
                json!({ "item": item, "question": question, "answer": answer })
            })
            .collect(),
        lessons: lessons
            .into_iter()
            .map(|(station, text)| json!({ "station": station, "lesson": text }))
            .collect(),
    })
}

/// What the drafting model is told: what the root context is for and how to revise it.
const INSTRUCTIONS: &str = "You keep the root context of a software team's work board: one page \
of Markdown that every agent station (triage, plan, spec, build, review) reads before it works on \
any item. It says who the org is and what it builds, what is active now, the rulings that stand, \
and the traps to avoid. Revise the current version with what happened since: add what a station \
needs to know from the closed items, the answered decisions and the accepted lessons; drop what \
is no longer true; keep everything else as it is. Never add what the material does not say. Stay \
under 8000 characters, in plain English. Answer JSON: {\"body\": the whole revised Markdown, \
\"reasons\": [{\"change\": what you changed, \"reason\": why, naming the item or decision}]}.";

#[derive(Debug, Deserialize)]
struct Drafted {
    body: String,
    #[serde(default)]
    reasons: Vec<Value>,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: ChatUsage,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ChatUsage {
    cost: Option<serde_json::Number>,
}

/// Ask OpenRouter's chat `model` for a JSON object, `system` then `user`: its text and cost in
/// micro-dollars. `who` names the caller in errors, which never carry the key.
pub(crate) async fn chat_json(
    state: &AppState,
    key: &str,
    model: &str,
    system: &str,
    user: &str,
    who: &str,
) -> Result<(String, u64), String> {
    let response = state
        .http
        .post(&state.config.openrouter_chat_api)
        .bearer_auth(key)
        .timeout(TIMEOUT)
        .json(&json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user },
            ],
            "response_format": { "type": "json_object" },
            "usage": { "include": true },
        }))
        .send()
        .await
        .map_err(|e| format!("OpenRouter could not be reached: {}", e.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("OpenRouter answered {status} to {who}"));
    }
    let body: ChatResponse = response
        .json()
        .await
        .map_err(|e| format!("{who}'s answer is not one: {}", e.without_url()))?;
    let cost = body
        .usage
        .cost
        .as_ref()
        .and_then(|n| sort::usd_micros(&n.to_string()))
        .unwrap_or(0);
    let text = body
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message.content)
        .ok_or_else(|| format!("{who} answered no text"))?;
    Ok((text, cost))
}

/// Draft the next version from `material`. Its body, reasons and cost; the error names the
/// cause, never the key.
async fn draft(
    state: &AppState,
    key: &str,
    model: &str,
    material: &Material,
) -> Result<(Drafted, u64), String> {
    let material = serde_json::to_string(material).unwrap_or_default();
    let (text, cost) =
        chat_json(state, key, model, INSTRUCTIONS, &material, "the proposer").await?;
    let drafted: Drafted = serde_json::from_str(text.trim())
        .map_err(|e| format!("the proposer's draft is not the asked JSON: {e}"))?;
    let chars = drafted.body.trim().chars().count();
    if chars == 0 || chars > CONTEXT_MAX_CHARS {
        return Err(format!(
            "the proposer's draft is {chars} characters; it must be 1 to {CONTEXT_MAX_CHARS}"
        ));
    }
    Ok((drafted, cost))
}

/// Draft a proposal for `org_id` now; an `EVENT` org event says how it ended. The proposal's
/// id, or `None` when nothing happened since or the run failed (the event says why).
pub async fn run(state: &AppState, org_id: Uuid, by: By) -> AppResult<Option<Uuid>> {
    if let Ok(mut running) = state.context_running.lock() {
        if !running.insert(org_id) {
            return Err(AppError::conflict("a context proposal is being drafted"));
        }
    }
    let ended = run_inner(state, org_id, by).await;
    if let Ok(mut running) = state.context_running.lock() {
        running.remove(&org_id);
    }
    ended
}

async fn run_inner(state: &AppState, org_id: Uuid, by: By) -> AppResult<Option<Uuid>> {
    let mut conn = state.db.acquire().await?;
    let material = material(&mut conn, org_id).await?;
    let base_version = latest(&mut conn, org_id, None).await?.version.unwrap_or(0);
    drop(conn);
    let outcome = if material.happened() == 0 {
        Err("nothing happened since the last version or proposal".to_owned())
    } else {
        match vault::board_value(state, org_id, sort::KEY_NAME).await {
            None => Err(format!(
                "the board holds no {}: set it as an org secret or on the board's host",
                sort::KEY_NAME
            )),
            Some(key) => {
                let model = state
                    .config
                    .var(MODEL_NAME)
                    .unwrap_or_else(|| DEFAULT_MODEL.to_owned());
                draft(state, &key, &model, &material).await
            }
        }
    };
    let mut tx = state.db.begin().await?;
    let (id, data) = match outcome {
        Ok((drafted, cost)) => {
            let id = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO context_proposals (id, org_id, base_version, body, reasons, \
                 cost_usd_micros) VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(id)
            .bind(org_id)
            .bind(base_version)
            .bind(drafted.body.trim())
            .bind(Json(Value::Array(drafted.reasons)))
            .bind(i64::try_from(cost).unwrap_or(i64::MAX))
            .execute(&mut *tx)
            .await?;
            (
                Some(id),
                json!({ "outcome": "proposed", "proposal_id": id, "cost_usd_micros": cost,
                        "read": material.happened() }),
            )
        }
        Err(cause) => (None, json!({ "outcome": "failed", "cause": cause })),
    };
    vault::org_event(&mut tx, org_id, EVENT, by, data).await?;
    tx.commit().await?;
    Ok(id)
}

/// The orgs due a run by themselves: they keep an org context, no run in the last day, and
/// [`TRIGGER`] things happened since its last version or proposal.
pub async fn due(conn: &mut PgConnection) -> AppResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "WITH o AS ( \
             SELECT DISTINCT d.org_id, greatest( \
                 (SELECT max(created_at) FROM context_documents x WHERE x.org_id = d.org_id \
                    AND x.project_id IS NULL), \
                 (SELECT max(created_at) FROM context_proposals p WHERE p.org_id = d.org_id), \
                 '-infinity'::timestamptz) AS since \
             FROM context_documents d WHERE d.project_id IS NULL \
         ) \
         SELECT o.org_id FROM o \
         WHERE NOT EXISTS (SELECT 1 FROM org_events v WHERE v.org_id = o.org_id AND v.kind = $1 \
                           AND v.created_at > now() - interval '1 day') \
           AND (SELECT count(*) FROM items i WHERE i.org_id = o.org_id AND i.state = 'close' \
                  AND i.updated_at > o.since) \
             + (SELECT count(*) FROM decisions d JOIN items i ON i.id = d.item_id \
                WHERE i.org_id = o.org_id AND d.status = 'answered' AND d.answered_at > o.since) \
             + (SELECT count(*) FROM station_lessons l WHERE l.org_id = o.org_id \
                AND l.status = 'active' AND l.decided_at > o.since) >= $2",
    )
    .bind(EVENT)
    .bind(TRIGGER)
    .fetch_all(conn)
    .await?)
}

/// Start the runs that are due, in the background.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let mut conn = state.db.acquire().await?;
    let orgs = due(&mut conn)
        .await
        .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
    drop(conn);
    for org_id in orgs {
        if state
            .context_running
            .lock()
            .is_ok_and(|r| r.contains(&org_id))
        {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = run(&state, org_id, By::Board).await {
                tracing::warn!(%org_id, error = %e.message, "a context proposal did not start");
            }
        });
    }
    Ok(())
}
