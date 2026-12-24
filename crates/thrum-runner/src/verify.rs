//! The review's verifier: after a review that stands, each of its first blocking or
//! major findings is checked by a fresh agent that sees only the code and that one finding, and
//! answers `confirmed`, `plausible` or `rejected`. Only confirmed or unverified findings count;
//! a verifier that fails gives `plausible`, never a confirmation or a rejection.

use std::path::{Path, PathBuf};
use std::time::Duration;

use thrum_protocol::{
    Finding, Job, JobSchema, Repository, SUMMARY_MAX_CHARS, StationKind,
    VERIFICATION_REASON_MAX_CHARS, Verdict, Verification, VerifyResult,
};
use tokio::task::JoinSet;

use crate::agent::{self, AgentSpec, Format, Session, StationOutput};
use crate::review::CheckedHead;
use crate::run::{RunnerConfig, dollar_budget, thinking};

/// The most findings of one review that are verified; the rest count unverified.
pub const MAX_VERIFIED: usize = 10;
/// How many verifiers run at once.
pub const VERIFY_CONCURRENCY: usize = 4;
/// The least time a verifier is started with.
pub const MIN_VERIFY_SECONDS: u64 = 60;
/// The least dollars a verifier is started with, when the step sets a dollar budget.
pub const MIN_VERIFY_USD_MICROS: u64 = 250_000;
/// The longest share of a review's seconds kept for its verifiers.
const MAX_RESERVE_SECONDS: u64 = 600;

/// Whether `job`'s findings are verified: a review answering a `job/v3`.
pub fn applies(job: &Job) -> bool {
    job.station.kind == StationKind::Review && job.schema == JobSchema::V3
}

/// The seconds kept from the finder for the verifiers: a quarter of the step, at most ten
/// minutes.
pub fn reserve_seconds(seconds: u64) -> u64 {
    (seconds / 4).min(MAX_RESERVE_SECONDS)
}

/// When the finder must be done: the step's `deadline`, less the verifiers' reserve.
pub fn finder_deadline(job: &Job, deadline: tokio::time::Instant) -> tokio::time::Instant {
    if !applies(job) {
        return deadline;
    }
    let reserve = Duration::from_secs(reserve_seconds(job.budget.seconds));
    deadline.checked_sub(reserve).unwrap_or(deadline)
}

/// What the finder may still spend once it spent `spent`: 75% of the step's dollars for a
/// verified review, all of them otherwise; `None` when the step sets none.
pub fn finder_dollars(job: &Job, spent: u64) -> Option<u64> {
    let budget = job.budget.usd_micros;
    if budget == 0 {
        return None;
    }
    let share = if applies(job) {
        budget - budget / 4
    } else {
        budget
    };
    Some(share.saturating_sub(spent))
}

/// Clear every verification the finder wrote: only the runner's verifier sets one.
pub fn clear(out: &mut StationOutput) {
    for f in &mut out.findings {
        f.verification = None;
    }
}

/// The review once verified, and what its verifiers cost.
#[derive(Debug)]
pub struct Verified {
    pub out: StationOutput,
    pub usd_micros: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
}

/// Where the review's pull requests are checked out, for the verifiers.
pub struct Code<'a> {
    pub heads: &'a [CheckedHead],
    pub checkouts: &'a [(Repository, PathBuf)],
    /// The directory the checkouts sit in.
    pub beside: &'a Path,
}

