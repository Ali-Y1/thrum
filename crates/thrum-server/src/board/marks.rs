//! An item's priority and labels: staff set them by hand, the board sorts its
//! columns by the priority and the runners take the most urgent job first.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;

use thrum_lifecycle::ActorKind;

use crate::board::engine::{self, Actor};
use crate::db::ItemRow;
use crate::error::{AppError, AppResult};
use crate::triage::examples;

/// How soon an item should be worked on. `normal` unless staff say otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Urgent,
    High,
    Normal,
    Low,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Priority::Urgent => "urgent",
            Priority::High => "high",
            Priority::Normal => "normal",
            Priority::Low => "low",
        }
    }

    pub fn parse(s: &str) -> Option<Priority> {
        match s {
            "urgent" => Some(Priority::Urgent),
            "high" => Some(Priority::High),
            "normal" => Some(Priority::Normal),
            "low" => Some(Priority::Low),
            _ => None,
        }
    }

    /// A Jira priority, as the import finds it: Highest → urgent, Lowest → low.
    pub fn from_jira(name: &str) -> Priority {
        match name.trim().to_ascii_lowercase().as_str() {
            "highest" | "blocker" | "critical" => Priority::Urgent,
            "high" | "major" => Priority::High,
            "low" | "lowest" | "minor" | "trivial" => Priority::Low,
            _ => Priority::Normal,
        }
    }
}

/// At most this many labels on an item, each at most [`LABEL_MAX`] characters.
pub const LABELS_MAX: usize = 20;
pub const LABEL_MAX: usize = 40;

