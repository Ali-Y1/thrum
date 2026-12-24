use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thrum_lifecycle::{State, StationKind, Thinking, Verdict};
use url::Url;
use uuid::Uuid;

use crate::sections::missing_sections;
use crate::{
    Cause, Decision, DecisionError, FeatureChange, Finding, FindingError, ItemKey, Job,
    MAX_FINDINGS, PREVIOUS_REASON_MAX_CHARS, PreviousFinding, PreviousStatus, PullRead,
    PullReadError, Sha256, WaitAsk, WaitError, body_sections, check_decisions,
    check_feature_changes, check_findings, check_pull_reads, check_waits, v2,
};

/// The section a review of a fix round gives its statuses in.
pub const PREVIOUS_FINDINGS_SECTION: &str = "Previous findings";

/// The artifact format an [`Artifact`] is read from and written as: `artifact/v2` or
/// `artifact/v3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ArtifactSchema {
    #[serde(rename = "artifact/v2")]
    V2,
    #[serde(rename = "artifact/v3")]
    V3,
}

impl ArtifactSchema {
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactSchema::V2 => "artifact/v2",
            ArtifactSchema::V3 => "artifact/v3",
        }
    }
}

/// Tag of the artifact format.
#[derive(JsonSchema)]
#[schemars(rename = "ArtifactSchema")]
#[allow(dead_code)]
enum ArtifactV3Tag {
    #[schemars(rename = "artifact/v3")]
    V3,
}

/// Which station definition ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StationRef {
    pub kind: StationKind,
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
    /// The board itself: a sort it ran with a decision model. Only a sort
    /// artifact names it, and every sort artifact does.
    Board,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunnerRef {
    pub kind: RunnerKind,
    pub id: String,
    /// The GitHub Actions run; required when `kind` is `github`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_url: Option<Url>,
    /// A `session`'s only: the station ran in a Claude Code session of its own that the runner's
    /// code started on the person's machine, not in the session that claimed it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
}

impl RunnerRef {
    /// Whether the person's own session wrote the answer, rather than a run started for it.
    pub fn is_own_session(&self) -> bool {
        self.kind == RunnerKind::Session && !self.fresh
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// An attached file: a screenshot, a log, a report. The bytes live in object storage,
/// addressed by the digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileRef {
    pub name: String,
    pub media_type: String,
    pub sha256: Sha256,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    PullRequest,
    Commit,
    Run,
    Release,
    Item,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub kind: LinkKind,
    pub url: Url,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// What the station read: the item as the job carried it, and earlier artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    /// [`ItemSnapshot::digest`](crate::ItemSnapshot::digest) of the job's item.
    pub item_digest: Sha256,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<Uuid>,
}

/// What the run cost. Money in micro-dollars (1 USD = 1 000 000).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cost {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub usd_micros: u64,
}

/// What one station run leaves: exactly one per run, a crashed run included. An item's
/// timeline is its artifacts in order.
///
/// One in-memory form for `artifact/v2` and `artifact/v3`; `schema` says which it is read
/// from and written as. Its fields are `v3`'s. A `v2` document is read through
/// [`v2::Artifact`] (each part's waits become `merged`, `next` is absent); a `v2` value is
/// written back through it, and refused when it holds what `v2` cannot carry
/// ([`Artifact::not_in_v2`]; [`Artifact::validate`] reports the same). Parsing is strict in
/// both versions.
///
/// Serde: use the traits (`serde_json::from_str`, `to_value`, …). The associated functions
/// `Artifact::serialize` and `Artifact::deserialize` that `#[serde(remote = "Self")]`
/// generates are the bare `v3` shape, the traits' building blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
#[schemars(
    rename = "Artifact",
    description = "What one station run leaves: exactly one per run, a crashed run included. An \
                   item's timeline is its artifacts in order."
)]
pub struct Artifact {
    #[schemars(with = "ArtifactV3Tag")]
    pub schema: ArtifactSchema,
    pub id: Uuid,
    /// The job this run answered.
    pub job: Uuid,
    pub item: ItemKey,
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
    /// The model and effort this run asks for the next station that runs on the item; a passing artifact only. That station's workflow step caps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Thinking>,
    /// What the run asks staff to choose, at most ten. On a `needs_human`
    /// artifact they block: the item waits for the answers, then the station runs again. On a
    /// passing plan or spec they are open: staff answer them before they approve it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<Decision>,
    /// What a review found on the pull request, each with its severity. A
    /// `blocking` or `major` one that the runner's verifier confirmed, or never verified,
    /// fails the review; a passing review lists no such one. The runner posts them
    /// on GitHub as one review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    /// A review of a fix round: one status for each of its job's
    /// `last_review.findings`, by number. Absent when the job carries no `last_review`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_findings: Vec<PreviousFinding>,
    /// The item a triage rules this one a duplicate of: with verdict `fail` (a
    /// duplicate) or `needs_human` (a suspected one, for staff), and one of the job's related
    /// items. The board acts on it by where that item stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicate_of: Option<ItemKey>,
    /// The items of the org a passing plan or spec says this item's build waits for, at most ten:
    /// work it builds on that is not merged (or verified, or released)
    /// yet. The board applies each as a "blocked by" link set by the agent, which staff see
    /// with its reason and may drop; the build, and the builds of the item's parts, start once
    /// each is met.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits_for: Vec<WaitAsk>,
    /// The features a passing spec's change touches, at most forty, each with what
    /// it does to it (adds, changes, removes, uses) and the sub-features it touches. The
    /// board gives later jobs of the item those features in full; verify proves their
    /// sub-features.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<FeatureChange>,
    /// Why an `error` run ended, when its runner can tell: its own trouble (the
    /// agent's sign-in, a full disk, a repository it could not reach, the model provider), for
    /// which the board queues the job again on a healthy runner, or the run's budget, for which
    /// it runs the station once more with a larger one. Absent for every other error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    /// The pull requests a check or a review read, as the runner checked them out:
    /// each one's head commit and the branch it targeted, and for a review the contract files
    /// it touches. The board merges a pull request itself only when the latest
    /// passing check and review read its current head and base and the review found no
    /// contract file, in a project with `merge_after_review`. Written by the runner, never by
    /// the agent; absent from a person's session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<PullRead>,
    pub inputs: Inputs,
    pub cost: Cost,
}

