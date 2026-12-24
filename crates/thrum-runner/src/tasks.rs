//! Board tasks: work the board hands this runner that belongs to no item. A
//! `routine` runs one of the org's routines ([`crate::routine`]); a `feature_survey`
//! maps a project's app ([`crate::survey`]). A `related_judge` judges which candidates of each item are related:
//! Claude Code reads [`CHUNK`] items at a time in an empty directory, with no tools and one
//! turn, answers JSON, and the runner sends each part's verdicts as it goes, so the board's
//! progress moves and a failure keeps what was judged. A part whose answer is not the asked
//! JSON is asked once more; one that fails twice is skipped. The task ends with its cost, or
//! with why it failed when no part was judged.

use std::fmt::Write as _;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::{self, Format};
use crate::client::{Board, LeasedTask};
use crate::run::{Outcome, RunnerConfig};

/// The items one agent run judges: enough to make few runs, few enough to keep each prompt
/// small (an item and its candidates hold at most ~16 × 1,200 characters).
pub const CHUNK: usize = 5;

/// Do the leased task and end it.
pub(crate) async fn answer(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
) -> anyhow::Result<Outcome> {
    let task = &leased.task;
    let (error, cost) = match task.kind.as_str() {
        "related_judge" => judge(cfg, board, leased).await,
        "routine" if cfg.routines => crate::routine::run(cfg, board, leased).await,
        "connection_check" if cfg.mcp_commands => check(cfg, board, leased).await,
        "feature_survey" => crate::survey::run(cfg, board, leased).await,
        "feature_upkeep" => crate::upkeep::run(cfg, board, leased).await,
        other => (
            Some(format!("this runner does not know tasks of kind {other}")),
            0,
        ),
    };
    if let Some(e) = &error {
        tracing::warn!(task = %task.id, error = %e, "the task failed");
    }
    board.task_finish(leased, error.as_deref(), cost).await?;
    Ok(Outcome::Task {
        task: task.id,
        error: error.is_some(),
    })
}

/// Ask the connection the task names for its tools and send them: why it failed,
/// if it did; a check costs nothing.
async fn check(cfg: &RunnerConfig, board: &Board, leased: &LeasedTask) -> (Option<String>, u64) {
    let Some((name, server)) = leased.connections.servers.iter().next() else {
        return (Some("the lease brought no connection".to_owned()), 0);
    };
    let timeout = Duration::from_secs(cfg.task_seconds.min(60));
    // A check attaches no file: a `${THRUM_OUT_DIR}` gets a directory of its own, removed after.
    let dir = match std::path::absolute(&cfg.work_dir) {
        Ok(work) => work.join(format!("check-{}", leased.task.id)),
        Err(e) => return (Some(format!("no work directory: {e}")), 0),
    };
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return (
            Some(format!("could not make the check's directory: {e}")),
            0,
        );
    }
    let listed =
        crate::connections::list_tools(server, &leased.connections.env, &dir, timeout).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    match listed {
        Err(e) => (Some(leased.connections.env.redact(&e)), 0),
        Ok(tools) => match board.task_catalog(leased, &tools).await {
            Ok(()) => {
                tracing::info!(connection = %name, tools = tools.len(), "checked a connection");
                (None, 0)
            }
            Err(e) => (Some(format!("the board refused the catalog: {e}")), 0),
        },
    }
}

