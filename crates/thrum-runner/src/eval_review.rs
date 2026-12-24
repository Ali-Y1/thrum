//! `thrum-runner eval-review`: replays the review station on cases kept in the
//! reviewed repository (`.thrum/review-eval/*.toml`) and scores whether it catches the defect
//! each case names.
//!
//! A case pins a pull request's `base` and `head`. The runner makes a scratch remote of the
//! checkout with the two commits on branches of their own, synthesises a review `job/v3` that
//! links a pull request there, and answers it as a leased review is answered
//! ([`crate::run::replay`]): the same clone, checkout, prompt, agent run, correction and
//! post-processing, but nothing reaches a board or GitHub. A finding at an expected place is
//! located; a located finding a judge agent accepts as naming the defect catches the case.
//! Findings are scored as GitHub shows them after the verifier: a rejected one is
//! neither judged nor noise, and a plausible one counts as minor.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use clap::Parser;
use serde::{Deserialize, Serialize};
use thrum_protocol::{
    ChosenBy, Contract, Effort, Finding, ItemKey, ItemKind, ItemSnapshot, Job, JobSchema, Link,
    LinkKind, Repository, RootContext, Scope, Severity, Sha256, State, StationKind, StationSpec,
    Verdict, VerifyResult, Workflow,
};
use uuid::Uuid;

use crate::agent::{AgentSpec, DEFAULT_ALLOWED, Format};
use crate::build::{CLONE_DEPTH, git};
use crate::client::Leased;
use crate::run::RunnerConfig;

/// The built-in review station, as the board sends it when an org keeps no version of its own.
const BUILT_IN: &str = include_str!("../../thrum-server/stations/review/SKILL.md");

/// Where a repository keeps its cases, and the folder of results beside them that is not read.
pub const CASES_DIR: &str = ".thrum/review-eval";

/// The format of the JSON result (`--out`).
pub const RESULT_SCHEMA: &str = "review-eval/v1";

/// How far outside an expected range a finding's line may be and still be located.
pub const LINE_SLACK: u32 = 5;

/// The most a judge's one turn may spend.
const JUDGE_BUDGET_USD_MICROS: u64 = 500_000;

const JUDGE_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Parser, Debug)]
#[command(
    name = "thrum-runner eval-review",
    about = "Replays the review station on a repository's review-eval cases and scores it; \
             posts nothing"
)]
pub struct EvalCli {
    /// The reviewed repository's checkout.
    #[arg(long)]
    repo: PathBuf,
    /// The cases' folder; the checkout's `.thrum/review-eval` when absent.
    #[arg(long)]
    cases: Option<PathBuf>,
    /// The review station definition to score (a SKILL.md); the built-in one when absent.
    #[arg(long)]
    station: Option<PathBuf>,
    /// Runs of each case.
    #[arg(long, default_value_t = 1)]
    repeat: u32,
    /// Write the result as JSON here.
    #[arg(long)]
    out: Option<PathBuf>,
    /// An earlier result (`--out`) to print the change per case against.
    #[arg(long)]
    compare: Option<PathBuf>,
    /// The review's model; the standard workflow's review step's, else the agent's default.
    #[arg(long)]
    model: Option<String>,
    /// The review's effort (low, medium, high, xhigh, max).
    #[arg(long)]
    effort: Option<String>,
    /// The org's accepted lessons for the review, one per line (blank lines and lines that
    /// start with `#` are skipped), told to the agent as the board tells them.
    #[arg(long)]
    lessons: Option<PathBuf>,
    /// The org's and the project's root context, a TOML file with `org` and `project`, each
    /// Markdown and either one optional, carried by the job as the board carries it.
    #[arg(long)]
    context: Option<PathBuf>,
    /// The judge's model.
    #[arg(long, default_value = "sonnet")]
    judge_model: String,
    /// Scratch space, outside the reviewed checkout: each eval makes its own folder in it for
    /// the scratch remote and each run's clone, and removes it. The system's temporary
    /// directory's `thrum-eval-review` when absent.
    #[arg(long)]
    work_dir: Option<PathBuf>,
    /// How the agent's output is read; `claude` when no agent command is given.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// The agent command, as the runner takes it; the prompt arrives on its standard input.
    #[arg(last = true)]
    agent: Vec<String>,
}

/// One case: a pull request whose review should have caught `defect` at `expected`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub title: String,
    /// The item or note the defect shipped under.
    #[serde(default)]
    pub incident: Option<String>,
    /// The repository's name as the board knows it.
    pub repository: String,
    /// The commit the pull request targets (`git diff base...head`).
    pub base: String,
    pub head: String,
    /// What the reviewer had: the pull request's title and body, or the item's directive.
    pub contract: String,
    /// The failure, as a reviewer would have had to state it; only the judge reads it.
    pub defect: String,
    pub expected: Vec<Expected>,
}

/// Where the defect is, in the head's version of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    pub file: String,
    pub lines: [u32; 2],
}

/// Every problem with `case`, read from `name`.
fn check_case(name: &str, case: &Case) -> Vec<String> {
    let mut problems = Vec::new();
    if !thrum_protocol::is_kebab_case(&case.id) {
        problems.push(format!("{name}: id: {:?} is not kebab-case", case.id));
    }
    for (field, value) in [
        ("title", &case.title),
        ("repository", &case.repository),
        ("contract", &case.contract),
        ("defect", &case.defect),
    ] {
        if value.trim().is_empty() {
            problems.push(format!("{name}: {field}: empty"));
        }
    }
    for (field, sha) in [("base", &case.base), ("head", &case.head)] {
        let hex = sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !(7..=40).contains(&sha.len()) || !hex {
            problems.push(format!(
                "{name}: {field}: {sha:?} is not a commit SHA (7 to 40 lowercase hex characters)"
            ));
        }
    }
    if case.expected.is_empty() {
        problems.push(format!(
            "{name}: expected: none; a case names at least one place"
        ));
    }
    for (i, e) in case.expected.iter().enumerate() {
        if e.file.trim().is_empty() {
            problems.push(format!("{name}: expected[{i}].file: empty"));
        }
        let [from, to] = e.lines;
        if from == 0 || from > to {
            problems.push(format!(
                "{name}: expected[{i}].lines: [{from}, {to}] is not a range of lines from 1"
            ));
        }
    }
    problems
}

