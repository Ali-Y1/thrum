//! The `v2` formats, frozen: `artifact/v2` and `job/v2` exactly as they shipped.
//!
//! These are wire types only. [`crate::Artifact`] and [`crate::Job`] are the in-memory form
//! of both versions: their serde reads a `v2` document through these types and converts it,
//! and writes a `v2` value back through them, so a `v2` document never gains a field. They
//! also generate `schemas/artifact.v2.json` and `schemas/job.v2.json`, so their shapes and
//! doc comments (the schemas' descriptions) are never edited (CLAUDE.md: a change of meaning
//! is a `v3` file beside the `v2` one).
//!
//! [`PartPlan`] is also the shape the runner's agent output and `thrumctl submit
//! --parts-file` read until they move to `v3`: `after` is a list of part numbers, each a
//! `merged` wait.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use chrono::{DateTime, Utc};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};
use thrum_lifecycle::{Budget, Effort, PlacedStation, State, StationKind, Until, Verdict};
use url::Url;
use uuid::Uuid;

use crate::{
    After, Contract, Conversation, Cost, FileRef, Inputs, ItemKey, ItemKind, Link, ModelRef,
    Outcome, PartWait, Scope,
};

/// An item's key in a `v2` document: never a part key (`AC-12.1` is `v3` only).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PlainKey(pub(crate) ItemKey);

/// Why a string is not a [`PlainKey`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlainKeyError {
    #[error(transparent)]
    Key(#[from] crate::KeyError),
    #[error("{0}: a part key is not part of the v2 formats; write v3")]
    Part(ItemKey),
}

impl PlainKey {
    pub fn key(&self) -> &ItemKey {
        &self.0
    }
}

impl TryFrom<ItemKey> for PlainKey {
    type Error = PlainKeyError;

    fn try_from(key: ItemKey) -> Result<PlainKey, PlainKeyError> {
        if key.is_part() {
            Err(PlainKeyError::Part(key))
        } else {
            Ok(PlainKey(key))
        }
    }
}

impl TryFrom<String> for PlainKey {
    type Error = PlainKeyError;

    fn try_from(s: String) -> Result<PlainKey, PlainKeyError> {
        PlainKey::try_from(s.parse::<ItemKey>()?)
    }
}

impl From<PlainKey> for String {
    fn from(key: PlainKey) -> String {
        key.0.to_string()
    }
}

impl From<PlainKey> for ItemKey {
    fn from(key: PlainKey) -> ItemKey {
        key.0
    }
}

impl fmt::Display for PlainKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl JsonSchema for PlainKey {
    fn schema_name() -> Cow<'static, str> {
        "ItemKey".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "An org prefix, a dash and a number: AC-12.",
            "pattern": "^[A-Z][A-Z0-9]{1,9}-[1-9][0-9]{0,17}$"
        })
    }
}

// ---------------------------------------------------------------------------------------
// artifact/v2