impl<'de> Deserialize<'de> for Artifact {
    /// Reads `artifact/v2` or `artifact/v3`, strictly, by the document's `schema`.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Artifact, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let parsed = match value.get("schema").and_then(serde_json::Value::as_str) {
            Some("artifact/v2") => serde_json::from_value::<v2::Artifact>(value).map(Into::into),
            Some("artifact/v3") => Artifact::deserialize(value),
            Some(other) => {
                return Err(D::Error::custom(format!(
                    "schema {other:?}: an artifact is artifact/v2 or artifact/v3"
                )));
            }
            None => return Err(D::Error::missing_field("schema")),
        };
        parsed.map_err(D::Error::custom)
    }
}

impl Serialize for Artifact {
    /// Writes the format `schema` names; a `v2` artifact holding what `v2` cannot carry is
    /// refused.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.schema {
            ArtifactSchema::V3 => Artifact::serialize(self, serializer),
            ArtifactSchema::V2 => v2::Artifact::try_from(self)
                .map_err(S::Error::custom)?
                .serialize(serializer),
        }
    }
}

/// One part a spec splits its item into. Approving the spec files it as a part of the item,
/// keyed `AC-12.1` and shown as a row of its card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartPlan {
    /// Its title.
    pub title: String,
    /// The one repository it changes, by its name in the org.
    pub repository: String,
    /// Its tasks, Markdown: the spec's `- [ ]` lines that belong to it.
    pub tasks: String,
    /// The parts it builds on, each with how it waits for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<After>,
    /// The model and effort of this part's build, capped by the build step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<Thinking>,
}

/// A part as a person or an agent writes it, read into a [`PartPlan`]: an agent's answer
/// to a spec job, a `thrumctl submit --parts-file`. Not a wire format of its own. `after`
/// also takes a bare number, which waits for that part to be merged: the older meaning,
/// kept so an answer written in the `v2` shape still reads as it did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartAsk {
    pub title: String,
    pub repository: String,
    pub tasks: String,
    #[serde(default)]
    pub after: Vec<AfterAsk>,
    #[serde(default)]
    pub thinking: Option<Thinking>,
}

/// One entry of a [`PartAsk`]'s `after`: a bare number (merged), or `{part, wait}`, whose
/// `wait` is `stack` when left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum AfterAsk {
    Merged(u32),
    Wait(After),
}

impl From<AfterAsk> for After {
    fn from(a: AfterAsk) -> After {
        match a {
            AfterAsk::Merged(n) => After::merged(n),
            AfterAsk::Wait(a) => a,
        }
    }
}

impl From<PartAsk> for PartPlan {
    fn from(p: PartAsk) -> PartPlan {
        PartPlan {
            title: p.title,
            repository: p.repository,
            tasks: p.tasks,
            after: p.after.into_iter().map(Into::into).collect(),
            thinking: p.thinking,
        }
    }
}

/// A part a part builds on, by number (1 is the first part), and how it waits for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct After {
    pub part: u32,
    #[serde(default)]
    pub wait: PartWait,
}

impl After {
    pub fn stack(part: u32) -> After {
        After {
            part,
            wait: PartWait::Stack,
        }
    }

