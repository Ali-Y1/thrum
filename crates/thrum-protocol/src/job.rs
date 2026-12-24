use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thrum_lifecycle::{ActorKind, Budget, Effort, Outcome, State, StationKind, WaitFor};
use url::Url;
use uuid::Uuid;

use crate::{
    AutoFix, DecisionMade, FEATURE_MAP_MAX_CHARS, FileRef, FindingError, ItemKey, JobDoctor,
    JobFeatureMap, JobFeatures, LastReview, Link, MAX_PULL_READS, Sha256, check_findings,
    is_commit, v2,
};

/// The job format a [`Job`] is read from and written as: `job/v2` or `job/v3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum JobSchema {
    #[serde(rename = "job/v2")]
    V2,
    #[serde(rename = "job/v3")]
    V3,
}

impl JobSchema {
    pub fn as_str(self) -> &'static str {
        match self {
            JobSchema::V2 => "job/v2",
            JobSchema::V3 => "job/v3",
        }
    }

    /// The artifact format that answers a job of this format: a `v3` job may name a part key,
    /// which only `artifact/v3` carries.
    pub fn artifact(self) -> crate::ArtifactSchema {
        match self {
            JobSchema::V2 => crate::ArtifactSchema::V2,
            JobSchema::V3 => crate::ArtifactSchema::V3,
        }
    }
}

/// Tag of the job format.
#[derive(JsonSchema)]
#[schemars(rename = "JobSchema")]
#[allow(dead_code)]
enum JobV3Tag {
    #[schemars(rename = "job/v3")]
    V3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Bug,
    Feature,
    Task,
}

/// The item as a contract: one shape for the reporter, the agent, the developer and the
/// tester.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    /// What should be true afterwards, and what is out of scope.
    pub directive: String,
    /// Where it happens, with pointers, not copies.
    pub context: String,
    /// How a tester proves it on stage.
    pub verification: String,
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
    /// The branch the build branches from and its pull request targets: a lower part's
    /// branch when the part stacks on it. The default branch when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// The item as the board held it when the job was issued. A part's key is its item's key
/// and its number, `AC-12.1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ItemSnapshot {
    pub key: ItemKey,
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
    /// The branch the build commits to and the pull request comes from: `thrum/ac-12` for an
    /// item, `thrum/ac-12.1` for a part, or the branch stored when it was filed: `cairn/ac-12`
    /// in earlier versions, `cairn/ac-14` for a part filed by an earlier version. Absent in `job/v2`,
    /// where the runner derives `cairn/<key>` from the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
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

/// The item this part belongs to, and the part's share of the work. The part's key is
/// `parent` and `number`, `AC-12.1`, or a plain key for a part filed by an earlier version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartOf {
    pub parent: ItemKey,
    pub parent_title: String,
    /// Its place among the parent's parts, from 1.
    pub number: u32,
    /// The one repository this part changes.
    pub repository: String,
    /// This part's tasks, Markdown: the spec's tasks that belong to it.
    pub tasks: String,
    /// Its place in its repository's stack: its pull request's title starts with
    /// it, `[api 1/2]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackPlace>,
    /// The part it stacks on got new commits since this part's last passing build: the build
    /// merges its base in first (a merge, never a rebase).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub behind: bool,
    /// The parent's other parts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub siblings: Vec<PartSummary>,
}

/// One part of a split item, as it stands; `key` is `AC-12.1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PartSummary {
    pub key: ItemKey,
    pub number: u32,
    pub title: String,
    pub repository: String,
    /// Its place in its repository's stack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<StackPlace>,
    pub state: State,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
}

/// A part's place among its parent's parts that change the same repository, in number
/// order: `index` from 1, of `size`. Part 3 of an item whose parts 1 and 3 change
/// `api` is `{ index: 2, size: 2 }`, titled `[api 2/2]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StackPlace {
    pub index: u32,
    pub size: u32,
}

/// A "blocked by" link: the item waits until `key` (an item's or a part's) gets to `until`,
/// or, for a `stack`, builds on it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Wait {
    pub key: ItemKey,
    pub until: WaitFor,
    /// Where the blocker stands.
    pub state: State,
    /// The blocker got there.
    pub reached: bool,
}