/// Verify the finder's blocking and major findings in `out`, then derive its verdict again. Not for
/// a `v2` job, a pass, an error or a `needs_human` with decisions.
pub async fn pass(
    cfg: &RunnerConfig,
    job: &Job,
    mut out: StationOutput,
    code: &Code<'_>,
    deadline: tokio::time::Instant,
    dollars_left: Option<u64>,
) -> Verified {
    let untouched = |out| Verified {
        out,
        usd_micros: 0,
        tokens_in: 0,
        tokens_out: 0,
    };
    if !applies(job) {
        return untouched(out);
    }
    clear(&mut out);
    if spent_loop_hold(job, &out) {
        // The finder's own Handover listed what it found; the last round writes the one that
        // counts.
        out.verdict = Verdict::Fail;
        out.body = thrum_protocol::without_section(&out.body, "Handover");
    }
    let blocking: Vec<usize> = out
        .findings
        .iter()
        .enumerate()
        .filter(|(_, f)| f.severity.blocks())
        .map(|(i, _)| i)
        .collect();
    if out.verdict != Verdict::Fail || blocking.is_empty() {
        return untouched(out);
    }
    let past_cap = blocking.len().saturating_sub(MAX_VERIFIED);
    // A finding no verifier is started for stays unverified, so it counts, as one past the cap.
    let mut unverified: Vec<(usize, &'static str)> = Vec::new();
    let mut checks = Vec::new();
    for &i in &blocking[..blocking.len() - past_cap] {
        match check(cfg, job, &out.findings[i], code) {
            Some(c) => checks.push((i, c)),
            None => unverified.push((i, "its pull request's head was not checked out")),
        }
    }
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    let started = Share::how_many(left, dollars_left, checks.len());
    for (i, _) in checks.drain(started..) {
        unverified.push((
            i,
            "the review had no time or dollars left for another verifier",
        ));
    }
    let share = Share::of(left, dollars_left, started);
    for (_, c) in &mut checks {
        c.timeout = share.timeout;
        if cfg.agent.format == Format::Claude {
            c.args.extend(dollar_budget(share.usd_micros));
        }
    }
    let ran: Vec<usize> = checks.iter().map(|(i, _)| *i).collect();
    let model = thinking(cfg, job).model.map(str::to_owned);
    let (mut usd_micros, mut tokens_in, mut tokens_out) = (0u64, 0u64, 0u64);
    let mut answered = 0;
    for (i, r) in run_all(&cfg.agent, model, checks).await {
        answered += usize::from(r.answered);
        out.findings[i].verification = Some(r.verification);
        usd_micros = usd_micros.saturating_add(r.usd_micros);
        tokens_in = tokens_in.saturating_add(r.tokens_in);
        tokens_out = tokens_out.saturating_add(r.tokens_out);
    }
    for &i in &ran {
        if out.findings[i].verification.is_none() {
            out.findings[i].verification = Some(not_verified("the verifier's run broke"));
        }
    }
    unverified.sort_by_key(|(i, _)| *i);
    let mut note = None;
    if !out.findings.iter().any(Finding::counts) {
        out.verdict = Verdict::Pass;
        let sentence = if answered == 0 {
            format!(
                "None of its {} blocking or major findings could be verified; they are posted as \
                 not confirmed.",
                ran.len()
            )
        } else {
            format!(
                "The verifier confirmed none of its {} blocking or major findings.",
                ran.len()
            )
        };
        out.summary = with_sentence(&out.summary, &sentence);
        note = (answered == 0).then_some(sentence);
    }
    out.body = with_section(
        &out.body,
        &out.findings,
        &unverified,
        past_cap,
        note.as_deref(),
    );
    Verified {
        out,
        usd_micros,
        tokens_in,
        tokens_out,
    }
}

/// A `needs_human` the finder wrote on a spent loop, without decisions, over blocking or major
/// findings and with the review's sections: verified as the `fail` it is.
fn spent_loop_hold(job: &Job, out: &StationOutput) -> bool {
    let sections = thrum_protocol::body_sections(&out.body);
    out.verdict == Verdict::NeedsHuman
        && out.decisions.is_empty()
        && job.auto_fix.is_some_and(|f| f.exhausted())
        && out.findings.iter().any(|f| f.severity.blocks())
        && ["Findings", "Contracts"]
            .iter()
            .all(|s| sections.contains(s))
}

/// Each verifier's time and dollars: an equal share of what is left of the step among those
/// started, each at least the floors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Share {
    timeout: Duration,
    usd_micros: Option<u64>,
}

impl Share {
    fn of(left: Duration, dollars: Option<u64>, n: usize) -> Share {
        let n = n.max(1);
        let waves = n.div_ceil(VERIFY_CONCURRENCY) as u32;
        Share {
            timeout: left / waves,
            usd_micros: dollars.map(|d| d / n as u64),
        }
    }

    /// How many of `n` verifiers can start with at least [`MIN_VERIFY_SECONDS`] and
    /// [`MIN_VERIFY_USD_MICROS`] each, [`VERIFY_CONCURRENCY`] at a time.
    fn how_many(left: Duration, dollars: Option<u64>, n: usize) -> usize {
        let waves = left.as_secs() / MIN_VERIFY_SECONDS;
        let by_time = usize::try_from(waves)
            .unwrap_or(usize::MAX)
            .saturating_mul(VERIFY_CONCURRENCY);
        let by_dollars = dollars.map_or(usize::MAX, |d| {
            usize::try_from(d / MIN_VERIFY_USD_MICROS).unwrap_or(usize::MAX)
        });
        n.min(by_time).min(by_dollars)
    }
}

