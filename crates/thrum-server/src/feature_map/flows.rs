//! The feature map's flows: named paths through the map's actions, "Issue a ticket
//! invoice" as the steps a person takes, each on a screen of the map and through one of its
//! actions.
//!
//! - **Walked by verify, named by staff.** A verify run's report names the flow it walked
//!   ([`observe`]): a new one is added, a known one is walked again for that run's item. Staff
//!   add, edit and delete flows ([`edit`], [`delete`]).
//! - **Staff's fields stand.** A flow's title, summary and steps are staff's once they change
//!   them; a run that walked it otherwise leaves a proposal, accepted or dismissed
//!   ([`decide`]), exactly as an entry's fields.
//! - **Whether a step holds is read, never stored.** A step is stale when its screen or its
//!   action is stale, or is no longer in the map; a flow with such a step is stale.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_protocol::feature_map::{TEXT_MAX, TITLE_MAX};
use thrum_protocol::{
    ActionKind, FeatureMapReport, FlowStep, MapFlow, MapFlowStep, MapStatus, step_problems,
};
use uuid::Uuid;

use super::{
    EntryRow, Observed, Offered, Place, ProposalView, Shared, Source, StoredProposal, bump,
    lock_map, log_of, next_version, proposal_views, trimmed,
};
use crate::db::ProjectRow;
use crate::error::{AppError, AppResult};

/// The fields of a flow staff edit and runs observe, in their order.
const FIELDS: [&str; 3] = ["title", "summary", "steps"];

#[derive(Debug, Clone, sqlx::FromRow)]
pub(super) struct FlowRow {
    id: Uuid,
    pub(super) slug: String,
    pub(super) title: String,
    pub(super) summary: Option<String>,
    steps: Json<Vec<FlowStep>>,
    staff_fields: Vec<String>,
    proposals: Json<BTreeMap<String, StoredProposal>>,
    walked_at: Option<DateTime<Utc>>,
    walked_item: Option<String>,
    edited_by_name: Option<String>,
    edited_at: Option<DateTime<Utc>>,
    version: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

const COLUMNS: &str = "f.id, f.slug, f.title, f.summary, f.steps, f.staff_fields, f.proposals, \
    f.walked_at, wi.key AS walked_item, eu.name AS edited_by_name, f.edited_at, f.version, \
    f.created_at, f.updated_at";
const FROM: &str = "feature_map_flows f LEFT JOIN items wi ON wi.id = f.walked_item_id \
    LEFT JOIN users eu ON eu.id = f.edited_by";

/// What a flow says, as staff and runs write it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Content {
    title: String,
    summary: Option<String>,
    steps: Vec<FlowStep>,
}

impl Content {
    fn get(&self, field: &str) -> Value {
        match field {
            "title" => json!(self.title),
            "summary" => json!(self.summary),
            _ => json!(self.steps),
        }
    }

    fn set(&mut self, field: &str, value: Value) {
        match field {
            "title" => super::put(&mut self.title, value),
            "summary" => super::put(&mut self.summary, value),
            _ => super::put(&mut self.steps, value),
        }
    }

    fn all(&self) -> Value {
        json!({ "title": self.title, "summary": self.summary, "steps": self.steps })
    }
}

/// A step as it is kept: its texts without the space around them, an empty one none.
fn tidy(steps: &[FlowStep]) -> Vec<FlowStep> {
    let text = |o: &Option<String>| o.as_deref().map(trimmed).filter(|t| !t.is_empty());
    steps
        .iter()
        .map(|s| FlowStep {
            entry: trimmed(&s.entry),
            action: text(&s.action),
            note: text(&s.note),
        })
        .collect()
}

/// Why `step` no longer holds on the map as `entries` has it, when it does not.
fn stale(step: &FlowStep, entries: &BTreeMap<&str, &EntryRow>) -> Option<String> {
    let Some(entry) = entries.get(step.entry.as_str()) else {
        return Some(format!("{} is not in the map", step.entry));
    };
    if entry.status() == MapStatus::Stale {
        return Some(match &entry.status_reason {
            Some(why) => format!("{} is stale: {why}", entry.title),
            None => format!("{} is stale", entry.title),
        });
    }
    let label = step.action.as_deref()?;
    match entry.action(label) {
        None => Some(format!(
            "{} has no action {label:?} in the map",
            entry.title
        )),
        Some(action) if action.status() == MapStatus::Stale => Some(match &action.status_reason {
            Some(why) => format!("{label:?} is stale: {why}"),
            None => format!("{label:?} is stale"),
        }),
        Some(_) => None,
    }
}

