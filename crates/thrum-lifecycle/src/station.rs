use std::collections::BTreeSet;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Thinking;

/// The kinds of station. Each kind has a fixed artifact body (`thrum-protocol` holds the
/// sections), so an artifact reads the same in every org.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum StationKind {
    /// Talks with the reporter until the report is confirmed and the item contract is
    /// written, or hands the item to a person.
    Triage,
    /// Approach, files likely touched, risks and size, once an item is validated.
    Plan,
    /// The specification of an item whose plan is approved: why, requirements with
    /// scenarios, design, tasks and verification.
    Spec,
    /// Implements the approved specification on its own branch and opens a draft pull
    /// request.
    Build,
    /// Runs the repository's gates on the pull request and records their counts.
    Check,
    /// Findings by severity, and the repository's contracts checked.
    Review,
    /// Runs the item's verification steps on stage and suggests a verdict to the tester.
    Verify,
    /// The changelog line and the note a client reads.
    Release,
    /// The reason an item is closed, and the duplicate it points to.
    Close,
    /// The board sorts the item with a decision model: its type and module labels, its
    /// priority, and the model and effort of its reasoning stations. The board runs
    /// it itself; no workflow places it and no runner leases it.
    Sort,
}

impl StationKind {
    /// The kinds a workflow places in its columns, in life-cycle order: every kind but
    /// [`StationKind::Sort`], which only the board runs.
    pub const ALL: [StationKind; 9] = [
        StationKind::Triage,
        StationKind::Plan,
        StationKind::Spec,
        StationKind::Build,
        StationKind::Check,
        StationKind::Review,
        StationKind::Verify,
        StationKind::Release,
        StationKind::Close,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            StationKind::Triage => "triage",
            StationKind::Plan => "plan",
            StationKind::Spec => "spec",
            StationKind::Build => "build",
            StationKind::Check => "check",
            StationKind::Review => "review",
            StationKind::Verify => "verify",
            StationKind::Release => "release",
            StationKind::Close => "close",
            StationKind::Sort => "sort",
        }
    }

    /// Only the board runs it: no workflow places it, no runner leases it.
    pub fn is_board_run(self) -> bool {
        self == StationKind::Sort
    }
}

// The kinds a workflow may place, and the kinds the `v2` formats name: every `StationKind`
// but `sort`. It gives `workflow/v2`, `artifact/v2` and `job/v2` their
// `StationKind` exactly as it was frozen, so its doc comments (the schemas'
// descriptions) are never edited.
/// The kinds of station. Each kind has a fixed artifact body (`thrum-protocol` holds the
/// sections), so an artifact reads the same in every org.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "StationKind")]
pub enum PlacedStation {
    /// Talks with the reporter until the report is confirmed and the item contract is
    /// written, or hands the item to a person.
    Triage,
    /// Approach, files likely touched, risks and size, once an item is validated.
    Plan,
    /// The specification of an item whose plan is approved: why, requirements with
    /// scenarios, design, tasks and verification.
    Spec,
    /// Implements the approved specification on its own branch and opens a draft pull
    /// request.
    Build,
    /// Runs the repository's gates on the pull request and records their counts.
    Check,
    /// Findings by severity, and the repository's contracts checked.
    Review,
    /// Runs the item's verification steps on stage and suggests a verdict to the tester.
    Verify,
    /// The changelog line and the note a client reads.
    Release,
    /// The reason an item is closed, and the duplicate it points to.
    Close,
}

impl From<PlacedStation> for StationKind {
    fn from(k: PlacedStation) -> StationKind {
        match k {
            PlacedStation::Triage => StationKind::Triage,
            PlacedStation::Plan => StationKind::Plan,
            PlacedStation::Spec => StationKind::Spec,
            PlacedStation::Build => StationKind::Build,
            PlacedStation::Check => StationKind::Check,
            PlacedStation::Review => StationKind::Review,
            PlacedStation::Verify => StationKind::Verify,
            PlacedStation::Release => StationKind::Release,
            PlacedStation::Close => StationKind::Close,
        }
    }
}

impl TryFrom<StationKind> for PlacedStation {
    type Error = StationKind;

    /// Refused for a kind only the board runs; the error is that kind.
    fn try_from(k: StationKind) -> Result<PlacedStation, StationKind> {
        Ok(match k {
            StationKind::Triage => PlacedStation::Triage,
            StationKind::Plan => PlacedStation::Plan,
            StationKind::Spec => PlacedStation::Spec,
            StationKind::Build => PlacedStation::Build,
            StationKind::Check => PlacedStation::Check,
            StationKind::Review => PlacedStation::Review,
            StationKind::Verify => PlacedStation::Verify,
            StationKind::Release => PlacedStation::Release,
            StationKind::Close => PlacedStation::Close,
            StationKind::Sort => return Err(k),
        })
    }
}

impl fmt::Display for StationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The board's own tools a station's agent may call, as Claude Code names them.
pub const BOARD_TOOLS: [&str; 3] = [
    "mcp__thrum__search_items",
    "mcp__thrum__read_item",
    "mcp__thrum__list_decisions",
];

