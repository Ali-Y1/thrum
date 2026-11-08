//! Which model and effort each station runs with on an item: what an earlier
//! artifact asked of it, what staff chose, and the workflow step as default and ceiling.
//!
//! The board's sort keeps what it chose for plan, spec, build and review beside
//! them: below staff and an artifact's ask, above the step, capped by the step.
//!
//! A passing artifact's `next` is kept on the item for the next station of the chain
//! (triage → plan → spec → build → check → review → verify → release → close, skipping the
//! ones the workflow does not run); a spec's `parts[].thinking` on each part for its build.
//! The choice stays until something replaces it, so a rerun or a send back runs with it too.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{Effort, ModelFamily, StationKind, StationStep, Thinking, Verdict, Workflow};
use thrum_protocol::{Artifact, ChosenBy};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::board::parts;
use crate::db::{self, ItemRow};
use crate::error::{AppError, AppResult};

/// What is kept for one station on one item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    /// What an artifact asked: a passing artifact's `next`, or a spec's `parts[].thinking`.
    /// The step caps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Thinking>,
    /// The artifact that asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<Uuid>,
    /// Staff's override: what it names applies uncapped, the rest is the step's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staff: Option<Thinking>,
    /// What the board's sort chose from the item's complexity. The step caps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort: Option<Thinking>,
}

impl Chosen {
    fn is_empty(&self) -> bool {
        self.ask.is_none() && self.staff.is_none() && self.sort.is_none()
    }
}

/// What a station run gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub thinking: Thinking,
    pub chosen_by: ChosenBy,
    pub capped: bool,
}

/// What a station on `step` runs with: staff's override, uncapped; else the artifact's ask,
/// capped by the step; else the sort's choice, capped by the step; else the step's
/// own. An ask or a sort that names nothing that counts (a model of no known family, or any
/// model under a step whose own has none) leaves it to the next.
pub fn resolve(chosen: Option<&Chosen>, step: &StationStep) -> Resolved {
    let own = step.thinking();
    if let Some(staff) = chosen.and_then(|c| c.staff.as_ref()) {
        return Resolved {
            thinking: Thinking {
                model: staff.model.clone().or(own.model),
                effort: staff.effort.or(own.effort),
            },
            chosen_by: ChosenBy::Staff,
            capped: false,
        };
    }
    let asks = [
        (chosen.and_then(|c| c.ask.as_ref()), ChosenBy::Artifact),
        (chosen.and_then(|c| c.sort.as_ref()), ChosenBy::Sort),
    ];
    for (ask, by) in asks {
        if let Some(ask) = ask.filter(|a| counts(a, &own)) {
            let applied = ask.capped_by(&own);
            return Resolved {
                thinking: applied.thinking,
                chosen_by: by,
                capped: applied.capped,
            };
        }
    }
    Resolved {
        thinking: own,
        chosen_by: ChosenBy::Step,
        capped: false,
    }
}

/// Whether `ask` changes anything [`Thinking::capped_by`] would look at: an effort, or a model
/// of a known family under a ceiling that has none or one of a known family.
fn counts(ask: &Thinking, ceiling: &Thinking) -> bool {
    let model = ask.model.as_deref().and_then(ModelFamily::of).is_some()
        && ceiling
            .model
            .as_deref()
            .is_none_or(|m| ModelFamily::of(m).is_some());
    ask.effort.is_some() || model
}

/// The station after `after` in the chain that `workflow` runs.
pub fn next_station(workflow: &Workflow, after: StationKind) -> Option<StationKind> {
    StationKind::ALL
        .into_iter()
        .skip_while(|k| *k != after)
        .skip(1)
        .find(|k| workflow.column_of(*k).is_some())
}

