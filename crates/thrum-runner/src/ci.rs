//! What CI said on the head a check runs on.
//!
//! A station's agent cannot read a GitHub Actions run: it has no token, and a rule
//! that let it run `gh run view` or `gh api` would let it read any repository the device's login
//! reaches, and write with `gh api -X`. So the runner reads for it, before the agent starts, with
//! the token the board handed out with the lease (the org's GitHub App, Actions read only), else
//! its own: the workflow runs on the pull request's head commit, the jobs of each one that
//! failed, the steps that failed in them, and each failed job's log. The agent gets the place
//! each log failed in its brief and the whole log as a file to read; the artifact gets the same
//! facts whatever the agent answers, so a failed check names the job, the step and the error.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::client::GitHubTokens;
use crate::review::CheckedHead;
use crate::run::RunnerConfig;

/// The directory the failed jobs' logs are saved in, beside the checkouts: inside what the
/// agent may read, outside every repository and outside the files the run attaches.
pub const DIR: &str = "_thrum_ci";

/// The most failed jobs whose logs one check reads; the others are named without one.
const MAX_LOGS: usize = 5;
/// The most runs of one head the runner asks for.
const PAGE: usize = 100;
/// The most of one log the runner keeps: its end.
const MAX_LOG_BYTES: usize = 4 * 1024 * 1024;
/// How many lines before the first error the brief shows.
const BEFORE_ERROR: usize = 60;
/// How many lines elsewhere in the failed step that look like failures the brief shows.
const MAX_MARKERS: usize = 20;
/// The most characters of one log in the brief, and of one line of it.
const MAX_EXCERPT_CHARS: usize = 6_000;
const MAX_LINE_CHARS: usize = 400;
/// How many of the excerpt's last lines the artifact repeats.
const ARTIFACT_LINES: usize = 12;

/// One job of a workflow run that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedJob {
    pub workflow: String,
    pub run_id: u64,
    pub attempt: u64,
    pub job: String,
    /// The job's page on GitHub, else its run's.
    pub url: String,
    /// `failure`, `timed_out`, …
    pub conclusion: String,
    /// The steps that failed, by name, in order.
    pub steps: Vec<String>,
    /// Where its log failed, when the runner read it.
    pub excerpt: Option<String>,
    /// The whole log, saved for the agent to read, and how many lines it holds.
    pub log: Option<(PathBuf, usize)>,
    /// Why there is no log.
    pub unread: Option<String>,
}

/// What GitHub Actions says of one pull request's head.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HeadCi {
    /// The repository's name in the org, its `owner/name` on GitHub and the pull request.
    pub repository: String,
    pub github: String,
    pub number: u64,
    pub sha: String,
    pub failed: Vec<FailedJob>,
    /// Runs that did not pass for another reason than a failed job (`cancelled`,
    /// `action_required`, `startup_failure`), as `workflow (conclusion)`.
    pub other: Vec<String>,
    /// Workflows still queued or running.
    pub running: Vec<String>,
    pub passed: usize,
    /// Why the runner could not read it.
    pub unread: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Runs {
    #[serde(default)]
    workflow_runs: Vec<Run>,
}

#[derive(Debug, Clone, Deserialize)]
struct Run {
    id: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    workflow_id: u64,
    #[serde(default)]
    event: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default = "first")]
    run_attempt: u64,
    #[serde(default)]
    run_number: u64,
    #[serde(default)]
    html_url: String,
}

fn first() -> u64 {
    1
}

#[derive(Debug, Deserialize)]
struct Jobs {
    #[serde(default)]
    jobs: Vec<Job>,
}

