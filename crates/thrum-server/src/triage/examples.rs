//! What the board keeps of staff's corrections to the sort: one example per item
//! and question, holding what Jev was given, what it answered, and the truth.
//!
//! - **`corrected`**: a person changed a mark the sort set: a label of a group the sort had
//!   labelled, a priority whose last change was the sort's, a station's thinking the sort
//!   chose. For thinking the truth is the complexity level whose tier gives what the person
//!   chose; when none does, the raw model and effort, which the replay leaves out.
//! - **`answered`**: staff answered a sort's decision; the truth is the answer.
//! - **`confirmed`**: the item closed as done still holding marks the sort set; the truth is
//!   the mark, Jev's own answer. It never replaces a correction or an answer.
//!
//! What Jev was given and answered comes from the sort run's `state.json`
//! (`artifacts.sort_state`), so nothing is asked again.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{Outcome, StationKind, Thinking};
use uuid::Uuid;

use crate::db::{self, ItemRow};
use crate::error::AppResult;
use crate::triage::sort::{self, THINKING_STATIONS};

pub const PRIORITY: &str = "priority";
pub const COMPLEXITY: &str = "complexity";
pub const LABEL_PREFIX: &str = "label:";
/// The file of a sort's artifact that holds what Jev was given and answered.
pub const STATE_FILE: &str = "state.json";

/// The question an example of label group `group` answers.
pub fn label_question(group: &str) -> String {
    format!("{LABEL_PREFIX}{group}")
}

/// One answer of Jev, as `state.json` and an example keep it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answered {
    /// The option; for complexity, the level's name.
    pub answer: String,
    pub confidence: f64,
    /// Every option's probability.
    #[serde(default)]
    pub probabilities: BTreeMap<String, f64>,
}

/// A sort run's `state.json`: what Jev was given and what it answered, by question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sent {
    pub sort_version: i32,
    pub model: String,
    pub state: Value,
    pub answers: BTreeMap<String, Answered>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Corrected,
    Answered,
    Confirmed,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Corrected => "corrected",
            Source::Answered => "answered",
            Source::Confirmed => "confirmed",
        }
    }
}

/// Keep `truth` as the example of `question` on `item`, from the sort run that answered it:
/// `artifact` when given, else the latest passing sort of the item that asked it. Nothing is
/// kept when no sort answered it. `true` when a row was written.
pub async fn record(
    conn: &mut PgConnection,
    item: &ItemRow,
    question: &str,
    source: Source,
    truth: Value,
    artifact: Option<Uuid>,
) -> AppResult<bool> {
    let found: Option<(Uuid, Json<Sent>)> = sqlx::query_as(
        "SELECT id, sort_state FROM artifacts WHERE item_id = $1 AND station = 'sort' \
         AND verdict = 'pass' AND sort_state -> 'answers' ? $2 AND ($3::uuid IS NULL OR id = $3) \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(item.id)
    .bind(question)
    .bind(artifact)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((artifact_id, Json(sent))) = found else {
        return Ok(false);
    };
    let Some(answer) = sent.answers.get(question) else {
        return Ok(false);
    };
    // A confirmation never replaces what a person said.
    let written = sqlx::query(
        "INSERT INTO sort_examples (org_id, item_id, question, source, state, sort_version, \
           artifact_id, answer, confidence, probabilities, truth) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (item_id, question) DO UPDATE SET source = EXCLUDED.source, \
           state = EXCLUDED.state, sort_version = EXCLUDED.sort_version, \
           artifact_id = EXCLUDED.artifact_id, answer = EXCLUDED.answer, \
           confidence = EXCLUDED.confidence, probabilities = EXCLUDED.probabilities, \
           truth = EXCLUDED.truth, recorded_at = now() \
         WHERE EXCLUDED.source <> 'confirmed' OR sort_examples.source = 'confirmed'",
    )
    .bind(item.org_id)
    .bind(item.id)
    .bind(question)
    .bind(source.as_str())
    .bind(&sent.state)
    .bind(sent.sort_version)
    .bind(artifact_id)
    .bind(&answer.answer)
    .bind(answer.confidence)
    .bind(Json(&answer.probabilities))
    .bind(truth)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(written > 0)
}

/// Whether the latest change of `item`'s priority was the sort's.
pub async fn sort_set_priority(conn: &mut PgConnection, item_id: Uuid) -> AppResult<bool> {
    let by: Option<Option<String>> = sqlx::query_scalar(
        "SELECT CASE WHEN actor_kind = 'system' THEN data ->> 'by' END FROM events \
         WHERE item_id = $1 AND kind = 'priority' ORDER BY id DESC LIMIT 1",
    )
    .bind(item_id)
    .fetch_optional(conn)
    .await?;
    Ok(by.flatten().as_deref() == Some("sort"))
}

/// Whether the board ever set or replaced a label of `group` on the item, by one of `by`:
/// `sort` (its run), `settled` (its answer to a decision nobody answered).
async fn sort_labelled(
    conn: &mut PgConnection,
    item_id: Uuid,
    group: &str,
    by: &[&str],
) -> AppResult<bool> {
    let by: Vec<String> = by.iter().map(|b| (*b).to_owned()).collect();
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM events WHERE item_id = $1 AND kind = 'labels' \
           AND actor_kind = 'system' AND data ->> 'by' = ANY($3) AND data ->> 'group' = $2)",
    )
    .bind(item_id)
    .bind(group)
    .bind(&by)
    .fetch_one(conn)
    .await?)
}

