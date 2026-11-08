//! The wire standard between the board and its runners.
//!
//! - [`Job`] (`job/v2`, `job/v3`): what a runner is handed — one item, one station in the
//!   column the item stands in, its scopes, its budget and its deadline.
//! - [`Artifact`] (`artifact/v2`, `artifact/v3`): what every station run leaves, exactly one
//!   per run, a crashed run included (verdict `error`).
//! - [`schema_files`]: the JSON Schemas generated from these types and from the
//!   [`Workflow`], checked in under `schemas/` so the web app and any other reader use
//!   the same contract.
//! - [`env`]: the `THRUM_*` environment the binaries read, and the `CAIRN_*` names they read
//!   until every deployment has moved.
//!
//! v2 replaced v1 before the tool shipped. v3 sits beside it: part keys
//! (`SB-12.1`), stacked parts, a repository's `base`, and the model and effort each station
//! asks of the next; later versions added the decisions a station asks staff and the answers later
//! jobs carry, the epic a job's item belongs to, a review's findings and where a review
//! stands in its project's fix loop, and the shipped item a follow-up points at. [`Job`] and [`Artifact`] are one
//! in-memory form of both versions, with `v3`'s fields; [`v2`] holds the frozen `v2` wire
//! types they read and write through.

mod artifact;
mod decision;
mod digest;
pub mod env;
mod finding;
mod job;
mod key;
mod schema;
mod sections;
pub mod v2;

pub use artifact::{
    After, AfterAsk, AnswerError, Artifact, ArtifactError, ArtifactSchema, Cost, FileRef, Inputs,
    Link, LinkKind, MAX_PARTS, ModelRef, PartAsk, PartError, PartPlan, PartWait, RunnerKind,
    RunnerRef, SUMMARY_MAX_CHARS, StationRef, check_parts,
};
pub use decision::{
    Decision, DecisionError, DecisionMade, DecisionOption, MAX_DECISIONS, MAX_OPTIONS,
    check_decisions, is_kebab_case,
};
pub use digest::{DigestError, Sha256};
pub use finding::{AutoFix, Finding, FindingError, MAX_FINDINGS, Severity, check_findings};
pub use job::{
    CONTEXT_MAX_CHARS, ChosenBy, Contract, Conversation, EXCERPT_MAX_CHARS, EpicContext,
    EpicMember, Excerpt, FollowsUp, ItemKind, ItemSnapshot, Job, JobError, JobSchema, Message,
    PartOf, PartSummary, RelatedItem, Repository, RootContext, Scope, StackPlace, StationSpec,
    Wait,
};
pub use key::{ItemKey, KeyError};
pub use schema::{SchemaFile, schema_files};
pub use sections::{body_sections, required_sections, section_text};
pub use thrum_lifecycle::{
    ActorKind, Applied, BOARD_TOOLS, Budget, Effort, ModelFamily, Outcome, State, StationKind,
    Thinking, Until, Verdict, WaitFor, Workflow,
};