/// Which station definition ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StationRef {
    pub kind: PlacedStation,
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunnerKind {
    /// An attached device: a laptop, a homelab or cloud machine.
    Device,
    /// Inside a GitHub Actions job.
    Github,
    /// A person's own Claude Code session, through the thrum plugin: they took the job
    /// (`claim`) and the work ran on their machine, with them watching.
    Session,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunnerRef {
    pub kind: RunnerKind,
    pub id: String,
    /// The GitHub Actions run; required when `kind` is `github`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_url: Option<Url>,
}

impl From<StationRef> for crate::StationRef {
    fn from(s: StationRef) -> crate::StationRef {
        crate::StationRef {
            kind: s.kind.into(),
            name: s.name,
            version: s.version,
        }
    }
}

impl From<RunnerRef> for crate::RunnerRef {
    fn from(r: RunnerRef) -> crate::RunnerRef {
        crate::RunnerRef {
            kind: match r.kind {
                RunnerKind::Device => crate::RunnerKind::Device,
                RunnerKind::Github => crate::RunnerKind::Github,
                RunnerKind::Session => crate::RunnerKind::Session,
            },
            id: r.id,
            run_url: r.run_url,
            fresh: false,
        }
    }
}

/// The `v2` form of a runner, `None` for one `v2` does not name (the board's, a fresh session).
pub(crate) fn runner_v2(r: &crate::RunnerRef) -> Option<RunnerRef> {
    if r.fresh {
        return None;
    }
    let kind = match r.kind {
        crate::RunnerKind::Device => RunnerKind::Device,
        crate::RunnerKind::Github => RunnerKind::Github,
        crate::RunnerKind::Session => RunnerKind::Session,
        crate::RunnerKind::Board => return None,
    };
    Some(RunnerRef {
        kind,
        id: r.id.clone(),
        run_url: r.run_url.clone(),
    })
}

/// Tag of the artifact format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum ArtifactSchema {
    #[serde(rename = "artifact/v2")]
    V2,
}

/// What one station run leaves: exactly one per run, a crashed run included. An item's
/// timeline is its artifacts in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub schema: ArtifactSchema,
    pub id: Uuid,
    /// The job this run answered.
    pub job: Uuid,
    pub item: PlainKey,
    /// The column the station ran in, and its place there.
    pub column: State,
    pub step: u32,
    pub station: StationRef,
    pub runner: RunnerRef,
    /// Absent only when the run broke before a model was chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub verdict: Verdict,
    /// One paragraph, shown on the card.
    pub summary: String,
    /// Markdown with the sections of the station's kind and verdict
    /// ([`required_sections`](crate::required_sections)).
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// A passing spec may split its item into parts, each its own pull request:
    /// none, or at least two.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartPlan>,
    pub inputs: Inputs,
    pub cost: Cost,
}

/// One part a spec splits its item into. Approving the spec files it as an item of its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartPlan {
    /// Its card's title.
    pub title: String,
    /// The one repository it changes, by its name in the org.
    pub repository: String,
    /// Its tasks, Markdown: the spec's `- [ ]` lines that belong to it.
    pub tasks: String,
    /// The parts it waits for to be merged, by number: 1 is the first part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
}

impl From<PartPlan> for crate::PartPlan {
    /// Each wait of a `v2` part is `merged`, the only wait it knew.
    fn from(p: PartPlan) -> crate::PartPlan {
        crate::PartPlan {
            title: p.title,
            repository: p.repository,
            tasks: p.tasks,
            after: p.after.into_iter().map(After::merged).collect(),
            thinking: None,
        }
    }
}

impl From<Artifact> for crate::Artifact {
    fn from(a: Artifact) -> crate::Artifact {
        crate::Artifact {
            schema: crate::ArtifactSchema::V2,
            id: a.id,
            job: a.job,
            item: a.item.into(),
            column: a.column,
            step: a.step,
            station: a.station.into(),
            runner: a.runner.into(),
            model: a.model,
            started_at: a.started_at,
            finished_at: a.finished_at,
            verdict: a.verdict,
            summary: a.summary,
            body: a.body,
            files: a.files,
            links: a.links,
            parts: a.parts.into_iter().map(Into::into).collect(),
            next: None,
            decisions: Vec::new(),
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
            cause: None,
            pull_requests: Vec::new(),
            inputs: a.inputs,
            cost: a.cost,
        }
    }
}

/// What a value holds that its `v2` form cannot: the fields, by name.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not part of {format}: {}; write v3", .fields.join(", "))]
pub struct NotInV2 {
    pub format: &'static str,
    pub fields: Vec<&'static str>,
}

impl TryFrom<&crate::Artifact> for Artifact {
    type Error = NotInV2;

