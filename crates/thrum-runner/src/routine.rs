//! A routine's run: a board task whose agent checks outside systems through the
//! MCP servers its routine names, and answers a report and its findings.
//!
//! - **Its connections only**. Claude Code runs in an empty directory with none of
//!   the device's MCP servers or the runner user's settings and skills, no built-in tool, and
//!   the run's own MCP config: the connections the lease brought, with their secrets put into
//!   their `${NAME}`s. The config is owner-only, beside the directory, and removed when the run
//!   ends.
//! - **One JSON answer**: `{ summary, report, findings: [{ title, body, severity, same_as? }] }`.
//!   An answer that is not one is asked for once more in the same session, in one turn.
//! - **Nothing leaves with a secret in it**: the report and the findings are redacted with the
//!   delivered values before the board gets them.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::agent::{self, Format};
use crate::client::{Board, LeasedTask, SecretEnv};
use crate::connections::Connections;
use crate::run::RunnerConfig;

/// What the board answers in a report, at most (the board refuses more).
const MAX_FINDINGS: usize = 20;
const TITLE_MAX: usize = 200;
const BODY_MAX: usize = 8_000;
const SUMMARY_MAX: usize = 300;
const REPORT_MAX: usize = 60_000;

/// docs/api.md "Routines": what the run's payload holds. Read leniently.
#[derive(Debug, Deserialize)]
struct Payload {
    #[serde(default)]
    routine: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    max_turns: u32,
    #[serde(default)]
    timeout_seconds: u64,
    #[serde(default)]
    known: Vec<Value>,
}

/// Run the routine and send its report: why it failed, if it did, and what it cost.
pub(crate) async fn run(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
) -> (Option<String>, u64) {
    let task = &leased.task;
    let payload: Payload = match serde_json::from_value(task.payload.clone()) {
        Ok(p) => p,
        Err(e) => return (Some(format!("the routine's payload does not read: {e}")), 0),
    };
    let dir = match std::path::absolute(&cfg.work_dir) {
        Ok(work) => work.join(format!("routine-{}", task.id)),
        Err(e) => return (Some(format!("no work directory: {e}")), 0),
    };
    let config = match mcp_config(&leased.connections, &dir) {
        Ok(c) => c,
        Err(e) => return (Some(e), 0),
    };
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return (Some(format!("could not make the run's directory: {e}")), 0);
    }
    let mcp = crate::chat::mcp_path(&dir);
    let (failed, cost) = match crate::chat::write_private(&mcp, &config.to_string()).await {
        Err(e) => (
            Some(format!("could not write the routine's servers: {e}")),
            0,
        ),
        Ok(()) => answer(cfg, board, leased, &payload, &dir, &mcp).await,
    };
    let _ = tokio::fs::remove_file(&mcp).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    (failed, cost)
}

async fn answer(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
    payload: &Payload,
    dir: &Path,
    mcp: &Path,
) -> (Option<String>, u64) {
    let task = &leased.task;
    let budget = u64::try_from(task.max_usd_micros.max(0)).unwrap_or(0);
    let timeout = Duration::from_secs(if payload.timeout_seconds > 0 {
        payload.timeout_seconds
    } else {
        cfg.task_seconds
    });
    let session = Uuid::new_v4().to_string();
    let first = Turn {
        prompt: format!("{}{}", prompt(payload), leased.connections.prompt(None)),
        max_turns: payload.max_turns.max(1),
        budget,
        start: Start::Fresh(&session),
    };
    let (text, mut cost, session) = run_once(cfg, leased, dir, mcp, &first, timeout).await;
    if let Err(e) = &text {
        crate::run::note_trouble(cfg, e, &leased.connections.env).await;
    }
    let mut parsed = text.and_then(|t| parse(&t));
    // Asked once more, in the same session, for the JSON only.
    if let (Err(why), Some(session)) = (&parsed, &session) {
        tracing::warn!(task = %task.id, error = %why, "the routine's answer is not its JSON");
        let left = budget.saturating_sub(cost);
        if budget == 0 || left > 0 {
            let again = Turn {
                prompt: AGAIN.to_owned(),
                max_turns: 1,
                budget: left,
                start: Start::Resume(session),
            };
            let (text, spent, _) = run_once(cfg, leased, dir, mcp, &again, timeout).await;
            if let Err(e) = &text {
                crate::run::note_trouble(cfg, e, &leased.connections.env).await;
            }
            cost += spent;
            parsed = text.and_then(|t| parse(&t));
        }
    }
    let report = match parsed {
        Ok(r) => redacted(&leased.connections.env, r),
        Err(e) => return (Some(e), cost),
    };
    match board.task_report(leased, &report).await {
        Ok(proposed) => {
            tracing::info!(task = %task.id, routine = %payload.routine, proposed, "the routine reported");
            (None, cost)
        }
        Err(e) => (Some(format!("the board refused the report: {e}")), cost),
    }
}

