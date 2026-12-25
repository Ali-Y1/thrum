//! A feature upkeep: the board task that keeps a project's feature files honest.
//!
//! The runner checks out the project's repositories on their default branch, runs the agent
//! beside them with the board's text (read the source for drift and uncovered surfaces, drive
//! each feature once with verify's browser), then checks what it changed itself:
//!
//! - only files under `.thrum/features/` may change; anything else blocks the run and nothing is
//!   pushed: product code is never edited;
//! - every changed feature file must hold (`feature/v1`, [`thrum_protocol::read_features`]);
//! - what changed is committed on `thrum/features-upkeep-<date>`, pushed, and a **draft** pull
//!   request opened with the runner's GitHub token; the runner never merges.
//!
//! It reports the outcome (`clean`, `changed` or `blocked`), the pull requests and the findings
//! for staff once (`POST /runner/tasks/{id}/upkeep`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent::{self, Format};
use crate::build::git;
use crate::client::{Board, LeasedTask, SecretEnv};
use crate::run::RunnerConfig;

const SUMMARY_MAX: usize = 300;
const REPORT_MAX: usize = 60_000;

#[derive(Debug, Deserialize)]
struct Repo {
    name: String,
    url: String,
    #[serde(default)]
    github: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Feature {
    repository: String,
    id: String,
    path: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    problems: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Payload {
    project: String,
    #[serde(default)]
    project_name: Option<String>,
    instructions: String,
    #[serde(default)]
    context: Value,
    repositories: Vec<Repo>,
    #[serde(default)]
    features: Vec<Feature>,
    #[serde(default)]
    max_turns: u32,
    #[serde(default)]
    timeout_seconds: u64,
}

/// What the agent answers.
#[derive(Debug, Default, Deserialize)]
struct Answered {
    outcome: String,
    summary: String,
    #[serde(default)]
    report: String,
    #[serde(default)]
    findings: Vec<Value>,
}

fn cut(text: &str, max: usize) -> String {
    let mut s: String = text.trim().chars().take(max).collect();
    if text.trim().chars().count() > max {
        s.pop();
        s.push('…');
    }
    s
}

fn prompt(p: &Payload, checkouts: &[(String, PathBuf)], out: &Path, secrets: &[&str]) -> String {
    let mut s = format!(
        "{}\n\n# The project\n\n{}{}\n\n",
        p.instructions.trim(),
        p.project,
        p.project_name
            .as_deref()
            .map(|n| format!(" ({n})"))
            .unwrap_or_default()
    );
    for (label, key) in [
        ("What this org knows", "org"),
        ("What this project knows", "project"),
    ] {
        if let Some(text) = p.context.get(key).and_then(Value::as_str) {
            s.push_str(&format!("# {label}\n\n{}\n\n", text.trim()));
        }
    }
    s.push_str("# The repositories\n\n");
    for (name, dir) in checkouts {
        s.push_str(&format!("- {name}, checked out at {}\n", dir.display()));
    }
    s.push_str("\n# The feature files as the board last read them\n\n");
    if p.features.is_empty() {
        s.push_str("None yet: every user-facing surface you find is uncovered.\n");
    }
    for f in &p.features {
        let title = f.title.as_deref().unwrap_or("(its file has problems)");
        s.push_str(&format!(
            "- {}: `{}` {title} (`{}`)",
            f.repository, f.id, f.path
        ));
        if !f.problems.is_empty() {
            s.push_str(&format!("; problems: {}", f.problems.join("; ")));
        }
        s.push('\n');
    }
    if !secrets.is_empty() {
        s.push_str(&format!(
            "\n# Your secrets\n\nTo sign in, read each value with `printenv NAME` alone, as its \
             own command, and type it: {}.\n",
            secrets.join(", ")
        ));
    }
    s.push_str(&format!(
        "\n# Your answer\n\nSave any screenshot into {}. Then reply with exactly one JSON \
         object and nothing else:\n\n{{\"outcome\": \"clean\" | \"changed\" | \"blocked\", \
         \"summary\": \"one line\", \"report\": \"Markdown: what you read, drove and changed, \
         and why\", \"findings\": [{{\"feature\": \"its ID, when it concerns one\", \
         \"repository\": \"…\", \"text\": \"the regression or the uncovered surface\", \
         \"source\": \"the source path it rests on\"}}]}}\n\nWrite in English.",
        out.display()
    ));
    s
}

fn claude_args(
    leased: &LeasedTask,
    mcp: &Path,
    dirs: &[&Path],
    max_turns: u32,
    secrets: &[&str],
) -> Vec<String> {
    let task = &leased.task;
    let mut args: Vec<String> = vec![
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        mcp.display().to_string(),
        "--setting-sources".to_owned(),
        "project".to_owned(),
        "--disable-slash-commands".to_owned(),
        "--model".to_owned(),
        task.model.clone(),
        "--effort".to_owned(),
        task.effort.clone(),
        "--output-format".to_owned(),
        "json".to_owned(),
        "--max-turns".to_owned(),
        max_turns.max(1).to_string(),
        "--tools".to_owned(),
        "Read,Glob,Grep,Edit,Write,Bash".to_owned(),
    ];
    let budget = u64::try_from(task.max_usd_micros.max(0)).unwrap_or(0);
    if budget > 0 {
        args.extend(["--max-budget-usd".to_owned(), crate::chat::dollars(budget)]);
    }
    for d in dirs {
        args.extend(["--add-dir".to_owned(), d.display().to_string()]);
    }
    // Edits only under each repository's features; the runner checks it afterwards too.
    let mut allowed: Vec<String> = Vec::new();
    for d in dirs {
        let features = d.join(thrum_protocol::FEATURES_DIR);
        // An absolute path is `//path` in a permission rule.
        allowed.push(format!("Edit(/{}/**)", features.display()));
        allowed.push(format!("Write(/{}/**)", features.display()));
    }
    allowed.extend(
        leased
            .connections
            .tools
            .iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| t.starts_with("mcp__")),
    );
    allowed.extend(secrets.iter().map(|n| format!("Bash(printenv {n})")));
    args.push("--allowedTools".to_owned());
    args.extend(allowed);
    args
}

/// The paths a checkout's working tree changed, from its root: tracked files changed or
/// removed, and new files.
async fn changed(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for args in [
        &["diff", "--name-only", "HEAD"][..],
        &["ls-files", "--others", "--exclude-standard"][..],
    ] {
        if let Ok(listed) = git(dir, args).await {
            out.extend(
                listed
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned),
            );
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The problems of the feature files `paths` touches in `dir`, as `path:line: message`.
async fn feature_problems(dir: &Path, paths: &[String]) -> Vec<String> {
    let mut files = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(dir.join(thrum_protocol::FEATURES_DIR)).await {
        while let Ok(Some(e)) = entries.next_entry().await {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Ok(text) = tokio::fs::read_to_string(e.path()).await {
                files.push((name, text));
            }
        }
    }
    let set = thrum_protocol::read_features(&files);
    let prefix = format!("{}/", thrum_protocol::FEATURES_DIR);
    let mut out = Vec::new();
    for p in paths {
        let Some(name) = p.strip_prefix(&prefix) else {
            continue;
        };
        if name == thrum_protocol::FEATURES_INDEX {
            out.extend(set.index_problems.iter().map(|x| x.in_file(p)));
        } else if let Some(f) = set.features.iter().find(|f| f.file == name) {
            out.extend(f.problems.iter().map(|x| x.in_file(p)));
        }
    }
    out
}

/// The branch an upkeep pushes, by today's date.
pub fn branch_name(date: chrono::NaiveDate) -> String {
    format!("thrum/features-upkeep-{}", date.format("%Y-%m-%d"))
}

/// Commit what changed in `dir` on `branch`, push it, and open a draft pull request of `github`
/// with the runner's token: its address.
async fn publish(
    cfg: &RunnerConfig,
    dir: &Path,
    github: Option<&str>,
    branch: &str,
    summary: &str,
) -> Result<String, String> {
    let e = |e: anyhow::Error| format!("{e:#}");
    let base = git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .map_err(e)?;
    git(dir, &["checkout", "--quiet", "-B", branch])
        .await
        .map_err(e)?;
    git(dir, &["add", "-A", "--", thrum_protocol::FEATURES_DIR])
        .await
        .map_err(e)?;
    git(
        dir,
        &[
            "-c",
            "user.name=thrum",
            "-c",
            "user.email=thrum@invalid",
            "commit",
            "--quiet",
            "-m",
            "docs(features): keep the feature files up to date",
            "-m",
            &format!("The board's feature upkeep: {summary}"),
        ],
    )
    .await
    .map_err(e)?;
    let refspec = format!("HEAD:refs/heads/{branch}");
    git(
        dir,
        &["push", "--quiet", "--force-with-lease", "origin", &refspec],
    )
    .await
    .map_err(e)?;
    let (Some(github), Some(token)) = (github, cfg.github_token.as_deref()) else {
        return Err(format!(
            "pushed {branch}, but opened no pull request: {}",
            if github.is_none() {
                "the repository has no GitHub name"
            } else {
                "the runner has no GitHub token"
            }
        ));
    };
    let body = format!(
        "The board's feature upkeep found the feature files out of date and corrected them. \
        Review and merge as any change; it was not merged.\n\n{summary}"
    );
    crate::build::open_draft_pull_request(
        cfg,
        github,
        token,
        branch,
        &base,
        "docs(features): keep the feature files up to date",
        &body,
    )
    .await
    .map_err(e)
}

/// Run the upkeep task: why it failed, if it did, and what it cost.
pub(crate) async fn run(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
) -> (Option<String>, u64) {
    let task = &leased.task;
    let payload: Payload = match serde_json::from_value(task.payload.clone()) {
        Ok(p) => p,
        Err(e) => return (Some(format!("the upkeep's payload does not read: {e}")), 0),
    };
    let dir = match std::path::absolute(&cfg.work_dir) {
        Ok(work) => work.join(format!("upkeep-{}", task.id)),
        Err(e) => return (Some(format!("no work directory: {e}")), 0),
    };
    let result = work(cfg, board, leased, &payload, &dir).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    let secrets = everything(leased);
    (result.0.map(|e| secrets.redact(&e)), result.1)
}

fn everything(leased: &LeasedTask) -> SecretEnv {
    let mut all = leased.env.0.clone();
    all.extend(leased.connections.env.0.clone());
    SecretEnv(all)
}

async fn work(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
    payload: &Payload,
    dir: &Path,
) -> (Option<String>, u64) {
    let out = dir.join("out");
    let checkout_dir = dir.join("checkouts");
    for d in [&out, &checkout_dir] {
        if let Err(e) = tokio::fs::create_dir_all(d).await {
            return (
                Some(format!("could not make the upkeep's directory: {e}")),
                0,
            );
        }
    }
    let mut checkouts: Vec<(String, PathBuf)> = Vec::new();
    for r in &payload.repositories {
        let target = checkout_dir.join(&r.name);
        if let Err(e) = crate::run::clone_default(&r.url, &target).await {
            return (Some(format!("could not check out {}: {e:#}", r.name)), 0);
        }
        checkouts.push((r.name.clone(), target));
    }
    let config = match leased.connections.config(None, &out) {
        Ok(c) => c,
        Err(e) => return (Some(e), 0),
    };
    let mcp = crate::chat::mcp_path(dir);
    if let Err(e) = crate::chat::write_private(&mcp, &config.to_string()).await {
        return (
            Some(format!("could not write the upkeep's servers: {e}")),
            0,
        );
    }
    let names: Vec<&str> = leased.env.0.keys().map(String::as_str).collect();
    let mut text = prompt(payload, &checkouts, &out, &names);
    if !leased.connections.is_empty() {
        text.push_str(&leased.connections.prompt(Some(&out)));
    }
    let dirs: Vec<&Path> = checkouts.iter().map(|(_, p)| p.as_path()).collect();
    let args = match cfg.agent.format {
        Format::Claude => claude_args(leased, &mcp, &dirs, payload.max_turns, &names),
        Format::Plain => Vec::new(),
    };
    let mut env: Vec<(String, String)> = leased
        .env
        .0
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    env.push(("THRUM_OUT_DIR".to_owned(), out.display().to_string()));
    env.push((
        "THRUM_WORKDIR".to_owned(),
        checkout_dir.display().to_string(),
    ));
    let timeout = Duration::from_secs(if payload.timeout_seconds > 0 {
        payload.timeout_seconds
    } else {
        cfg.task_seconds
    });
    let finished = agent::execute(
        &cfg.agent,
        agent::Run {
            prompt: &text,
            env,
            cwd: &checkout_dir,
            timeout,
            args,
            isolated: true,
        },
    )
    .await;
    let _ = tokio::fs::remove_file(&mcp).await;
    let (answer, cost) = match finished {
        Err(e) => (Err(e.reason), 0),
        Ok(f) => match cfg.agent.format {
            Format::Claude => {
                match agent::parse_claude_reply(&f.stdout, Some(&leased.task.model)) {
                    Some(r) => (r.text, r.usd_micros),
                    None => (Err(f.failure()), 0),
                }
            }
            Format::Plain if f.status.success() => (Ok(f.stdout), 0),
            Format::Plain => (Err(f.failure()), 0),
        },
    };
    if let Err(e) = &answer {
        crate::run::note_trouble(cfg, e, &everything(leased)).await;
    }
    let answered: Answered = match answer.and_then(|t| {
        let t = t.trim();
        let start = t
            .find('{')
            .ok_or("the upkeep's answer holds no JSON object")?;
        let end = t
            .rfind('}')
            .ok_or("the upkeep's answer holds no JSON object")?;
        serde_json::from_str(&t[start..=end]).map_err(|e| format!("its answer does not read: {e}"))
    }) {
        Ok(a) => a,
        Err(e) => return (Some(e), cost),
    };
    let (outcome, report, pulls, said) = settle(cfg, payload, &checkouts, &answered).await;
    let mut body = json!({
        "outcome": outcome,
        "summary": cut(&answered.summary, SUMMARY_MAX),
        "report": cut(&format!("{}{report}", answered.report.trim()), REPORT_MAX),
        "pull_requests": pulls,
        "findings": answered.findings.iter().filter(|f| f.get("text").and_then(Value::as_str).is_some_and(|t| !t.trim().is_empty())).take(100).collect::<Vec<_>>(),
    });
    if body["summary"].as_str().is_some_and(str::is_empty) {
        body["summary"] = json!(said);
    }
    everything(leased).redact_json(&mut body);
    match board.task_upkeep(leased, &body).await {
        Ok(_) => (None, cost),
        Err(e) => (
            Some(format!("the board refused the upkeep's report: {e}")),
            cost,
        ),
    }
}

/// What the run comes to once the runner checked its changes: the outcome, what the report
/// adds, the pull requests opened, and a one-line summary.
async fn settle(
    cfg: &RunnerConfig,
    payload: &Payload,
    checkouts: &[(String, PathBuf)],
    answered: &Answered,
) -> (String, String, Vec<Value>, String) {
    let prefix = format!("{}/", thrum_protocol::FEATURES_DIR);
    let mut notes = Vec::new();
    let mut blocked = answered.outcome == "blocked";
    let mut to_publish = Vec::new();
    for (name, dir) in checkouts {
        let paths = changed(dir).await;
        if paths.is_empty() {
            continue;
        }
        let outside: Vec<&String> = paths.iter().filter(|p| !p.starts_with(&prefix)).collect();
        if !outside.is_empty() {
            blocked = true;
            notes.push(format!(
                "{name}: changed files outside {}: {}; nothing was pushed (product code is \
                 never edited)",
                thrum_protocol::FEATURES_DIR,
                outside
                    .iter()
                    .map(|p| p.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        }
        let problems = feature_problems(dir, &paths).await;
        if !problems.is_empty() {
            blocked = true;
            notes.push(format!(
                "{name}: the changed feature files do not hold, so nothing was pushed: {}",
                problems.join("; ")
            ));
            continue;
        }
        to_publish.push((name.clone(), dir.clone()));
    }
    let mut pulls = Vec::new();
    if !blocked {
        let branch = branch_name(chrono::Utc::now().date_naive());
        for (name, dir) in &to_publish {
            let github = payload
                .repositories
                .iter()
                .find(|r| &r.name == name)
                .and_then(|r| r.github.as_deref());
            match publish(cfg, dir, github, &branch, answered.summary.trim()).await {
                Ok(url) => pulls.push(json!({ "repository": name, "url": url, "branch": branch })),
                Err(e) => {
                    blocked = true;
                    notes.push(format!("{name}: {e}"));
                }
            }
        }
    }
    let outcome = if blocked && pulls.is_empty() {
        "blocked"
    } else if !pulls.is_empty() {
        "changed"
    } else {
        if answered.outcome == "changed" {
            notes.push("the agent said changed, but no feature file changed".to_owned());
        }
        "clean"
    };
    let report = if notes.is_empty() {
        String::new()
    } else {
        format!("\n\n## From the runner\n\n- {}\n", notes.join("\n- "))
    };
    let said = notes
        .first()
        .cloned()
        .unwrap_or_else(|| format!("The upkeep ended {outcome}."));
    (outcome.to_owned(), report, pulls, cut(&said, SUMMARY_MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branch_is_named_by_the_day() {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 11, 20).unwrap();
        assert_eq!(branch_name(day), "thrum/features-upkeep-2026-11-20");
        assert_eq!(cut("  abc  ", 2), "a…");
    }
}