impl ItemSnapshot {
    /// SHA-256 of the snapshot's JSON as thrum writes it (fields in declaration order,
    /// maps sorted). An artifact records it, so the board knows which version of the item
    /// the station read.
    pub fn digest(&self) -> Sha256 {
        let json = serde_json::to_vec(self).expect("an item snapshot always serialises");
        Sha256::of(&json)
    }
}

/// One message of an item's conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Message {
    /// The board's id; a later message has a larger one.
    pub id: i64,
    pub at: DateTime<Utc>,
    /// A reporter, a tester, staff, or the agent.
    pub from: ActorKind,
    /// The person's name; absent for the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Markdown; may be empty when the message carries files.
    pub body: String,
    /// Screenshots and other files sent with the message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileRef>,
}

/// An item's conversation as a job carries it: what was said so far, and how long the
/// runner waits for a person's next message before it ends the run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Conversation {
    pub idle_seconds: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<Message>,
}

/// An item like the job's, found by the board: its key, where it stands, and what its latest
/// spec, plan or close note said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelatedItem {
    pub key: ItemKey,
    pub title: String,
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The summary of its latest spec, plan, close note or triage, in that preference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// For a plan or spec job (`v3`): the section of its latest passing plan or spec
    /// most like the job's item, and that section's opening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<Excerpt>,
}

/// What staff keep for every station of an org: the org's root context and the
/// item's project's, each lean Markdown (who the org is, what is active, the rulings, the
/// traps). At least one is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RootContext {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// The most characters of each of a [`RootContext`]'s two texts: a page a station reads on
/// every run.
pub const CONTEXT_MAX_CHARS: usize = 8_000;

/// A section of a related item's plan or spec: which, and how it opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Excerpt {
    /// `plan` or `spec`, and the section's heading: `spec · Design`.
    pub section: String,
    /// At most [`EXCERPT_MAX_CHARS`] characters of the section.
    pub text: String,
}

/// The most characters of an [`Excerpt`]'s text.
pub const EXCERPT_MAX_CHARS: usize = 600;

/// The epic a job's item belongs to: its key, its title, its goal (the epic's body:
/// the goal, the scope, what "done" means) and its other members. Members are items, never
/// parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EpicContext {
    pub key: ItemKey,
    pub title: String,
    pub goal: String,
    /// The epic's members other than the job's item (or the part's item), in board order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<EpicMember>,
}

/// Another member of the job's item's epic, as it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EpicMember {
    pub key: ItemKey,
    pub title: String,
    pub state: State,
}

/// The item a follow-up points at: a problem found once it shipped, filed as a new
/// bug. Where it stands, what it shipped as (its pull requests and releases, its parts'
/// included) and what its approved spec said, so the stations judge whether this is a
/// regression of it or a new problem, and start from what shipped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FollowsUp {
    pub key: ItemKey,
    pub title: String,
    /// `ship`, or `close` once a release closed it.
    pub state: State,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// The release that closed it, by tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_version: Option<String>,
    /// Its `pull_request` and `release` links, its parts' included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// The summary of the spec staff approved it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_summary: Option<String>,
}

/// What a job's credential may do. Nothing beyond the one item it was issued for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    ReadItem,
    ReadArtifacts,
    WriteArtifact,
    /// Read the item's conversation as it goes on.
    ReadMessages,
    /// Post to the item's conversation.
    WriteMessage,
}

/// The station definition a job runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StationSpec {
    pub kind: StationKind,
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
    /// Where `model` and `effort` came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_by: Option<ChosenBy>,
    /// An artifact or the board's sort asked for more than the workflow step allows, and the
    /// run is held to the step's model or effort.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capped: bool,
}

/// Who chose a station run's model and effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChosenBy {
    /// The workflow step's own: nothing earlier on the item chose.
    Step,
    /// An earlier artifact's `next`, or the spec's `parts[].thinking` for a part's build,
    /// capped by the step.
    Artifact,
    /// Staff, with `thrumctl think`; never capped.
    Staff,
    /// The board's sort: the complexity it judged the item at, capped by the
    /// step. Below staff and an artifact's ask, above the step.
    Sort,
}