    pub fn merged(part: u32) -> After {
        After {
            part,
            wait: PartWait::Merged,
        }
    }
}

/// How a part waits for one it builds on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PartWait {
    /// In the same repository, it starts once the earlier part's build passed, branches from
    /// that part's branch and targets it with its pull request. In another repository it
    /// starts at once.
    #[default]
    Stack,
    /// It starts once the earlier part is merged: for what git cannot carry, such as a
    /// package published on merge or a migration that must run on stage first.
    Merged,
}

impl PartWait {
    pub fn as_str(self) -> &'static str {
        match self {
            PartWait::Stack => "stack",
            PartWait::Merged => "merged",
        }
    }
}

/// The most parts one item splits into.
pub const MAX_PARTS: usize = 20;

/// Why a list of parts is malformed. [`check_parts`] reports every one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PartError {
    #[error("an item splits into at least two parts, or none")]
    OnlyOne,
    #[error("an item splits into at most {MAX_PARTS} parts")]
    TooMany,
    #[error("part {0}: its {1} is empty")]
    Empty(u32, &'static str),
    #[error("part {part} waits for part {after}, which does not exist")]
    NoSuchPart { part: u32, after: u32 },
    #[error("part {0} waits for itself")]
    WaitsForItself(u32),
    #[error("part {part} lists part {after} twice")]
    DuplicateWait { part: u32, after: u32 },
    #[error("part {part} stacks on two parts in {repository:?}; it builds on one branch")]
    StacksOnTwo { part: u32, repository: String },
    #[error("the parts wait for each other in a circle")]
    Cycle,
}

/// Every problem with `parts`, added after `existing` parts the item already has: they are
/// numbered `existing + 1` on, and may wait for any part before or among them.
///
/// A part stacks on at most one part of its own repository, since it builds on one branch.
/// The repositories of the `existing` parts are not known here, so a `stack` wait on one of
/// them is not counted.
pub fn check_parts(parts: &[PartPlan], existing: u32) -> Vec<PartError> {
    let mut errors = Vec::new();
    if existing == 0 && parts.len() == 1 {
        errors.push(PartError::OnlyOne);
    }
    if parts.len() + existing as usize > MAX_PARTS {
        errors.push(PartError::TooMany);
        return errors;
    }
    let last = existing + parts.len() as u32;
    for (i, p) in parts.iter().enumerate() {
        let number = existing + i as u32 + 1;
        for (field, value) in [
            ("title", &p.title),
            ("repository", &p.repository),
            ("tasks", &p.tasks),
        ] {
            if value.trim().is_empty() {
                errors.push(PartError::Empty(number, field));
            }
        }
        if let Some(t) = &p.thinking {
            if t.is_empty() {
                errors.push(PartError::Empty(number, "thinking"));
            }
            if t.model.as_ref().is_some_and(|m| m.trim().is_empty()) {
                errors.push(PartError::Empty(number, "thinking.model"));
            }
        }
        let mut seen = BTreeSet::new();
        let mut stacked_here = BTreeSet::new();
        for &After { part: after, wait } in &p.after {
            let new = after > existing && after <= last;
            let same_repository = new
                && parts[(after - existing - 1) as usize].repository.trim() == p.repository.trim();
            if wait == PartWait::Stack && same_repository && after != number {
                stacked_here.insert(after);
            }
            if after == number {
                errors.push(PartError::WaitsForItself(number));
            } else if after == 0 || after > last {
                errors.push(PartError::NoSuchPart {
                    part: number,
                    after,
                });
            } else if !seen.insert(after) {
                errors.push(PartError::DuplicateWait {
                    part: number,
                    after,
                });
            }
        }
        if stacked_here.len() > 1 {
            errors.push(PartError::StacksOnTwo {
                part: number,
                repository: p.repository.trim().to_owned(),
            });
        }
    }
    if errors.is_empty() && has_cycle(parts, existing) {
        errors.push(PartError::Cycle);
    }
    errors
}

/// Whether the new parts wait for each other in a circle; the existing ones cannot wait for
/// a new one, so a circle runs through new parts only.
fn has_cycle(parts: &[PartPlan], existing: u32) -> bool {
    // 0 unseen, 1 on the path, 2 done.
    fn visit(i: usize, parts: &[PartPlan], existing: u32, mark: &mut [u8]) -> bool {
        match mark[i] {
            1 => return true,
            2 => return false,
            _ => {}
        }
        mark[i] = 1;
        for &After { part: after, .. } in &parts[i].after {
            if after > existing {
                let j = (after - existing - 1) as usize;
                if j < parts.len() && visit(j, parts, existing, mark) {
                    return true;
                }
            }
        }
        mark[i] = 2;
        false
    }
    let mut mark = vec![0u8; parts.len()];
    (0..parts.len()).any(|i| visit(i, parts, existing, &mut mark))
}