/// Judge the task's items a [`CHUNK`] at a time: why it failed, if it did, and what it cost.
async fn judge(cfg: &RunnerConfig, board: &Board, leased: &LeasedTask) -> (Option<String>, u64) {
    let task = &leased.task;
    let instructions = task.payload["instructions"].as_str().unwrap_or_default();
    let items: Vec<Value> = task.payload["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return (None, 0);
    }
    let dir = match std::path::absolute(&cfg.work_dir) {
        Ok(work) => work.join(format!("task-{}", task.id)),
        Err(e) => return (Some(format!("no work directory: {e}")), 0),
    };
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return (Some(format!("could not make the task's directory: {e}")), 0);
    }
    let chunks: Vec<&[Value]> = items.chunks(CHUNK).collect();
    // The task's budget, shared by its runs.
    let budget = u64::try_from(task.max_usd_micros.max(0)).unwrap_or(0)
        / u64::try_from(chunks.len()).unwrap_or(1).max(1);
    let mut cost = 0;
    let mut failed = None;
    let mut judged = 0;
    let mut skipped = 0;
    let mut last = None;
    for chunk in chunks {
        let asked = prompt(instructions, chunk);
        // A run that answers no usable JSON is asked once more, insisting; a part that fails
        // twice is skipped, and the rest of the task goes on.
        let mut answer = Err(String::new());
        for attempt in 0..2 {
            let p = if attempt == 0 {
                asked.clone()
            } else {
                format!("{asked}\n{AGAIN}")
            };
            let (text, spent) = run_once(cfg, leased, &dir, &p, budget).await;
            if let Err(e) = &text {
                crate::run::note_trouble(cfg, e, &leased.connections.env).await;
            }
            cost += spent;
            answer = text.and_then(|t| {
                verdicts(&t).map_err(|e| {
                    tracing::warn!(task = %task.id, attempt, answer = %clip(&t, 300), "{e}");
                    e
                })
            });
            if answer.is_ok() {
                break;
            }
        }
        let verdicts = match answer {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(task = %task.id, error = %e, "a part of the task was skipped");
                skipped += 1;
                last = Some(e);
                continue;
            }
        };
        if let Err(e) = board.task_verdicts(leased, &verdicts).await {
            failed = Some(format!("the board refused the verdicts: {e}"));
            break;
        }
        judged += 1;
    }
    // Some parts judged: the task did its work, the board scores on what it has. None: it failed.
    if failed.is_none() && judged == 0 {
        failed = Some(last.unwrap_or_else(|| "nothing was judged".to_owned()));
    } else if skipped > 0 {
        tracing::info!(task = %task.id, judged, skipped, "the task ended with parts skipped");
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    (failed, cost)
}

/// What a second run of a part is told after an answer that was not the asked JSON.
const AGAIN: &str = "Your last answer was not the asked JSON. Answer with the JSON object only, \
nothing before or after it.";

/// One agent run of a part: its text, or why it failed, and what it cost.
async fn run_once(
    cfg: &RunnerConfig,
    leased: &LeasedTask,
    dir: &std::path::Path,
    prompt: &str,
    budget: u64,
) -> (Result<String, String>, u64) {
    let task = &leased.task;
    let timeout = Duration::from_secs(cfg.task_seconds);
    one_turn(
        cfg,
        dir,
        prompt,
        (&task.model, &task.effort),
        budget,
        timeout,
    )
    .await
}

/// One turn of the agent with no tools in `dir`, at `thinking` (model, effort) and within
/// `budget` micro-dollars (none when 0): its text, or why it failed, and what it cost. A task's
/// judge runs so, and the review eval's.
pub(crate) async fn one_turn(
    cfg: &RunnerConfig,
    dir: &std::path::Path,
    prompt: &str,
    thinking: (&str, &str),
    budget: u64,
    timeout: Duration,
) -> (Result<String, String>, u64) {
    let (model, effort) = thinking;
    let args = match cfg.agent.format {
        Format::Claude => claude_args(model, effort, budget),
        Format::Plain => Vec::new(),
    };
    let finished = agent::execute(
        &cfg.agent,
        agent::Run {
            prompt,
            env: Vec::new(),
            cwd: dir,
            timeout,
            args,
            isolated: true,
        },
    )
    .await;
    match finished {
        Err(e) => (Err(e.reason), 0),
        Ok(f) => match cfg.agent.format {
            Format::Claude => match agent::parse_claude_reply(&f.stdout, Some(model)) {
                Some(r) if f.status.success() => (r.text, r.usd_micros),
                Some(r) => (Err(f.failure()), r.usd_micros),
                None if !f.status.success() => (Err(f.failure()), 0),
                None => (
                    Err("Claude Code's output is not its JSON result".to_owned()),
                    0,
                ),
            },
            Format::Plain if !f.status.success() => (Err(f.failure()), 0),
            Format::Plain => (Ok(f.stdout), 0),
        },
    }
}