#[derive(Debug, Deserialize)]
struct Job {
    id: u64,
    name: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct Step {
    name: String,
    #[serde(default)]
    conclusion: Option<String>,
}

/// A conclusion a job's log explains.
fn failed(conclusion: Option<&str>) -> bool {
    matches!(conclusion, Some("failure" | "timed_out"))
}

/// The newest run of each workflow and event among `runs`: a workflow started twice on one
/// commit (a push and a pull request, a run asked again) counts once per event, by its last.
fn latest(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_by(|a, b| {
        (a.workflow_id, &a.event, b.run_number, b.id).cmp(&(
            b.workflow_id,
            &b.event,
            a.run_number,
            a.id,
        ))
    });
    runs.dedup_by(|later, kept| later.workflow_id == kept.workflow_id && later.event == kept.event);
    runs.sort_by_key(|r| r.id);
    runs
}

/// Read GitHub Actions for each of `heads` (a check's pull requests, checked out), saving the
/// failed jobs' logs under `logs_dir`. One entry per head, in order; never an error: a head it
/// cannot read says why.
pub async fn read(
    cfg: &RunnerConfig,
    leased: &GitHubTokens,
    heads: &[CheckedHead],
    logs_dir: &Path,
) -> Vec<HeadCi> {
    if heads.is_empty() {
        return Vec::new();
    }
    let own = if heads.iter().all(|h| leased.get(&h.pr.github).is_some()) {
        None
    } else {
        crate::review::token(cfg).await
    };
    let mut all = Vec::new();
    let mut logs_left = MAX_LOGS;
    for head in heads {
        let mut ci = HeadCi {
            repository: head.pr.repository.clone(),
            github: head.pr.github.clone(),
            number: head.pr.number,
            sha: head.sha.clone(),
            ..HeadCi::default()
        };
        match leased.get(&head.pr.github).or(own.as_deref()) {
            Some(token) => {
                if let Err(e) = read_head(cfg, token, &mut ci, logs_dir, &mut logs_left).await {
                    ci.unread = Some(format!("{e:#}"));
                }
            }
            None => {
                ci.unread = Some(
                    "the board's GitHub App is not installed on this repository's owner and \
                     this runner has no THRUM_GITHUB_TOKEN"
                        .to_owned(),
                );
            }
        }
        all.push(ci);
    }
    all
}

async fn read_head(
    cfg: &RunnerConfig,
    token: &str,
    ci: &mut HeadCi,
    logs_dir: &Path,
    logs_left: &mut usize,
) -> anyhow::Result<()> {
    let http = reqwest::Client::builder()
        .user_agent("thrum-runner")
        .timeout(Duration::from_secs(60))
        .build()?;
    let api = cfg.github_api.trim_end_matches('/');
    let repo = format!("{api}/repos/{}", ci.github);
    let runs: Runs = get(
        &http,
        token,
        &format!("{repo}/actions/runs?head_sha={}&per_page={PAGE}", ci.sha),
    )
    .await?;
    for run in latest(runs.workflow_runs) {
        let workflow = run.name.clone().unwrap_or_else(|| "workflow".to_owned());
        if run.status.as_deref() != Some("completed") {
            ci.running.push(workflow);
            continue;
        }
        match run.conclusion.as_deref() {
            Some("success" | "skipped" | "neutral") => ci.passed += 1,
            conclusion if failed(conclusion) => {
                let jobs: Jobs = get(
                    &http,
                    token,
                    &format!(
                        "{repo}/actions/runs/{}/jobs?filter=latest&per_page={PAGE}",
                        run.id
                    ),
                )
                .await?;
                let before = ci.failed.len();
                for job in jobs.jobs {
                    if !failed(job.conclusion.as_deref()) {
                        continue;
                    }
                    let mut found = FailedJob {
                        workflow: workflow.clone(),
                        run_id: run.id,
                        attempt: run.run_attempt,
                        job: job.name.clone(),
                        url: job
                            .html_url
                            .clone()
                            .filter(|u| !u.is_empty())
                            .unwrap_or_else(|| run.html_url.clone()),
                        conclusion: job.conclusion.clone().unwrap_or_default(),
                        steps: job
                            .steps
                            .iter()
                            .filter(|s| failed(s.conclusion.as_deref()))
                            .map(|s| s.name.clone())
                            .collect(),
                        excerpt: None,
                        log: None,
                        unread: None,
                    };
                    if *logs_left == 0 {
                        found.unread = Some(format!(
                            "the runner reads the logs of the first {MAX_LOGS} failed jobs only"
                        ));
                    } else {
                        *logs_left -= 1;
                        let url = format!("{repo}/actions/jobs/{}/logs", job.id);
                        match log(&http, token, &url).await {
                            Ok(text) => {
                                let text = clean(&text);
                                found.excerpt = Some(excerpt(&text));
                                let file = logs_dir.join(format!(
                                    "{}-pr{}-job{}.log",
                                    ci.repository, ci.number, job.id
                                ));
                                match save(&file, &text).await {
                                    Ok(()) => found.log = Some((file, text.lines().count())),
                                    Err(e) => {
                                        found.unread =
                                            Some(format!("its log could not be saved ({e:#})"));
                                    }
                                }
                            }
                            Err(e) => found.unread = Some(format!("{e:#}")),
                        }
                    }
                    ci.failed.push(found);
                }
                if ci.failed.len() == before {
                    // The run failed without a failed job GitHub lists (a workflow file it
                    // could not start, say).
                    ci.other.push(format!(
                        "{workflow} ({}, no failed job listed: {})",
                        run.conclusion.as_deref().unwrap_or("failure"),
                        run.html_url
                    ));
                }
            }
            other => ci
                .other
                .push(format!("{workflow} ({})", other.unwrap_or("no conclusion"))),
        }
    }
    Ok(())
}

async fn get<T: for<'de> Deserialize<'de>>(
    http: &reqwest::Client,
    token: &str,
    url: &str,
) -> anyhow::Result<T> {
    let res = http
        .get(url)
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await?;
    let status = res.status();
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::NOT_FOUND {
        anyhow::bail!(
            "GitHub answered {status} to the read of its Actions runs: the token needs Actions: \
             read on the repository"
        );
    }
    anyhow::ensure!(status.is_success(), "GitHub answered {status}");
    Ok(res.json().await?)
}

/// A job's log as GitHub serves it (a redirect to the file, followed without the token), its
/// last [`MAX_LOG_BYTES`] at most.
async fn log(http: &reqwest::Client, token: &str, url: &str) -> anyhow::Result<String> {
    let mut res = http
        .get(url)
        .bearer_auth(token)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .send()
        .await?;
    anyhow::ensure!(
        res.status().is_success(),
        "GitHub answered {} to the read of its log",
        res.status()
    );
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > 2 * MAX_LOG_BYTES {
            bytes.drain(..bytes.len() - MAX_LOG_BYTES);
        }
    }
    if bytes.len() > MAX_LOG_BYTES {
        bytes.drain(..bytes.len() - MAX_LOG_BYTES);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

async fn save(file: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(dir) = file.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    tokio::fs::write(file, text).await?;
    Ok(())
}

/// A log as a person reads it: each line without GitHub's timestamp, without terminal colours,
/// and the byte order mark gone.
pub fn clean(log: &str) -> String {
    let mut out = String::with_capacity(log.len());
    for line in log.trim_start_matches('\u{feff}').lines() {
        out.push_str(strip_ansi(strip_timestamp(line.trim_start_matches('\u{feff}'))).trim_end());
        out.push('\n');
    }
    out
}

/// `line` without a leading `2026-11-19T09:12:44.1234567Z `.
fn strip_timestamp(line: &str) -> &str {
    let b = line.as_bytes();
    let digits = |range: std::ops::Range<usize>| b[range].iter().all(u8::is_ascii_digit);
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || b[10] != b'T'
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return line;
    }
    let mut end = 19;
    if b.get(end) == Some(&b'.') {
        end += 1;
        while b.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
    }
    if b.get(end) != Some(&b'Z') {
        return line;
    }
    end += 1;
    match b.get(end) {
        Some(b' ') => &line[end + 1..],
        None => "",
        Some(_) => line,
    }
}

/// `line` without ANSI escape sequences (`ESC [ … letter`).
fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        }
    }
    out
}