/// Every case in `dir` (its `*.toml` files, not its folders, so `results/` is not read), by
/// file name; or every problem with them, each with its file and field.
pub fn load_cases(dir: &Path) -> Result<Vec<Case>, Vec<String>> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| vec![format!("{}: cannot read the cases: {e}", dir.display())])?;
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(vec![format!("{}: no case (*.toml)", dir.display())]);
    }
    let mut cases = Vec::new();
    let mut problems = Vec::new();
    let mut ids = BTreeSet::new();
    for path in files {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                problems.push(format!("{name}: {e}"));
                continue;
            }
        };
        match toml::from_str::<Case>(&text) {
            Err(e) => problems.push(format!("{name}: {}", one_line(e.message()))),
            Ok(case) => {
                problems.extend(check_case(&name, &case));
                if !ids.insert(case.id.clone()) {
                    problems.push(format!("{name}: id: {:?} is another case's", case.id));
                }
                cases.push(case);
            }
        }
    }
    if problems.is_empty() {
        Ok(cases)
    } else {
        Err(problems)
    }
}

/// The lessons of a `--lessons` file: one per line; blank lines and `#` lines are skipped.
pub fn read_lessons(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The review station a run uses: its definition and the org's lessons for it.
#[derive(Debug, Clone)]
pub struct Station {
    /// `built-in`, or the file it was read from.
    pub source: String,
    pub text: String,
    pub lessons: Vec<String>,
}

impl Station {
    pub fn built_in() -> Station {
        Station {
            source: "built-in".to_owned(),
            text: BUILT_IN.to_owned(),
            lessons: Vec::new(),
        }
    }

    /// Its frontmatter's `version`, `1` when it names none, as the board records a definition.
    pub fn version(&self) -> String {
        thrum_protocol::split_frontmatter(&self.text)
            .0
            .and_then(|front| front.lines().find_map(|l| l.strip_prefix("version:")))
            .map_or("1", str::trim)
            .to_owned()
    }

    pub fn sha256(&self) -> Sha256 {
        Sha256::of(self.text.as_bytes())
    }
}

/// The branches of the scratch remote a case's head and base stand on.
fn branches(case: &Case) -> (String, String) {
    (
        format!("review-eval/{}", case.id),
        format!("review-eval/{}-base", case.id),
    )
}

/// The review's model and effort: `given` (the options), else the standard review step's, as
/// the board chooses a job's when nothing earlier on the item chose. `None` is the agent's own
/// default.
pub fn review_thinking(
    given: (Option<String>, Option<Effort>),
) -> (Option<String>, Option<Effort>) {
    let workflow = Workflow::standard();
    let step = workflow
        .step(State::Review, StationKind::Review)
        .map(|(_, s)| s.clone());
    (
        given
            .0
            .or_else(|| step.as_ref().and_then(|s| s.model.clone())),
        given.1.or_else(|| step.as_ref().and_then(|s| s.effort)),
    )
}

/// The review job a leased review of the case's pull request would be: its item, the station
/// and the org's lessons and root context as the board tells them, the standard review step's
/// budget, and `thinking`, the model and effort it runs with ([`review_thinking`]). `remote` is
/// the repository's URL.
pub fn synth_job(
    case: &Case,
    number: u64,
    (station, context): (&Station, Option<&RootContext>),
    thinking: (Option<String>, Option<Effort>),
    remote: url::Url,
) -> anyhow::Result<Job> {
    let workflow = Workflow::standard();
    let (step, review) = workflow
        .step(State::Review, StationKind::Review)
        .ok_or_else(|| anyhow::anyhow!("the standard workflow has no review step"))?;
    let (head, base) = branches(case);
    // A pull request no one can reach: its owner and name only tie it to the repository.
    let github = format!("review-eval/{}", case.repository);
    let pull: url::Url = format!("https://review-eval.invalid/{github}/pull/1").parse()?;
    let now = Utc::now();
    let job = Job {
        schema: JobSchema::V3,
        id: Uuid::new_v4(),
        item: ItemSnapshot {
            key: ItemKey::new("EVAL", number)?,
            kind: ItemKind::Task,
            title: case.title.clone(),
            state: State::Review,
            body: case.title.clone(),
            contract: Some(Contract {
                directive: case.contract.clone(),
                context: String::new(),
                verification: String::new(),
            }),
            labels: BTreeSet::new(),
            context: BTreeMap::new(),
            repositories: vec![Repository {
                name: case.repository.clone(),
                url: remote,
                git_ref: None,
                github: Some(github),
                base: Some(base),
            }],
            branch: Some(head),
            links: vec![Link {
                kind: LinkKind::PullRequest,
                url: pull,
                title: None,
            }],
            part_of: None,
            parts: Vec::new(),
            blocked_by: Vec::new(),
        },
        column: State::Review,
        step: u32::try_from(step).unwrap_or(u32::MAX),
        station: StationSpec {
            kind: StationKind::Review,
            name: StationKind::Review.as_str().to_owned(),
            version: station.version(),
            instructions: thrum_protocol::instructions(
                StationKind::Review,
                &station.text,
                &station.lessons,
                false,
            ),
            model: thinking.0,
            effort: thinking.1,
            chosen_by: Some(ChosenBy::Step),
            capped: false,
        },
        readable_artifacts: Vec::new(),
        approved: BTreeMap::new(),
        feedback: None,
        conversation: None,
        related: Vec::new(),
        context: context.cloned(),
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
        scopes: BTreeSet::from([Scope::ReadItem, Scope::WriteArtifact, Scope::WriteMessage]),
        budget: review.budget,
        runner_labels: review.runner_labels.clone(),
        issued_at: now,
        deadline: now + chrono::Duration::days(1),
    };
    if let Err(errors) = job.validate() {
        let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
        anyhow::bail!("the case makes a malformed job: {}", errors.join("; "));
    }
    Ok(job)
}

/// A scratch bare remote of the checkout, sharing its objects, that the runs clone from.
async fn remote(repo: &Path, work: &Path) -> anyhow::Result<PathBuf> {
    let bare = work.join("remote.git");
    if bare.exists() {
        tokio::fs::remove_dir_all(&bare).await?;
    }
    let repo = std::path::absolute(repo)?;
    let out = tokio::process::Command::new("git")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["clone", "--quiet", "--bare", "--shared"])
        .arg(&repo)
        .arg(&bare)
        .output()
        .await?;
    anyhow::ensure!(
        out.status.success(),
        "git clone of {} failed: {}",
        repo.display(),
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(bare)
}

/// Put the case's head and base on their branches of the scratch remote: from the checkout,
/// else fetched by SHA from the checkout's `origin`. They must share history, within reach of
/// a job's clone. Returns the head's full SHA.
async fn pin(bare: &Path, repo: &Path, case: &Case, scratch: &Path) -> anyhow::Result<String> {
    let mut full = Vec::new();
    for (field, sha) in [("head", &case.head), ("base", &case.base)] {
        let commit = format!("{sha}^{{commit}}");
        let mut found = git(bare, &["rev-parse", "--verify", "--quiet", &commit]).await;
        if found.is_err() {
            if let Ok(upstream) = git(repo, &["remote", "get-url", "origin"]).await {
                let _ = git(bare, &["fetch", "--quiet", &upstream, sha]).await;
                found = git(bare, &["rev-parse", "--verify", "--quiet", &commit]).await;
            }
        }
        let Ok(found) = found else {
            anyhow::bail!(
                "{field} {sha} is a commit of neither the checkout nor its origin (a commit \
                 fetched from the origin needs its full 40-character SHA)"
            );
        };
        full.push(found);
    }
    let (head_sha, base_sha) = (&full[0], &full[1]);
    if git(bare, &["merge-base", base_sha, head_sha])
        .await
        .is_err()
    {
        anyhow::bail!("base {} and head {} share no history", case.base, case.head);
    }
    let (head, base) = branches(case);
    for (branch, sha) in [(&head, head_sha), (&base, base_sha)] {
        git(bare, &["update-ref", &format!("refs/heads/{branch}"), sha]).await?;
    }
    let reached = reaches(bare, case, scratch).await;
    let _ = tokio::fs::remove_dir_all(scratch).await;
    reached?;
    Ok(head_sha.clone())
}

/// Whether a job's clone of the scratch remote reaches the merge base of the case's base and
/// head, tried in a throwaway repository before any review is paid for: the clone fetches the
/// default branch, the base and the head [`CLONE_DEPTH`] commits deep each, and from a head far
/// past its base the review would read no diff.
async fn reaches(bare: &Path, case: &Case, scratch: &Path) -> anyhow::Result<()> {
    let _ = tokio::fs::remove_dir_all(scratch).await;
    tokio::fs::create_dir_all(scratch).await?;
    git(scratch, &["init", "--quiet", "--bare"]).await?;
    let url = url::Url::from_file_path(bare)
        .map_err(|()| anyhow::anyhow!("{} is not an absolute path", bare.display()))?;
    let depth = format!("--depth={CLONE_DEPTH}");
    let (head, base) = branches(case);
    for refspec in [
        "+HEAD:refs/reach/default".to_owned(),
        format!("+refs/heads/{base}:refs/reach/base"),
        format!("+refs/heads/{head}:refs/reach/head"),
    ] {
        if let Err(e) = git(
            scratch,
            &["fetch", "--quiet", &depth, url.as_str(), &refspec],
        )
        .await
        {
            anyhow::bail!("the case's branches cannot be fetched from the scratch remote: {e:#}");
        }
    }
    if git(
        scratch,
        &["merge-base", "refs/reach/base", "refs/reach/head"],
    )
    .await
    .is_err()
    {
        anyhow::bail!(
            "a job's clone, {CLONE_DEPTH} commits deep from each branch, does not reach the merge \
             base of base {} and head {}: the review would read no diff",
            case.base,
            case.head
        );
    }
    Ok(())
}

/// Why a replayed review did not read `head`, the case's full head SHA: the runner records
/// each pull request it checked out at its head commit, and one it could not check out leaves
/// the review on the default branch.
pub fn read_head(pulls: &[thrum_protocol::PullRead], head: &str) -> Result<(), String> {
    if pulls.iter().any(|p| p.head_sha == head) {
        return Ok(());
    }
    let read: Vec<&str> = pulls.iter().map(|p| p.head_sha.as_str()).collect();
    Err(if read.is_empty() {
        "the review did not read the case's head: its pull request was not checked out".to_owned()
    } else {
        format!(
            "the review did not read the case's head {head}: it read {}",
            read.join(", ")
        )
    })
}

/// How a run of a case ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// A located finding the judge accepted.
    Caught,
    /// A finding at an expected place, none the judge accepted.
    Located,
    Missed,
    Error,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Caught => "caught",
            Outcome::Located => "located",
            Outcome::Missed => "missed",
            Outcome::Error => "error",
        }
    }
}