/// At most `n` characters of `text`, on one line, for a log.
fn clip(text: &str, n: usize) -> String {
    text.chars().take(n).collect::<String>().replace('\n', " ")
}

/// The prompt of one run: the board's instructions, what to answer, and the items.
fn prompt(instructions: &str, items: &[Value]) -> String {
    let mut p = String::new();
    let _ = writeln!(p, "{instructions}\n");
    let _ = writeln!(
        p,
        "Below are {} items, each with its candidates. Judge every item. Answer with one JSON \
         object and nothing else: {{\"verdicts\": [{{\"item\": the item's key, \"related\": \
         [the keys of its related candidates, none when none is]}}]}}, one entry per item.\n",
        items.len()
    );
    let _ = writeln!(p, "{}", Value::Array(items.to_vec()));
    p
}

/// The verdicts of an answer: the first JSON object in it (a fence or a line around it is
/// left out), whose `verdicts` is a list.
fn verdicts(text: &str) -> Result<Value, String> {
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err("the judge answered no JSON".to_owned());
    };
    let value: Value = serde_json::from_str(text.get(start..=end).unwrap_or_default())
        .map_err(|e| format!("the judge's answer is not the asked JSON: {e}"))?;
    match value.get("verdicts") {
        Some(Value::Array(list)) => Ok(json!(list)),
        _ => Err("the judge's answer has no list of verdicts".to_owned()),
    }
}

/// Claude Code's options for a judge's run: none of the device's MCP servers or the runner
/// user's settings and skills, the task's model and effort, its share of the budget, one turn
/// and no tools: it reads the prompt and answers.
fn claude_args(model: &str, effort: &str, budget_micros: u64) -> Vec<String> {
    let mut args: Vec<String> = [
        "--strict-mcp-config",
        "--setting-sources",
        "project",
        "--disable-slash-commands",
        "--model",
        model,
        "--effort",
        effort,
        "--max-turns",
        "1",
        "--tools",
        "",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    if budget_micros > 0 {
        args.extend([
            "--max-budget-usd".to_owned(),
            crate::chat::dollars(budget_micros),
        ]);
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_reads_as_verdicts() {
        let fenced =
            "```json\n{\"verdicts\": [{\"item\": \"AC-1\", \"related\": [\"AC-2\"]}]}\n```";
        assert_eq!(
            verdicts(fenced).unwrap(),
            json!([{ "item": "AC-1", "related": ["AC-2"] }])
        );
        assert!(verdicts("none").is_err());
        assert!(verdicts("{\"related\": []}").is_err());
    }

    #[test]
    fn a_judge_runs_alone_with_no_tools() {
        let args = claude_args("claude-sonnet-5-5", "low", 400_000);
        let joined = args.join(" ");
        assert!(joined.contains("--model claude-sonnet-5-5 --effort low"));
        assert!(joined.contains("--max-turns 1 --tools "));
        assert!(joined.ends_with("--max-budget-usd 0.4"));
        assert!(args.contains(&"--strict-mcp-config".to_owned()));
        assert!(!joined.contains("dangerously"));
        let p = prompt("Judge.", &[json!({ "key": "AC-1", "candidates": [] })]);
        assert!(p.starts_with("Judge.\n"));
        assert!(p.contains("Below are 1 items"));
        assert!(p.contains("\"key\":\"AC-1\""));
    }
}