/// docs/api.md `FlowStep`, as the map reads it: the step, what its action is and where it
/// leads, and why it no longer holds.
#[derive(Debug, Clone, Serialize)]
pub struct StepView {
    pub entry: String,
    /// The entry's title; `None` when it is no longer in the map.
    pub entry_title: Option<String>,
    pub action: Option<String>,
    pub note: Option<String>,
    /// What the action is, where it leads and whether it changes data, from the map.
    pub kind: Option<ActionKind>,
    pub to: Option<String>,
    pub state: Option<String>,
    pub changes_data: bool,
    pub stale: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct WalkedView {
    pub at: DateTime<Utc>,
    pub item: Option<String>,
}

/// docs/api.md `MapFlow`.
#[derive(Debug, Clone, Serialize)]
pub struct FlowView {
    pub slug: String,
    pub title: String,
    pub summary: Option<String>,
    pub steps: Vec<StepView>,
    /// `stale` when a step no longer holds.
    pub status: MapStatus,
    pub walked: Option<WalkedView>,
    pub staff_fields: Vec<String>,
    pub proposals: Vec<ProposalView>,
    pub edited_by: Option<String>,
    pub edited_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
}

impl FlowRow {
    fn content(&self) -> Content {
        Content {
            title: self.title.clone(),
            summary: self.summary.clone(),
            steps: self.steps.0.clone(),
        }
    }

    fn view(self, entries: &BTreeMap<&str, &EntryRow>) -> FlowView {
        let steps: Vec<StepView> = self
            .steps
            .0
            .iter()
            .map(|s| {
                let entry = entries.get(s.entry.as_str());
                let action = entry.and_then(|e| s.action.as_deref().and_then(|l| e.action(l)));
                StepView {
                    entry: s.entry.clone(),
                    entry_title: entry.map(|e| e.title.clone()),
                    action: s.action.clone(),
                    note: s.note.clone(),
                    kind: action.map(|a| a.kind()),
                    to: action.and_then(|a| a.leads_to.clone()),
                    state: action.and_then(|a| a.state.clone()),
                    changes_data: action.is_some_and(|a| a.changes_data),
                    stale: stale(s, entries),
                }
            })
            .collect();
        FlowView {
            status: if steps.iter().any(|s| s.stale.is_some()) {
                MapStatus::Stale
            } else {
                MapStatus::Seen
            },
            steps,
            proposals: proposal_views(FIELDS.into_iter(), &self.proposals.0),
            staff_fields: FIELDS
                .into_iter()
                .filter(|f| self.staff_fields.iter().any(|s| s == f))
                .map(str::to_owned)
                .collect(),
            walked: self.walked_at.map(|at| WalkedView {
                at,
                item: self.walked_item,
            }),
            slug: self.slug,
            title: self.title,
            summary: self.summary,
            edited_by: self.edited_by_name,
            edited_at: self.edited_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
            version: self.version,
        }
    }

    /// The flow as a job carries it in full.
    pub(super) fn for_job(&self, entries: &BTreeMap<&str, &EntryRow>) -> MapFlow {
        let steps: Vec<MapFlowStep> = self
            .steps
            .0
            .iter()
            .map(|s| MapFlowStep {
                entry: s.entry.clone(),
                action: s.action.clone(),
                note: s.note.clone(),
                stale: stale(s, entries),
            })
            .collect();
        MapFlow {
            slug: self.slug.clone(),
            title: self.title.clone(),
            summary: self.summary.clone(),
            status: if steps.iter().any(|s| s.stale.is_some()) {
                MapStatus::Stale
            } else {
                MapStatus::Seen
            },
            steps,
            walked_at: self.walked_at,
            walked_by: self.walked_item.clone(),
        }
    }

    /// The entries its steps are on, each once.
    pub(super) fn entries(&self) -> impl Iterator<Item = &str> {
        self.steps.0.iter().map(|s| s.entry.as_str())
    }
}

/// The entries by slug, for reading whether a flow's steps hold.
pub(super) fn by_slug(entries: &[EntryRow]) -> BTreeMap<&str, &EntryRow> {
    entries.iter().map(|e| (e.slug.as_str(), e)).collect()
}

/// The flows as the map shows them, each step read against `entries`.
pub(super) fn views(rows: Vec<FlowRow>, entries: &[EntryRow]) -> Vec<FlowView> {
    let entries = by_slug(entries);
    rows.into_iter().map(|r| r.view(&entries)).collect()
}

/// The project's flows, by title.
pub(super) async fn all(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Vec<FlowRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE f.project_id = $1 ORDER BY lower(f.title), f.slug"
    ))
    .bind(project_id)
    .fetch_all(conn)
    .await?)
}