pub const SUMMARY_MAX_CHARS: usize = 800;

/// Why an artifact is malformed on its own. [`Artifact::validate`] reports every one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArtifactError {
    #[error("finished_at is before started_at")]
    FinishedBeforeStart,
    #[error("{0} is empty")]
    Empty(&'static str),
    #[error("the summary is {0} characters; at most {SUMMARY_MAX_CHARS}")]
    SummaryTooLong(usize),
    #[error("the summary is more than one paragraph")]
    SummaryNotOneParagraph,
    #[error("a {station} artifact with verdict {verdict} lacks the sections {missing:?}")]
    MissingSections {
        station: StationKind,
        verdict: Verdict,
        missing: Vec<&'static str>,
    },
    #[error("file name {0:?} is not a plain file name")]
    BadFileName(String),
    #[error("file {0:?} is attached twice")]
    DuplicateFile(String),
    #[error("input artifact {0} is listed twice")]
    DuplicateInput(Uuid),
    #[error("an artifact cannot list itself as an input")]
    InputIsSelf,
    #[error("a github runner must give its run_url")]
    GithubRunWithoutUrl,
    #[error("only the board writes a sort artifact, and it writes no other")]
    BoardRunnerOutOfPlace,
    #[error("a check artifact must link the pull request it checked")]
    CheckWithoutPullRequest,
    #[error("a passing build artifact must link the pull request it opened")]
    BuildWithoutPullRequest,
    #[error("only a passing spec splits its item into parts")]
    PartsOutsideSpec,
    #[error("{0}")]
    Part(PartError),
    #[error("only a passing artifact names the next station's model and effort")]
    NextWithoutPass,
    #[error(
        "decisions are asked with verdict needs_human, or with a passing plan, spec or sort; \
         not by a {station} artifact with verdict {verdict}"
    )]
    DecisionsOutOfPlace {
        station: StationKind,
        verdict: Verdict,
    },
    #[error("{0}")]
    Decision(DecisionError),
    #[error("only a person's session answers a decision it asks (`answered`); an agent asks staff")]
    AnsweredOutsideSession,
    #[error("only a person's session runs a station in a fresh session (`runner.fresh`)")]
    FreshOutsideSession,
    #[error("only the review station lists findings")]
    FindingsOutsideReview,
    #[error(
        "a passing review lists no confirmed or unverified blocking or major finding; it fails"
    )]
    BlockingFindingOnPass,
    #[error(
        "a failing review with findings lists at least one confirmed or unverified blocking or \
         major one; without one it passes"
    )]
    FailWithoutBlockingFinding,
    #[error("only the runner's verifier sets a finding's verification, never a person's session")]
    VerificationFromSession,
    #[error("{0}")]
    Finding(FindingError),
    #[error("only the review station gives previous findings a status")]
    PreviousFindingsOutsideReview,
    #[error("a review gives at most {MAX_FINDINGS} previous findings a status")]
    TooManyPreviousFindings,
    #[error("previous finding entry {0}: findings are numbered from 1")]
    PreviousFindingZero(u32),
    #[error("previous finding entry {0}: a status other than fixed needs a reason")]
    PreviousFindingNoReason(u32),
    #[error("previous finding entry {0}: its reason is empty")]
    PreviousFindingEmptyReason(u32),
    #[error(
        "previous finding entry {0}: its reason is longer than {PREVIOUS_REASON_MAX_CHARS} \
         characters"
    )]
    PreviousFindingReasonTooLong(u32),
    #[error("only the triage station names the item this one duplicates")]
    DuplicateOutsideTriage,
    #[error(
        "a duplicate is named with verdict fail (it is one) or needs_human (staff decide), not \
         {0}"
    )]
    DuplicateOutOfPlace(Verdict),
    #[error("{0} is a part: name its item as the original")]
    DuplicateOfPart(ItemKey),
    #[error("only an error artifact names a cause, not one with verdict {0}")]
    CauseWithoutError(Verdict),
    #[error(
        "only a passing plan or spec says what its item's build waits for, not a {station} \
         artifact with verdict {verdict}"
    )]
    WaitsOutOfPlace {
        station: StationKind,
        verdict: Verdict,
    },
    #[error("{0}")]
    Wait(WaitError),
    #[error(
        "only a passing spec names the features its change touches, not a {station} \
         artifact with verdict {verdict}"
    )]
    FeaturesOutOfPlace {
        station: StationKind,
        verdict: Verdict,
    },
    #[error("{0}")]
    Feature(String),
    #[error("only a check or a review lists the pull requests it read, not a {0} artifact")]
    PullReadsOutOfPlace(StationKind),
    #[error("only a review lists a pull request's contract files")]
    ContractFilesOutsideReview,
    #[error("{0}")]
    PullRead(PullReadError),
    #[error("{0} is not part of artifact/v2; write artifact/v3")]
    NotInV2(&'static str),
}