/// A line that reads as a failure whatever the tool: a failed test, a panic, a compiler or
/// script error.
fn is_marker(line: &str) -> bool {
    let l = line.trim_start();
    l.contains("panicked at")
        || l.contains("FAILED")
        || l.starts_with("error:")
        || l.starts_with("error[")
        || l.starts_with("Error:")
        || l.starts_with("ERROR")
        || l.starts_with("FAIL")
        || l.starts_with("--- FAIL")
        || l.starts_with("not ok ")
        || l.contains("AssertionError")
        || l.starts_with("Traceback (most recent call last)")
        || l.starts_with('✗')
        || l.starts_with('✕')
        || l.starts_with('×')
}

fn cut(line: &str) -> String {
    if line.chars().count() <= MAX_LINE_CHARS {
        line.to_owned()
    } else {
        let kept: String = line.chars().take(MAX_LINE_CHARS).collect();
        format!("{kept}…")
    }
}

/// Where a cleaned job log failed: the lines before its first `##[error]` (GitHub writes one
/// where a step ends in failure), back to the start of that step at most, the lines earlier in
/// the step that read as failures (a test binary that failed long before the step ended), and
/// every later `##[error]`. A log without one gives its end.
pub fn excerpt(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let is_error = |l: &&str| l.starts_with("##[error]");
    let mut out: Vec<String> = Vec::new();
    match lines.iter().position(is_error) {
        None => {
            let from = lines.len().saturating_sub(BEFORE_ERROR);
            if from > 0 {
                out.push("…".to_owned());
            }
            out.extend(lines[from..].iter().map(|l| cut(l)));
        }
        Some(error) => {
            // The step it ended: GitHub opens a `run:` step with `##[group]Run <command>`.
            let step = lines[..error]
                .iter()
                .rposition(|l| l.starts_with("##[group]Run "))
                .unwrap_or(0);
            let from = step.max(error.saturating_sub(BEFORE_ERROR));
            if from > step {
                out.push(cut(lines[step]));
                let markers: Vec<&str> = lines[step + 1..from]
                    .iter()
                    .copied()
                    .filter(|l| is_marker(l))
                    .collect();
                let skipped = markers.len().saturating_sub(MAX_MARKERS);
                out.extend(markers.iter().take(MAX_MARKERS).map(|l| cut(l)));
                if skipped > 0 {
                    out.push(format!("… ({skipped} more lines like these)"));
                }
                out.push("…".to_owned());
            } else if from > 0 {
                out.push("…".to_owned());
            }
            out.extend(lines[from..=error].iter().map(|l| cut(l)));
            let later: Vec<&str> = lines[error + 1..]
                .iter()
                .copied()
                .filter(is_error)
                .take(10)
                .collect();
            if !later.is_empty() {
                out.push("…".to_owned());
                out.extend(later.iter().map(|l| cut(l)));
            }
        }
    }
    // Over the limit, the end stays: it says how the step ended.
    let mut kept: Vec<String> = Vec::new();
    let mut chars = 0;
    for line in out.iter().rev() {
        chars += line.chars().count() + 1;
        if chars > MAX_EXCERPT_CHARS && !kept.is_empty() {
            kept.push("…".to_owned());
            break;
        }
        kept.push(line.clone());
    }
    kept.reverse();
    kept.join("\n")
}