/// What a station's agent may do: the tools it gets, the git commands it may run, whether it
/// may run the repository's build, lint and test commands and edit files, and what is always
/// refused. The runner enforces it; the board shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tools {
    /// Claude Code's tools, by name.
    pub tools: &'static [&'static str],
    /// Git commands it may run: one named alone takes any arguments (`git status`), one named
    /// with its arguments runs only as written (`git fetch origin`).
    pub git: &'static [&'static str],
    /// It may run the build, lint and test commands the runner allows.
    pub commands: bool,
    /// Its edits are accepted without asking.
    pub edits: bool,
    /// Commands it is always refused.
    pub refused: &'static [&'static str],
}

const READ: [&str; 3] = ["Read", "Grep", "Glob"];
const GIT: [&str; 6] = [
    "git status",
    "git diff",
    "git log",
    "git show",
    "git add",
    "git commit",
];

impl StationKind {
    /// What this kind of station's agent may do.
    /// Whether its agent gets the board's tools: the stations that decide what an
    /// item is and how it is done, and the review.
    pub fn uses_board_tools(self) -> bool {
        matches!(
            self,
            StationKind::Triage | StationKind::Plan | StationKind::Spec | StationKind::Review
        )
    }

    /// Whether its agent may also run the commands its repository lists in `.thrum/commands`: the
    /// stations that run the repository's gates, the build and the check.
    /// Verify runs commands too, but not the repository's checks: those are the check's and a
    /// person's own verification.
    pub fn runs_repository_commands(self) -> bool {
        matches!(self, StationKind::Build | StationKind::Check)
    }

    /// Whether a passing run may leave open decisions for staff; every
    /// station may ask blocking ones with `needs_human`.
    pub fn decides_on_pass(self) -> bool {
        matches!(
            self,
            StationKind::Plan | StationKind::Spec | StationKind::Sort
        )
    }

    pub fn tools(self) -> Tools {
        match self {
            StationKind::Build => Tools {
                tools: &["Read", "Grep", "Glob", "Edit", "Write", "Bash"],
                git: &GIT,
                commands: true,
                edits: true,
                refused: &["git push"],
            },
            StationKind::Check => Tools {
                tools: &["Read", "Grep", "Glob", "Bash"],
                git: &GIT_READ,
                commands: true,
                edits: false,
                refused: &[],
            },
            StationKind::Verify => Tools {
                tools: &["Read", "Grep", "Glob", "Bash"],
                git: &GIT_VERIFY,
                commands: true,
                edits: false,
                refused: &[],
            },
            // The review reads the pull request's diff: read-only git, nothing else to run.
            StationKind::Review => Tools {
                tools: &["Read", "Grep", "Glob", "Bash"],
                git: &GIT_READ,
                commands: false,
                edits: false,
                refused: &[],
            },
            _ => Tools {
                tools: &READ,
                git: &[],
                commands: false,
                edits: false,
                refused: &[],
            },
        }
    }
}

const GIT_READ: [&str; 4] = ["git status", "git diff", "git log", "git show"];
/// Verify also reads the default branch as it is now. Only `git fetch origin`, as
/// written: a fetch's options can start a command (`--upload-pack`), so `git fetch` with any
/// arguments would run anything.
const GIT_VERIFY: [&str; 5] = [
    "git status",
    "git diff",
    "git log",
    "git show",
    "git fetch origin",
];

/// A station run's verdict, carried by its artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    /// A person has to look: questions for the reporter, or a hand-over to staff.
    NeedsHuman,
    /// The run itself broke; the artifact says how.
    Error,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
            Verdict::NeedsHuman => "needs_human",
            Verdict::Error => "error",
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How hard the agent thinks: Claude Code's effort levels.
// Ordered as declared, `Low < Medium < High < Xhigh < Max`: a step's effort is the ceiling of
// what an artifact may ask for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 5] = [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::Xhigh,
        Effort::Max,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The ceiling for one station run. Money is in micro-dollars (1 USD = 1 000 000), so no
/// float ever holds a cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    pub tokens: u64,
    pub seconds: u64,
    pub usd_micros: u64,
}

/// One station in a column. A column's stations run in the order listed: each
/// starts when the one before it passed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StationStep {
    #[schemars(with = "PlacedStation")]
    pub station: StationKind,
    /// Labels a runner must carry to take the job (`build`, `stage-access`, …); empty means
    /// any runner.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub runner_labels: BTreeSet<String>,
    pub budget: Budget,
    /// The model the agent runs (`opus`, `sonnet`, or a full name) when nothing earlier on the
    /// item chose one, and the most an artifact may ask for: an ask of a higher family runs at
    /// this one. The runner's own default when absent, and then no ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// How hard it thinks when nothing earlier on the item chose, and the most an artifact may
    /// ask for: a higher effort runs at this one. The runner's own default when
    /// absent, and then no ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

impl StationStep {
    /// The step's own model and effort: its default and its ceiling.
    pub fn thinking(&self) -> Thinking {
        Thinking {
            model: self.model.clone(),
            effort: self.effort,
        }
    }
}