async fn store(
    conn: &mut PgConnection,
    item_id: Uuid,
    station: StationKind,
    change: impl FnOnce(&mut Chosen),
) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, false).await?;
    let mut all = item.thinking.0.clone();
    let mut chosen = all.remove(&station).unwrap_or_default();
    change(&mut chosen);
    if !chosen.is_empty() {
        all.insert(station, chosen);
    }
    sqlx::query("UPDATE items SET thinking = $2 WHERE id = $1")
        .bind(item_id)
        .bind(Json(&all))
        .execute(conn)
        .await?;
    Ok(())
}

/// What `station` on `item` runs with as kept: its own choices, and for a part the sort of
/// its parent when it has none of its own (a part is never sorted).
pub async fn chosen_for(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<Option<Chosen>> {
    let mut chosen = item.thinking.0.get(&station).cloned();
    if let Some(parent) = item.parent_id {
        let parent = db::item_by_id(conn, parent, false).await?;
        let sorted = parent.thinking.0.get(&station).and_then(|c| c.sort.clone());
        if let Some(sorted) = sorted {
            let own = chosen.get_or_insert_with(Chosen::default);
            own.sort.get_or_insert(sorted);
        }
    }
    Ok(chosen)
}

/// The sort chose `thinking` for `station` on `item`. Nothing changes, and `false`
/// comes back, when staff chose that station's or the sort chose the same before.
pub async fn set_by_sort(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
    thinking: &Thinking,
) -> AppResult<bool> {
    let kept = item.thinking.0.get(&station);
    if kept.is_some_and(|c| c.staff.is_some())
        || kept.and_then(|c| c.sort.as_ref()) == Some(thinking)
    {
        return Ok(false);
    }
    store(conn, item.id, station, |c| c.sort = Some(thinking.clone())).await?;
    Ok(true)
}

/// A passing artifact on `item` asked the next station for a model and an effort: keep it
/// where that station runs, the part for its build, check and review, the parent for the
/// others. Before the next station is queued, so it runs with it.
pub async fn record_next(
    conn: &mut PgConnection,
    workflow: &Workflow,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    let Some(next) = artifact.next.as_ref().filter(|t| !t.is_empty()) else {
        return Ok(());
    };
    if artifact.verdict != Verdict::Pass {
        return Ok(());
    }
    let Some(station) = next_station(workflow, artifact.station.kind) else {
        return Ok(());
    };
    let target = match item.parent_id {
        Some(parent) if !station.runs_on_part() => parent,
        _ => item.id,
    };
    store(conn, target, station, |c| {
        c.ask = Some(next.clone());
        c.artifact = Some(artifact.id);
    })
    .await?;
    engine::event(
        conn,
        target,
        "thinking",
        Actor::agent(),
        json!({
            "station": station, "model": next.model, "effort": next.effort,
            "by": "artifact", "artifact_id": artifact.id, "from": artifact.station.kind,
        }),
    )
    .await
}

/// A part's build starts from what its spec asked for it, else what the spec asked of the
/// item's build; staff's override of the item's build carries over.
pub async fn inherit_build(
    conn: &mut PgConnection,
    parent: &ItemRow,
    part_id: Uuid,
    asked: Option<&thrum_lifecycle::Thinking>,
    spec_id: Option<Uuid>,
) -> AppResult<()> {
    let item_build = parent
        .thinking
        .0
        .get(&StationKind::Build)
        .cloned()
        .unwrap_or_default();
    let own = asked.filter(|t| !t.is_empty());
    let chosen = Chosen {
        ask: own.cloned().or(item_build.ask),
        artifact: if own.is_some() {
            spec_id
        } else {
            item_build.artifact
        },
        staff: item_build.staff,
        // A part reads its parent's sort as it runs ([`chosen_for`]).
        sort: None,
    };
    if chosen.is_empty() {
        return Ok(());
    }
    store(conn, part_id, StationKind::Build, |c| *c = chosen).await
}

/// One half of a staff override: left as it is, cleared, or set.
pub type Patch<T> = Option<Option<T>>;

/// Staff choose `station`'s model and effort on `item`, uncapped. A half given as `None`
/// clears it; with both cleared, the artifact's ask (or the step) applies again.
pub async fn set_by_staff(
    conn: &mut PgConnection,
    org: &db::OrgRow,
    item: &ItemRow,
    station: StationKind,
    model: Patch<String>,
    effort: Patch<Effort>,
    actor: Actor,
) -> AppResult<()> {
    if item.is_epic() {
        return Err(AppError::invalid(
            format!(
                "{} is an epic: it runs no stations; its members do",
                item.key
            ),
            Vec::new(),
        ));
    }
    if org.workflow.column_of(station).is_none() {
        return Err(AppError::invalid(
            format!("the {station} station is not in this org's workflow"),
            Vec::new(),
        ));
    }
    let split = parts::has_parts(conn, item.id).await?;
    if !parts::station_runs(item, split, station) {
        let on = if item.is_part() {
            "its item"
        } else {
            "its parts"
        };
        return Err(AppError::invalid(
            format!(
                "the {station} station does not run on {}: set it on {on}",
                item.key
            ),
            Vec::new(),
        ));
    }
    let model = match model {
        Some(Some(m)) if m.trim().is_empty() => {
            return Err(AppError::invalid(
                "a model is a name such as sonnet or claude-opus-5-5",
                Vec::new(),
            ));
        }
        Some(m) => Some(m.map(|m| m.trim().to_owned())),
        None => None,
    };
    // The sort chose this station's and no person had: a change corrects it.
    let kept = item.thinking.0.get(&station);
    let corrects = kept.is_some_and(|c| c.sort.is_some() && c.staff.is_none());
    let mut now = None;
    store(conn, item.id, station, |c| {
        let mut staff = c.staff.take().unwrap_or_default();
        if let Some(m) = model {
            staff.model = m;
        }
        if let Some(e) = effort {
            staff.effort = e;
        }
        if !staff.is_empty() {
            c.staff = Some(staff.clone());
        }
        now = Some(staff);
    })
    .await?;
    let now = now.unwrap_or_default();
    engine::event(
        conn,
        item.id,
        "thinking",
        actor,
        json!({ "station": station, "model": now.model, "effort": now.effort, "by": "staff" }),
    )
    .await?;
    if corrects {
        crate::triage::examples::thinking_corrected(conn, item, station, &now).await?;
    }
    Ok(())
}

/// What each station that runs on `item` would run with now, in the chain's order.
#[derive(Debug, Serialize)]
pub struct ThinkingView {
    pub station: StationKind,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub chosen_by: ChosenBy,
    /// An artifact asked for more than the step allows.
    pub capped: bool,
    /// What an artifact asked, and which one.
    pub ask: Option<Thinking>,
    pub artifact_id: Option<Uuid>,
    /// Staff's override.
    pub staff: Option<Thinking>,
    /// What the board's sort chose.
    pub sort: Option<Thinking>,
}

pub fn views(workflow: &Workflow, item: &ItemRow, split: bool) -> Vec<ThinkingView> {
    let kept: &BTreeMap<StationKind, Chosen> = &item.thinking.0;
    StationKind::ALL
        .into_iter()
        .filter(|k| parts::station_runs(item, split, *k))
        .filter_map(|k| {
            let column = workflow.column_of(k)?;
            let (_, step) = workflow.step(column, k)?;
            let chosen = kept.get(&k);
            let r = resolve(chosen, step);
            Some(ThinkingView {
                station: k,
                model: r.thinking.model,
                effort: r.thinking.effort,
                chosen_by: r.chosen_by,
                capped: r.capped,
                ask: chosen.and_then(|c| c.ask.clone()),
                artifact_id: chosen.and_then(|c| c.artifact),
                staff: chosen.and_then(|c| c.staff.clone()),
                sort: chosen.and_then(|c| c.sort.clone()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(model: Option<&str>, effort: Option<Effort>) -> StationStep {
        let mut s = Workflow::standard().stations_in(thrum_lifecycle::State::Build)[0].clone();
        s.model = model.map(str::to_owned);
        s.effort = effort;
        s
    }

    fn think(model: Option<&str>, effort: Option<Effort>) -> Thinking {
        Thinking {
            model: model.map(str::to_owned),
            effort,
        }
    }

    fn asked(t: Thinking) -> Chosen {
        Chosen {
            ask: Some(t),
            ..Chosen::default()
        }
    }

    #[test]
    fn the_sort_comes_after_staff_and_the_ask_and_the_step_caps_it() {
        let s = step(Some("sonnet"), Some(Effort::High));
        let sorted = Chosen {
            sort: Some(think(Some("opus"), Some(Effort::Medium))),
            ..Chosen::default()
        };
        let r = resolve(Some(&sorted), &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("sonnet"), Some(Effort::Medium)),
                ChosenBy::Sort,
                true
            )
        );
        let mut both = sorted.clone();
        both.ask = Some(think(None, Some(Effort::Low)));
        let r = resolve(Some(&both), &s);
        assert_eq!(r.chosen_by, ChosenBy::Artifact);
        both.staff = Some(think(Some("opus"), None));
        let r = resolve(Some(&both), &s);
        assert_eq!(
            (r.thinking, r.chosen_by),
            (think(Some("opus"), Some(Effort::High)), ChosenBy::Staff)
        );
        // A sort that names nothing that counts leaves it to the step.
        let odd = Chosen {
            sort: Some(think(Some("gpt-5"), None)),
            ..Chosen::default()
        };
        assert_eq!(resolve(Some(&odd), &s).chosen_by, ChosenBy::Step);
    }

    #[test]
    fn staff_then_ask_then_step() {
        let s = step(Some("sonnet"), Some(Effort::High));
        let r = resolve(None, &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("sonnet"), Some(Effort::High)),
                ChosenBy::Step,
                false
            )
        );
        let r = resolve(Some(&asked(think(Some("opus"), Some(Effort::Low)))), &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("sonnet"), Some(Effort::Low)),
                ChosenBy::Artifact,
                true
            )
        );
        let r = resolve(Some(&asked(think(Some("haiku"), None))), &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("haiku"), Some(Effort::High)),
                ChosenBy::Artifact,
                false
            )
        );
        let mut both = asked(think(Some("haiku"), None));
        both.staff = Some(think(Some("opus"), None));
        let r = resolve(Some(&both), &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("opus"), Some(Effort::High)),
                ChosenBy::Staff,
                false
            )
        );
    }

    #[test]
    fn an_ask_that_counts_for_nothing_leaves_it_to_the_step() {
        let s = step(Some("fable"), None);
        let r = resolve(Some(&asked(think(Some("haiku"), None))), &s);
        assert_eq!(
            (r.thinking, r.chosen_by),
            (think(Some("fable"), None), ChosenBy::Step)
        );
        let s = step(Some("sonnet"), None);
        let r = resolve(Some(&asked(think(Some("gpt-5"), None))), &s);
        assert_eq!(r.chosen_by, ChosenBy::Step);
        // An effort still counts under a model of no known family.
        let s = step(Some("fable"), Some(Effort::Medium));
        let r = resolve(Some(&asked(think(Some("opus"), Some(Effort::Max)))), &s);
        assert_eq!(
            (r.thinking, r.chosen_by, r.capped),
            (
                think(Some("fable"), Some(Effort::Medium)),
                ChosenBy::Artifact,
                true
            )
        );
    }

    #[test]
    fn the_chain_skips_what_the_workflow_does_not_run() {
        let w = Workflow::standard();
        assert_eq!(
            next_station(&w, StationKind::Triage),
            Some(StationKind::Plan)
        );
        assert_eq!(
            next_station(&w, StationKind::Spec),
            Some(StationKind::Build)
        );
        assert_eq!(next_station(&w, StationKind::Close), None);
        let mut lean = w.clone();
        for steps in lean.stations.values_mut() {
            steps.retain(|s| s.station != StationKind::Check);
        }
        assert_eq!(
            next_station(&lean, StationKind::Build),
            Some(StationKind::Review)
        );
    }
}