    /// The `v2` form of an artifact, whatever its tag says; refused when it holds what
    /// `v2` cannot carry ([`crate::Artifact::not_in_v2`]).
    fn try_from(a: &crate::Artifact) -> Result<Artifact, NotInV2> {
        let fields = a.not_in_v2();
        if !fields.is_empty() {
            return Err(NotInV2 {
                format: "artifact/v2",
                fields,
            });
        }
        Ok(Artifact {
            schema: ArtifactSchema::V2,
            id: a.id,
            job: a.job,
            item: PlainKey(a.item.clone()),
            column: a.column,
            step: a.step,
            // Refused above (`not_in_v2`): a sort, the board's runner.
            station: StationRef {
                kind: PlacedStation::try_from(a.station.kind).map_err(|_| NotInV2 {
                    format: "artifact/v2",
                    fields: vec!["station.kind"],
                })?,
                name: a.station.name.clone(),
                version: a.station.version.clone(),
            },
            runner: runner_v2(&a.runner).ok_or(NotInV2 {
                format: "artifact/v2",
                fields: vec!["runner.kind"],
            })?,
            model: a.model.clone(),
            started_at: a.started_at,
            finished_at: a.finished_at,
            verdict: a.verdict,
            summary: a.summary.clone(),
            body: a.body.clone(),
            files: a.files.clone(),
            links: a.links.clone(),
            parts: a
                .parts
                .iter()
                .map(|p| PartPlan {
                    title: p.title.clone(),
                    repository: p.repository.clone(),
                    tasks: p.tasks.clone(),
                    after: p.after.iter().map(|w| w.part).collect(),
                })
                .collect(),
            inputs: a.inputs.clone(),
            cost: a.cost,
        })
    }
}

// ---------------------------------------------------------------------------------------
// job/v2

/// Tag of the job format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum JobSchema {
    #[serde(rename = "job/v2")]
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Repository {
    pub name: String,
    pub url: Url,
    /// Branch, tag or commit to check out; the default branch when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    /// `owner/name` on GitHub: where the build station opens its pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
}

/// The item as the board held it when the job was issued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemSnapshot {
    pub key: PlainKey,
    pub kind: ItemKind,
    pub title: String,
    pub state: State,
    /// The report as written, Markdown.
    pub body: String,
    /// Absent until triage has written it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Contract>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub labels: BTreeSet<String>,
    /// What the product's Report button captured: app version, page, the request id of the
    /// last failed call.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<Repository>,
    /// What the forge linked to the item: its pull request, its release.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// The item is one part of another: the build changes only its repository and
    /// does only its tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<PartOf>,
    /// The item is split: its parts carry the work, each with its own pull request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PartSummary>,
    /// What the item waits for before its build may start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<Wait>,
}

/// The item this part belongs to, and the part's share of the work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartOf {
    pub parent: PlainKey,
    pub parent_title: String,
    /// Its place among the parent's parts, from 1.
    pub number: u32,
    /// The one repository this part changes.
    pub repository: String,
    /// This part's tasks, Markdown: the spec's tasks that belong to it.
    pub tasks: String,
    /// The parent's other parts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub siblings: Vec<PartSummary>,
}

/// One part of a split item, as it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartSummary {
    pub key: PlainKey,
    pub number: u32,
    pub title: String,
    pub repository: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

/// A "blocked by" link: the item waits until `key` gets to `until`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    pub key: PlainKey,
    pub until: Until,
    /// Where the blocker stands.
    pub state: State,
    /// The blocker got there.
    pub reached: bool,
}

/// An item like the job's, found by the board: its key, where it stands, and what its latest
/// spec, plan or close note said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelatedItem {
    pub key: PlainKey,
    pub title: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The summary of its latest spec, plan, close note or triage, in that preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// The station definition a job runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StationSpec {
    pub kind: PlacedStation,
    pub name: String,
    pub version: String,
    /// The station's instructions to the agent, Markdown.
    pub instructions: String,
    /// The model to run; the runner's own default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How hard the agent thinks; the runner's own default when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