/// The label of `group` among `labels`: `none` when there is none, `None` when there are
/// several (no single truth).
fn group_truth(group: &sort::LabelGroup, labels: &[String]) -> Option<String> {
    let members = group.labels();
    let held: Vec<&String> = labels.iter().filter(|l| members.contains(l)).collect();
    match held.as_slice() {
        [] => Some(sort::NONE.to_owned()),
        [one] => Some((*one).clone()),
        _ => None,
    }
}

/// A person changed `item`'s labels (`item` as it was before): each group the sort had
/// labelled and the change touched becomes a `corrected` example.
pub async fn labels_corrected(
    conn: &mut PgConnection,
    item: &ItemRow,
    added: &[String],
    removed: &[String],
) -> AppResult<()> {
    let Some((_, file)) = sort::file(conn, item.org_id).await? else {
        return Ok(());
    };
    let after: Vec<String> = item
        .labels
        .iter()
        .filter(|l| !removed.contains(l))
        .chain(added)
        .cloned()
        .collect();
    for g in &file.labels {
        let members = g.labels();
        let touched = added.iter().chain(removed).any(|l| members.contains(l));
        // A person correcting what the board settled corrects the sort's likeliest answer too.
        if !touched || !sort_labelled(conn, item.id, &g.name, &["sort", "settled"]).await? {
            continue;
        }
        if let Some(truth) = group_truth(g, &after) {
            record(
                conn,
                item,
                &label_question(&g.name),
                Source::Corrected,
                json!(truth),
                None,
            )
            .await?;
        }
    }
    Ok(())
}

/// A person set `item`'s priority to `to` where the sort had set it.
pub async fn priority_corrected(
    conn: &mut PgConnection,
    item: &ItemRow,
    to: &str,
) -> AppResult<()> {
    record(conn, item, PRIORITY, Source::Corrected, json!(to), None).await?;
    Ok(())
}

/// Staff chose `now` for `station` where the sort had chosen: the truth is the complexity
/// level whose tier for that station is `now`, else the raw choice (left out of the replay).
pub async fn thinking_corrected(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
    now: &Thinking,
) -> AppResult<()> {
    if now.is_empty() {
        return Ok(());
    }
    let Some((_, file)) = sort::file(conn, item.org_id).await? else {
        return Ok(());
    };
    let level = file.thinking.as_ref().and_then(|t| {
        t.complexity
            .iter()
            .find(|l| l.stations.get(&station) == Some(now))
    });
    let truth = match level {
        Some(l) => json!(l.level),
        None => json!({ "station": station, "model": now.model, "effort": now.effort }),
    };
    record(conn, item, COMPLEXITY, Source::Corrected, truth, None).await?;
    Ok(())
}

/// `item_id` closed as done: each mark the sort set and nobody changed since becomes a
/// `confirmed` example.
pub async fn confirm(conn: &mut PgConnection, item_id: Uuid) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, false).await?;
    if item.outcome.as_deref() != Some(Outcome::Done.as_str()) || item.is_epic() || item.is_part() {
        return Ok(());
    }
    let Some((_, file)) = sort::file(conn, item.org_id).await? else {
        return Ok(());
    };
    for g in &file.labels {
        let pinned: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE item_id = $1 AND kind = 'labels' \
               AND actor_kind <> 'system' \
               AND ((data -> 'added') ?| $2 OR (data -> 'removed') ?| $2 OR data ->> 'group' = $3))",
        )
        .bind(item.id)
        .bind(g.labels())
        .bind(&g.name)
        .fetch_one(&mut *conn)
        .await?;
        // What the board settled and nobody changed confirms nothing.
        if pinned || !sort_labelled(conn, item.id, &g.name, &["sort"]).await? {
            continue;
        }
        if let Some(truth) = group_truth(g, &item.labels) {
            let q = label_question(&g.name);
            record(conn, &item, &q, Source::Confirmed, json!(truth), None).await?;
        }
    }
    if file.priority.is_some() && sort_set_priority(conn, item.id).await? {
        let truth = json!(item.priority);
        record(conn, &item, PRIORITY, Source::Confirmed, truth, None).await?;
    }
    let sorted = THINKING_STATIONS.iter().any(|k| {
        item.thinking
            .0
            .get(k)
            .is_some_and(|c| c.sort.is_some() && c.staff.is_none())
    });
    if sorted {
        // The level the sort set them from is its latest complexity answer.
        let level: Option<String> = sqlx::query_scalar(
            "SELECT sort_state -> 'answers' -> 'complexity' ->> 'answer' FROM artifacts \
             WHERE item_id = $1 AND station = 'sort' AND verdict = 'pass' \
               AND sort_state -> 'answers' ? 'complexity' \
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(item.id)
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
        if let Some(level) = level {
            record(
                conn,
                &item,
                COMPLEXITY,
                Source::Confirmed,
                json!(level),
                None,
            )
            .await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_group_has_one_truth_or_none() {
        let g: sort::LabelGroup = serde_json::from_value(json!({
            "name": "type", "instructions": "x",
            "options": [ { "label": "error", "criteria": "e" },
                         { "label": "feature", "criteria": "f" } ]
        }))
        .unwrap();
        let l = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(group_truth(&g, &l(&["gdpr"])), Some("none".to_owned()));
        assert_eq!(
            group_truth(&g, &l(&["gdpr", "feature"])),
            Some("feature".to_owned())
        );
        assert_eq!(group_truth(&g, &l(&["error", "feature"])), None);
    }
}