async fn flow(
    conn: &mut PgConnection,
    project_id: Uuid,
    slug: &str,
    lock: bool,
) -> AppResult<Option<FlowRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE f.project_id = $1 AND f.slug = $2{}",
        if lock { " FOR UPDATE OF f" } else { "" }
    ))
    .bind(project_id)
    .bind(slug)
    .fetch_optional(conn)
    .await?)
}

async fn flow_view(conn: &mut PgConnection, project_id: Uuid, slug: &str) -> AppResult<FlowView> {
    let row = flow(conn, project_id, slug, false)
        .await?
        .ok_or_else(|| AppError::not_found(format!("no flow {slug} in the feature map")))?;
    let entries = super::entries(conn, project_id).await?;
    Ok(row.view(&by_slug(&entries)))
}

async fn insert(
    conn: &mut PgConnection,
    place: Place,
    id: Uuid,
    slug: &str,
    title: &str,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO feature_map_flows (id, org_id, project_id, slug, title, version) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(place.org_id)
    .bind(place.project_id)
    .bind(slug)
    .bind(title)
    .bind(place.version)
    .execute(conn)
    .await?;
    Ok(())
}

async fn store(
    conn: &mut PgConnection,
    id: Uuid,
    content: &Content,
    staff_fields: &[String],
    proposals: &BTreeMap<String, StoredProposal>,
    version: i32,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_map_flows SET title = $2, summary = $3, steps = $4, staff_fields = $5, \
           proposals = $6, version = $7, updated_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(&content.title)
    .bind(&content.summary)
    .bind(Json(&content.steps))
    .bind(staff_fields)
    .bind(Json(proposals))
    .bind(version)
    .execute(conn)
    .await?;
    Ok(())
}

/// Merge the flows of `report` into the project's map, as `source` walked them: a new flow
/// with a title is added, a known one is walked again, and what the run walked otherwise takes
/// its place unless staff changed it (then it waits as a proposal).
pub(super) async fn observe(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Uuid,
    source: &Source,
    report: &FeatureMapReport,
    version: &mut Option<i32>,
    out: &mut Observed,
) -> AppResult<()> {
    let now = Utc::now();
    for seen in &report.flows {
        let slug = seen.slug.as_str();
        let row = flow(conn, project_id, slug, true).await?;
        let title = seen.title.as_deref().map(trimmed).filter(|t| !t.is_empty());
        let summary = seen
            .summary
            .as_deref()
            .map(trimmed)
            .filter(|t| !t.is_empty());
        let steps = tidy(&seen.steps);
        let Some(row) = row else {
            let Some(title) = title else {
                out.left_out
                    .push(format!("flow {slug}: a new flow without a title"));
                continue;
            };
            let place = Place {
                org_id,
                project_id,
                version: bump(version, conn, project_id).await?,
            };
            let content = Content {
                title,
                summary,
                steps,
            };
            let id = Uuid::new_v4();
            insert(conn, place, id, slug, &content.title).await?;
            store(conn, id, &content, &[], &BTreeMap::new(), place.version).await?;
            walked(conn, id, source).await?;
            log_of(conn, place, "flow", slug, "created", content.all(), source).await?;
            out.flows += 1;
            continue;
        };
        let mut content = row.content();
        let mut proposals = row.proposals.0.clone();
        let mut updated = serde_json::Map::new();
        let mut proposed = serde_json::Map::new();
        let mut shared = Shared {
            staff_fields: &row.staff_fields,
            proposals: &mut proposals,
            source,
            now,
        };
        for (field, value) in [
            ("title", title.map(|t| json!(t))),
            ("summary", summary.map(|s| json!(s))),
            ("steps", Some(json!(steps))),
        ] {
            let Some(value) = value else { continue };
            match shared.offer(field, &content.get(field), value) {
                Offered::Nothing => {}
                Offered::Takes(value) => {
                    content.set(field, value.clone());
                    updated.insert(field.to_owned(), value);
                }
                Offered::Proposed(value) => {
                    proposed.insert(field.to_owned(), value);
                }
            }
        }
        let changed = !updated.is_empty() || !proposed.is_empty() || proposals != row.proposals.0;
        let v = if changed {
            bump(version, conn, project_id).await?
        } else {
            row.version
        };
        let place = Place {
            org_id,
            project_id,
            version: v,
        };
        store(conn, row.id, &content, &row.staff_fields, &proposals, v).await?;
        walked(conn, row.id, source).await?;
        if !updated.is_empty() {
            log_of(
                conn,
                place,
                "flow",
                slug,
                "updated",
                Value::Object(updated),
                source,
            )
            .await?;
        }
        out.proposed += i32::try_from(proposed.len()).unwrap_or(i32::MAX);
        if !proposed.is_empty() {
            log_of(
                conn,
                place,
                "flow",
                slug,
                "proposed",
                Value::Object(proposed),
                source,
            )
            .await?;
        }
        out.flows += 1;
    }
    Ok(())
}