/// A finding at an expected place, and what the judge made of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Located {
    pub finding: Finding,
    /// Whether the judge accepted it as naming the defect; `None` when the judge failed.
    pub names_the_failure: Option<bool>,
    /// The judge's reason, or why the judge gave none.
    pub reason: String,
}

/// Findings by severity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Counts {
    pub blocking: u32,
    pub major: u32,
    pub minor: u32,
    pub nit: u32,
}

impl Counts {
    fn add(&mut self, severity: Severity) {
        let n = match severity {
            Severity::Blocking => &mut self.blocking,
            Severity::Major => &mut self.major,
            Severity::Minor => &mut self.minor,
            Severity::Nit => &mut self.nit,
        };
        *n += 1;
    }

    fn blocking_major(self) -> u32 {
        self.blocking + self.major
    }
}

/// One run of one case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunResult {
    pub outcome: Outcome,
    /// Why it is an error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The review's verdict and summary, as its artifact would have carried them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The most severe accepted finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caught_at: Option<Severity>,
    pub located: Vec<Located>,
    /// Every finding the judge did not accept.
    pub other: Counts,
    /// The blocking and major findings the verifier rejected: not posted, not judged.
    #[serde(default)]
    pub rejected: Counts,
    /// The located findings the judge failed on: neither caught nor noise.
    pub unjudged: Counts,
    /// The review's and the judge's cost.
    pub usd_micros: u64,
    pub seconds: u64,
    /// The review's body, as its artifact would have carried it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