/// Why an artifact does not answer the job it names. [`Artifact::answers`] reports every one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnswerError {
    #[error("artifact answers job {got}, not {expected}")]
    WrongJob { expected: Uuid, got: Uuid },
    #[error("artifact is for {got}, the job for {expected}")]
    WrongItem { expected: ItemKey, got: ItemKey },
    #[error("artifact records a different column or step than the job")]
    WrongPlace,
    #[error("artifact records a different station than the job")]
    WrongStation,
    #[error("artifact read a different version of the item than the job carried")]
    StaleItem,
    #[error("artifact read {0}, which the job did not allow")]
    UnreadableInput(Uuid),
    #[error("the run started before the job was issued")]
    StartedBeforeIssue,
    #[error("the run finished after the job's deadline")]
    AfterDeadline,
    #[error("the run used {used} tokens of a {budget} budget")]
    OverTokens { used: u64, budget: u64 },
    #[error("the run cost {used} micro-dollars of a {budget} budget")]
    OverCost { used: u64, budget: u64 },
    #[error("the run took {used} s of a {budget} s budget")]
    OverTime { used: u64, budget: u64 },
    #[error("part {part} changes {repository:?}, which is not one of the item's repositories")]
    UnknownRepository { part: u32, repository: String },
    #[error("{0} is not one of the job's related items; a duplicate is one of them")]
    DuplicateNotRelated(ItemKey),
    #[error("the job carries no last_review, so there are no previous findings to give a status")]
    PreviousFindingsWithoutLastReview,
    #[error("a review of a fix round has a `## {PREVIOUS_FINDINGS_SECTION}` section")]
    PreviousFindingsSectionMissing,
    #[error("previous finding {0} has no status")]
    PreviousFindingMissing(u32),
    #[error("previous finding {0} is not one of the job's last_review.findings")]
    PreviousFindingUnknown(u32),
    #[error("previous finding {0} has two statuses")]
    PreviousFindingTwice(u32),
}

impl AnswerError {
    /// The artifact belongs to another job, item, move or station, or read what it may
    /// not: the board refuses it. The other errors are overruns, which it records and flags.
    pub fn is_mismatch(&self) -> bool {
        matches!(
            self,
            AnswerError::WrongJob { .. }
                | AnswerError::WrongItem { .. }
                | AnswerError::WrongPlace
                | AnswerError::WrongStation
                | AnswerError::StaleItem
                | AnswerError::UnreadableInput(_)
                | AnswerError::UnknownRepository { .. }
                | AnswerError::DuplicateNotRelated(_)
                | AnswerError::PreviousFindingsWithoutLastReview
                | AnswerError::PreviousFindingsSectionMissing
                | AnswerError::PreviousFindingMissing(_)
                | AnswerError::PreviousFindingUnknown(_)
                | AnswerError::PreviousFindingTwice(_)
        )
    }
}