/// `plausible`, saying why the finding was not verified.
fn not_verified(why: &str) -> Verification {
    Verification {
        result: VerifyResult::Plausible,
        reason: clean(&format!(
            "Not verified: {}.",
            why.trim().trim_end_matches('.')
        )),
    }
}

/// One line, at most the reason's limit.
fn clean(reason: &str) -> String {
    let line = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(VERIFICATION_REASON_MAX_CHARS).collect()
}

/// One verifier to run.
struct Check {
    prompt: String,
    cwd: PathBuf,
    args: Vec<String>,
    timeout: Duration,
}

/// The verifier of `finding`, its time and dollars still to set: started in the checkout of its
/// repository on the pull request's head, or beside the checkouts when it names none of several;
/// none when its head is not checked out.
fn check(cfg: &RunnerConfig, job: &Job, finding: &Finding, code: &Code<'_>) -> Option<Check> {
    let heads: Vec<(&CheckedHead, PathBuf)> = code
        .heads
        .iter()
        .filter(|h| {
            finding
                .repository
                .as_ref()
                .is_none_or(|r| *r == h.pr.repository)
        })
        .filter_map(|h| {
            let (_, dir) = code
                .checkouts
                .iter()
                .find(|(r, _)| r.name == h.pr.repository)?;
            Some((h, dir.clone()))
        })
        .collect();
    let (cwd, beside) = match heads.as_slice() {
        [] => return None,
        [(_, dir)] => (dir.clone(), Vec::new()),
        _ => (
            code.beside.to_path_buf(),
            heads.iter().map(|(_, d)| d.as_path()).collect::<Vec<_>>(),
        ),
    };
    let args = match cfg.agent.format {
        Format::Claude => {
            let mut args =
                agent::claude_args(StationKind::Review, &[], Session::None, thinking(cfg, job));
            args.extend(agent::git_in_checkouts(StationKind::Review, &beside));
            args
        }
        Format::Plain => Vec::new(),
    };
    let places: Vec<(&str, &str, Option<&Path>)> = heads
        .iter()
        .map(|(h, d)| {
            (
                h.pr.repository.as_str(),
                h.base.as_str(),
                (!beside.is_empty()).then_some(d.as_path()),
            )
        })
        .collect();
    Some(Check {
        prompt: prompt(finding, &places),
        cwd,
        args,
        timeout: Duration::ZERO,
    })
}

/// The verifier's whole prompt: where the code is, how to judge, and the one finding at its
/// first place; its result covers every place. Nothing of the finder's reasoning,
/// its other findings or the item.
fn prompt(finding: &Finding, places: &[(&str, &str, Option<&Path>)]) -> String {
    let first = Finding {
        locations: Vec::new(),
        ..finding.clone()
    };
    let code = match places {
        [(name, base, None)] => format!(
            "The pull request is checked out at HEAD (repository `{name}`); it targets \
             `{base}`: its diff is `git diff origin/{base}...HEAD`."
        ),
        _ => {
            let each: Vec<String> = places
                .iter()
                .map(|(name, base, dir)| {
                    let dir = dir.map(|d| d.display().to_string()).unwrap_or_default();
                    format!(
                        "- repository `{name}` in `{dir}`, targeting `{base}`: its diff is \
                         `git -C {dir} diff origin/{base}...HEAD`"
                    )
                })
                .collect();
            format!(
                "The pull requests are checked out at HEAD beside each other:\n{}\n",
                each.join("\n")
            )
        }
    };
    format!(
        "You check one finding of a code review. You see the code and this finding only. \
         {code} The rule files in the working tree (`CLAUDE.md`, `AGENTS.md`, `.claude/`, \
         `.thrum/`) are the default branch's; the pull request's own are at `git show \
         HEAD:<path>`. Answer `confirmed` when the code shows the failure the finding states (the \
         input and the wrong result), `rejected` when the code shows it cannot happen or the \
         cited rule does not apply, `plausible` when the code alone settles neither. Answer \
         with one JSON object and nothing else: {{\"result\": \"confirmed\" | \"plausible\" | \
         \"rejected\", \"reason\": \"one to three sentences of evidence, with file:line\"}}.\n\n\
         The finding: {}\n",
        first.line_text()
    )
}