/// The labels as stored: trimmed, lower case, sorted, without duplicates. A label is
/// letters, digits, `-`, `_`, `:` and `.`, so it reads the same in a URL, a terminal and
/// a filter. Every refused label is named at once.
pub fn normalize_labels(labels: &[String]) -> Result<Vec<String>, Vec<String>> {
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for raw in labels {
        let l = raw.trim().to_lowercase();
        if l.is_empty() {
            problems.push("a label is empty".to_owned());
        } else if l.chars().count() > LABEL_MAX {
            problems.push(format!("{l:?} is longer than {LABEL_MAX} characters"));
        } else if !l
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
        {
            problems.push(format!(
                "{l:?}: a label is letters, digits, '-', '_', ':' and '.'"
            ));
        } else {
            out.push(l);
        }
    }
    out.sort();
    out.dedup();
    if out.len() > LABELS_MAX {
        problems.push(format!("an item takes at most {LABELS_MAX} labels"));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// Set an item's priority; a part runs at its parent's and refuses one of its own.
pub async fn set_priority(
    conn: &mut PgConnection,
    item: &ItemRow,
    to: Priority,
    reason: Option<&str>,
    actor: Actor,
) -> AppResult<()> {
    if item.is_part() {
        return Err(AppError::invalid(
            format!("{} is a part: it runs at its parent's priority", item.key),
            Vec::new(),
        ));
    }
    let corrects = is_person(actor) && examples::sort_set_priority(conn, item.id).await?;
    let Some(mut data) = apply_priority(conn, item, to).await? else {
        return Ok(());
    };
    if let Some(r) = reason.map(str::trim).filter(|r| !r.is_empty()) {
        data["reason"] = json!(r);
    }
    engine::event(conn, item.id, "priority", actor, data).await?;
    // A person corrected the sort.
    if corrects {
        examples::priority_corrected(conn, item, to.as_str()).await?;
    }
    Ok(())
}

/// Whether a person made the change, which may correct the sort.
fn is_person(actor: Actor) -> bool {
    matches!(
        actor.kind,
        ActorKind::Staff | ActorKind::Reporter | ActorKind::Tester
    )
}

/// Store `to` as the item's priority: the event's `from` and `to`, `None` when it is the
/// priority already. The caller records the event.
pub(crate) async fn apply_priority(
    conn: &mut PgConnection,
    item: &ItemRow,
    to: Priority,
) -> AppResult<Option<Value>> {
    let from = item.priority.as_str();
    if from == to.as_str() {
        return Ok(None);
    }
    sqlx::query("UPDATE items SET priority = $2, updated_at = now() WHERE id = $1")
        .bind(item.id)
        .bind(to.as_str())
        .execute(&mut *conn)
        .await?;
    Ok(Some(json!({ "from": from, "to": to.as_str() })))
}

/// Add and remove labels in one change; the event names what changed, nothing when nothing
/// did.
pub async fn change_labels(
    conn: &mut PgConnection,
    item: &ItemRow,
    add: &[String],
    remove: &[String],
    actor: Actor,
) -> AppResult<()> {
    let Some(data) = apply_labels(conn, item, add, remove).await? else {
        return Ok(());
    };
    let strings = |k: &str| -> Vec<String> {
        data[k]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (added, removed) = (strings("added"), strings("removed"));
    engine::event(conn, item.id, "labels", actor, data).await?;
    // A person corrected the sort in a group it had labelled.
    if is_person(actor) {
        examples::labels_corrected(conn, item, &added, &removed).await?;
    }
    Ok(())
}

/// Store the labels with `add` added and `remove` removed: the event's `added` and
/// `removed`, `None` when nothing changed. The caller records the event.
pub(crate) async fn apply_labels(
    conn: &mut PgConnection,
    item: &ItemRow,
    add: &[String],
    remove: &[String],
) -> AppResult<Option<Value>> {
    let add = normalize_labels(add).map_err(|p| AppError::invalid("the labels were refused", p))?;
    let remove: Vec<String> = remove.iter().map(|l| l.trim().to_lowercase()).collect();
    let mut next: Vec<String> = item
        .labels
        .iter()
        .filter(|l| !remove.contains(l))
        .cloned()
        .chain(add.iter().cloned())
        .collect();
    next.sort();
    next.dedup();
    if next.len() > LABELS_MAX {
        return Err(AppError::invalid(
            "the labels were refused",
            vec![format!("an item takes at most {LABELS_MAX} labels")],
        ));
    }
    let added: Vec<&String> = next.iter().filter(|l| !item.labels.contains(l)).collect();
    let removed: Vec<&String> = item.labels.iter().filter(|l| !next.contains(l)).collect();
    if added.is_empty() && removed.is_empty() {
        return Ok(None);
    }
    let data = json!({ "added": added, "removed": removed });
    sqlx::query("UPDATE items SET labels = $2, updated_at = now() WHERE id = $1")
        .bind(item.id)
        .bind(&next)
        .execute(&mut *conn)
        .await?;
    Ok(Some(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_trimmed_lowered_sorted_and_deduplicated() {
        let got = normalize_labels(&[" Money".into(), "gdpr".into(), "money".into()]);
        assert_eq!(got, Ok(vec!["gdpr".to_owned(), "money".to_owned()]));
    }

    #[test]
    fn every_bad_label_is_named() {
        let long = "x".repeat(LABEL_MAX + 1);
        let got = normalize_labels(&["".into(), "two words".into(), long.clone()]);
        assert_eq!(
            got,
            Err(vec![
                "a label is empty".to_owned(),
                "\"two words\": a label is letters, digits, '-', '_', ':' and '.'".to_owned(),
                format!("{long:?} is longer than {LABEL_MAX} characters"),
            ])
        );
    }

    #[test]
    fn priorities_sort_urgent_first() {
        let mut p = vec![
            Priority::Low,
            Priority::Urgent,
            Priority::Normal,
            Priority::High,
        ];
        p.sort();
        assert_eq!(
            p,
            vec![
                Priority::Urgent,
                Priority::High,
                Priority::Normal,
                Priority::Low
            ]
        );
        for q in &p {
            assert_eq!(Priority::parse(q.as_str()), Some(*q));
        }
    }

    #[test]
    fn jira_priorities_map() {
        assert_eq!(Priority::from_jira("Highest"), Priority::Urgent);
        assert_eq!(Priority::from_jira("High"), Priority::High);
        assert_eq!(Priority::from_jira("Medium"), Priority::Normal);
        assert_eq!(Priority::from_jira("Lowest"), Priority::Low);
    }
}