/// What a runner is handed: one station on one item, in the column the item stands in, with
/// what it may read and spend. A runner answers with exactly one
/// [`Artifact`](crate::Artifact).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Job {
    pub schema: JobSchema,
    pub id: Uuid,
    pub item: ItemSnapshot,
    /// The column the station runs in; the item stands there.
    pub column: State,
    /// The station's place among the column's stations, from 0.
    pub step: u32,
    pub station: StationSpec,
    /// Earlier artifacts the station may read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readable_artifacts: Vec<uuid::Uuid>,
    /// The artifacts a person approved on the way here, by station: the plan an item was
    /// accepted on, the spec it was specified on. Each is also readable.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approved: BTreeMap<StationKind, Uuid>,
    /// Staff's comment when they sent this station's last output back, or a person's reason
    /// for the move that brought the item here (a failed test, for the build).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
    /// The item's conversation as it stands at the lease: triage talks in it, every other
    /// station reads it (the rulings people made there, their screenshots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
    /// Items of the org like this one, for precedent and duplicates.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub related: Vec<RelatedItem>,
    pub scopes: BTreeSet<Scope>,
    pub budget: Budget,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub runner_labels: BTreeSet<String>,
    pub issued_at: DateTime<Utc>,
    pub deadline: DateTime<Utc>,
}

impl From<Repository> for crate::Repository {
    fn from(r: Repository) -> crate::Repository {
        crate::Repository {
            name: r.name,
            url: r.url,
            git_ref: r.git_ref,
            github: r.github,
            base: None,
        }
    }
}

impl From<PartSummary> for crate::PartSummary {
    fn from(p: PartSummary) -> crate::PartSummary {
        crate::PartSummary {
            key: p.key.into(),
            number: p.number,
            title: p.title,
            repository: p.repository,
            stack: None,
            state: p.state,
            links: p.links,
        }
    }
}

impl From<Job> for crate::Job {
    fn from(j: Job) -> crate::Job {
        let i = j.item;
        crate::Job {
            schema: crate::JobSchema::V2,
            id: j.id,
            item: crate::ItemSnapshot {
                key: i.key.into(),
                kind: i.kind,
                title: i.title,
                state: i.state,
                body: i.body,
                contract: i.contract,
                labels: i.labels,
                context: i.context,
                repositories: i.repositories.into_iter().map(Into::into).collect(),
                branch: None,
                links: i.links,
                part_of: i.part_of.map(|p| crate::PartOf {
                    parent: p.parent.into(),
                    parent_title: p.parent_title,
                    number: p.number,
                    repository: p.repository,
                    tasks: p.tasks,
                    stack: None,
                    behind: false,
                    siblings: p.siblings.into_iter().map(Into::into).collect(),
                }),
                parts: i.parts.into_iter().map(Into::into).collect(),
                blocked_by: i
                    .blocked_by
                    .into_iter()
                    .map(|w| crate::Wait {
                        key: w.key.into(),
                        until: w.until.into(),
                        state: w.state,
                        reached: w.reached,
                    })
                    .collect(),
            },
            column: j.column,
            step: j.step,
            station: crate::StationSpec {
                kind: j.station.kind.into(),
                name: j.station.name,
                version: j.station.version,
                instructions: j.station.instructions,
                model: j.station.model,
                effort: j.station.effort,
                chosen_by: None,
                capped: false,
            },
            readable_artifacts: j.readable_artifacts,
            approved: j.approved,
            feedback: j.feedback,
            conversation: j.conversation,
            related: j
                .related
                .into_iter()
                .map(|r| crate::RelatedItem {
                    key: r.key.into(),
                    title: r.title,
                    state: r.state,
                    outcome: r.outcome,
                    summary: r.summary,
                    excerpt: None,
                })
                .collect(),
            context: None,
            feature_map: None,
            features: None,
            doctor: None,
            decisions: Vec::new(),
            epic: None,
            follows_up: None,
            auto_fix: None,
            last_review: None,
            agent_resolves_conflicts: false,
            fix_without_spec: false,
            continues: None,
            scopes: j.scopes,
            budget: j.budget,
            runner_labels: j.runner_labels,
            issued_at: j.issued_at,
            deadline: j.deadline,
        }
    }
}