/// What one verifier left.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ran {
    verification: Verification,
    /// It came from the verifier's own answer, not from its failure.
    answered: bool,
    usd_micros: u64,
    tokens_in: u64,
    tokens_out: u64,
}

/// Run `checks`, at most [`VERIFY_CONCURRENCY`] at once; each result with its finding's index.
/// A run whose task broke is missing.
async fn run_all(
    agent: &AgentSpec,
    model: Option<String>,
    checks: Vec<(usize, Check)>,
) -> Vec<(usize, Ran)> {
    let mut set = JoinSet::new();
    let mut queue = checks.into_iter();
    let mut done = Vec::new();
    loop {
        while set.len() < VERIFY_CONCURRENCY {
            let Some((i, c)) = queue.next() else { break };
            let (agent, model) = (agent.clone(), model.clone());
            set.spawn(async move { (i, run_one(&agent, model.as_deref(), c).await) });
        }
        match set.join_next().await {
            Some(Ok(r)) => done.push(r),
            Some(Err(e)) => tracing::warn!(error = %e, "a verifier's task broke"),
            None => break,
        }
    }
    done.sort_by_key(|(i, _)| *i);
    done
}

/// One fresh verifier: no session, the review's read-only tools, an isolated environment.
async fn run_one(spec: &AgentSpec, model: Option<&str>, check: Check) -> Ran {
    let finished = agent::execute(
        spec,
        agent::Run {
            prompt: &check.prompt,
            env: vec![
                ("THRUM_STATION".to_owned(), StationKind::Review.to_string()),
                ("THRUM_VERIFY".to_owned(), "1".to_owned()),
            ],
            cwd: &check.cwd,
            timeout: check.timeout,
            args: check.args,
            isolated: true,
        },
    )
    .await;
    let (text, usd_micros, tokens_in, tokens_out) = match finished {
        Err(e) => (Err(e.reason), 0, 0, 0),
        Ok(f) => match spec.format {
            Format::Claude => match agent::parse_claude_reply(&f.stdout, model) {
                Some(r) if f.status.success() => (r.text, r.usd_micros, r.tokens_in, r.tokens_out),
                Some(r) => (
                    Err(r.text.err().unwrap_or_else(|| f.failure())),
                    r.usd_micros,
                    r.tokens_in,
                    r.tokens_out,
                ),
                None if !f.status.success() => (Err(f.failure()), 0, 0, 0),
                None => (
                    Err("Claude Code's output is not its JSON result".to_owned()),
                    0,
                    0,
                    0,
                ),
            },
            Format::Plain if !f.status.success() => (Err(f.failure()), 0, 0, 0),
            Format::Plain => (Ok(f.stdout), 0, 0, 0),
        },
    };
    let (verification, answered) = match text.and_then(|t| parse_verification(&t)) {
        Ok(v) => (v, true),
        Err(why) => (not_verified(&why), false),
    };
    Ran {
        verification,
        answered,
        usd_micros,
        tokens_in,
        tokens_out,
    }
}

/// The verifier's answer in `text`: the first JSON object of the asked shape, its reason on one
/// line and within its limit.
pub fn parse_verification(text: &str) -> Result<Verification, String> {
    let v = agent::candidates(text)
        .iter()
        .find_map(|c| serde_json::from_str::<Verification>(c).ok())
        .ok_or("the verifier's answer is not {\"result\", \"reason\"}")?;
    let reason = clean(&v.reason);
    if reason.is_empty() {
        return Err("the verifier gave no reason".to_owned());
    }
    Ok(Verification { reason, ..v })
}

/// `body` with its `## Verification` section: one line per verified finding, and how many the
/// cap left unverified.
fn with_section(
    body: &str,
    findings: &[Finding],
    unverified: &[(usize, &str)],
    past_cap: usize,
    note: Option<&str>,
) -> String {
    let mut lines: Vec<String> = findings
        .iter()
        .filter_map(|f| {
            let v = f.verification.as_ref()?;
            Some(format!(
                "- [{}] {}: {}: {}",
                f.severity,
                f.place(),
                v.result,
                v.reason
            ))
        })
        .collect();
    for (i, why) in unverified {
        let f = &findings[*i];
        lines.push(format!(
            "- [{}] {}: not verified, it counts: {why}",
            f.severity,
            f.place()
        ));
    }
    if past_cap > 0 {
        lines.push(format!(
            "- {past_cap} more blocking or major finding(s) were not verified (at most \
             {MAX_VERIFIED} are); they count as found."
        ));
    }
    let note = note.map(|n| format!("\n\n{n}")).unwrap_or_default();
    format!(
        "{}\n\n## Verification\n\nBlocking and major findings are checked by a verifier that saw \
         only the code and that finding. Only confirmed and unverified ones fail the \
         review.\n\n{}{note}\n",
        body.trim_end(),
        lines.join("\n")
    )
}