/// Flow `id` was walked now, by `source`'s run.
async fn walked(conn: &mut PgConnection, id: Uuid, source: &Source) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_map_flows SET walked_at = now(), walked_job_id = $2, walked_item_id = $3 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(source.job())
    .bind(source.item())
    .execute(conn)
    .await?;
    Ok(())
}

/// docs/api.md `FlowEdit`: a field left out stays; `""` clears the summary.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowEdit {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub steps: Option<Vec<FlowStep>>,
}

impl FlowEdit {
    /// Every problem, in the order of docs/api.md: the slug, the title, the summary, then the
    /// steps as a report's flow checks them.
    pub fn problems(&self, slug: &str, creating: bool) -> Vec<String> {
        let mut out = Vec::new();
        if !thrum_protocol::is_slug(slug) {
            out.push(format!(
                "slug {slug:?} is not lower-case letters, digits and -, starting with a letter or \
                 digit, at most 64"
            ));
        }
        match self.title.as_deref() {
            None if creating => out.push("a new flow needs a title".to_owned()),
            Some(t) if t.trim().is_empty() => out.push("title cannot be cleared".to_owned()),
            Some(t) if t.chars().count() > TITLE_MAX => {
                out.push(format!("title is longer than {TITLE_MAX} characters"));
            }
            _ => {}
        }
        if self
            .summary
            .as_deref()
            .is_some_and(|s| s.chars().count() > TEXT_MAX)
        {
            out.push(format!("summary is longer than {TEXT_MAX} characters"));
        }
        match &self.steps {
            None if creating => out.push("a new flow needs its steps".to_owned()),
            Some(steps) => out.extend(step_problems(steps)),
            None => {}
        }
        out
    }

    fn values(&self) -> Vec<(&'static str, Value)> {
        let mut out = Vec::new();
        if let Some(title) = &self.title {
            out.push(("title", json!(trimmed(title))));
        }
        if let Some(summary) = &self.summary {
            out.push((
                "summary",
                if summary.trim().is_empty() {
                    Value::Null
                } else {
                    json!(trimmed(summary))
                },
            ));
        }
        if let Some(steps) = &self.steps {
            out.push(("steps", json!(tidy(steps))));
        }
        out
    }
}