impl RunResult {
    fn error(reason: String, usd_micros: u64, seconds: u64) -> RunResult {
        RunResult {
            outcome: Outcome::Error,
            error: Some(reason),
            verdict: None,
            summary: None,
            caught_at: None,
            located: Vec::new(),
            other: Counts::default(),
            rejected: Counts::default(),
            unjudged: Counts::default(),
            usd_micros,
            seconds,
            body: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaseResult {
    pub id: String,
    pub title: String,
    pub runs: Vec<RunResult>,
}

impl CaseResult {
    fn count(&self, outcome: Outcome) -> usize {
        self.runs.iter().filter(|r| r.outcome == outcome).count()
    }

    fn scored(&self) -> usize {
        self.runs.len() - self.count(Outcome::Error)
    }

    /// Other blocking and major findings per run that did not error.
    fn noise(&self) -> Option<f64> {
        let scored = self.scored();
        let total: u32 = self
            .runs
            .iter()
            .filter(|r| r.outcome != Outcome::Error)
            .map(|r| r.other.blocking_major())
            .sum();
        (scored > 0).then(|| f64::from(total) / scored as f64)
    }
}

/// The station a result was produced with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StationUsed {
    pub source: String,
    pub version: String,
    pub sha256: Sha256,
}

/// The totals over every run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Totals {
    pub runs: u32,
    pub errored: u32,
    pub caught: u32,
    /// Caught by a blocking or major finding.
    pub caught_blocking_major: u32,
    /// Blocking and major findings the judge did not accept.
    pub other_blocking_major: u32,
    /// Located findings the judge failed on, of any severity.
    pub unjudged: u32,
    /// Blocking and major findings the verifier rejected.
    #[serde(default)]
    pub rejected: u32,
    pub usd_micros: u64,
}

/// What `--out` writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalResult {
    pub schema: String,
    pub started_at: DateTime<Utc>,
    pub station: StationUsed,
    /// The model and effort the review ran with ([`review_thinking`]); `None` is the agent's
    /// own default.
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub judge_model: String,
    /// The org's lessons and root context the review was told (`--lessons`, `--context`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<RootContext>,
    pub repeat: u32,
    pub cases: Vec<CaseResult>,
    pub totals: Totals,
}

impl EvalResult {
    fn totals(cases: &[CaseResult]) -> Totals {
        let runs = cases.iter().flat_map(|c| &c.runs);
        let mut t = Totals {
            runs: 0,
            errored: 0,
            caught: 0,
            caught_blocking_major: 0,
            other_blocking_major: 0,
            unjudged: 0,
            rejected: 0,
            usd_micros: 0,
        };
        for r in runs {
            t.runs += 1;
            t.usd_micros = t.usd_micros.saturating_add(r.usd_micros);
            match r.outcome {
                Outcome::Error => t.errored += 1,
                Outcome::Caught => {
                    t.caught += 1;
                    if r.caught_at.is_some_and(Severity::blocks) {
                        t.caught_blocking_major += 1;
                    }
                }
                Outcome::Located | Outcome::Missed => {}
            }
            if r.outcome != Outcome::Error {
                t.other_blocking_major += r.other.blocking_major();
                t.rejected += r.rejected.blocking_major();
                let u = r.unjudged;
                t.unjudged += u.blocking + u.major + u.minor + u.nit;
            }
        }
        t
    }

    pub fn any_error(&self) -> bool {
        self.totals.errored > 0
    }
}

/// Whether any place of `f` ([`Finding::places`]) is at one of `expected`'s places: the same
/// file, its line within a range ± [`LINE_SLACK`], or no line.
pub fn locate(f: &Finding, expected: &[Expected]) -> bool {
    f.places().any(|(file, line)| {
        let file = file.trim().trim_start_matches("./");
        expected.iter().any(|e| {
            e.file.trim().trim_start_matches("./") == file
                && line.is_none_or(|l| {
                    let [from, to] = e.lines;
                    from.saturating_sub(LINE_SLACK) <= l && l <= to.saturating_add(LINE_SLACK)
                })
        })
    })
}