impl Artifact {
    /// Every problem with this artifact on its own, or `Ok` when there is none.
    pub fn validate(&self) -> Result<(), Vec<ArtifactError>> {
        let mut errors = Vec::new();
        if self.finished_at < self.started_at {
            errors.push(ArtifactError::FinishedBeforeStart);
        }
        self.check_text(&mut errors);
        self.check_attachments(&mut errors);
        let missing = missing_sections(self.station.kind, self.verdict, &self.body);
        if !missing.is_empty() {
            errors.push(ArtifactError::MissingSections {
                station: self.station.kind,
                verdict: self.verdict,
                missing,
            });
        }
        if self.runner.kind == RunnerKind::Github && self.runner.run_url.is_none() {
            errors.push(ArtifactError::GithubRunWithoutUrl);
        }
        if self.runner.fresh && self.runner.kind != RunnerKind::Session {
            errors.push(ArtifactError::FreshOutsideSession);
        }
        if (self.runner.kind == RunnerKind::Board) != self.station.kind.is_board_run() {
            errors.push(ArtifactError::BoardRunnerOutOfPlace);
        }
        let checked = matches!(self.verdict, Verdict::Pass | Verdict::Fail);
        let links_pr = self.links.iter().any(|l| l.kind == LinkKind::PullRequest);
        if self.station.kind == StationKind::Check && checked && !links_pr {
            errors.push(ArtifactError::CheckWithoutPullRequest);
        }
        if self.station.kind == StationKind::Build && self.verdict == Verdict::Pass && !links_pr {
            errors.push(ArtifactError::BuildWithoutPullRequest);
        }
        if let Some(next) = &self.next {
            if next.is_empty() {
                errors.push(ArtifactError::Empty("next"));
            }
            if next.model.as_ref().is_some_and(|m| m.trim().is_empty()) {
                errors.push(ArtifactError::Empty("next.model"));
            }
            if self.verdict != Verdict::Pass {
                errors.push(ArtifactError::NextWithoutPass);
            }
        }
        if !self.parts.is_empty() {
            if (self.station.kind, self.verdict) != (StationKind::Spec, Verdict::Pass) {
                errors.push(ArtifactError::PartsOutsideSpec);
            }
            errors.extend(
                check_parts(&self.parts, 0)
                    .into_iter()
                    .map(ArtifactError::Part),
            );
        }
        if !self.decisions.is_empty() {
            // Only a person's session answers its own questions; an agent asks.
            if !self.runner.is_own_session() && self.decisions.iter().any(|d| !d.is_open()) {
                errors.push(ArtifactError::AnsweredOutsideSession);
            }
            if self.decisions.iter().any(Decision::is_open) && !self.may_ask_decisions() {
                errors.push(ArtifactError::DecisionsOutOfPlace {
                    station: self.station.kind,
                    verdict: self.verdict,
                });
            }
            errors.extend(
                check_decisions(&self.decisions)
                    .into_iter()
                    .map(ArtifactError::Decision),
            );
        }
        if !self.findings.is_empty() {
            self.check_findings(&mut errors);
        }
        if !self.previous_findings.is_empty() {
            self.check_previous_findings(&mut errors);
        }
        if let Some(original) = &self.duplicate_of {
            if self.station.kind != StationKind::Triage {
                errors.push(ArtifactError::DuplicateOutsideTriage);
            }
            if !matches!(self.verdict, Verdict::Fail | Verdict::NeedsHuman) {
                errors.push(ArtifactError::DuplicateOutOfPlace(self.verdict));
            }
            if original.is_part() {
                errors.push(ArtifactError::DuplicateOfPart(original.clone()));
            }
        }
        if self.cause.is_some() && self.verdict != Verdict::Error {
            errors.push(ArtifactError::CauseWithoutError(self.verdict));
        }
        if !self.waits_for.is_empty() {
            if !self.may_declare_waits() {
                errors.push(ArtifactError::WaitsOutOfPlace {
                    station: self.station.kind,
                    verdict: self.verdict,
                });
            }
            errors.extend(
                check_waits(&self.item, &self.waits_for)
                    .into_iter()
                    .map(ArtifactError::Wait),
            );
        }
        if !self.features.is_empty() {
            if self.station.kind != StationKind::Spec || self.verdict != Verdict::Pass {
                errors.push(ArtifactError::FeaturesOutOfPlace {
                    station: self.station.kind,
                    verdict: self.verdict,
                });
            }
            errors.extend(
                check_feature_changes(&self.features)
                    .into_iter()
                    .map(ArtifactError::Feature),
            );
        }
        if !self.pull_requests.is_empty() {
            if !matches!(self.station.kind, StationKind::Check | StationKind::Review) {
                errors.push(ArtifactError::PullReadsOutOfPlace(self.station.kind));
            }
            if self.station.kind != StationKind::Review
                && self
                    .pull_requests
                    .iter()
                    .any(|r| r.contract_files.is_some())
            {
                errors.push(ArtifactError::ContractFilesOutsideReview);
            }
            errors.extend(
                check_pull_reads(&self.pull_requests)
                    .into_iter()
                    .map(ArtifactError::PullRead),
            );
        }
        if self.schema == ArtifactSchema::V2 {
            errors.extend(self.not_in_v2().into_iter().map(ArtifactError::NotInV2));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Findings belong to a review, and its verdict follows from the ones that count: a pass
    /// lists none, a fail at least one.
    fn check_findings(&self, errors: &mut Vec<ArtifactError>) {
        if self.station.kind != StationKind::Review {
            errors.push(ArtifactError::FindingsOutsideReview);
        }
        let blocks = self.blocking_findings().next().is_some();
        match self.verdict {
            Verdict::Pass if blocks => errors.push(ArtifactError::BlockingFindingOnPass),
            Verdict::Fail if !blocks => errors.push(ArtifactError::FailWithoutBlockingFinding),
            _ => {}
        }
        if self.runner.is_own_session() && self.findings.iter().any(|f| f.verification.is_some()) {
            errors.push(ArtifactError::VerificationFromSession);
        }
        errors.extend(
            check_findings(&self.findings)
                .into_iter()
                .map(ArtifactError::Finding),
        );
    }

    /// Statuses belong to a review; each is numbered from 1, and one that is not fixed says why.
    fn check_previous_findings(&self, errors: &mut Vec<ArtifactError>) {
        if self.station.kind != StationKind::Review {
            errors.push(ArtifactError::PreviousFindingsOutsideReview);
        }
        if self.previous_findings.len() > MAX_FINDINGS {
            errors.push(ArtifactError::TooManyPreviousFindings);
        }
        for (i, p) in self.previous_findings.iter().enumerate() {
            let entry = i as u32 + 1;
            if p.finding == 0 {
                errors.push(ArtifactError::PreviousFindingZero(entry));
            }
            match p.reason.as_deref() {
                None if p.status != PreviousStatus::Fixed => {
                    errors.push(ArtifactError::PreviousFindingNoReason(entry));
                }
                // A fixed one needs no reason, so a blank one stands for none.
                Some(r) if r.trim().is_empty() && p.status != PreviousStatus::Fixed => {
                    errors.push(ArtifactError::PreviousFindingEmptyReason(entry));
                }
                Some(r) if r.chars().count() > PREVIOUS_REASON_MAX_CHARS => {
                    errors.push(ArtifactError::PreviousFindingReasonTooLong(entry));
                }
                _ => {}
            }
        }
    }

    /// Every way its statuses fail its job's `last_review`, in order: statuses on a
    /// job without one; then, when the job has previous findings and this is not an `error`, a
    /// missing `## Previous findings` section; then each number outside the list or given
    /// twice, in the order given; then each number without a status. All are mismatches.
    pub fn previous_findings_problems(&self, job: &Job) -> Vec<AnswerError> {
        let mut errors = Vec::new();
        let Some(last) = &job.last_review else {
            if !self.previous_findings.is_empty() {
                errors.push(AnswerError::PreviousFindingsWithoutLastReview);
            }
            return errors;
        };
        let count = last.findings.len() as u32;
        let required = count > 0 && self.verdict != Verdict::Error;
        if required && !body_sections(&self.body).contains(&PREVIOUS_FINDINGS_SECTION) {
            errors.push(AnswerError::PreviousFindingsSectionMissing);
        }
        let mut given = BTreeSet::new();
        for p in &self.previous_findings {
            if p.finding == 0 || p.finding > count {
                errors.push(AnswerError::PreviousFindingUnknown(p.finding));
            } else if !given.insert(p.finding) {
                errors.push(AnswerError::PreviousFindingTwice(p.finding));
            }
        }
        if required {
            errors.extend(
                (1..=count)
                    .filter(|n| !given.contains(n))
                    .map(AnswerError::PreviousFindingMissing),
            );
        }
        errors
    }

    /// The findings that fail it and feed the fix loop, in order: `blocking` and `major` ones,
    /// confirmed or never verified ([`Finding::counts`]).
    pub fn blocking_findings(&self) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(|f| f.counts())
    }

    /// Whether this run may ask decisions: any station with verdict
    /// `needs_human` (they block), or a plan, spec or sort that passes (they are open;
    /// the sort came later).
    pub fn may_ask_decisions(&self) -> bool {
        self.verdict == Verdict::NeedsHuman
            || (self.verdict == Verdict::Pass
                && matches!(
                    self.station.kind,
                    StationKind::Plan | StationKind::Spec | StationKind::Sort
                ))
    }

    /// Whether this run may say what its item's build waits for: a plan or a spec
    /// that passes.
    pub fn may_declare_waits(&self) -> bool {
        self.verdict == Verdict::Pass
            && matches!(self.station.kind, StationKind::Plan | StationKind::Spec)
    }

    /// Whether its decisions block the item: they do on a `needs_human` artifact.
    pub fn decisions_block(&self) -> bool {
        self.verdict == Verdict::NeedsHuman
    }

    /// What this artifact holds that `artifact/v2` cannot carry, by field: a part key, `next`,
    /// a part's `thinking`, a wait other than `merged`, `decisions`, `findings`,
    /// `previous_findings`, `duplicate_of`, `cause`, `waits_for`. Empty for every artifact read from `v2`.
    pub fn not_in_v2(&self) -> Vec<&'static str> {
        let mut fields = Vec::new();
        if self.item.is_part() {
            fields.push("item");
        }
        if self.station.kind.is_board_run() {
            fields.push("station.kind");
        }
        if self.runner.kind == RunnerKind::Board {
            fields.push("runner.kind");
        }
        if self.next.is_some() {
            fields.push("next");
        }
        if !self
            .parts
            .iter()
            .all(|p| p.after.iter().all(v2::wait_fits_v2))
        {
            fields.push("parts[].after[].wait");
        }
        if self.parts.iter().any(|p| p.thinking.is_some()) {
            fields.push("parts[].thinking");
        }
        if !self.decisions.is_empty() {
            fields.push("decisions");
        }
        if !self.findings.is_empty() {
            fields.push("findings");
        }
        if !self.previous_findings.is_empty() {
            fields.push("previous_findings");
        }
        if self.duplicate_of.is_some() {
            fields.push("duplicate_of");
        }
        if self.cause.is_some() {
            fields.push("cause");
        }
        if !self.waits_for.is_empty() {
            fields.push("waits_for");
        }
        if !self.features.is_empty() {
            fields.push("features");
        }
        if !self.pull_requests.is_empty() {
            fields.push("pull_requests");
        }
        fields
    }