/// What a second run is told after an answer that was not the asked JSON.
const AGAIN: &str = "Your last answer was not the asked JSON object. Answer now with the JSON \
object only (summary, report, findings), nothing before or after it, from what you found.";

enum Start<'a> {
    Fresh(&'a str),
    Resume(&'a str),
}

struct Turn<'a> {
    prompt: String,
    max_turns: u32,
    budget: u64,
    start: Start<'a>,
}

/// One agent run: its text or why it failed, what it cost, and its session.
async fn run_once(
    cfg: &RunnerConfig,
    leased: &LeasedTask,
    dir: &Path,
    mcp: &Path,
    turn: &Turn<'_>,
    timeout: Duration,
) -> (Result<String, String>, u64, Option<String>) {
    let task = &leased.task;
    let args = match cfg.agent.format {
        Format::Claude => claude_args(
            &task.model,
            &task.effort,
            &leased.connections.tools,
            mcp,
            turn,
        ),
        Format::Plain => Vec::new(),
    };
    let finished = agent::execute(
        &cfg.agent,
        agent::Run {
            prompt: &turn.prompt,
            env: Vec::new(),
            cwd: dir,
            timeout,
            args,
            isolated: true,
        },
    )
    .await;
    let f = match finished {
        Ok(f) => f,
        Err(e) => return (Err(e.reason), 0, None),
    };
    match cfg.agent.format {
        // A run stopped at its budget or step limit still reports its cost.
        Format::Claude => match agent::parse_claude_reply(&f.stdout, Some(&task.model)) {
            Some(r) => (
                if f.status.success() || r.text.is_err() {
                    r.text
                } else {
                    Err(f.failure())
                },
                r.usd_micros,
                r.session,
            ),
            None if !f.status.success() => (Err(f.failure()), 0, None),
            None => (
                Err("Claude Code's output is not its JSON result".to_owned()),
                0,
                None,
            ),
        },
        Format::Plain if !f.status.success() => (Err(f.failure()), 0, None),
        Format::Plain => (Ok(f.stdout), 0, None),
    }
}

/// Claude Code's options for a routine's run: only its own MCP servers (none of the device's),
/// none of the runner user's settings and skills, no built-in tool, exactly its tools, its
/// model, effort, budget (none when 0) and turn limit, and its session. Never a flag that skips
/// permissions: a tool it does not list is refused.
fn claude_args(
    model: &str,
    effort: &str,
    tools: &[String],
    mcp: &Path,
    turn: &Turn<'_>,
) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "--strict-mcp-config".to_owned(),
        "--mcp-config".to_owned(),
        mcp.display().to_string(),
        "--setting-sources".to_owned(),
        "project".to_owned(),
        "--disable-slash-commands".to_owned(),
        "--model".to_owned(),
        model.to_owned(),
        "--effort".to_owned(),
        effort.to_owned(),
    ];
    if turn.budget > 0 {
        args.extend([
            "--max-budget-usd".to_owned(),
            crate::chat::dollars(turn.budget),
        ]);
    }
    args.extend(["--max-turns".to_owned(), turn.max_turns.to_string()]);
    match turn.start {
        Start::Fresh(id) => args.extend(["--session-id".to_owned(), id.to_owned()]),
        Start::Resume(id) => args.extend(["--resume".to_owned(), id.to_owned()]),
    }
    args.extend(["--tools".to_owned(), String::new()]);
    // Only its connections' tools, as the lease names them.
    let tools: Vec<String> = tools
        .iter()
        .map(|t| t.trim().to_owned())
        .filter(|t| t.starts_with("mcp__"))
        .collect();
    if !tools.is_empty() {
        args.push("--allowedTools".to_owned());
        args.extend(tools);
    }
    args
}