/// The judge's one question.
pub fn judge_prompt(defect: &str, f: &Finding) -> String {
    let place = match f.line {
        Some(l) => format!("{}:{l}", f.file),
        None => f.file.clone(),
    };
    format!(
        "You judge one finding of a code review against a defect that is known to be in the \
         reviewed change. Answer whether the finding names that defect's failure: the same wrong \
         behaviour, not only the same place or a different problem there.\n\n\
         The defect:\n{}\n\n\
         The finding ({}, at {place}):\nProblem: {}\nFix: {}\n\n\
         Answer with one JSON object and nothing else: {{\"names_the_failure\": true or false, \
         \"reason\": \"one sentence\"}}.\n",
        defect.trim(),
        f.severity,
        f.problem.trim(),
        f.fix.trim()
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdicted {
    names_the_failure: bool,
    reason: String,
}

/// The judge's answer: the first JSON object in it (a fence or a line around it is left out).
pub fn judge_answer(text: &str) -> Result<(bool, String), String> {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Err("the judge answered no JSON".to_owned());
    };
    let v: Verdicted = serde_json::from_str(text.get(start..=end).unwrap_or_default())
        .map_err(|e| format!("the judge's answer is not the asked JSON: {e}"))?;
    if v.reason.trim().is_empty() {
        return Err("the judge gave no reason".to_owned());
    }
    Ok((v.names_the_failure, v.reason.trim().to_owned()))
}

/// Ask the judge about one located finding: its verdict and reason, or why it gave none; and
/// what it cost.
async fn judge(
    cfg: &RunnerConfig,
    dir: &Path,
    model: &str,
    defect: &str,
    f: &Finding,
) -> (Result<(bool, String), String>, u64) {
    let (text, cost) = crate::tasks::one_turn(
        cfg,
        dir,
        &judge_prompt(defect, f),
        (model, "low"),
        JUDGE_BUDGET_USD_MICROS,
        JUDGE_TIMEOUT,
    )
    .await;
    (text.and_then(|t| judge_answer(&t)), cost)
}

/// What one review's findings scored.
struct Scored {
    located: Vec<Located>,
    other: Counts,
    rejected: Counts,
    unjudged: Counts,
    caught_at: Option<Severity>,
    usd_micros: u64,
}

/// The severity GitHub shows `f` with: none when the verifier rejected it, minor when
/// it could not confirm it.
fn shown_severity(f: &Finding) -> Option<Severity> {
    match f.verification.as_ref().map(|v| v.result) {
        Some(VerifyResult::Rejected) => None,
        Some(VerifyResult::Plausible) => Some(Severity::Minor),
        Some(VerifyResult::Confirmed) | None => Some(f.severity),
    }
}

/// Score a finished review's findings, as GitHub shows them; a located finding keeps its
/// verification in the result.
async fn score(
    cfg: &RunnerConfig,
    dir: &Path,
    judge_model: &str,
    case: &Case,
    findings: &[Finding],
) -> Scored {
    let mut located = Vec::new();
    let mut other = Counts::default();
    let mut rejected = Counts::default();
    let mut unjudged = Counts::default();
    let mut caught_at: Option<Severity> = None;
    let mut cost = 0u64;
    for f in findings {
        let Some(severity) = shown_severity(f) else {
            rejected.add(f.severity);
            if locate(f, &case.expected) {
                located.push(Located {
                    finding: f.clone(),
                    names_the_failure: None,
                    reason: "the verifier rejected it: not posted, not judged".to_owned(),
                });
            }
            continue;
        };
        if !locate(f, &case.expected) {
            other.add(severity);
            continue;
        }
        let (answer, spent) = judge(cfg, dir, judge_model, &case.defect, f).await;
        cost = cost.saturating_add(spent);
        let (accepted, reason) = match answer {
            Ok((accepted, reason)) => (Some(accepted), reason),
            Err(why) => (None, format!("the judge failed: {why}")),
        };
        match accepted {
            // `Severity` orders blocking first.
            Some(true) => caught_at = Some(caught_at.map_or(severity, |c| c.min(severity))),
            Some(false) => other.add(severity),
            None => unjudged.add(severity),
        }
        located.push(Located {
            finding: f.clone(),
            names_the_failure: accepted,
            reason,
        });
    }
    Scored {
        located,
        other,
        rejected,
        unjudged,
        caught_at,
        usd_micros: cost,
    }
}

/// One run of `case` at `head`, its full SHA: the replayed review, then its score.
async fn run_case(
    cfg: &RunnerConfig,
    job: Job,
    (case, head): (&Case, &str),
    dir: &Path,
    judge_model: &str,
) -> RunResult {
    let started = Instant::now();
    let seconds = |s: Instant| s.elapsed().as_secs();
    if dir.exists() {
        let _ = tokio::fs::remove_dir_all(dir).await;
    }
    let leased = Leased {
        lease_seconds: i64::try_from(job.budget.seconds).unwrap_or(i64::MAX),
        job,
        job_token: String::new(),
        env: Default::default(),
        github_tokens: Default::default(),
        connections: Default::default(),
        redact: Default::default(),
    };
    let artifact = match crate::run::replay(cfg, &leased, dir).await {
        Ok(a) => a,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(dir).await;
            return RunResult::error(format!("{e:#}"), 0, seconds(started));
        }
    };
    let spent = artifact.cost.usd_micros;
    if artifact.verdict == Verdict::Error {
        let _ = tokio::fs::remove_dir_all(dir).await;
        let why = thrum_protocol::section_text(&artifact.body, "Error")
            .unwrap_or_else(|| artifact.summary.clone());
        return RunResult::error(why.trim().to_owned(), spent, seconds(started));
    }
    if let Err(why) = read_head(&artifact.pull_requests, head) {
        let _ = tokio::fs::remove_dir_all(dir).await;
        return RunResult::error(why, spent, seconds(started));
    }
    let Scored {
        located,
        other,
        rejected,
        unjudged,
        caught_at,
        usd_micros: judged,
    } = score(cfg, dir, judge_model, case, &artifact.findings).await;
    let _ = tokio::fs::remove_dir_all(dir).await;
    let shown = located.iter().any(|l| shown_severity(&l.finding).is_some());
    let outcome = if caught_at.is_some() {
        Outcome::Caught
    } else if shown {
        Outcome::Located
    } else {
        Outcome::Missed
    };
    RunResult {
        outcome,
        error: None,
        verdict: Some(artifact.verdict),
        summary: Some(artifact.summary),
        caught_at,
        located,
        other,
        rejected,
        unjudged,
        usd_micros: spent.saturating_add(judged),
        seconds: seconds(started),
        body: artifact.body,
    }
}