/// Staff's edit of flow `slug` of `project` (made when it has none): each field whose value
/// changes becomes staff's and drops its proposal. A step names an entry of the map; its
/// action may be one the map does not have yet, and then reads as stale.
pub async fn edit(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    edit: &FlowEdit,
    by: Uuid,
) -> AppResult<FlowView> {
    lock_map(conn, project.org_id, project.id).await?;
    let row = flow(conn, project.id, slug, true).await?;
    let mut problems = edit.problems(slug, row.is_none());
    let known = super::parents(conn, project.id).await?;
    for (n, step) in edit.steps.iter().flatten().enumerate() {
        let entry = step.entry.trim();
        if thrum_protocol::is_slug(entry) && !known.contains_key(entry) {
            problems.push(format!(
                "step {}: {entry} is not an entry of the map",
                n + 1
            ));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the flow is not valid", problems));
    }
    let (id, mut content, mut staff_fields, mut proposals, created) = match row {
        Some(r) => (
            r.id,
            r.content(),
            r.staff_fields.clone(),
            r.proposals.0.clone(),
            false,
        ),
        None => (
            Uuid::new_v4(),
            Content::default(),
            Vec::new(),
            BTreeMap::new(),
            true,
        ),
    };
    let mut changed = serde_json::Map::new();
    for (field, value) in edit.values() {
        if content.get(field) == value {
            continue;
        }
        content.set(field, value.clone());
        if !staff_fields.iter().any(|f| f == field) {
            staff_fields.push(field.to_owned());
        }
        proposals.remove(field);
        changed.insert(field.to_owned(), value);
    }
    if changed.is_empty() {
        return flow_view(conn, project.id, slug).await;
    }
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    if created {
        insert(conn, place, id, slug, &content.title).await?;
    }
    store(conn, id, &content, &staff_fields, &proposals, place.version).await?;
    sqlx::query("UPDATE feature_map_flows SET edited_by = $2, edited_at = now() WHERE id = $1")
        .bind(id)
        .bind(by)
        .execute(&mut *conn)
        .await?;
    log_of(
        conn,
        place,
        "flow",
        slug,
        if created { "created" } else { "edited" },
        Value::Object(changed),
        &Source::Staff(by),
    )
    .await?;
    flow_view(conn, project.id, slug).await
}

async fn existing(conn: &mut PgConnection, project: &ProjectRow, slug: &str) -> AppResult<FlowRow> {
    lock_map(conn, project.org_id, project.id).await?;
    flow(conn, project.id, slug, true)
        .await?
        .ok_or_else(|| AppError::not_found(format!("no flow {slug} in the feature map")))
}

/// Staff remove flow `slug`; its last content stays in its `deleted` change.
pub async fn delete(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    by: Uuid,
) -> AppResult<()> {
    let row = existing(conn, project, slug).await?;
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    sqlx::query("DELETE FROM feature_map_flows WHERE id = $1")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    log_of(
        conn,
        place,
        "flow",
        slug,
        "deleted",
        row.content().all(),
        &Source::Staff(by),
    )
    .await
}

/// Staff accept a run's proposal of `field` (what the run walked replaces theirs, and the
/// field is the runs' again) or dismiss it (theirs stays).
pub async fn decide(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    field: &str,
    accept: bool,
    by: Uuid,
) -> AppResult<FlowView> {
    let row = existing(conn, project, slug).await?;
    let missing = || AppError::not_found(format!("no proposal of {field} on flow {slug}"));
    let field = FIELDS
        .into_iter()
        .find(|f| *f == field)
        .ok_or_else(missing)?;
    let mut proposals = row.proposals.0.clone();
    let proposal = proposals.remove(field).ok_or_else(missing)?;
    let mut content = row.content();
    let mut staff_fields = row.staff_fields.clone();
    if accept {
        content.set(field, proposal.value.clone());
        staff_fields.retain(|f| f != field);
    }
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    store(
        conn,
        row.id,
        &content,
        &staff_fields,
        &proposals,
        place.version,
    )
    .await?;
    log_of(
        conn,
        place,
        "flow",
        slug,
        if accept { "accepted" } else { "dismissed" },
        json!({ field: proposal.value }),
        &Source::Staff(by),
    )
    .await?;
    flow_view(conn, project.id, slug).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flow_edit_names_every_problem() {
        let edit = FlowEdit {
            title: Some(" ".to_owned()),
            summary: Some("s".repeat(TEXT_MAX + 1)),
            steps: Some(vec![
                FlowStep {
                    entry: "Invoices".to_owned(),
                    action: Some("New".to_owned()),
                    note: None,
                },
                FlowStep {
                    entry: "invoices".to_owned(),
                    action: None,
                    note: Some(" ".to_owned()),
                },
            ]),
        };
        assert_eq!(
            edit.problems("Issue", false),
            [
                "slug \"Issue\" is not lower-case letters, digits and -, starting with a letter \
                 or digit, at most 64",
                "title cannot be cleared",
                "summary is longer than 1000 characters",
                "step 1: entry \"Invoices\" is not a slug",
                "step 2 names no action and says nothing in note",
            ]
        );
        assert_eq!(
            FlowEdit::default().problems("issue", true),
            ["a new flow needs a title", "a new flow needs its steps"]
        );
        assert!(FlowEdit::default().problems("issue", false).is_empty());
        // Kept without the space around its texts; an empty note is none.
        assert_eq!(
            tidy(&[FlowStep {
                entry: " invoices ".to_owned(),
                action: Some(" New ".to_owned()),
                note: Some("  ".to_owned()),
            }]),
            [FlowStep {
                entry: "invoices".to_owned(),
                action: Some("New".to_owned()),
                note: None,
            }]
        );
    }
}