/// The run's MCP config: the connections the lease brought, every `${NAME}` filled; a
/// routine attaches no file, so `${THRUM_OUT_DIR}` is its own directory, removed with it.
fn mcp_config(connections: &Connections, dir: &Path) -> Result<Value, String> {
    if connections.is_empty() {
        return Err("the lease brought no connection".to_owned());
    }
    connections.config(None, dir)
}

/// The prompt: the routine's instructions, what it found before, and the answer it ends with.
fn prompt(payload: &Payload) -> String {
    let mut p = String::new();
    let _ = writeln!(
        p,
        "You run the routine \"{}\" ({}) for the board: a check that is not an item. Use the \
         tools you have (the routine's connections) to look, then report. Change nothing in \
         the systems you read, even when a tool would let you.\n",
        payload.title, payload.routine
    );
    let _ = writeln!(p, "## What to check\n\n{}\n", payload.instructions.trim());
    let _ = writeln!(p, "## What it found before\n");
    if payload.known.is_empty() {
        let _ = writeln!(p, "Nothing in the last 30 days.\n");
    } else {
        let _ = writeln!(
            p,
            "These findings are known (proposed to staff, filed as an item, added to one, or \
             dismissed as not a problem). When you see one of them again, report it with its id \
             in `same_as` instead of as a new finding; do not report a dismissed one as new.\n"
        );
        for k in &payload.known {
            let item = match k["item"]["key"].as_str() {
                Some(key) => format!(
                    ", item {key} ({})",
                    k["item"]["state"].as_str().unwrap_or("?")
                ),
                None => String::new(),
            };
            let _ = writeln!(
                p,
                "- {} [{}, {}, seen {} times{item}]: {}",
                k["id"].as_str().unwrap_or_default(),
                k["severity"].as_str().unwrap_or_default(),
                k["status"].as_str().unwrap_or_default(),
                k["seen"].as_i64().unwrap_or(1),
                k["title"].as_str().unwrap_or_default(),
            );
        }
        p.push('\n');
    }
    let _ = writeln!(
        p,
        "## Your answer\n\nEnd with one JSON object and nothing after it: {{\"summary\": one \
         line, at most {SUMMARY_MAX} characters, \"report\": what you checked and saw, in \
         Markdown, \"findings\": [{{\"title\": at most {TITLE_MAX} characters, \"body\": what \
         is wrong, the evidence (counts, times, ids, a short excerpt) and where to look, at \
         most {BODY_MAX} characters, \"severity\": \"info\", \"low\", \"medium\", \"high\" or \
         \"critical\", \"same_as\": a known finding's id when it is that one again}}]}}. At \
         most {MAX_FINDINGS} findings, one per problem; none when nothing is wrong. Never put \
         a token, a password or a personal detail in it."
    );
    p
}