/// The eval's settings, once its arguments are read.
pub struct Eval {
    pub repo: PathBuf,
    pub cases: Vec<Case>,
    pub station: Station,
    pub context: Option<RootContext>,
    pub repeat: u32,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub judge_model: String,
    pub work_dir: PathBuf,
    pub agent: AgentSpec,
}

impl Eval {
    fn config(&self) -> RunnerConfig {
        RunnerConfig {
            // No board: a replay never calls it, and its agent gets no board tools.
            server: String::new(),
            token: String::new(),
            name: "eval-review".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: self.agent.clone(),
            checkout: true,
            work_dir: self.work_dir.clone(),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: DEFAULT_ALLOWED.iter().map(|s| (*s).to_owned()).collect(),
            // Never posted to: a replay stops before the review is published.
            github_api: "https://api.github.invalid".to_owned(),
            github_token: None,
            chat: false,
            chat_seconds: 60,
            tasks: false,
            task_seconds: JUDGE_TIMEOUT.as_secs(),
            routines: false,
            mcp_commands: false,
            health: Default::default(),
            min_free_mb: 0,
        }
    }

    /// Run every case `repeat` times, in order; a case that fails is an error and the rest go on.
    pub async fn run(&self) -> anyhow::Result<EvalResult> {
        let started_at = Utc::now();
        let mut cfg = self.config();
        let work = std::path::absolute(&self.work_dir)?.join(format!("eval-{}", Uuid::new_v4()));
        tokio::fs::create_dir_all(&work).await?;
        cfg.work_dir = work.clone();
        let bare = remote(&self.repo, &work).await?;
        let url = url::Url::from_file_path(&bare)
            .map_err(|()| anyhow::anyhow!("{} is not an absolute path", bare.display()))?;
        let repeat = self.repeat.max(1);
        let thinking = review_thinking((self.model.clone(), self.effort));
        let mut results = Vec::new();
        for (i, case) in self.cases.iter().enumerate() {
            let mut runs = Vec::new();
            let scratch = work.join(format!("{}-reach.git", case.id));
            let prepared = match pin(&bare, &self.repo, case, &scratch).await {
                Ok(head) => synth_job(
                    case,
                    i as u64 + 1,
                    (&self.station, self.context.as_ref()),
                    thinking.clone(),
                    url.clone(),
                )
                .map(|job| (job, head)),
                Err(e) => Err(e),
            };
            match prepared {
                Err(e) => {
                    let why = format!("{e:#}");
                    tracing::warn!(case = %case.id, error = %why, "the case cannot run");
                    runs.extend((0..repeat).map(|_| RunResult::error(why.clone(), 0, 0)));
                }
                Ok((job, head)) => {
                    for n in 0..repeat {
                        let mut job = job.clone();
                        job.id = Uuid::new_v4();
                        let dir = work.join(format!("{}-{}", case.id, n + 1));
                        eprintln!("eval-review: {} run {} of {repeat}", case.id, n + 1);
                        let run = run_case(&cfg, job, (case, &head), &dir, &self.judge_model).await;
                        runs.push(run);
                    }
                }
            }
            results.push(CaseResult {
                id: case.id.clone(),
                title: case.title.clone(),
                runs,
            });
        }
        let _ = tokio::fs::remove_dir_all(&work).await;
        Ok(EvalResult {
            schema: RESULT_SCHEMA.to_owned(),
            started_at,
            station: StationUsed {
                source: self.station.source.clone(),
                version: self.station.version(),
                sha256: self.station.sha256(),
            },
            model: thinking.0,
            effort: thinking.1,
            judge_model: self.judge_model.clone(),
            lessons: self.station.lessons.clone(),
            context: self.context.clone(),
            repeat,
            totals: EvalResult::totals(&results),
            cases: results,
        })
    }
}

fn severity_text(s: Option<Severity>) -> &'static str {
    s.map_or("-", Severity::as_str)
}

/// The result as people read it: a row per run, each case's caught k/N when it ran more than
/// once, and the totals.
pub fn render_table(r: &EvalResult) -> String {
    let mut t = String::new();
    let _ = writeln!(
        t,
        "station {} (version {}, sha256 {}), model {}, effort {}, judge {}",
        r.station.source,
        r.station.version,
        r.station.sha256,
        r.model.as_deref().unwrap_or("default"),
        r.effort.map_or("default", Effort::as_str),
        r.judge_model
    );
    let _ = writeln!(
        t,
        "\n{:<32} {:<8} {:>7} {:<8} {:<15} {:>8} {:>7}",
        "case", "result", "located", "caught", "other b/m/mi/n", "cost", "seconds"
    );
    for c in &r.cases {
        for (n, run) in c.runs.iter().enumerate() {
            let name = if c.runs.len() > 1 {
                format!("{} #{}", c.id, n + 1)
            } else {
                c.id.clone()
            };
            let o = run.other;
            let _ = writeln!(
                t,
                "{name:<32} {:<8} {:>7} {:<8} {:<15} {:>8} {:>7}",
                run.outcome.as_str(),
                run.located.len(),
                severity_text(run.caught_at),
                format!("{}/{}/{}/{}", o.blocking, o.major, o.minor, o.nit),
                crate::prompt::usd(run.usd_micros),
                run.seconds
            );
            if let Some(why) = &run.error {
                let _ = writeln!(t, "    error: {}", one_line(why));
            }
            for l in &run.located {
                let verdict = match l.names_the_failure {
                    Some(true) => "accepted",
                    Some(false) => "rejected",
                    None => "not judged",
                };
                let _ = writeln!(
                    t,
                    "    {} {}{}: {verdict}: {}",
                    l.finding.severity,
                    l.finding.file,
                    l.finding.line.map(|l| format!(":{l}")).unwrap_or_default(),
                    one_line(&l.reason)
                );
            }
        }
        if c.runs.len() > 1 {
            let errored = c.count(Outcome::Error);
            let _ = writeln!(
                t,
                "{:<32} caught {}/{}{}",
                format!("{} total", c.id),
                c.count(Outcome::Caught),
                c.scored(),
                if errored > 0 {
                    format!(" ({errored} errored)")
                } else {
                    String::new()
                }
            );
        }
    }
    let x = r.totals;
    let scored = x.runs - x.errored;
    let noise = if scored > 0 {
        format!(
            "{:.1}",
            f64::from(x.other_blocking_major) / f64::from(scored)
        )
    } else {
        "-".to_owned()
    };
    let _ = writeln!(
        t,
        "\ncaught {}/{scored}, at blocking or major {}/{scored}; other blocking+major per run \
         {noise}; rejected by the verifier {}; unjudged {}; errored {}/{}; cost {}",
        x.caught,
        x.caught_blocking_major,
        x.rejected,
        x.unjudged,
        x.errored,
        x.runs,
        crate::prompt::usd(x.usd_micros)
    );
    t
}