fn summary_v2(p: &crate::PartSummary) -> PartSummary {
    PartSummary {
        key: PlainKey(p.key.clone()),
        number: p.number,
        title: p.title.clone(),
        repository: p.repository.clone(),
        state: p.state,
        links: p.links.clone(),
    }
}

impl TryFrom<&crate::Job> for Job {
    type Error = NotInV2;

    /// The `v2` form of a job, whatever its tag says; refused when it holds what `v2`
    /// cannot carry ([`crate::Job::not_in_v2`]).
    fn try_from(j: &crate::Job) -> Result<Job, NotInV2> {
        let fields = j.not_in_v2();
        if !fields.is_empty() {
            return Err(NotInV2 {
                format: "job/v2",
                fields,
            });
        }
        let i = &j.item;
        Ok(Job {
            schema: JobSchema::V2,
            id: j.id,
            item: ItemSnapshot {
                key: PlainKey(i.key.clone()),
                kind: i.kind,
                title: i.title.clone(),
                state: i.state,
                body: i.body.clone(),
                contract: i.contract.clone(),
                labels: i.labels.clone(),
                context: i.context.clone(),
                repositories: i
                    .repositories
                    .iter()
                    .map(|r| Repository {
                        name: r.name.clone(),
                        url: r.url.clone(),
                        git_ref: r.git_ref.clone(),
                        github: r.github.clone(),
                    })
                    .collect(),
                links: i.links.clone(),
                part_of: i.part_of.as_ref().map(|p| PartOf {
                    parent: PlainKey(p.parent.clone()),
                    parent_title: p.parent_title.clone(),
                    number: p.number,
                    repository: p.repository.clone(),
                    tasks: p.tasks.clone(),
                    siblings: p.siblings.iter().map(summary_v2).collect(),
                }),
                parts: i.parts.iter().map(summary_v2).collect(),
                blocked_by: i
                    .blocked_by
                    .iter()
                    .map(|w| Wait {
                        key: PlainKey(w.key.clone()),
                        // A stack is refused above (`not_in_v2`).
                        until: w.until.until().unwrap_or(Until::Merged),
                        state: w.state,
                        reached: w.reached,
                    })
                    .collect(),
            },
            column: j.column,
            step: j.step,
            station: StationSpec {
                // Refused above (`not_in_v2`): a sort.
                kind: PlacedStation::try_from(j.station.kind).map_err(|_| NotInV2 {
                    format: "job/v2",
                    fields: vec!["station.kind"],
                })?,
                name: j.station.name.clone(),
                version: j.station.version.clone(),
                instructions: j.station.instructions.clone(),
                model: j.station.model.clone(),
                effort: j.station.effort,
            },
            readable_artifacts: j.readable_artifacts.clone(),
            approved: j.approved.clone(),
            feedback: j.feedback.clone(),
            conversation: j.conversation.clone(),
            related: j
                .related
                .iter()
                .map(|r| RelatedItem {
                    key: PlainKey(r.key.clone()),
                    title: r.title.clone(),
                    state: r.state,
                    outcome: r.outcome,
                    summary: r.summary.clone(),
                })
                .collect(),
            scopes: j.scopes.clone(),
            budget: j.budget,
            runner_labels: j.runner_labels.clone(),
            issued_at: j.issued_at,
            deadline: j.deadline,
        })
    }
}

/// `v2` keeps a part's waits as numbers; anything but `merged` needs `v3`.
pub(crate) fn wait_fits_v2(w: &After) -> bool {
    w.wait == PartWait::Merged
}