/// The report of an answer: the last JSON object in it (a fence or text around it is left out)
/// with a `summary`, cut to what the board takes.
fn parse(text: &str) -> Result<Value, String> {
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err("the routine answered no JSON".to_owned());
    };
    let value: Value = serde_json::from_str(text.get(start..=end).unwrap_or_default())
        .map_err(|e| format!("the routine's answer is not the asked JSON: {e}"))?;
    let summary = value["summary"].as_str().map(str::trim).unwrap_or_default();
    if summary.is_empty() {
        return Err("the routine's answer has no summary".to_owned());
    }
    let findings: Vec<Value> = value["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f["title"].as_str().is_some_and(|t| !t.trim().is_empty()))
        .take(MAX_FINDINGS)
        .map(|f| {
            let severity = match f["severity"].as_str().map(str::trim) {
                Some(s @ ("info" | "low" | "medium" | "high" | "critical")) => s.to_owned(),
                _ => "medium".to_owned(),
            };
            let mut out = json!({
                "title": cut(f["title"].as_str().unwrap_or_default().trim(), TITLE_MAX),
                "body": cut(f["body"].as_str().unwrap_or_default().trim(), BODY_MAX),
                "severity": severity,
            });
            if let Some(id) = f["same_as"]
                .as_str()
                .and_then(|s| s.trim().parse::<Uuid>().ok())
            {
                out["same_as"] = json!(id);
            }
            out
        })
        .collect();
    Ok(json!({
        "summary": cut(summary, SUMMARY_MAX),
        "report": cut(value["report"].as_str().unwrap_or_default().trim(), REPORT_MAX),
        "findings": findings,
    }))
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The report with every delivered secret taken out of its texts. A
/// replacement may make a text longer than the board takes: cut again.
fn redacted(env: &SecretEnv, mut report: Value) -> Value {
    let fix = |v: &mut Value, max: usize| {
        if let Some(s) = v.as_str() {
            *v = Value::String(cut(&env.redact(s), max));
        }
    };
    fix(&mut report["summary"], SUMMARY_MAX);
    fix(&mut report["report"], REPORT_MAX);
    if let Some(list) = report["findings"].as_array_mut() {
        for f in list {
            fix(&mut f["title"], TITLE_MAX);
            fix(&mut f["body"], BODY_MAX);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn env() -> SecretEnv {
        SecretEnv(BTreeMap::from([(
            "GRAFANA_TOKEN".to_owned(),
            "glsa_secret_value".to_owned(),
        )]))
    }

    fn payload() -> Payload {
        serde_json::from_value(json!({
            "routine": "prod-errors",
            "title": "Production errors",
            "instructions": "Read the error logs.",
            "connections": [{ "connection": "grafana", "tools": [] }],
            "max_turns": 40,
            "timeout_seconds": 1800,
            "known": [{ "id": "6d1f0c4e-0000-4000-8000-000000000001", "title": "Export times out",
                        "severity": "high", "status": "filed", "seen": 2,
                        "item": { "key": "AC-9", "state": "build" } }],
        }))
        .unwrap()
    }

    #[test]
    fn a_run_needs_its_connections() {
        assert_eq!(
            mcp_config(&Connections::default(), Path::new("/work/routine-1")),
            Err("the lease brought no connection".to_owned())
        );
    }

    #[test]
    fn a_run_has_its_servers_and_tools_only() {
        let turn = Turn {
            prompt: String::new(),
            max_turns: 40,
            budget: 2_000_000,
            start: Start::Fresh("s-1"),
        };
        let args = claude_args(
            "claude-sonnet-5-5",
            "medium",
            &["mcp__grafana".to_owned()],
            Path::new("/work/routine-1.mcp.json"),
            &turn,
        );
        assert_eq!(
            args,
            [
                "--strict-mcp-config",
                "--mcp-config",
                "/work/routine-1.mcp.json",
                "--setting-sources",
                "project",
                "--disable-slash-commands",
                "--model",
                "claude-sonnet-5-5",
                "--effort",
                "medium",
                "--max-budget-usd",
                "2",
                "--max-turns",
                "40",
                "--session-id",
                "s-1",
                "--tools",
                "",
                "--allowedTools",
                "mcp__grafana",
            ]
        );
        assert!(!args.join(" ").contains("dangerously"));
    }

    #[test]
    fn the_prompt_names_what_it_found_before() {
        let text = prompt(&payload());
        assert!(text.contains("routine \"Production errors\" (prod-errors)"));
        assert!(text.contains("## What to check\n\nRead the error logs."));
        assert!(text.contains(
            "- 6d1f0c4e-0000-4000-8000-000000000001 [high, filed, seen 2 times, item AC-9 \
             (build)]: Export times out"
        ));
        assert!(text.contains("\"same_as\""));
    }

    #[test]
    fn an_answer_reads_as_a_report_without_secrets() {
        let answer = "Done.\n```json\n{\"summary\": \"One problem.\", \"report\": \"Token \
            glsa_secret_value leaked\", \"findings\": [{\"title\": \"Timeouts\", \"body\": \"41\", \
            \"severity\": \"loud\", \"same_as\": \"6d1f0c4e-0000-4000-8000-000000000001\"}, \
            {\"title\": \" \"}]}\n```";
        let report = redacted(&env(), parse(answer).unwrap());
        assert_eq!(
            report,
            json!({
                "summary": "One problem.",
                "report": "Token [secret GRAFANA_TOKEN] leaked",
                "findings": [{ "title": "Timeouts", "body": "41", "severity": "medium",
                               "same_as": "6d1f0c4e-0000-4000-8000-000000000001" }],
            })
        );
        assert!(parse("nothing").is_err());
        assert!(parse("{\"findings\": []}").is_err());
    }
}