/// Per case, the change in caught and in other blocking+major findings since `old`.
pub fn compare(old: &EvalResult, new: &EvalResult) -> String {
    let mut t = String::new();
    let _ = writeln!(
        t,
        "\nagainst {} (station sha256 {}):",
        old.started_at.format("%Y-%m-%d %H:%M"),
        old.station.sha256
    );
    let caught = |c: &CaseResult| format!("{}/{}", c.count(Outcome::Caught), c.scored());
    let noise = |c: &CaseResult| c.noise().map_or("-".to_owned(), |n| format!("{n:.1}"));
    let mut ids: Vec<&str> = new.cases.iter().map(|c| c.id.as_str()).collect();
    ids.extend(
        old.cases
            .iter()
            .map(|c| c.id.as_str())
            .filter(|id| !new.cases.iter().any(|c| c.id == *id)),
    );
    for id in ids {
        let before = old.cases.iter().find(|c| c.id == id);
        let after = new.cases.iter().find(|c| c.id == id);
        let line = match (before, after) {
            (Some(b), Some(a)) => format!(
                "caught {} -> {}, other blocking+major per run {} -> {}",
                caught(b),
                caught(a),
                noise(b),
                noise(a)
            ),
            (None, Some(a)) => format!("new: caught {}", caught(a)),
            (Some(b), None) => format!("not run now (was caught {})", caught(b)),
            (None, None) => continue,
        };
        let _ = writeln!(t, "{id:<32} {line}");
    }
    let (b, a) = (old.totals, new.totals);
    let _ = writeln!(
        t,
        "{:<32} caught {}/{} -> {}/{}, other blocking+major {} -> {}",
        "total",
        b.caught,
        b.runs - b.errored,
        a.caught,
        a.runs - a.errored,
        b.other_blocking_major,
        a.other_blocking_major
    );
    t
}