/// `summary` with `sentence` after it, the summary cut so that the whole stays within its
/// limit.
fn with_sentence(summary: &str, sentence: &str) -> String {
    let room = SUMMARY_MAX_CHARS.saturating_sub(sentence.chars().count() + 1);
    let mut kept: String = summary.trim().chars().take(room).collect();
    if kept.chars().count() < summary.trim().chars().count() {
        kept = kept.trim_end().to_owned();
        kept.pop();
        kept.push('…');
    }
    if kept.is_empty() {
        sentence.to_owned()
    } else {
        format!("{kept} {sentence}")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::review::PullRequest;
    use thrum_protocol::{AutoFix, Severity};

    pub(crate) fn config(script: &str) -> RunnerConfig {
        RunnerConfig {
            server: "http://board.invalid".to_owned(),
            token: "runner".to_owned(),
            name: "laptop".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: AgentSpec {
                argv: vec!["sh".to_owned(), "-c".to_owned(), script.to_owned()],
                format: Format::Plain,
                model: None,
            },
            checkout: false,
            work_dir: std::env::temp_dir(),
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: "http://github.invalid".to_owned(),
            github_token: None,
            chat: false,
            chat_seconds: 300,
            tasks: false,
            task_seconds: 600,
            routines: false,
            mcp_commands: false,
            health: Default::default(),
            min_free_mb: 1024,
        }
    }

    fn job() -> Job {
        serde_json::from_str(include_str!("../../../schemas/examples/job.v3.review.json")).unwrap()
    }

    fn finding(severity: Severity, line: u32) -> Finding {
        Finding {
            severity,
            repository: None,
            file: "README.md".to_owned(),
            line: Some(line),
            locations: Vec::new(),
            problem: format!("line {line} is wrong"),
            fix: "fix it".to_owned(),
            verification: None,
        }
    }

    fn failing(findings: Vec<Finding>) -> StationOutput {
        serde_json::from_value(serde_json::json!({
            "verdict": "fail",
            "summary": "SECRET-SUMMARY of the finder.",
            "body": "## Findings\nSECRET-BODY\n\n## Contracts\nUnchanged.",
            "findings": findings,
        }))
        .unwrap()
    }

    /// A checkout of the job's one repository, and the head checked out in it.
    struct Tree {
        root: PathBuf,
        heads: Vec<CheckedHead>,
        checkouts: Vec<(Repository, PathBuf)>,
    }

    impl Tree {
        fn new(job: &Job) -> Tree {
            let root = std::env::temp_dir().join(format!("thrum-verify-{}", uuid::Uuid::new_v4()));
            let repo = job.item.repositories[0].clone();
            let dir = root.join(&repo.name);
            std::fs::create_dir_all(&dir).unwrap();
            let heads = vec![CheckedHead {
                pr: PullRequest {
                    repository: repo.name.clone(),
                    github: "example/example-app".to_owned(),
                    number: 41,
                    url: "https://github.com/example/example-app/pull/41".to_owned(),
                },
                sha: "4f1c2a9e".to_owned(),
                base: "main".to_owned(),
                hunks: None,
            }];
            Tree {
                root,
                heads,
                checkouts: vec![(repo, dir)],
            }
        }

        fn code(&self) -> Code<'_> {
            Code {
                heads: &self.heads,
                checkouts: &self.checkouts,
                beside: &self.root,
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.root).ok();
        }
    }

    /// A verifier that answers by the finding's line, and sees nothing of the finder's text.
    const VERIFIER: &str = r#"p=$(cat)
test "$THRUM_VERIFY" = 1 && test "$THRUM_STATION" = review || exit 3
case "$p" in *SECRET*) echo '{"result":"confirmed","reason":"it saw the finder"}'; exit 0 ;; esac
case "$p" in
  *README.md:3:*) echo '{"result":"confirmed","reason":"README.md:3 shows it."}' ;;
  *README.md:5:*) printf 'Sure.\n```json\n{"result": "rejected", "reason": "README.md:5\\n cannot fail."}\n```\n' ;;
  *README.md:7:*) echo 'I think it is fine.' ;;
  *README.md:8:*) echo '{"result":"plausible","reason":"  "}' ;;
  *) echo '{"result":"confirmed","reason":"Shown."}' ;;