/// What a runner is handed: one station on one item, in the column the item stands in, with
/// what it may read and spend. A runner answers with exactly one
/// [`Artifact`](crate::Artifact).
///
/// One in-memory form for `job/v2` and `job/v3`; `schema` says which it is read from and
/// written as. Its fields are `v3`'s. A `v2` document is read through [`v2::Job`] (no
/// `base`, no `chosen_by`, plain keys); a `v2` value is written back through it, and refused
/// when it holds what `v2` cannot carry ([`Job::not_in_v2`]; [`Job::validate`] reports the
/// same). Parsing is strict in both versions.
///
/// Serde: use the traits. The associated functions `Job::serialize` and `Job::deserialize`
/// that `#[serde(remote = "Self")]` generates are the bare `v3` shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
#[schemars(
    rename = "Job",
    description = "What a runner is handed: one station on one item, in the column the item \
                   stands in, with what it may read and spend. A runner answers with exactly \
                   one artifact."
)]
pub struct Job {
    #[schemars(with = "JobV3Tag")]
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
    /// The org's and its project's root context (`v3`), when staff keep one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<RootContext>,
    /// The item's project's feature map (`v3`), for verify, spec, plan and
    /// build, when the project keeps one: how to reach each screen of its app, what it shows,
    /// the actions that lead from it and the flows through them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_map: Option<JobFeatureMap>,
    /// The project's features (`v3`), for verify, spec, plan and build, when its
    /// repositories define some: the ones the item's approved spec names in full (before a
    /// spec, plan and spec get the ones most like the item), a line for each other one, and
    /// for verify the repositories' indexes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<JobFeatures>,
    /// What the doctor checks before verify drives anything (`v3`): the deployed
    /// commit of each repository with a merged pull request of the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doctor: Option<JobDoctor>,
    /// What staff decided on the item, oldest first: the decisions its stations
    /// asked and staff answered, a part's parent's included. They stand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub decisions: Vec<DecisionMade>,
    /// The epic the item belongs to, a part's item's for a part: the goal it
    /// serves and the other items working towards it. Context for plan and spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epic: Option<EpicContext>,
    /// The item this one follows up, a part's item's for a part: what shipped, and
    /// the problem found with it since. Context for every station, triage, plan and spec
    /// first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows_up: Option<FollowsUp>,
    /// A review in a project with `auto_fix`: how many times a failing review
    /// already sent the item back to Build, and how many the project allows. Absent
    /// elsewhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_fix: Option<AutoFix>,
    /// A review of a fix round, `auto_fix.rounds` 1 or more: what the review that
    /// sent the item back to Build found and the heads it read. Absent elsewhere, and when the
    /// board has neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_review: Option<LastReview>,
    /// A build in a project with `agent_resolves_conflicts`: when the runner merges
    /// the branch's target in (or the branch's own moved head, on pushing) and the merge
    /// conflicts in no contract file, the build's agent resolves it with a merge commit. Off
    /// elsewhere: a person resolves every conflict.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_resolves_conflicts: bool,
    /// A build sent back to fix work built outside the board: the item
    /// has no approved spec, links the pull request that carries its work, and the job's
    /// feedback says what to fix (the review's findings, or a person's reason for the move).
    /// The build writes no spec file and works from the feedback on the item's branch as the
    /// remote has it. Off elsewhere: a build without an approved spec is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fix_without_spec: bool,
    /// The artifact of this station's last run on the item, which stopped at its budget: this run
    /// carries on from it, with a larger budget, and is told what it had
    /// done. One of the readable artifacts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<Uuid>,
    pub scopes: BTreeSet<Scope>,
    pub budget: Budget,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub runner_labels: BTreeSet<String>,
    pub issued_at: DateTime<Utc>,
    pub deadline: DateTime<Utc>,
}