    fn check_text(&self, errors: &mut Vec<ArtifactError>) {
        let summary = self.summary.trim();
        if summary.is_empty() {
            errors.push(ArtifactError::Empty("summary"));
        }
        let chars = summary.chars().count();
        if chars > SUMMARY_MAX_CHARS {
            errors.push(ArtifactError::SummaryTooLong(chars));
        }
        if summary.lines().any(|l| l.trim().is_empty()) {
            errors.push(ArtifactError::SummaryNotOneParagraph);
        }
        for (field, value) in [
            ("station.name", &self.station.name),
            ("station.version", &self.station.version),
            ("runner.id", &self.runner.id),
        ] {
            if value.trim().is_empty() {
                errors.push(ArtifactError::Empty(field));
            }
        }
        if self
            .model
            .as_ref()
            .is_some_and(|m| m.name.trim().is_empty())
        {
            errors.push(ArtifactError::Empty("model.name"));
        }
    }

    fn check_attachments(&self, errors: &mut Vec<ArtifactError>) {
        let mut names = BTreeSet::new();
        for file in &self.files {
            if !is_plain_file_name(&file.name) {
                errors.push(ArtifactError::BadFileName(file.name.clone()));
            } else if !names.insert(file.name.as_str()) {
                errors.push(ArtifactError::DuplicateFile(file.name.clone()));
            }
            if file.media_type.trim().is_empty() {
                errors.push(ArtifactError::Empty("files[].media_type"));
            }
        }
        let mut inputs = BTreeSet::new();
        for id in &self.inputs.artifacts {
            if *id == self.id {
                errors.push(ArtifactError::InputIsSelf);
            } else if !inputs.insert(id) {
                errors.push(ArtifactError::DuplicateInput(*id));
            }
        }
    }