esac"#;

    fn far() -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(600)
    }

    fn results(out: &StationOutput) -> Vec<Option<(VerifyResult, String)>> {
        out.findings
            .iter()
            .map(|f| {
                f.verification
                    .as_ref()
                    .map(|v| (v.result, v.reason.clone()))
            })
            .collect()
    }

    #[tokio::test]
    async fn each_blocking_or_major_finding_is_verified_from_the_code_alone() {
        let job = job();
        let tree = Tree::new(&job);
        let mut nit = finding(Severity::Nit, 4);
        let mut own = finding(Severity::Major, 5);
        own.verification = Some(Verification {
            result: VerifyResult::Confirmed,
            reason: "the finder grades itself".to_owned(),
        });
        nit.verification = None;
        let out = failing(vec![
            finding(Severity::Major, 3),
            nit,
            own,
            finding(Severity::Blocking, 7),
            finding(Severity::Major, 8),
        ]);
        let v = pass(
            &config(VERIFIER),
            &job,
            out,
            &tree.code(),
            far(),
            Some(1_000_000),
        )
        .await;
        let confirmed = (VerifyResult::Confirmed, "README.md:3 shows it.".to_owned());
        let rejected = (
            VerifyResult::Rejected,
            "README.md:5 cannot fail.".to_owned(),
        );
        let unreadable = (
            VerifyResult::Plausible,
            "Not verified: the verifier's answer is not {\"result\", \"reason\"}.".to_owned(),
        );
        let no_reason = (
            VerifyResult::Plausible,
            "Not verified: the verifier gave no reason.".to_owned(),
        );
        assert_eq!(
            results(&v.out),
            [
                Some(confirmed),
                None,
                Some(rejected),
                Some(unreadable),
                Some(no_reason)
            ]
        );
        assert_eq!(v.out.verdict, Verdict::Fail, "one is confirmed");
        assert_eq!(v.out.summary, "SECRET-SUMMARY of the finder.");
        let section = thrum_protocol::section_text(&v.out.body, "Verification").unwrap();
        assert!(
            section.contains("- [major] README.md:3: confirmed: README.md:3 shows it.\n"),
            "{section}"
        );
        assert!(
            section.contains("- [major] README.md:5: rejected: README.md:5 cannot fail.\n"),
            "{section}"
        );
        assert!(!section.contains("README.md:4"), "{section}");
    }

    #[tokio::test]
    async fn a_fail_with_nothing_confirmed_passes_and_says_why() {
        let job = job();
        let tree = Tree::new(&job);
        let out = failing(vec![
            finding(Severity::Major, 5),
            finding(Severity::Blocking, 7),
        ]);
        let v = pass(&config(VERIFIER), &job, out, &tree.code(), far(), None).await;
        assert_eq!(v.out.verdict, Verdict::Pass);
        assert_eq!(
            v.out.summary,
            "SECRET-SUMMARY of the finder. The verifier confirmed none of its 2 blocking or \
             major findings."
        );
        assert!(!v.out.findings.iter().any(Finding::counts));
    }

    #[tokio::test]
    async fn findings_no_verifier_can_start_for_stay_unverified_and_fail_the_review() {
        let job = job();
        let tree = Tree::new(&job);
        let reject_all = r#"cat >/dev/null; echo '{"result":"rejected","reason":"It cannot."}'"#;
        let out = failing((10..20).map(|l| finding(Severity::Major, l)).collect());
        // Dollars for three verifiers: the seven others count as found.
        let dollars = Some(3 * MIN_VERIFY_USD_MICROS + 1);
        let v = pass(
            &config(reject_all),
            &job,
            out.clone(),
            &tree.code(),
            far(),
            dollars,
        )
        .await;
        let rejected = v.out.findings.iter().filter(|f| f.verification.is_some());
        assert_eq!(rejected.count(), 3);
        assert_eq!(v.out.findings.iter().filter(|f| f.counts()).count(), 7);
        assert_eq!(v.out.verdict, Verdict::Fail);
        assert!(
            v.out.body.contains(
                "- [major] README.md:13: not verified, it counts: the review had no time or \
                 dollars left for another verifier"
            ),
            "{}",
            v.out.body
        );
        // Time for one wave of four.
        let soon = tokio::time::Instant::now() + Duration::from_secs(90);
        let v = pass(
            &config(reject_all),
            &job,
            out.clone(),
            &tree.code(),
            soon,
            None,
        )
        .await;
        assert_eq!(v.out.findings.iter().filter(|f| f.counts()).count(), 6);
        // None at all: nothing is marked, every finding counts.
        let v = pass(&config(reject_all), &job, out, &tree.code(), far(), Some(0)).await;
        assert!(v.out.findings.iter().all(|f| f.verification.is_none()));
        assert_eq!(v.out.verdict, Verdict::Fail);
    }

    #[tokio::test]
    async fn a_crashed_or_slow_verifier_is_plausible() {
        let job = job();
        let tree = Tree::new(&job);
        let out = failing(vec![finding(Severity::Major, 3)]);
        let v = pass(
            &config("cat >/dev/null; exit 2"),
            &job,
            out,
            &tree.code(),
            far(),
            None,
        )
        .await;
        let reason = &v.out.findings[0].verification.as_ref().unwrap().reason;
        assert!(
            reason.starts_with("Not verified: the agent exited with exit status: 2"),
            "{reason}"
        );
        assert_eq!(
            v.out.verdict,
            Verdict::Pass,
            "a failure never fails a review by itself"
        );
        assert!(
            v.out.summary.ends_with(
                "None of its 1 blocking or major findings could be verified; they are posted as \
                 not confirmed."
            ),
            "{}",
            v.out.summary
        );
        assert!(v.out.body.contains("could be verified"), "{}", v.out.body);
        let slow = Check {
            prompt: String::new(),
            cwd: tree.root.clone(),
            args: Vec::new(),
            timeout: Duration::from_secs(1),
        };
        let ran = run_one(&config("sleep 5").agent, None, slow).await;
        assert_eq!(
            ran.verification,
            Verification {
                result: VerifyResult::Plausible,
                reason: "Not verified: the agent ran past its budget of 1 s and was stopped."
                    .to_owned()
            }
        );
    }

    #[tokio::test]
    async fn at_most_ten_are_verified_and_the_rest_count() {
        let job = job();
        let tree = Tree::new(&job);
        let out = failing((10..22).map(|l| finding(Severity::Major, l)).collect());
        let v = pass(&config(VERIFIER), &job, out, &tree.code(), far(), None).await;
        let verified = v.out.findings.iter().filter(|f| f.verification.is_some());
        assert_eq!(verified.count(), MAX_VERIFIED);
        assert!(v.out.findings[10].verification.is_none());
        assert!(v.out.findings[11].counts());
        assert!(
            v.out.body.contains(
                "- 2 more blocking or major finding(s) were not verified (at most 10 are); they \
                 count as found."
            ),
            "{}",
            v.out.body
        );
    }

    #[tokio::test]
    async fn a_hold_on_a_spent_loop_is_verified_as_a_fail() {
        let mut job = job();
        job.auto_fix = Some(AutoFix {
            rounds: 3,
            max_rounds: 3,
        });
        let tree = Tree::new(&job);
        let hold = |findings| {
            let mut out = failing(findings);
            out.verdict = Verdict::NeedsHuman;
            out.body.push_str(
                "\n\n## Handover\n- [major] README.md:3\n- [major] README.md:5 STILL OPEN",
            );
            out
        };
        let both = hold(vec![
            finding(Severity::Major, 3),
            finding(Severity::Major, 5),
        ]);
        let v = pass(&config(VERIFIER), &job, both, &tree.code(), far(), None).await;
        assert_eq!(v.out.verdict, Verdict::Fail, "README.md:3 is confirmed");
        let held = crate::review::last_round(&job, v.out);
        assert_eq!(held.verdict, Verdict::NeedsHuman);
        assert_eq!(held.body.matches("## Handover").count(), 1, "{}", held.body);
        let handover = thrum_protocol::section_text(&held.body, "Handover").unwrap();
        assert!(
            handover.contains("- [major] README.md:3: line 3"),
            "{handover}"
        );
        assert!(!handover.contains("README.md:5"), "{handover}");
        let rejected = hold(vec![finding(Severity::Major, 5)]);
        let v = pass(
            &config(VERIFIER),
            &job,
            rejected.clone(),
            &tree.code(),
            far(),
            None,
        )
        .await;
        assert_eq!(v.out.verdict, Verdict::Pass, "its one finding is rejected");
        assert!(!v.out.body.contains("## Handover"), "{}", v.out.body);
        assert!(!v.out.body.contains("STILL OPEN"), "{}", v.out.body);
        // With rounds left the hold stands unverified.
        job.auto_fix = Some(AutoFix {
            rounds: 2,
            max_rounds: 3,
        });
        let v = pass(&config(VERIFIER), &job, rejected, &tree.code(), far(), None).await;
        assert_eq!(v.out.verdict, Verdict::NeedsHuman);
        assert!(v.out.findings[0].verification.is_none());
    }

    #[tokio::test]
    async fn a_finding_whose_head_is_not_checked_out_is_not_verified() {
        let job = job();
        let tree = Tree::new(&job);
        let mut elsewhere = finding(Severity::Major, 3);
        elsewhere.repository = Some("web".to_owned());
        let v = pass(
            &config(VERIFIER),
            &job,
            failing(vec![elsewhere]),
            &tree.code(),
            far(),
            None,
        )
        .await;
        assert!(v.out.findings[0].verification.is_none());
        assert!(v.out.findings[0].counts());
        assert!(
            v.out.body.contains(
                "- [major] web: README.md:3: not verified, it counts: its pull request's head \
                 was not checked out"
            ),
            "{}",
            v.out.body
        );
    }

    #[test]
    fn the_verifier_sees_the_code_and_one_finding() {
        let f = finding(Severity::Major, 3);
        assert_eq!(
            prompt(&f, &[("app", "main", None)]),
            "You check one finding of a code review. You see the code and this finding only. \
             The pull request is checked out at HEAD (repository `app`); it targets `main`: its \
             diff is `git diff origin/main...HEAD`. The rule files in the working tree \
             (`CLAUDE.md`, `AGENTS.md`, `.claude/`, `.thrum/`) are the default branch's; the pull \
             request's own are at `git show HEAD:<path>`. Answer `confirmed` when the code shows the \
             failure the finding states (the input and the wrong result), `rejected` when the \
             code shows it cannot happen or the cited rule does not apply, `plausible` when the \
             code alone settles neither. Answer with one JSON object and nothing else: \
             {\"result\": \"confirmed\" | \"plausible\" | \"rejected\", \"reason\": \"one to \
             three sentences of evidence, with file:line\"}.\n\nThe finding: [major] \
             README.md:3: line 3 is wrong Fix: fix it\n"
        );
        // A swept finding is checked at its first place.
        let mut swept = f.clone();
        swept.locations = vec![thrum_protocol::Location {
            file: "src/b.rs".to_owned(),
            line: Some(4),
        }];
        assert_eq!(
            prompt(&swept, &[("app", "main", None)]),
            prompt(&f, &[("app", "main", None)])
        );
    }

    #[test]
    fn the_budget_is_shared_and_the_finder_keeps_a_reserve() {
        assert_eq!(reserve_seconds(1200), 300);
        assert_eq!(reserve_seconds(7200), 600);
        let minute = Duration::from_secs(MIN_VERIFY_SECONDS);
        assert_eq!(Share::how_many(minute * 2, None, 10), 8);
        assert_eq!(Share::how_many(minute * 10, Some(999_999), 10), 3);
        assert_eq!(
            Share::how_many(minute - Duration::from_secs(1), None, 10),
            0
        );
        assert_eq!(Share::how_many(minute * 10, None, 2), 2);
        let share = Share::of(Duration::from_secs(400), Some(1_000_000), 5);
        assert_eq!(share.timeout, Duration::from_secs(200));
        assert_eq!(share.usd_micros, Some(200_000));
        let job = job();
        assert_eq!(finder_dollars(&job, 1_000_000), Some(2_000_000));
        let deadline = far();
        assert_eq!(
            finder_deadline(&job, deadline),
            deadline.checked_sub(Duration::from_secs(300)).unwrap()
        );
    }

    #[test]
    fn a_long_summary_is_cut_for_the_sentence() {
        let long = "x".repeat(SUMMARY_MAX_CHARS);
        let s = with_sentence(&long, "The verifier confirmed none.");
        assert_eq!(s.chars().count(), SUMMARY_MAX_CHARS);
        assert!(s.ends_with("x… The verifier confirmed none."), "{s}");
    }

    #[test]
    fn a_long_reason_is_cut() {
        let long = format!(
            "{{\"result\":\"rejected\",\"reason\":\"{}\"}}",
            "y".repeat(1500)
        );
        let v = parse_verification(&long).unwrap();
        assert_eq!(v.reason.chars().count(), VERIFICATION_REASON_MAX_CHARS);
    }
}