impl<'de> Deserialize<'de> for Job {
    /// Reads `job/v2` or `job/v3`, strictly, by the document's `schema`.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Job, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let parsed = match value.get("schema").and_then(serde_json::Value::as_str) {
            Some("job/v2") => serde_json::from_value::<v2::Job>(value).map(Into::into),
            Some("job/v3") => Job::deserialize(value),
            Some(other) => {
                return Err(D::Error::custom(format!(
                    "schema {other:?}: a job is job/v2 or job/v3"
                )));
            }
            None => return Err(D::Error::missing_field("schema")),
        };
        parsed.map_err(D::Error::custom)
    }
}

impl Serialize for Job {
    /// Writes the format `schema` names; a `v2` job holding what `v2` cannot carry is
    /// refused.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.schema {
            JobSchema::V3 => Job::serialize(self, serializer),
            JobSchema::V2 => v2::Job::try_from(self)
                .map_err(S::Error::custom)?
                .serialize(serializer),
        }
    }
}

/// Why a job is malformed. [`Job::validate`] reports every one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    #[error("{0} is longer than {CONTEXT_MAX_CHARS} characters")]
    ContextTooLong(&'static str),
    #[error("feature_map is {0} characters; at most {FEATURE_MAP_MAX_CHARS}")]
    FeatureMapTooLong(usize),
    #[error("feature_map names {0} more than once")]
    FeatureMapRepeats(String),
    #[error("{0}")]
    Features(String),
    #[error("{0}")]
    Doctor(String),
    #[error("a related item's excerpt is longer than {EXCERPT_MAX_CHARS} characters")]
    ExcerptTooLong,
    #[error("the deadline is not after issued_at")]
    DeadlineNotAfterIssue,
    #[error("{0} is empty")]
    Empty(&'static str),
    #[error("every job needs the {0:?} scope")]
    MissingScope(Scope),
    #[error("readable artifacts are listed without the read_artifacts scope")]
    ReadableWithoutScope,
    #[error("readable artifact {0} is listed twice")]
    DuplicateReadable(Uuid),
    #[error("the approved {0} artifact is not readable")]
    ApprovedNotReadable(StationKind),
    #[error("a conversation needs the read_messages and write_message scopes")]
    ConversationWithoutScopes,
    #[error("a conversation needs an idle limit")]
    NoIdleLimit,
    #[error("message {0} is from the forge; only people and the agent talk")]
    MessageFromForge(i64),
    #[error("repository {0}: github must be owner/name")]
    BadGithubRepository(String),
    #[error("the budget must allow some tokens and some seconds")]
    EmptyBudget,
    #[error("the item is in {state}; the job runs in {column}")]
    ItemNotInColumn { state: State, column: State },
    #[error("only a model and effort an artifact or the sort asked for are capped")]
    CappedNotByArtifactOrSort,
    #[error("{0} does not match its place among its item's parts")]
    PartKey(ItemKey),
    #[error("{0}: a stack place is an index from 1 to its size")]
    StackPlace(ItemKey),
    #[error("only a review job carries auto_fix")]
    AutoFixOutsideReview,
    #[error("only a build job carries agent_resolves_conflicts")]
    ResolvesConflictsOutsideBuild,
    #[error("only a build job carries fix_without_spec")]
    FixWithoutSpecOutsideBuild,
    #[error("fix_without_spec on a job with an approved spec: the build implements that")]
    FixWithoutSpecHasSpec,
    #[error("fix_without_spec without feedback: nothing says what to fix")]
    FixWithoutSpecNoFeedback,
    #[error("fix_without_spec on an item that links no pull request: there is no work to fix")]
    FixWithoutSpecNoPullRequest,
    #[error("the run it continues, artifact {0}, is not readable")]
    ContinuesNotReadable(Uuid),
    #[error(
        "auto_fix: {}/{} rounds; a project allows at least one, and no review has more",
        .0.rounds, .0.max_rounds
    )]
    AutoFixRounds(AutoFix),
    #[error("only a review job of a fix round (auto_fix.rounds 1 or more) carries last_review")]
    LastReviewOutOfPlace,
    #[error("last_review head {0}: head_sha {1:?} is no commit (40 or 64 lowercase hex digits)")]
    LastReviewBadSha(u32, String),
    #[error("last_review: {0}")]
    LastReviewFinding(FindingError),
    #[error("last_review lists at most {MAX_PULL_READS} heads")]
    LastReviewTooManyHeads,
    #[error("last_review head {0}: its repository is empty")]
    LastReviewHeadNoRepository(u32),
    #[error("last_review head {0}: its pull request has a head already")]
    LastReviewHeadTwice(u32),
    #[error("{0} is not part of job/v2; write job/v3")]
    NotInV2(&'static str),
    #[error("{0} is a part's key: an epic and its members are items")]
    EpicPartKey(ItemKey),
    #[error("the epic lists {0} among the other members; it is the job's own item")]
    EpicListsItself(ItemKey),
    #[error("follows_up names {0}, a part's key: a follow-up points at an item")]
    FollowsUpPartKey(ItemKey),
    #[error("follows_up names {0}, the job's own item")]
    FollowsUpItself(ItemKey),
}

