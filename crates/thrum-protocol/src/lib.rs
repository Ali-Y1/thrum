//! The wire standard between the board and its runners.
//!
//! - [`Job`] (`job/v2`, `job/v3`): what a runner is handed — one item, one station in the
//!   column the item stands in, its scopes, its budget and its deadline.
//! - [`Artifact`] (`artifact/v2`, `artifact/v3`): what every station run leaves, exactly one
//!   per run, a crashed run included (verdict `error`).
//! - [`schema_files`]: the JSON Schemas generated from these types and from the
//!   [`Workflow`], checked in under `schemas/` so the web app and any other reader use
//!   the same contract.
//! - [`env`]: the `THRUM_*` environment the binaries read.
//!
//! v2 replaced v1 before the tool shipped. v3 sits beside it: part keys
//! (`AC-12.1`), stacked parts, a repository's `base`, and the model and effort each station
//! asks of the next; later versions added the decisions a station asks staff and the answers later
//! jobs carry, the epic a job's item belongs to, a review's findings and where a review
//! stands in its project's fix loop, the shipped item a follow-up points at, the items a plan
//! or spec says its item's build waits for, a finding's other places, the last review a fix
//! round's review job carries and the status a review gives each of its findings. [`Job`] and [`Artifact`] are one
//! in-memory form of both versions, with `v3`'s fields; [`v2`] holds the frozen `v2` wire
//! types they read and write through.
//! - [`FeatureMapReport`] (`feature-map/v2`; `feature-map/v1` is read
//!   through [`feature_map::v1`]): what a verify run or a survey saw of a project's screens,
//!   their actions and the flows it walked, the file a verify run attaches; `job/v3` carries
//!   the project's map as [`JobFeatureMap`].
//! - [`feature`]: `feature/v1`, the files a product repository defines its features
//!   in, parsed strictly ([`parse_feature`], [`read_features`]); `feature-results/v1`, what a
//!   verify run proved of each sub-feature; `job/v3` carries the features as [`JobFeatures`]
//!   and a spec's `artifact/v3` names the ones it touches as [`FeatureChange`].
//! - [`doctor`]: what verify's doctor checks (`job/v3` [`JobDoctor`]) and read
//!   (`doctor/v1`, [`DoctorReport`]).

mod artifact;
mod cause;
mod decision;
mod digest;
pub mod doctor;
pub mod env;
pub mod feature;
pub mod feature_map;
mod finding;
mod instructions;
mod job;
mod key;
mod pull_read;
mod schema;
mod sections;
pub mod v2;
mod wait;

pub use artifact::{
    After, AfterAsk, AnswerError, Artifact, ArtifactError, ArtifactSchema, Cost, FileRef, Inputs,
    Link, LinkKind, MAX_PARTS, ModelRef, PREVIOUS_FINDINGS_SECTION, PartAsk, PartError, PartPlan,
    PartWait, RunnerKind, RunnerRef, SUMMARY_MAX_CHARS, StationRef, check_parts,
};
pub use cause::Cause;
pub use decision::{
    Answered, Decision, DecisionError, DecisionMade, DecisionOption, MAX_DECISIONS, MAX_OPTIONS,
    check_decisions, is_kebab_case,
};
pub use digest::{DigestError, Sha256};
pub use doctor::{
    DOCTOR_FILE, DoctorCheck, DoctorMerge, DoctorReading, DoctorReport, JobDoctor, MergeReading,
};
pub use feature::results::{
    FEATURE_RESULTS_FILE, FeatureNote, FeatureResult, FeatureResults, NoteKind, SubFeatureResult,
    SubFeatureStatus, verdict_problems,
};
pub use feature::{
    FEATURES_DIR, FEATURES_INDEX, FEATURES_MAX_CHARS, Feature, FeatureChange, FeatureChangeKind,
    FeatureFrontmatter, FeatureIndexText, FeatureLine, FeatureProblem, FeatureRead, FeatureSet,
    JobFeature, JobFeatures, SubFeatureLast, check_feature_changes, parse_feature, read_features,
};
pub use feature_map::{
    ActionKind, ActionObservation, ApiCall, FEATURE_MAP_FILE, FEATURE_MAP_MAX_CHARS,
    FeatureMapError, FeatureMapReport, FeatureMapSchema, FlowObservation, FlowStep, HttpMethod,
    JobFeatureMap, MapAction, MapEntry, MapFlow, MapFlowLine, MapFlowStep, MapIndexEntry,
    MapStatus, ScreenKind, ScreenObservation, Shortcut, action_key, is_api_path, is_app_path,
    is_picture_name, is_slug, lenient::Salvaged, step_problems,
};
pub use finding::{
    AutoFix, Finding, FindingError, LastReview, Location, MAX_FINDINGS, MAX_LOCATIONS,
    PREVIOUS_REASON_MAX_CHARS, PreviousFinding, PreviousStatus, ReviewedHead, Severity,
    VERIFICATION_REASON_MAX_CHARS, Verification, VerifyResult, check_findings,
};
pub use instructions::{asks_for_lessons, instructions, split_frontmatter};
pub use job::{
    CONTEXT_MAX_CHARS, ChosenBy, Contract, Conversation, EXCERPT_MAX_CHARS, EpicContext,
    EpicMember, Excerpt, FollowsUp, ItemKind, ItemSnapshot, Job, JobError, JobSchema, Message,
    PartOf, PartSummary, RelatedItem, Repository, RootContext, Scope, StackPlace, StationSpec,
    Wait,
};
pub use key::{ItemKey, KeyError};
pub use pull_read::{
    ContractRead, MAX_CONTRACT_FILES, MAX_PULL_READS, PullRead, PullReadError, check_pull_reads,
    is_commit,
};
pub use schema::{SchemaFile, schema_files};
pub use sections::{body_sections, required_sections, section_text, without_section};
pub use thrum_lifecycle::{
    ActorKind, Applied, BOARD_TOOLS, Budget, Effort, ModelFamily, Outcome, State, StationKind,
    Thinking, Until, Verdict, WaitFor, Workflow,
};
pub use wait::{MAX_WAITS, WAIT_REASON_MAX_CHARS, WaitAsk, WaitError, check_waits};