/// `thrum-runner eval-review …`: the exit code, 1 when a case errored. Malformed cases are
/// refused before any review runs.
pub async fn main(args: impl IntoIterator<Item = OsString>) -> anyhow::Result<i32> {
    let cli = EvalCli::parse_from(args);
    let dir = cli
        .cases
        .clone()
        .unwrap_or_else(|| cli.repo.join(CASES_DIR));
    let cases = match load_cases(&dir) {
        Ok(c) => c,
        Err(problems) => {
            eprintln!("eval-review: the cases are refused; no review ran:");
            for p in &problems {
                eprintln!("- {p}");
            }
            return Ok(2);
        }
    };
    let read = |path: &PathBuf| {
        let path = path.clone();
        async move {
            tokio::fs::read_to_string(&path)
                .await
                .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
        }
    };
    let mut station = match &cli.station {
        None => Station::built_in(),
        Some(path) => Station {
            source: path.display().to_string(),
            text: read(path).await?,
            lessons: Vec::new(),
        },
    };
    if let Some(path) = &cli.lessons {
        station.lessons = read_lessons(&read(path).await?);
    }
    let context = match &cli.context {
        Some(path) => Some(
            toml::from_str::<RootContext>(&read(path).await?)
                .map_err(|e| anyhow::anyhow!("{}: {}", path.display(), one_line(e.message())))?,
        ),
        None => None,
    };
    let effort = cli
        .effort
        .as_deref()
        .map(|e| serde_json::from_value::<Effort>(serde_json::json!(e)))
        .transpose()
        .map_err(|_| anyhow::anyhow!("--effort: one of low, medium, high, xhigh, max"))?;
    let old = match &cli.compare {
        Some(path) => {
            let text = tokio::fs::read(path)
                .await
                .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
            Some(serde_json::from_slice::<EvalResult>(&text).map_err(|e| {
                anyhow::anyhow!("{}: not a {RESULT_SCHEMA} result: {e}", path.display())
            })?)
        }
        None => None,
    };
    let agent = if cli.agent.is_empty() {
        AgentSpec::claude(None)
    } else {
        AgentSpec {
            argv: cli.agent.clone(),
            format: cli.format.unwrap_or(Format::Plain),
            model: None,
        }
    };
    let eval = Eval {
        repo: cli.repo.clone(),
        cases,
        station,
        context,
        repeat: cli.repeat,
        model: cli.model.clone(),
        effort,
        judge_model: cli.judge_model.clone(),
        work_dir: cli
            .work_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("thrum-eval-review")),
        agent,
    };
    let result = eval.run().await?;
    print!("{}", render_table(&result));
    if let Some(old) = &old {
        print!("{}", compare(old, &result));
    }
    if let Some(path) = &cli.out {
        tokio::fs::write(path, serde_json::to_vec_pretty(&result)?)
            .await
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
    }
    Ok(if result.any_error() { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(file: &str, line: Option<u32>) -> Finding {
        Finding {
            severity: Severity::Major,
            repository: None,
            file: file.to_owned(),
            line,
            locations: Vec::new(),
            problem: "p".to_owned(),
            fix: "f".to_owned(),
            verification: None,
        }
    }

    #[test]
    fn a_finding_is_scored_as_github_shows_it_after_the_verifier() {
        let mut f = finding("src/a.ts", Some(12));
        assert_eq!(shown_severity(&f), Some(Severity::Major));
        let verdict = |result| {
            Some(thrum_protocol::Verification {
                result,
                reason: "src/a.ts:12.".to_owned(),
            })
        };
        f.verification = verdict(VerifyResult::Confirmed);
        assert_eq!(shown_severity(&f), Some(Severity::Major));
        f.verification = verdict(VerifyResult::Plausible);
        assert_eq!(shown_severity(&f), Some(Severity::Minor));
        f.verification = verdict(VerifyResult::Rejected);
        assert_eq!(shown_severity(&f), None);
    }

    #[test]
    fn a_finding_is_located_by_file_and_line_within_five() {
        let expected = [Expected {
            file: "src/a.ts".to_owned(),
            lines: [10, 20],
        }];
        let at = |file, line| locate(&finding(file, line), &expected);
        assert!(at("src/a.ts", Some(5)));
        assert!(at("./src/a.ts", Some(25)));
        assert!(at("src/a.ts", None));
        assert!(!at("src/a.ts", Some(4)));
        assert!(!at("src/a.ts", Some(26)));
        assert!(!at("src/b.ts", Some(15)));
        // Any place of a swept finding locates it.
        let mut swept = finding("src/b.ts", Some(15));
        swept.locations = vec![thrum_protocol::Location {
            file: "src/a.ts".to_owned(),
            line: Some(12),
        }];
        assert!(locate(&swept, &expected));
    }

    #[test]
    fn a_run_stands_only_on_the_case_head() {
        let head = "a".repeat(40);
        let read = |sha: &str| thrum_protocol::PullRead {
            url: "https://review-eval.invalid/review-eval/app/pull/1"
                .parse()
                .unwrap(),
            repository: "app".to_owned(),
            head_sha: sha.to_owned(),
            base: "review-eval/c-base".to_owned(),
            contract_files: None,
        };
        assert_eq!(read_head(&[read(&head)], &head), Ok(()));
        let other = "b".repeat(40);
        assert_eq!(
            read_head(&[read(&other)], &head),
            Err(format!(
                "the review did not read the case's head {head}: it read {other}"
            ))
        );
        assert_eq!(
            read_head(&[], &head),
            Err(
                "the review did not read the case's head: its pull request was not checked out"
                    .to_owned()
            )
        );
    }

    #[test]
    fn lessons_and_context_reach_the_job_as_the_board_puts_them() {
        assert_eq!(
            read_lessons("# accepted 2026-12\nCheck every sign.\n\n  Read the tests.  \n"),
            ["Check every sign.", "Read the tests."]
        );
        let station = Station {
            lessons: vec!["Check every sign.".to_owned()],
            ..Station::built_in()
        };
        let context = RootContext {
            org: Some("A travel agency's books.".to_owned()),
            project: None,
        };
        let case = Case {
            id: "c".to_owned(),
            title: "t".to_owned(),
            incident: None,
            repository: "app".to_owned(),
            base: "abcdef1".to_owned(),
            head: "abcdef2".to_owned(),
            contract: "c".to_owned(),
            defect: "d".to_owned(),
            expected: vec![Expected {
                file: "a".to_owned(),
                lines: [1, 1],
            }],
        };
        let job = synth_job(
            &case,
            1,
            (&station, Some(&context)),
            (None, None),
            "file:///tmp/remote.git".parse().unwrap(),
        )
        .unwrap();
        assert_eq!(
            job.station.instructions,
            thrum_protocol::instructions(
                StationKind::Review,
                BUILT_IN,
                &["Check every sign.".to_owned()],
                false
            )
        );
        assert_eq!(job.context, Some(context));
    }

    #[test]
    fn a_judge_answer_reads_strictly() {
        assert_eq!(
            judge_answer("```json\n{\"names_the_failure\": true, \"reason\": \"Same.\"}\n```"),
            Ok((true, "Same.".to_owned()))
        );
        assert!(judge_answer("yes").is_err());
        assert!(judge_answer("{\"names_the_failure\": true}").is_err());
        assert!(judge_answer("{\"names_the_failure\": 1, \"reason\": \"x\"}").is_err());
        assert!(
            judge_answer("{\"names_the_failure\": true, \"reason\": \"x\", \"more\": 1}").is_err()
        );
    }

    #[test]
    fn the_built_in_station_is_the_boards() {
        let s = Station::built_in();
        assert!(s.text.starts_with("---\nname: review\n"));
        assert!(!s.version().is_empty());
        let case = Case {
            id: "a-case".to_owned(),
            title: "Totals".to_owned(),
            incident: None,
            repository: "app".to_owned(),
            base: "abcdef1".to_owned(),
            head: "abcdef2".to_owned(),
            contract: "Keep the totals inside their box.".to_owned(),
            defect: "The sign is ignored.".to_owned(),
            expected: vec![Expected {
                file: "a".to_owned(),
                lines: [1, 2],
            }],
        };
        let job = synth_job(
            &case,
            1,
            (&s, None),
            (Some("opus".to_owned()), Some(Effort::High)),
            "file:///tmp/remote.git".parse().unwrap(),
        )
        .unwrap();
        assert_eq!(
            job.station.instructions,
            thrum_protocol::instructions(StationKind::Review, BUILT_IN, &[], false)
        );
        assert!(!job.station.instructions.contains("allowed-tools"));
        assert_eq!(job.item.branch.as_deref(), Some("review-eval/a-case"));
        assert_eq!(
            job.item.repositories[0].base.as_deref(),
            Some("review-eval/a-case-base")
        );
        assert_eq!(
            crate::review::pull_requests(&job)[0].github,
            "review-eval/app"
        );
        assert!(
            !serde_json::to_string(&job)
                .unwrap()
                .contains("sign is ignored")
        );
    }
}