/// `text` in a fenced block no line of it can close, each line indented by `indent`.
fn fenced(text: &str, indent: &str) -> String {
    let ticks = text
        .lines()
        .map(|l| l.trim_start().chars().take_while(|c| *c == '`').count())
        .max()
        .unwrap_or(0)
        .max(2)
        + 1;
    let fence = "`".repeat(ticks);
    let mut s = format!("{indent}{fence}\n");
    for line in text.lines() {
        let _ = writeln!(s, "{indent}{line}");
    }
    let _ = writeln!(s, "{indent}{fence}");
    s
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn steps_text(job: &FailedJob) -> String {
    match job.steps.as_slice() {
        [] => String::new(),
        [one] => format!(", step `{one}`"),
        many => format!(
            ", steps {}",
            many.iter()
                .map(|s| format!("`{s}`"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn job_line(job: &FailedJob) -> String {
    format!(
        "**{}** / job `{}`{} ({}; run {}, attempt {}): {}",
        job.workflow,
        job.job,
        steps_text(job),
        job.conclusion,
        job.run_id,
        job.attempt,
        job.url
    )
}

/// What the check's agent is told of CI on the heads it checks. Empty when there is none to
/// tell of (no pull request on GitHub was checked out).
pub fn prompt_section(all: &[HeadCi]) -> String {
    if all.is_empty() {
        return String::new();
    }
    let mut s = "\n# CI on the pull request's head\n\nThe runner read GitHub Actions for the \
                 commit you check; you have no token for GitHub and need none: do not \
                 run `gh`. A run that failed there is a failed gate. For each one, name the job, \
                 the step, the failing test (or the command) and the error lines in your summary \
                 and under Gates, taken from where its log failed below and from the whole log \
                 at the path given, which you may Read and Grep. A run still going is said as \
                 not finished, never as passed or failed.\n"
        .to_owned();
    for ci in all {
        let _ = writeln!(
            s,
            "\n## {}: pull request #{} at `{}`\n",
            ci.repository,
            ci.number,
            short(&ci.sha)
        );
        if let Some(why) = &ci.unread {
            let _ = writeln!(
                s,
                "- The runner could not read its runs: {why}. Say so under Gates, with this \
                 reason; do not guess what CI said."
            );
            continue;
        }
        for job in &ci.failed {
            let _ = writeln!(s, "- Failed: {}", job_line(job));
            if let Some((file, lines)) = &job.log {
                let _ = writeln!(s, "  The whole log ({lines} lines): {}", file.display());
            }
            if let Some(why) = &job.unread {
                let _ = writeln!(s, "  Its log was not read: {why}. Say so.");
            }
            if let Some(excerpt) = job.excerpt.as_deref().filter(|e| !e.trim().is_empty()) {
                let _ = writeln!(s, "  Where it failed:\n\n{}", fenced(excerpt, "  "));
            }
        }
        for other in &ci.other {
            let _ = writeln!(s, "- Did not pass: {other}");
        }
        for workflow in &ci.running {
            let _ = writeln!(s, "- Still running: {workflow}");
        }
        let none = ci.failed.is_empty() && ci.other.is_empty() && ci.running.is_empty();
        match (none, ci.passed) {
            (true, 0) => {
                let _ = writeln!(s, "- GitHub Actions has no run on this commit.");
            }
            (true, n) => {
                let _ = writeln!(s, "- No run failed on this commit ({n} passed).");
            }
            (false, 0) => {}
            (false, n) => {
                let _ = writeln!(s, "- Passed: {n} other run(s).");
            }
        }
    }
    s
}

/// What the artifact says of CI, after the agent's answer and whatever it answered: each failed
/// job with its step, its page and how its log ended (`## Failed CI runs`), and each head the
/// runner could not read (`## CI not read`). Empty when nothing failed and all was read.
pub fn artifact_section(all: &[HeadCi]) -> String {
    let mut s = String::new();
    let failing: Vec<&HeadCi> = all.iter().filter(|c| !c.failed.is_empty()).collect();
    if !failing.is_empty() {
        s.push_str(
            "\n\n## Failed CI runs\n\nGitHub Actions on the pull request's head, as the runner \
             read it before the check:\n",
        );
        for ci in failing {
            let _ = writeln!(
                s,
                "\n{}#{} at `{}`:\n",
                ci.github,
                ci.number,
                short(&ci.sha)
            );
            for job in &ci.failed {
                let _ = writeln!(s, "- {}", job_line(job));
                if let Some(why) = &job.unread {
                    let _ = writeln!(s, "  Its log was not read: {why}.");
                }
                if let Some(excerpt) = &job.excerpt {
                    let lines: Vec<&str> = excerpt.lines().collect();
                    let from = lines.len().saturating_sub(ARTIFACT_LINES);
                    let end = lines[from..].join("\n");
                    if !end.trim().is_empty() {
                        let _ = write!(s, "\n{}", fenced(&end, "  "));
                    }
                }
            }
        }
    }
    let unread: Vec<String> = all
        .iter()
        .filter_map(|c| {
            c.unread
                .as_ref()
                .map(|why| format!("- {}#{}: {why}.", c.github, c.number))
        })
        .collect();
    if !unread.is_empty() {
        let _ = write!(
            s,
            "\n\n## CI not read\n\nThe runner could not read GitHub Actions for the pull \
             request's head, so this check says nothing of CI:\n\n{}\n",
            unread.join("\n")
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\u{feff}2026-11-19T09:12:40.0000000Z ##[group]Run actions/checkout@v4\n\
2026-11-19T09:12:41.0000000Z ##[endgroup]\n\
2026-11-19T09:12:44.1000000Z ##[group]Run cargo test --workspace\n\
2026-11-19T09:12:44.2000000Z \u{1b}[36;1mcargo test --workspace\u{1b}[0m\n\
2026-11-19T09:12:44.3000000Z ##[endgroup]\n\
2026-11-19T09:13:01.0000000Z test boundaries::crates_depend_downwards ... ok\n\
2026-11-19T09:13:02.0000000Z test boundaries::no_web_in_accounting ... FAILED\n\
2026-11-19T09:13:02.1000000Z \n\
2026-11-19T09:13:02.2000000Z ---- boundaries::no_web_in_accounting stdout ----\n\
2026-11-19T09:13:02.3000000Z thread 'boundaries::no_web_in_accounting' panicked at tests/boundaries.rs:41:5:\n\
2026-11-19T09:13:02.4000000Z egret-accounting depends on egret-web\n\
2026-11-19T09:13:02.5000000Z test result: FAILED. 1 passed; 1 failed; 0 ignored\n\
2026-11-19T09:13:02.6000000Z error: test failed, to rerun pass `-p boundaries --test boundaries`\n\
2026-11-19T09:13:02.7000000Z ##[error]Process completed with exit code 101.\n\
2026-11-19T09:13:03.0000000Z ##[group]Run actions/cache/save@v4\n\
2026-11-19T09:13:03.1000000Z Post job cleanup.\n";

    #[test]
    fn a_log_reads_without_timestamps_and_colours() {
        let cleaned = clean(LOG);
        assert!(
            cleaned.starts_with("##[group]Run actions/checkout@v4\n##[endgroup]\n"),
            "{cleaned}"
        );
        assert!(cleaned.contains("\ncargo test --workspace\n"), "{cleaned}");
        assert!(!cleaned.contains('\u{1b}') && !cleaned.contains("2026-11-19T"));
        // A line that only looks like one keeps its start.
        assert_eq!(
            strip_timestamp("2026-11-19 is the day"),
            "2026-11-19 is the day"
        );
        assert_eq!(strip_timestamp("2026-11-19T09:12:44Z done"), "done");
        assert_eq!(strip_timestamp("2026-11-19T09:12:44.12Z"), "");
    }

    #[test]
    fn the_excerpt_is_the_failed_step_up_to_its_error() {
        let e = excerpt(&clean(LOG));
        let lines: Vec<&str> = e.lines().collect();
        assert_eq!(
            lines.first(),
            Some(&"…"),
            "the steps before it are left out"
        );
        assert_eq!(lines[1], "##[group]Run cargo test --workspace");
        assert!(e.contains("test boundaries::no_web_in_accounting ... FAILED"));
        assert!(e.contains("panicked at tests/boundaries.rs:41:5:"));
        assert_eq!(
            lines.last(),
            Some(&"##[error]Process completed with exit code 101.")
        );
        assert!(!e.contains("actions/checkout"), "{e}");
        assert!(!e.contains("Post job cleanup"), "{e}");
    }

    #[test]
    fn a_failure_far_before_the_steps_end_is_still_shown() {
        let mut log = String::from("##[group]Run cargo test --no-fail-fast\n##[endgroup]\n");
        log.push_str("test ledger::posts_balance ... FAILED\n");
        log.push_str("thread 'ledger::posts_balance' panicked at src/ledger.rs:9:1:\n");
        for n in 0..300 {
            log.push_str(&format!("test other::t{n} ... ok\n"));
        }
        log.push_str("error: 1 target failed:\n##[error]Process completed with exit code 101.\n");
        log.push_str("##[error]The operation was canceled.\n");
        let e = excerpt(&log);
        let lines: Vec<&str> = e.lines().collect();
        assert_eq!(
            lines[..4],
            [
                "##[group]Run cargo test --no-fail-fast",
                "test ledger::posts_balance ... FAILED",
                "thread 'ledger::posts_balance' panicked at src/ledger.rs:9:1:",
                "…"
            ]
        );
        assert!(
            !e.contains("test other::t0 ... ok"),
            "only the end of the step"
        );
        assert!(e.contains("test other::t299 ... ok"));
        assert!(e.ends_with(
            "##[error]Process completed with exit code 101.\n…\n##[error]The operation was \
             canceled."
        ));
        assert!(lines.len() <= BEFORE_ERROR + 8, "{}", lines.len());
    }

    #[test]
    fn a_log_without_an_error_line_gives_its_end() {
        let log: String = (0..100).map(|n| format!("line {n}\n")).collect();
        let e = excerpt(&log);
        assert!(e.starts_with("…\nline 40\n"), "{e}");
        assert!(e.ends_with("line 99"));
        assert_eq!(excerpt("one\ntwo\n"), "one\ntwo");
        assert_eq!(excerpt(""), "");
        // Long lines and long excerpts are cut, the end kept.
        let wide = format!("{}\n##[error]boom\n", "x".repeat(2 * MAX_LINE_CHARS));
        let e = excerpt(&wide);
        assert!(e.starts_with(&"x".repeat(MAX_LINE_CHARS)) && e.contains("…\n##[error]boom"));
        let long: String = (0..BEFORE_ERROR)
            .map(|_| format!("{}\n", "y".repeat(MAX_LINE_CHARS)))
            .collect();
        let e = excerpt(&format!("{long}##[error]boom\n"));
        assert!(e.chars().count() <= MAX_EXCERPT_CHARS + MAX_LINE_CHARS + 4);
        assert!(e.starts_with("…\n") && e.ends_with("##[error]boom"));
    }

    #[test]
    fn the_newest_run_of_each_workflow_and_event_counts() {
        let run = |id: u64, workflow_id: u64, event: &str, run_number: u64| Run {
            id,
            name: Some(format!("w{workflow_id}")),
            workflow_id,
            event: event.to_owned(),
            status: Some("completed".to_owned()),
            conclusion: Some("failure".to_owned()),
            run_attempt: 1,
            run_number,
            html_url: String::new(),
        };
        let kept = latest(vec![
            run(10, 1, "pull_request", 7),
            run(12, 1, "pull_request", 8),
            run(11, 1, "push", 3),
            run(13, 2, "pull_request", 1),
        ]);
        assert_eq!(
            kept.iter().map(|r| r.id).collect::<Vec<_>>(),
            [11, 12, 13],
            "run 10 was asked again as run 12"
        );
    }

    fn failed_job() -> FailedJob {
        FailedJob {
            workflow: "Boundaries, tests and build".to_owned(),
            run_id: 44_531_850_822,
            attempt: 2,
            job: "test".to_owned(),
            url: "https://github.com/example/api/actions/runs/44531850822/job/7".to_owned(),
            conclusion: "failure".to_owned(),
            steps: vec!["Run cargo test".to_owned()],
            excerpt: Some(excerpt(&clean(LOG))),
            log: Some((PathBuf::from("/w/checkouts/_thrum_ci/api-pr3-job7.log"), 16)),
            unread: None,
        }
    }

    #[test]
    fn the_brief_and_the_artifact_name_the_job_the_step_and_the_error() {
        let ci = HeadCi {
            repository: "api".to_owned(),
            github: "example/api".to_owned(),
            number: 3,
            sha: "1a2b3c4d5e6f".to_owned(),
            failed: vec![failed_job()],
            running: vec!["Deploy preview".to_owned()],
            other: vec!["Lint (cancelled)".to_owned()],
            passed: 2,
            unread: None,
        };
        let p = prompt_section(std::slice::from_ref(&ci));
        assert!(p.starts_with("\n# CI on the pull request's head\n"), "{p}");
        assert!(
            p.contains("\n## api: pull request #3 at `1a2b3c4`\n"),
            "{p}"
        );
        assert!(
            p.contains(
                "- Failed: **Boundaries, tests and build** / job `test`, step `Run cargo test` \
                 (failure; run 44531850822, attempt 2): \
                 https://github.com/example/api/actions/runs/44531850822/job/7\n  The whole log \
                 (16 lines): /w/checkouts/_thrum_ci/api-pr3-job7.log\n  Where it failed:\n\n  \
                 ```\n"
            ),
            "{p}"
        );
        assert!(p.contains("  test boundaries::no_web_in_accounting ... FAILED\n"));
        assert!(p.contains("- Did not pass: Lint (cancelled)\n- Still running: Deploy preview\n"));
        assert!(p.ends_with("- Passed: 2 other run(s).\n"), "{p}");

        let a = artifact_section(std::slice::from_ref(&ci));
        assert!(a.starts_with("\n\n## Failed CI runs\n\n"), "{a}");
        assert!(a.contains("\nexample/api#3 at `1a2b3c4`:\n\n- **Boundaries, tests and build** / job `test`, step `Run cargo test`"));
        assert!(a.contains(
            "  thread 'boundaries::no_web_in_accounting' panicked at tests/boundaries.rs:41:5:\n"
        ));
        assert!(a.contains("  ##[error]Process completed with exit code 101.\n  ```\n"));
        assert!(!a.contains("## CI not read"));
    }

    #[test]
    fn a_head_that_passed_or_was_not_read_says_so() {
        let passed = HeadCi {
            repository: "web".to_owned(),
            github: "example/web".to_owned(),
            number: 9,
            sha: "abc".to_owned(),
            passed: 3,
            ..HeadCi::default()
        };
        let none = HeadCi {
            passed: 0,
            ..passed.clone()
        };
        let unread = HeadCi {
            unread: Some("GitHub answered 403 Forbidden".to_owned()),
            ..passed.clone()
        };
        assert!(
            prompt_section(std::slice::from_ref(&passed))
                .ends_with("- No run failed on this commit (3 passed).\n")
        );
        assert!(
            prompt_section(std::slice::from_ref(&none))
                .ends_with("- GitHub Actions has no run on this commit.\n")
        );
        assert!(prompt_section(std::slice::from_ref(&unread)).contains(
            "- The runner could not read its runs: GitHub answered 403 Forbidden. Say so"
        ));
        assert_eq!(artifact_section(&[passed, none]), "");
        assert_eq!(
            artifact_section(&[unread]),
            "\n\n## CI not read\n\nThe runner could not read GitHub Actions for the pull \
             request's head, so this check says nothing of CI:\n\n- example/web#9: \
             GitHub answered 403 Forbidden.\n"
        );
        assert_eq!(prompt_section(&[]), "");
        assert_eq!(artifact_section(&[]), "");
    }

    #[test]
    fn a_fence_holds_a_log_that_has_fences() {
        assert_eq!(
            fenced("a\n```\nb", "  "),
            "  ````\n  a\n  ```\n  b\n  ````\n"
        );
        assert_eq!(fenced("a", ""), "```\na\n```\n");
    }
}