    /// Every way this artifact fails to answer `job`, or `Ok` when it answers it.
    pub fn answers(&self, job: &Job) -> Result<(), Vec<AnswerError>> {
        let mut errors = Vec::new();
        if self.job != job.id {
            errors.push(AnswerError::WrongJob {
                expected: job.id,
                got: self.job,
            });
        }
        if self.item != job.item.key {
            errors.push(AnswerError::WrongItem {
                expected: job.item.key.clone(),
                got: self.item.clone(),
            });
        }
        if (self.column, self.step) != (job.column, job.step) {
            errors.push(AnswerError::WrongPlace);
        }
        let s = &job.station;
        if (self.station.kind, &self.station.name, &self.station.version)
            != (s.kind, &s.name, &s.version)
        {
            errors.push(AnswerError::WrongStation);
        }
        if self.inputs.item_digest != job.item.digest() {
            errors.push(AnswerError::StaleItem);
        }
        for id in &self.inputs.artifacts {
            if !job.readable_artifacts.contains(id) {
                errors.push(AnswerError::UnreadableInput(*id));
            }
        }
        for (i, part) in self.parts.iter().enumerate() {
            let known = job
                .item
                .repositories
                .iter()
                .any(|r| r.name == part.repository.trim());
            if !known {
                errors.push(AnswerError::UnknownRepository {
                    part: i as u32 + 1,
                    repository: part.repository.clone(),
                });
            }
        }
        if let Some(original) = &self.duplicate_of
            && !job.related.iter().any(|r| r.key == *original)
        {
            errors.push(AnswerError::DuplicateNotRelated(original.clone()));
        }
        errors.extend(self.previous_findings_problems(job));
        if self.started_at < job.issued_at {
            errors.push(AnswerError::StartedBeforeIssue);
        }
        if self.finished_at > job.deadline {
            errors.push(AnswerError::AfterDeadline);
        }
        self.check_budget(job, &mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn check_budget(&self, job: &Job, errors: &mut Vec<AnswerError>) {
        let budget = job.budget;
        let tokens = self.cost.tokens_in.saturating_add(self.cost.tokens_out);
        if tokens > budget.tokens {
            errors.push(AnswerError::OverTokens {
                used: tokens,
                budget: budget.tokens,
            });
        }
        if self.cost.usd_micros > budget.usd_micros {
            errors.push(AnswerError::OverCost {
                used: self.cost.usd_micros,
                budget: budget.usd_micros,
            });
        }
        let seconds = (self.finished_at - self.started_at).num_seconds();
        let seconds = u64::try_from(seconds).unwrap_or(0);
        if seconds > budget.seconds {
            errors.push(AnswerError::OverTime {
                used: seconds,
                budget: budget.seconds,
            });
        }
    }
}

fn is_plain_file_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}