impl Job {
    /// Every problem with this job, or `Ok` when there is none.
    pub fn validate(&self) -> Result<(), Vec<JobError>> {
        let mut errors = Vec::new();
        if self.deadline <= self.issued_at {
            errors.push(JobError::DeadlineNotAfterIssue);
        }
        for (field, value) in [
            ("item.title", &self.item.title),
            ("station.name", &self.station.name),
            ("station.version", &self.station.version),
            ("station.instructions", &self.station.instructions),
        ] {
            if value.trim().is_empty() {
                errors.push(JobError::Empty(field));
            }
        }
        if self.feedback.as_ref().is_some_and(|f| f.trim().is_empty()) {
            errors.push(JobError::Empty("feedback"));
        }
        if let Some(c) = &self.context {
            let texts = [("context.org", &c.org), ("context.project", &c.project)];
            if texts.iter().all(|(_, t)| t.is_none()) {
                errors.push(JobError::Empty("context"));
            }
            for (field, text) in texts {
                let Some(text) = text else { continue };
                if text.trim().is_empty() {
                    errors.push(JobError::Empty(field));
                }
                if text.chars().count() > CONTEXT_MAX_CHARS {
                    errors.push(JobError::ContextTooLong(field));
                }
            }
        }
        if let Some(m) = &self.feature_map {
            if m.is_empty() {
                errors.push(JobError::Empty("feature_map"));
            }
            let chars = m.chars();
            if chars > FEATURE_MAP_MAX_CHARS {
                errors.push(JobError::FeatureMapTooLong(chars));
            }
            for slug in m.repeated() {
                errors.push(JobError::FeatureMapRepeats(slug.to_owned()));
            }
        }
        if let Some(f) = &self.features {
            errors.extend(f.problems().into_iter().map(JobError::Features));
        }
        if let Some(d) = &self.doctor {
            if self.station.kind != StationKind::Verify {
                errors.push(JobError::Doctor(
                    "only a verify job carries a doctor".to_owned(),
                ));
            }
            if d.checks.is_empty() {
                errors.push(JobError::Empty("doctor"));
            }
            for c in &d.checks {
                if c.merges.is_empty() {
                    errors.push(JobError::Doctor(format!(
                        "doctor: {} has no merge to check",
                        c.repository
                    )));
                }
                if !crate::doctor::is_pointer(&c.pointer) {
                    errors.push(JobError::Doctor(format!(
                        "doctor: {:?} is not a JSON pointer",
                        c.pointer
                    )));
                }
            }
        }
        for e in self.related.iter().filter_map(|r| r.excerpt.as_ref()) {
            if e.section.trim().is_empty() || e.text.trim().is_empty() {
                errors.push(JobError::Empty("related[].excerpt"));
            }
            if e.text.chars().count() > EXCERPT_MAX_CHARS {
                errors.push(JobError::ExcerptTooLong);
            }
        }
        for (field, blank) in [
            (
                "decisions[].question",
                self.decisions.iter().any(|d| d.question.trim().is_empty()),
            ),
            (
                "decisions[].answer",
                self.decisions.iter().any(|d| d.answer.trim().is_empty()),
            ),
            (
                "decisions[].note",
                self.decisions
                    .iter()
                    .any(|d| d.note.as_ref().is_some_and(|n| n.trim().is_empty())),
            ),
        ] {
            if blank {
                errors.push(JobError::Empty(field));
            }
        }
        for scope in [Scope::ReadItem, Scope::WriteArtifact] {
            if !self.scopes.contains(&scope) {
                errors.push(JobError::MissingScope(scope));
            }
        }
        if !self.readable_artifacts.is_empty() && !self.scopes.contains(&Scope::ReadArtifacts) {
            errors.push(JobError::ReadableWithoutScope);
        }
        let mut seen = BTreeSet::new();
        for id in &self.readable_artifacts {
            if !seen.insert(id) {
                errors.push(JobError::DuplicateReadable(*id));
            }
        }
        for (station, id) in &self.approved {
            if !self.readable_artifacts.contains(id) {
                errors.push(JobError::ApprovedNotReadable(*station));
            }
        }
        if self.budget.tokens == 0 || self.budget.seconds == 0 {
            errors.push(JobError::EmptyBudget);
        }
        self.check_conversation(&mut errors);
        for repo in &self.item.repositories {
            if repo
                .github
                .as_deref()
                .is_some_and(|g| !is_owner_and_name(g))
            {
                errors.push(JobError::BadGithubRepository(repo.name.clone()));
            }
        }
        if self.item.state != self.column {
            errors.push(JobError::ItemNotInColumn {
                state: self.item.state,
                column: self.column,
            });
        }
        if self
            .item
            .repositories
            .iter()
            .any(|r| r.base.as_ref().is_some_and(|b| b.trim().is_empty()))
        {
            errors.push(JobError::Empty("item.repositories[].base"));
        }
        if self
            .item
            .branch
            .as_ref()
            .is_some_and(|b| b.trim().is_empty())
        {
            errors.push(JobError::Empty("item.branch"));
        }
        // The step caps an artifact's ask and the sort's choice; staff and the step itself
        // are never capped.
        if self.station.capped
            && !matches!(
                self.station.chosen_by,
                Some(ChosenBy::Artifact | ChosenBy::Sort)
            )
        {
            errors.push(JobError::CappedNotByArtifactOrSort);
        }
        self.check_part_keys(&mut errors);
        self.check_stack_places(&mut errors);
        self.check_epic(&mut errors);
        self.check_follows_up(&mut errors);
        if let Some(fix) = self.auto_fix {
            if self.station.kind != StationKind::Review {
                errors.push(JobError::AutoFixOutsideReview);
            }
            if fix.max_rounds == 0 || fix.rounds > fix.max_rounds {
                errors.push(JobError::AutoFixRounds(fix));
            }
        }
        self.check_last_review(&mut errors);
        if self.agent_resolves_conflicts && self.station.kind != StationKind::Build {
            errors.push(JobError::ResolvesConflictsOutsideBuild);
        }
        if self.fix_without_spec {
            if self.station.kind != StationKind::Build {
                errors.push(JobError::FixWithoutSpecOutsideBuild);
            }
            if self.approved.contains_key(&StationKind::Spec) {
                errors.push(JobError::FixWithoutSpecHasSpec);
            }
            if self.feedback.is_none() {
                errors.push(JobError::FixWithoutSpecNoFeedback);
            }
            if !self
                .item
                .links
                .iter()
                .any(|l| l.kind == crate::LinkKind::PullRequest)
            {
                errors.push(JobError::FixWithoutSpecNoPullRequest);
            }
        }
        if let Some(stopped) = self.continues {
            if !self.readable_artifacts.contains(&stopped) {
                errors.push(JobError::ContinuesNotReadable(stopped));
            }
        }
        if self.schema == JobSchema::V2 {
            errors.extend(self.not_in_v2().into_iter().map(JobError::NotInV2));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// What this job holds that `job/v2` cannot carry, by field: a part key, a repository's
    /// `base`, the item's `branch`, a part's stack place or `behind`, a `stack` wait,
    /// `station.chosen_by`, `station.capped`, `decisions`, `epic`, `follows_up`, `auto_fix`,
    /// `last_review`, `agent_resolves_conflicts`, `fix_without_spec`, `continues`, `feature_map`, `features`,
    /// `doctor`. Empty for
    /// every job read from `v2`.
    pub fn not_in_v2(&self) -> Vec<&'static str> {
        let i = &self.item;
        let part_of = i.part_of.as_ref();
        let mut fields = Vec::new();
        for (field, present) in [
            ("item.key", i.key.is_part()),
            (
                "item.part_of.parent",
                part_of.is_some_and(|p| p.parent.is_part()),
            ),
            (
                "item.part_of.siblings[].key",
                part_of.is_some_and(|p| p.siblings.iter().any(|s| s.key.is_part())),
            ),
            (
                "item.part_of.siblings[].stack",
                part_of.is_some_and(|p| p.siblings.iter().any(|s| s.stack.is_some())),
            ),
            (
                "item.part_of.stack",
                part_of.is_some_and(|p| p.stack.is_some()),
            ),
            ("item.part_of.behind", part_of.is_some_and(|p| p.behind)),
            ("item.parts[].key", i.parts.iter().any(|p| p.key.is_part())),
            (
                "item.parts[].stack",
                i.parts.iter().any(|p| p.stack.is_some()),
            ),
            (
                "item.blocked_by[].key",
                i.blocked_by.iter().any(|w| w.key.is_part()),
            ),
            (
                "item.blocked_by[].until",
                i.blocked_by.iter().any(|w| w.until.until().is_none()),
            ),
            ("item.branch", i.branch.is_some()),
            (
                "related[].key",
                self.related.iter().any(|r| r.key.is_part()),
            ),
            (
                "related[].excerpt",
                self.related.iter().any(|r| r.excerpt.is_some()),
            ),
            ("context", self.context.is_some()),
            ("feature_map", self.feature_map.is_some()),
            ("features", self.features.is_some()),
            ("doctor", self.doctor.is_some()),
            (
                "item.repositories[].base",
                i.repositories.iter().any(|r| r.base.is_some()),
            ),
            ("station.kind", self.station.kind.is_board_run()),
            ("station.chosen_by", self.station.chosen_by.is_some()),
            ("station.capped", self.station.capped),
            ("decisions", !self.decisions.is_empty()),
            ("epic", self.epic.is_some()),
            ("follows_up", self.follows_up.is_some()),
            ("auto_fix", self.auto_fix.is_some()),
            ("last_review", self.last_review.is_some()),
            ("agent_resolves_conflicts", self.agent_resolves_conflicts),
            ("fix_without_spec", self.fix_without_spec),
            ("continues", self.continues.is_some()),
        ] {
            if present {
                fields.push(field);
            }
        }
        fields
    }

    /// `last_review` rides on a review of a fix round only, holds a finding or a head, and its
    /// findings and heads are well formed.
    fn check_last_review(&self, errors: &mut Vec<JobError>) {
        let Some(last) = &self.last_review else {
            return;
        };
        let in_round = self.station.kind == StationKind::Review
            && self.auto_fix.is_some_and(|f| f.rounds >= 1);
        if !in_round {
            errors.push(JobError::LastReviewOutOfPlace);
        }
        if last.findings.is_empty() && last.heads.is_empty() {
            errors.push(JobError::Empty("last_review"));
        }
        errors.extend(
            check_findings(&last.findings)
                .into_iter()
                .map(JobError::LastReviewFinding),
        );
        if last.heads.len() > MAX_PULL_READS {
            errors.push(JobError::LastReviewTooManyHeads);
        }
        for (i, head) in last.heads.iter().enumerate() {
            let n = i as u32 + 1;
            if head.repository.trim().is_empty() {
                errors.push(JobError::LastReviewHeadNoRepository(n));
            }
            if !is_commit(&head.head_sha) {
                errors.push(JobError::LastReviewBadSha(n, head.head_sha.clone()));
            }
            if last.heads[..i].iter().any(|h| h.url == head.url) {
                errors.push(JobError::LastReviewHeadTwice(n));
            }
        }
    }

    /// A part key names its place: the job's item `AC-12.1` is part 1 of `AC-12`, and the
    /// parts and siblings it lists are numbered as their keys say. Plain keys (parts filed
    /// in earlier versions) are not checked.
    fn check_part_keys(&self, errors: &mut Vec<JobError>) {
        let i = &self.item;
        let fits = |key: &ItemKey, parent: &ItemKey, number: u32| {
            !key.is_part() || (key.parent().as_ref() == Some(parent) && key.part() == Some(number))
        };
        let placed = match &i.part_of {
            Some(p) => fits(&i.key, &p.parent, p.number),
            None => !i.key.is_part(),
        };
        if !placed {
            errors.push(JobError::PartKey(i.key.clone()));
        }
        let siblings = i.part_of.iter().flat_map(|p| {
            p.siblings
                .iter()
                .filter(|s| !fits(&s.key, &p.parent, s.number))
        });
        let parts = i.parts.iter().filter(|s| !fits(&s.key, &i.key, s.number));
        for s in siblings.chain(parts) {
            errors.push(JobError::PartKey(s.key.clone()));
        }
    }

    /// Every stack place is an index from 1 to its size.
    fn check_stack_places(&self, errors: &mut Vec<JobError>) {
        let bad = |s: &Option<StackPlace>| s.is_some_and(|s| s.index == 0 || s.index > s.size);
        let i = &self.item;
        if let Some(p) = &i.part_of {
            if bad(&p.stack) {
                errors.push(JobError::StackPlace(i.key.clone()));
            }
            for s in p.siblings.iter().filter(|s| bad(&s.stack)) {
                errors.push(JobError::StackPlace(s.key.clone()));
            }
        }
        for s in i.parts.iter().filter(|s| bad(&s.stack)) {
            errors.push(JobError::StackPlace(s.key.clone()));
        }
    }

    /// The epic has a title; it and its members are items, and its members are the others: the
    /// job's item, or a part's item, is not among them.
    fn check_epic(&self, errors: &mut Vec<JobError>) {
        let Some(epic) = &self.epic else {
            return;
        };
        if epic.title.trim().is_empty() {
            errors.push(JobError::Empty("epic.title"));
        }
        let own = match &self.item.part_of {
            Some(p) => &p.parent,
            None => &self.item.key,
        };
        for key in std::iter::once(&epic.key).chain(epic.members.iter().map(|m| &m.key)) {
            if key.is_part() {
                errors.push(JobError::EpicPartKey(key.clone()));
            }
        }
        if epic.members.iter().any(|m| &m.key == own) {
            errors.push(JobError::EpicListsItself(own.clone()));
        }
    }

    /// The item followed up has a title; it is an item, and another than the job's own (a
    /// part's item's, for a part).
    fn check_follows_up(&self, errors: &mut Vec<JobError>) {
        let Some(origin) = &self.follows_up else {
            return;
        };
        if origin.title.trim().is_empty() {
            errors.push(JobError::Empty("follows_up.title"));
        }
        if origin
            .released_version
            .as_ref()
            .is_some_and(|v| v.trim().is_empty())
        {
            errors.push(JobError::Empty("follows_up.released_version"));
        }
        if origin.key.is_part() {
            errors.push(JobError::FollowsUpPartKey(origin.key.clone()));
        }
        let own = match &self.item.part_of {
            Some(p) => &p.parent,
            None => &self.item.key,
        };
        if &origin.key == own {
            errors.push(JobError::FollowsUpItself(own.clone()));
        }
    }

    fn check_conversation(&self, errors: &mut Vec<JobError>) {
        let Some(c) = &self.conversation else {
            return;
        };
        if !self.scopes.contains(&Scope::ReadMessages)
            || !self.scopes.contains(&Scope::WriteMessage)
        {
            errors.push(JobError::ConversationWithoutScopes);
        }
        if c.idle_seconds == 0 {
            errors.push(JobError::NoIdleLimit);
        }
        for m in &c.messages {
            if m.from == ActorKind::Forge {
                errors.push(JobError::MessageFromForge(m.id));
            }
        }
    }
}

/// `owner/name`: two non-empty parts of letters, digits, `-`, `_` and `.`.
fn is_owner_and_name(text: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p != "."
            && p != ".."
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!(text.split_once('/'), Some((owner, name)) if part(owner) && part(name))
}
