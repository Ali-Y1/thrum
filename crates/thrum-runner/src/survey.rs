//! A feature map's survey: a board task whose agent walks the project's app
//! with the browser verify is granted, looking only, and answers every screen it reached, the
//! actions that lead from each, and what it saw a way to and did not open.
//!
//! - **Verify's reach, nothing more.** Claude Code runs in an empty directory with the lease's
//!   connections only (the browser, saving into the run's `out/`), none of the device's MCP
//!   servers or the runner user's settings, the built-in tools to read what it saved (Read,
//!   Glob), and Bash only as `printenv NAME`, exactly, for each secret the lease brought: the
//!   sign-in it types. Its secrets are in its environment, never in its prompt.
//! - **One JSON answer**: `{ summary, report, screens: [ScreenObservation], not_opened }`. An
//!   answer that is not one is asked for once more in the same session.
//! - **It explores.** The prompt gives the backlog first (what the last survey did not open),
//!   then the map as a checklist to confirm on the way, never as the scope; what this run did
//!   not open goes back as `not_opened`, the backlog from then.
//! - **No browser, said so.** A lease without a connection fails before any agent runs, at no
//!   cost. Claude Code runs with `--output-format stream-json`, whose `system`/`init` event says
//!   how each MCP server started and which tools it gave ([`Mcp`]): a survey whose servers all
//!   failed, or gave no tools, fails with Claude Code's status and is not asked again; one that
//!   reached no screen says why when its browser's calls all failed, with the first error.
//! - **What holds goes.** The screens become a `feature-map/v2` report ([`crate::run::feature_map`],
//!   read leniently: a field that does not hold is left out of its screen and said in the
//!   report, the screen stays); the pictures it names are uploaded, then the report, with every
//!   delivered secret taken out of its texts.

use std::collections::BTreeMap;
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

/// What the board takes in a report, at most.
const SUMMARY_MAX: usize = 300;
const REPORT_MAX: usize = 60_000;
/// A picture the board takes, at most.
const FILE_LIMIT: u64 = 20 * 1024 * 1024;
/// What a failure quotes of a tool's error or of the agent's summary, at most: the board keeps
/// 500 characters of a task's error.
const QUOTE_MAX: usize = 200;

/// docs/api.md "Feature map": what a survey's payload holds. Read leniently.
#[derive(Debug, Default, Deserialize)]
struct Payload {
    #[serde(default)]
    project: String,
    #[serde(default)]
    project_name: String,
    #[serde(default)]
    instructions: String,
    #[serde(default)]
    context: Option<Context>,
    /// What the last survey saw a way to and did not open: visited first.
    #[serde(default)]
    backlog: Vec<NotOpened>,
    #[serde(default)]
    entries: Vec<Known>,
    #[serde(default)]
    max_turns: u32,
    #[serde(default)]
    timeout_seconds: u64,
}

#[derive(Debug, Default, Deserialize)]
struct Context {
    #[serde(default)]
    org: Option<String>,
    #[serde(default)]
    project: Option<String>,
}

/// Something a survey saw a way to and did not open.
#[derive(Debug, Default, Deserialize)]
struct NotOpened {
    #[serde(default)]
    label: String,
    #[serde(default, rename = "where")]
    seen_where: Option<String>,
    #[serde(default)]
    reason: Option<String>,
}

/// An entry of the map the survey keeps the slug of, and confirms on its way.
#[derive(Debug, Default, Deserialize)]
struct Known {
    slug: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    kind: Option<String>,
    /// The entry it lives in, and the step from there.
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    menu: Vec<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    actions: Vec<KnownAction>,
}

/// An action of an entry as the map has it.
#[derive(Debug, Default, Deserialize)]
struct KnownAction {
    #[serde(default)]
    label: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    changes_data: bool,
    #[serde(default)]
    status: String,
}

/// Run the survey and send its report: why it failed, if it did, and what it cost.
pub(crate) async fn run(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
) -> (Option<String>, u64) {
    let task = &leased.task;
    let payload: Payload = match serde_json::from_value(task.payload.clone()) {
        Ok(p) => p,
        Err(e) => return (Some(format!("the survey's payload does not read: {e}")), 0),
    };
    if let Some(why) = no_browser(&leased.connections, cfg.mcp_commands) {
        return (Some(why), 0);
    }
    let dir = match std::path::absolute(&cfg.work_dir) {
        Ok(work) => work.join(format!("survey-{}", task.id)),
        Err(e) => return (Some(format!("no work directory: {e}")), 0),
    };
    let out = dir.join("out");
    if let Err(e) = tokio::fs::create_dir_all(&out).await {
        return (
            Some(format!("could not make the survey's directory: {e}")),
            0,
        );
    }
    // The browser saves into the run's own directory, as a verify job's does.
    let config = match leased.connections.config(None, &out) {
        Ok(c) => c,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return (Some(e), 0);
        }
    };
    let mcp = crate::chat::mcp_path(&dir);
    let (failed, cost) = match crate::chat::write_private(&mcp, &config.to_string()).await {
        Err(e) => (
            Some(format!("could not write the survey's servers: {e}")),
            0,
        ),
        Ok(()) => answer(cfg, board, leased, &payload, &dir, &out, &mcp).await,
    };
    let _ = tokio::fs::remove_file(&mcp).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    // A tool's error may quote what the agent typed: no delivered value leaves in it.
    (failed.map(|e| everything(leased).redact(&e)), cost)
}

/// Why the survey cannot walk the app before any agent runs: its lease brought no connection,
/// so it has no browser. The board leaves out of a lease a connection that is disabled or whose
/// secrets are missing, and one that starts a command when the runner may not start commands.
fn no_browser(connections: &Connections, commands: bool) -> Option<String> {
    if !connections.is_empty() {
        return None;
    }
    Some(format!(
        "the survey got no browser: its lease brought no connection (none is granted to \
         verify, or the board withheld it){}",
        if commands {
            ""
        } else {
            "; this runner was started without --mcp-commands, so a browser that starts a \
             command never reaches it"
        }
    ))
}

async fn answer(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
    payload: &Payload,
    dir: &Path,
    out: &Path,
    mcp: &Path,
) -> (Option<String>, u64) {
    let task = &leased.task;
    let budget = u64::try_from(task.max_usd_micros.max(0)).unwrap_or(0);
    let timeout = Duration::from_secs(if payload.timeout_seconds > 0 {
        payload.timeout_seconds
    } else {
        cfg.task_seconds
    });
    let names: Vec<&str> = leased.env.0.keys().map(String::as_str).collect();
    let session = Uuid::new_v4().to_string();
    let first = Turn {
        prompt: format!(
            "{}{}",
            prompt(payload, out, &names),
            leased.connections.prompt(Some(out))
        ),
        max_turns: payload.max_turns.max(1),
        budget,
        start: Start::Fresh(&session),
    };
    let (text, mut cost, session, seen) =
        run_once(cfg, leased, dir, out, mcp, &first, timeout).await;
    // A run broken by the runner's own trouble stops the runner, as a routine's does;
    // the survey's secrets and its browser's are taken out of what the board is told.
    if let Err(e) = &text {
        crate::run::note_trouble(cfg, e, &everything(leased)).await;
    }
    let servers: Vec<&str> = leased
        .connections
        .servers
        .keys()
        .map(String::as_str)
        .collect();
    // No server started: no answer can hold, and asking again starts none.
    if !seen.started(&servers) {
        let mut why = format!(
            "the survey's browser did not start on this runner: Claude Code reports {}",
            seen.not_started(&servers).join(", ")
        );
        if let Err(e) = &text {
            let _ = write!(why, "; the run also failed: {e}");
        }
        return (Some(why), cost);
    }
    let mut parsed = text.and_then(|t| parse(&t));
    // Asked once more, in the same session, for the JSON only.
    if let (Err(why), Some(session)) = (&parsed, &session) {
        tracing::warn!(task = %task.id, error = %why, "the survey's answer is not its JSON");
        let left = budget.saturating_sub(cost);
        if budget == 0 || left > 0 {
            let again = Turn {
                prompt: AGAIN.to_owned(),
                max_turns: 1,
                budget: left,
                start: Start::Resume(session),
            };
            let (text, spent, _, _) = run_once(cfg, leased, dir, out, mcp, &again, timeout).await;
            if let Err(e) = &text {
                crate::run::note_trouble(cfg, e, &everything(leased)).await;
            }
            cost += spent;
            parsed = text.and_then(|t| parse(&t));
        }
    }
    let Answered {
        summary,
        mut report,
        screens,
        not_opened,
    } = match parsed {
        Ok(p) => p,
        Err(e) => return (Some(e), cost),
    };
    let (map, notes) = crate::run::feature_map(&screens, out);
    let Some(map) = map else {
        let why = no_screen(&seen, &servers, &notes, &summary, &everything(leased));
        return (Some(why), cost);
    };
    if !notes.is_empty() {
        let _ = write!(
            report,
            "\n\nLeft out of the map:\n\n- {}\n",
            notes.join("\n- ")
        );
    }
    let secrets = everything(leased);
    for name in map.screenshots() {
        if let Err(e) = upload(board, leased, &secrets, out, name).await {
            return (Some(e), cost);
        }
    }
    let mut body = json!({
        "summary": cut(&summary, SUMMARY_MAX),
        "report": cut(&report, REPORT_MAX),
        "map": map,
    });
    // What it did not open is the map's backlog from now; an answer that does not say leaves
    // the backlog as it is.
    if let Some(left) = not_opened {
        body["not_opened"] = left;
    }
    secrets.redact_json(&mut body);
    body["summary"] = json!(cut(
        body["summary"].as_str().unwrap_or_default(),
        SUMMARY_MAX
    ));
    body["report"] = json!(cut(body["report"].as_str().unwrap_or_default(), REPORT_MAX));
    match board.task_map(leased, &body).await {
        Ok(observed) => {
            tracing::info!(task = %task.id, project = %payload.project, ?observed, "the survey reported");
            (None, cost)
        }
        Err(e) => (
            Some(format!("the board refused the survey's report: {e}")),
            cost,
        ),
    }
}

/// Every value the survey must not report: its secrets and its connections'.
fn everything(leased: &LeasedTask) -> SecretEnv {
    let mut all = leased.env.0.clone();
    all.extend(leased.connections.env.0.clone());
    SecretEnv(all)
}

/// Upload one picture of the survey, screened like a job's files.
async fn upload(
    board: &Board,
    leased: &LeasedTask,
    secrets: &SecretEnv,
    out: &Path,
    name: &str,
) -> Result<(), String> {
    let path = out.join(name);
    let size = tokio::fs::metadata(&path)
        .await
        .map_err(|e| format!("the screenshot {name} is gone: {e}"))?
        .len();
    if size > FILE_LIMIT {
        return Err(format!("the screenshot {name} is over 20 MB"));
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("the screenshot {name} does not read: {e}"))?;
    let bytes = secrets.screen(name, bytes)?;
    board
        .task_file(leased, name, crate::run::media_type(name), bytes)
        .await
        .map_err(|e| format!("the board refused the screenshot {name}: {e}"))
}

/// What a second run is told after an answer that was not the asked JSON.
const AGAIN: &str = "Your last answer was not the asked JSON object. Answer now with the JSON \
object only (summary, report, screens, not_opened), nothing before or after it, from what you \
saw.";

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

/// One agent run: its text or why it failed, what it cost, its session, and what Claude Code
/// said of its MCP servers and their tools' calls.
async fn run_once(
    cfg: &RunnerConfig,
    leased: &LeasedTask,
    dir: &Path,
    out: &Path,
    mcp: &Path,
    turn: &Turn<'_>,
    timeout: Duration,
) -> (Result<String, String>, u64, Option<String>, Mcp) {
    let task = &leased.task;
    let names: Vec<&str> = leased.env.0.keys().map(String::as_str).collect();
    let args = match cfg.agent.format {
        Format::Claude => claude_args(
            &task.model,
            &task.effort,
            &leased.connections.tools,
            &names,
            mcp,
            out,
            turn,
        ),
        Format::Plain => Vec::new(),
    };
    let mut env: Vec<(String, String)> = leased
        .env
        .0
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    env.push(("THRUM_OUT_DIR".to_owned(), out.display().to_string()));
    let finished = agent::execute(
        &cfg.agent,
        agent::Run {
            prompt: &turn.prompt,
            env,
            cwd: dir,
            timeout,
            args,
            isolated: true,
        },
    )
    .await;
    let f = match finished {
        Ok(f) => f,
        Err(e) => return (Err(e.reason), 0, None, Mcp::default()),
    };
    match cfg.agent.format {
        Format::Claude => {
            let (result, seen) = stream(&f.stdout);
            // A run stopped at its budget or step limit still reports its cost.
            let (text, cost, session) = match agent::parse_claude_reply(result, Some(&task.model)) {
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
            };
            (text, cost, session, seen)
        }
        Format::Plain if !f.status.success() => (Err(f.failure()), 0, None, Mcp::default()),
        Format::Plain => (Ok(f.stdout), 0, None, Mcp::default()),
    }
}

/// What Claude Code said of a run's MCP servers in its `stream-json` events: the `system`/`init`
/// event's status of each server and its tools, and each call of a server's tool with whether it
/// failed. Empty when it said nothing (another output format, or no agent of Claude Code's).
#[derive(Debug, Default, PartialEq, Eq)]
struct Mcp {
    /// Its `init` event; `None` without one.
    init: Option<Init>,
    /// Each call of an `mcp__` tool, in order: its name and, when it failed, what it said.
    calls: Vec<(String, Option<String>)>,
}

/// Claude Code's `system`/`init` event: how each MCP server started and every tool the run has.
#[derive(Debug, Default, PartialEq, Eq)]
struct Init {
    /// Each server by name with its status: `connected`, `failed`, `needs-auth`, `pending`.
    servers: Vec<(String, String)>,
    /// As Claude Code names them: `Read`, `mcp__browser__browser_navigate`.
    tools: Vec<String>,
}

impl Mcp {
    /// The prefix of `server`'s tools as Claude Code names them: `mcp__browser__`.
    fn prefix(server: &str) -> String {
        let name: String = server
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        format!("mcp__{name}__")
    }

    fn of<'a>(server: &str, servers: &'a [&str]) -> Option<&'a str> {
        servers
            .iter()
            .copied()
            .find(|s| server.starts_with(&Mcp::prefix(s)))
    }

    /// Whether one of `servers` started and gave the agent a tool, as far as Claude Code said:
    /// true when it said nothing, or a server is still `pending` when the run began.
    fn started(&self, servers: &[&str]) -> bool {
        let Some(Init {
            servers: status,
            tools,
        }) = &self.init
        else {
            return true;
        };
        servers.iter().any(|server| {
            match status.iter().find(|(name, _)| name == server) {
                Some((_, s)) if s == "pending" => true,
                Some((_, s)) if s == "connected" => {
                    let prefix = Mcp::prefix(server);
                    tools.iter().any(|t| t.starts_with(&prefix))
                }
                Some(_) => false,
                // A server Claude Code does not name: it did not say.
                None => true,
            }
        })
    }

    /// Each of `servers` Claude Code says did not start or gave no tool, in its own words:
    /// `browser failed`, `browser connected with no tools`.
    fn not_started(&self, servers: &[&str]) -> Vec<String> {
        let Some(Init {
            servers: status,
            tools,
        }) = &self.init
        else {
            return Vec::new();
        };
        servers
            .iter()
            .filter_map(|server| {
                let (_, s) = status.iter().find(|(name, _)| name == server)?;
                let prefix = Mcp::prefix(server);
                match s.as_str() {
                    "pending" => None,
                    "connected" if tools.iter().any(|t| t.starts_with(&prefix)) => None,
                    "connected" => Some(format!("{server} connected with no tools")),
                    other => Some(format!("{server} {other}")),
                }
            })
            .collect()
    }

    /// The calls of `servers`' tools: how many, how many failed, and the first failure's text.
    fn calls(&self, servers: &[&str]) -> (usize, usize, Option<&str>) {
        let theirs: Vec<&(String, Option<String>)> = self
            .calls
            .iter()
            .filter(|(tool, _)| Mcp::of(tool, servers).is_some())
            .collect();
        let failed: Vec<&str> = theirs.iter().filter_map(|(_, e)| e.as_deref()).collect();
        (theirs.len(), failed.len(), failed.first().copied())
    }
}

/// Claude Code's `stream-json` output: the line of its `result` event (the whole output when it
/// wrote no such line, as `--output-format json` does) and what it said of the MCP servers.
fn stream(stdout: &str) -> (&str, Mcp) {
    let mut result = None;
    let mut seen = Mcp::default();
    let mut tools: BTreeMap<String, String> = BTreeMap::new();
    for line in stdout.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let Ok(event) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match (event["type"].as_str(), event["subtype"].as_str()) {
            (Some("result"), _) => result = Some(line),
            (Some("system"), Some("init")) => {
                let servers = event["mcp_servers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|s| {
                        Some((
                            s["name"].as_str()?.to_owned(),
                            s["status"].as_str().unwrap_or("unknown").to_owned(),
                        ))
                    })
                    .collect();
                let names = event["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|t| t.as_str().map(str::to_owned))
                    .collect();
                // The first init is the run's; a resumed session writes its own.
                seen.init.get_or_insert(Init {
                    servers,
                    tools: names,
                });
            }
            (Some("assistant"), _) => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_use"
                        && let (Some(id), Some(name)) =
                            (block["id"].as_str(), block["name"].as_str())
                        && name.starts_with("mcp__")
                    {
                        tools.insert(id.to_owned(), name.to_owned());
                    }
                }
            }
            (Some("user"), _) => {
                for block in event["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] != "tool_result" {
                        continue;
                    }
                    let Some(name) = block["tool_use_id"].as_str().and_then(|id| tools.get(id))
                    else {
                        continue;
                    };
                    let failed = (block["is_error"] == true).then(|| said(&block["content"]));
                    seen.calls.push((name.clone(), failed));
                }
            }
            _ => {}
        }
    }
    (result.unwrap_or(stdout), seen)
}

/// What a tool result says, on one line: its text, without Markdown headings (`### Result`).
fn said(content: &Value) -> String {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let line = lines.join(" ");
    if line.is_empty() {
        "no message".to_owned()
    } else {
        line
    }
}

/// Why a survey that answered no screen that holds failed: its browser's calls all failed (the
/// first's error), a server did not start (Claude Code's status), else what did not hold and
/// what the agent said. What it quotes is redacted of `secrets` before it is cut, so no part of
/// a value is left at the cut.
fn no_screen(
    seen: &Mcp,
    servers: &[&str],
    notes: &[String],
    summary: &str,
    secrets: &SecretEnv,
) -> String {
    let quote = |text: &str| cut(&secrets.redact(text), QUOTE_MAX);
    let (calls, failed, first) = seen.calls(servers);
    let not_started = seen.not_started(servers);
    if calls > 0 && failed == calls {
        let mut why = format!(
            "the survey's browser did not work on this runner: {}, the first with: {}",
            if calls == 1 {
                "its one call failed".to_owned()
            } else {
                format!("all {calls} of its calls failed")
            },
            quote(first.unwrap_or_default())
        );
        if !not_started.is_empty() {
            let _ = write!(why, "; Claude Code reports {}", not_started.join(", "));
        }
        return why;
    }
    if calls == 0 && !not_started.is_empty() {
        return format!(
            "the survey's browser did not start on this runner: Claude Code reports {}",
            not_started.join(", ")
        );
    }
    let mut why = String::from("the survey answered no screen that holds");
    if !notes.is_empty() {
        let _ = write!(why, ": {}", notes.join("; "));
    }
    if calls == 0 && seen.init.is_some() {
        why.push_str("; it called no tool of its browser");
    }
    let _ = write!(why, "; it said: {}", quote(summary));
    why
}

/// Claude Code's options for a survey's run: only its own MCP servers (none of the device's),
/// none of the runner user's settings and skills, Read and Glob to see what it saved, Bash only
/// as `printenv NAME` exactly for each of its secrets, the browser's tools as the lease names
/// them, its model, effort, budget (none when 0), turn limit and session. Never a flag that
/// skips permissions: a tool it does not list is refused.
fn claude_args(
    model: &str,
    effort: &str,
    tools: &[String],
    secrets: &[&str],
    mcp: &Path,
    out: &Path,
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
        // Its events say how each MCP server started and how each call of its tools went
        // ([`Mcp`]); the last one is the result `--output-format json` would print. Claude Code
        // takes the last `--output-format` given.
        "--output-format".to_owned(),
        "stream-json".to_owned(),
        "--verbose".to_owned(),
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
    args.extend([
        "--tools".to_owned(),
        "Read,Glob,Bash".to_owned(),
        "--add-dir".to_owned(),
        out.display().to_string(),
    ]);
    let mut allowed: Vec<String> = tools
        .iter()
        .map(|t| t.trim().to_owned())
        .filter(|t| t.starts_with("mcp__"))
        .collect();
    // A secret is read to be typed, by its exact command: any other shell
    // command is refused.
    allowed.extend(secrets.iter().map(|n| format!("Bash(printenv {n})")));
    if !allowed.is_empty() {
        args.push("--allowedTools".to_owned());
        args.extend(allowed);
    }
    args
}

/// One entry of the map as the survey's prompt lists it, with what lives in it under it.
fn known_line(p: &mut String, e: &Known, depth: usize) {
    let pad = "  ".repeat(depth);
    let mut reach = Vec::new();
    if let Some(step) = e.step.as_deref().filter(|s| !s.trim().is_empty()) {
        reach.push(step.trim().to_owned());
    } else if let Some(parent) = &e.parent {
        reach.push(format!("inside `{parent}`"));
    }
    if let Some(url) = &e.url {
        reach.push(format!("`{url}`"));
    }
    if !e.menu.is_empty() {
        reach.push(format!("menu {}", e.menu.join(" › ")));
    }
    let kind = e
        .kind
        .as_deref()
        .filter(|k| !k.is_empty() && *k != "page")
        .map(|k| format!(" ({k})"))
        .unwrap_or_default();
    let _ = writeln!(
        p,
        "{pad}- `{}` {}{kind}{}{}",
        e.slug,
        e.title.trim(),
        if reach.is_empty() {
            String::new()
        } else {
            format!(": {}", reach.join(" · "))
        },
        if e.status == "stale" { " (stale)" } else { "" }
    );
    if !e.actions.is_empty() {
        let actions: Vec<String> = e
            .actions
            .iter()
            .map(|a| {
                let mut marks = Vec::new();
                if let Some(kind) = a
                    .kind
                    .as_deref()
                    .filter(|k| !k.is_empty() && *k != "button")
                {
                    marks.push(kind.to_owned());
                }
                if a.changes_data {
                    marks.push("changes data".to_owned());
                }
                if a.status == "stale" {
                    marks.push("stale".to_owned());
                }
                let mut line = a.label.trim().to_owned();
                if !marks.is_empty() {
                    let _ = write!(line, " ({})", marks.join(", "));
                }
                if let Some(to) = &a.to {
                    let _ = write!(line, " → `{to}`");
                }
                line
            })
            .collect();
        let _ = writeln!(p, "{pad}  actions: {}", actions.join("; "));
    }
}

/// The prompt: the board's survey instructions, what the org knows, the backlog to visit first,
/// the map's entries as a tree (a checklist to confirm on the way, never the scope), the
/// secrets by name, and the answer it ends with.
fn prompt(payload: &Payload, out: &Path, secrets: &[&str]) -> String {
    let mut p = String::new();
    let project = if payload.project_name.is_empty() {
        payload.project.clone()
    } else {
        format!("{} ({})", payload.project_name, payload.project)
    };
    let _ = writeln!(p, "You survey the project {project} for the board.\n");
    if let Some(c) = &payload.context {
        let _ = writeln!(
            p,
            "# What this org knows\n\nStaff keep this for every run. It stands.\n"
        );
        for (heading, text) in [("The org", &c.org), ("This project", &c.project)] {
            if let Some(text) = text.as_deref().filter(|t| !t.trim().is_empty()) {
                let _ = writeln!(p, "## {heading}\n\n{}\n", text.trim());
            }
        }
    }
    let _ = writeln!(p, "# Your task\n\n{}\n", payload.instructions.trim());
    let backlog: Vec<&NotOpened> = payload
        .backlog
        .iter()
        .filter(|b| !b.label.trim().is_empty())
        .collect();
    if !backlog.is_empty() {
        let _ = writeln!(
            p,
            "# Not opened yet\n\nThe last survey saw a way to these and did not open them. Open \
             them first.\n"
        );
        for b in backlog {
            let _ = writeln!(
                p,
                "- {}{}{}",
                b.label.trim(),
                b.seen_where
                    .as_deref()
                    .map(|w| format!(" ({})", w.trim()))
                    .unwrap_or_default(),
                b.reason
                    .as_deref()
                    .map(|r| format!(": {}", r.trim()))
                    .unwrap_or_default()
            );
        }
        p.push('\n');
    }
    let _ = writeln!(p, "# The map as it stands\n");
    if payload.entries.is_empty() {
        let _ = writeln!(
            p,
            "The map is empty: this survey starts it. Every screen you reach is new.\n"
        );
    } else {
        let _ = writeln!(
            p,
            "What earlier runs and staff mapped, each screen under the one it lives in: a \
             checklist to confirm on your way, never your scope. Keep these slugs for these \
             screens; try to reach each as it says, and each of its actions that does not change \
             data. Every screen of the app it does not list is yours to find.\n"
        );
        // The tree: the entries whose parent is not in the map first, each with what lives in it.
        let slugs: std::collections::BTreeSet<&str> =
            payload.entries.iter().map(|e| e.slug.as_str()).collect();
        let mut placed = std::collections::BTreeSet::new();
        fn place<'a>(
            p: &mut String,
            all: &'a [Known],
            e: &'a Known,
            depth: usize,
            placed: &mut std::collections::BTreeSet<&'a str>,
        ) {
            if !placed.insert(e.slug.as_str()) {
                return;
            }
            known_line(p, e, depth);
            for child in all
                .iter()
                .filter(|c| c.parent.as_deref() == Some(e.slug.as_str()))
            {
                place(p, all, child, depth + 1, placed);
            }
        }
        for e in &payload.entries {
            let root = e
                .parent
                .as_deref()
                .is_none_or(|parent| !slugs.contains(parent) || parent == e.slug);
            if root {
                place(&mut p, &payload.entries, e, 0, &mut placed);
            }
        }
        for e in &payload.entries {
            place(&mut p, &payload.entries, e, 0, &mut placed);
        }
        p.push('\n');
    }
    if !secrets.is_empty() {
        let names: Vec<String> = secrets.iter().map(|n| format!("`{n}`")).collect();
        let _ = writeln!(
            p,
            "# Your secrets\n\nYour environment holds {}. Read one to type it with `printenv \
             NAME` alone, as its own command; any other command is refused. Never write a \
             value into your answer or a file.\n",
            names.join(", ")
        );
    }
    let _ = writeln!(
        p,
        "# Your answer\n\nSave each screenshot by its full path in `{}`. End with one JSON \
         object and nothing after it: {{\"summary\": one line, at most {SUMMARY_MAX} \
         characters, with how many screens you reached and how many are left, \"report\": what \
         you walked and what you could not reach, in Markdown, \"screens\": [{{\"slug\", \
         \"reached\": true, \"title\", \"kind\": \"page\" | \"record\" | \"tab\" | \"dialog\" | \
         \"form\", \"area\", \"parent\": the slug of the screen it lives in, \"step\": how it is \
         reached from there, \"url\": \"/path/from/the/app's/base\", \"menu\": [label], \
         \"summary\": one line of what it shows, for every screen, \"notes\": only what a person \
         must know to use it, left out when there is nothing, \"fields\": [label], \"actions\": \
         [{{\"label\", \"kind\": \"menu\" | \"button\" | \"tab\" | \"tile\" | \"row\" | \"link\" | \
         \"shortcut\", \"to\": the slug of the screen it opened, \"state\": the state it left \
         that screen in, \"condition\": what a person must know before it works}}], for a \
         control that changes data {{\"label\", \"kind\", \"changes_data\": true}} and nothing \
         more (never taken), \"shortcuts\": [{{\"keys\", \"does\"}}], \"api\": [{{\"method\": \
         \"GET\", \"path\": \"/api/…/{{id}}\"}}], \"screenshot\": \"03-<slug>.png\"}}], \
         \"not_opened\": [{{\"label\", \"where\", \"reason\"}}]}}. A screen of the map you could \
         not reach as it says is {{\"slug\", \"reached\": false, \"reason\": what you found \
         instead}}, nothing else; an action of the map that is gone from its screen is \
         {{\"label\", \"stale\": what you found}} on that screen. Labels, never values; never a \
         password, a token or a personal detail.",
        out.display()
    );
    p
}

/// A survey's answer: its summary, report, screens and what it did not open.
#[derive(Debug)]
struct Answered {
    summary: String,
    report: String,
    screens: Value,
    /// A list, or `None` when the answer does not give one: the backlog then stays.
    not_opened: Option<Value>,
}

/// The answer: the last JSON object in it with a `summary` and its `screens`.
fn parse(text: &str) -> Result<Answered, String> {
    let start = text.find('{');
    let end = text.rfind('}');
    let (Some(start), Some(end)) = (start, end) else {
        return Err("the survey answered no JSON".to_owned());
    };
    let value: Value = serde_json::from_str(text.get(start..=end).unwrap_or_default())
        .map_err(|e| format!("the survey's answer is not the asked JSON: {e}"))?;
    let summary = value["summary"].as_str().map(str::trim).unwrap_or_default();
    if summary.is_empty() {
        return Err("the survey's answer has no summary".to_owned());
    }
    if !value["screens"].is_array() {
        return Err("the survey's answer has no screens".to_owned());
    }
    Ok(Answered {
        summary: summary.to_owned(),
        report: value["report"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default()
            .to_owned(),
        screens: value["screens"].clone(),
        not_opened: value["not_opened"]
            .is_array()
            .then(|| value["not_opened"].clone()),
    })
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn payload() -> Payload {
        Payload {
            project: "main".to_owned(),
            project_name: "Example app".to_owned(),
            instructions: "Walk the app; change nothing.".to_owned(),
            context: Some(Context {
                org: None,
                project: Some("Stage is at https://stage.example.test.".to_owned()),
            }),
            backlog: vec![NotOpened {
                label: "Suppliers".to_owned(),
                seen_where: Some("Purchases menu".to_owned()),
                reason: Some("ran out of turns".to_owned()),
            }],
            entries: vec![
                Known {
                    slug: "invoices".to_owned(),
                    title: "Invoices".to_owned(),
                    url: Some("/invoices".to_owned()),
                    menu: vec!["Sales".to_owned(), "Invoices".to_owned()],
                    status: "stale".to_owned(),
                    actions: vec![
                        KnownAction {
                            label: "+ Travel Invoice".to_owned(),
                            to: Some("invoices-new".to_owned()),
                            status: "seen".to_owned(),
                            ..KnownAction::default()
                        },
                        KnownAction {
                            label: "Delete".to_owned(),
                            changes_data: true,
                            status: "stale".to_owned(),
                            ..KnownAction::default()
                        },
                    ],
                    ..Known::default()
                },
                Known {
                    slug: "invoices-new-ticket".to_owned(),
                    title: "Ticket".to_owned(),
                    kind: Some("form".to_owned()),
                    parent: Some("invoices-new".to_owned()),
                    step: Some("click the \"Ticket\" tile".to_owned()),
                    status: "seen".to_owned(),
                    ..Known::default()
                },
                Known {
                    slug: "invoices-new".to_owned(),
                    title: "New Invoice".to_owned(),
                    parent: Some("invoices".to_owned()),
                    status: "seen".to_owned(),
                    actions: vec![KnownAction {
                        label: "Ticket".to_owned(),
                        kind: Some("tile".to_owned()),
                        to: Some("invoices-new-ticket".to_owned()),
                        status: "seen".to_owned(),
                        ..KnownAction::default()
                    }],
                    ..Known::default()
                },
            ],
            max_turns: 100,
            timeout_seconds: 600,
        }
    }

    #[test]
    fn the_prompt_names_the_map_and_the_secrets_but_no_value() {
        let p = prompt(
            &payload(),
            Path::new("/w/survey-1/out"),
            &["STAGE_PASSWORD"],
        );
        assert!(p.contains("## This project\n\nStage is at https://stage.example.test."));
        assert!(p.contains("`STAGE_PASSWORD`"));
        assert!(p.contains("`/w/survey-1/out`"));
        // The backlog first, then the map as a tree: a screen under the one it lives in, with
        // the step from there, and each screen's actions with where they lead.
        let backlog = p.find("# Not opened yet").expect("the backlog");
        let map = p.find("# The map as it stands").expect("the map");
        assert!(backlog < map, "{p}");
        assert!(
            p.contains("- Suppliers (Purchases menu): ran out of turns\n"),
            "{p}"
        );
        assert!(
            p.contains(
                "- `invoices` Invoices: `/invoices` · menu Sales › Invoices (stale)\n\
                 \x20 actions: + Travel Invoice → `invoices-new`; Delete (changes data, stale)\n\
                 \x20 - `invoices-new` New Invoice: inside `invoices`\n\
                 \x20   actions: Ticket (tile) → `invoices-new-ticket`\n\
                 \x20   - `invoices-new-ticket` Ticket (form): click the \"Ticket\" tile\n"
            ),
            "{p}"
        );
        assert!(p.contains("a checklist to confirm on your way"), "{p}");
        assert!(p.contains("\"not_opened\": [{\"label\""), "{p}");
        assert!(p.contains("\"changes_data\": true"), "{p}");
        let empty = Payload {
            entries: Vec::new(),
            backlog: Vec::new(),
            ..payload()
        };
        let first = prompt(&empty, Path::new("/o"), &[]);
        assert!(first.contains("this survey starts it"));
        assert!(!first.contains("# Your secrets"));
        assert!(!first.contains("# Not opened yet"));
    }

    #[test]
    fn a_survey_may_read_its_pictures_and_print_its_secrets_and_nothing_else() {
        let turn = Turn {
            prompt: String::new(),
            max_turns: 100,
            budget: 2_000_000,
            start: Start::Fresh("s-1"),
        };
        let args = claude_args(
            "claude-sonnet-5-5",
            "medium",
            &[
                "mcp__browser__browser_navigate".to_owned(),
                "Bash".to_owned(),
            ],
            &["STAGE_PASSWORD"],
            Path::new("/w/s.mcp.json"),
            Path::new("/w/s/out"),
            &turn,
        );
        let tools = args.iter().position(|a| a == "--tools").unwrap();
        assert_eq!(args[tools + 1], "Read,Glob,Bash");
        let allowed = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(
            args[allowed + 1..],
            [
                "mcp__browser__browser_navigate",
                "Bash(printenv STAGE_PASSWORD)"
            ]
        );
        assert!(args.contains(&"--strict-mcp-config".to_owned()));
        assert!(args.contains(&"--max-budget-usd".to_owned()));
        let format = args.iter().position(|a| a == "--output-format").unwrap();
        assert_eq!(args[format + 1..format + 3], ["stream-json", "--verbose"]);
        assert!(!args.iter().any(|a| a.contains("dangerously")));
    }

    #[test]
    fn an_answer_reads_its_summary_and_screens() {
        let answered = parse(
            "Done.\n```json\n{\"summary\": \"Two screens.\", \"report\": \"Walked it.\", \
             \"screens\": [{\"slug\": \"invoices\", \"reached\": true}], \
             \"not_opened\": [{\"label\": \"Suppliers\", \"where\": \"Purchases menu\"}]}\n```",
        )
        .unwrap();
        assert_eq!(
            (answered.summary.as_str(), answered.report.as_str()),
            ("Two screens.", "Walked it.")
        );
        assert_eq!(answered.screens[0]["slug"], "invoices");
        assert_eq!(
            answered.not_opened,
            Some(json!([{ "label": "Suppliers", "where": "Purchases menu" }]))
        );
        // An answer that does not say what it left leaves the backlog as it is.
        let silent =
            parse("{\"summary\": \"x\", \"screens\": [], \"not_opened\": \"none\"}").unwrap();
        assert_eq!(silent.not_opened, None);
        assert_eq!(
            parse("{\"summary\": \"x\"}").unwrap_err(),
            "the survey's answer has no screens"
        );
        let secrets = SecretEnv(BTreeMap::from([(
            "STAGE_PASSWORD".to_owned(),
            "stage-only-password".to_owned(),
        )]));
        let mut body = json!({ "summary": "typed stage-only-password", "map": { "screens": [
            { "slug": "a", "reached": false, "reason": "stage-only-password failed" } ] } });
        secrets.redact_json(&mut body);
        assert!(!body.to_string().contains("stage-only-password"));
    }

    #[test]
    fn a_lease_without_a_connection_says_why_there_is_no_browser() {
        let none = Connections::default();
        let why = no_browser(&none, true).unwrap();
        assert!(why.starts_with("the survey got no browser: its lease brought no connection"));
        assert!(!why.contains("--mcp-commands"), "{why}");
        let why = no_browser(&none, false).unwrap();
        assert!(why.contains("started without --mcp-commands"), "{why}");
        let browser = Connections {
            servers: serde_json::from_value(json!({ "browser": { "command": "npx" } })).unwrap(),
            ..Connections::default()
        };
        assert_eq!(no_browser(&browser, false), None);
    }

    /// Claude Code 2.1's `stream-json` events, as a survey whose Chrome is missing writes them.
    const STREAM: &str = r####"{"type":"system","subtype":"init","session_id":"s-1","mcp_servers":[{"name":"browser","status":"connected","source":"dynamic"},{"name":"grafana","status":"failed","source":"dynamic"}],"tools":["Read","Glob","Bash","mcp__browser__browser_navigate"]}
{"type":"assistant","message":{"content":[{"type":"text","text":"Opening the app."},{"type":"tool_use","id":"toolu_1","name":"mcp__browser__browser_navigate","input":{"url":"https://stage.example.test"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":true,"content":"### Result\nError: browserType.launchPersistentContext: Chromium distribution 'chrome' is not found\n"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_2","name":"Read","input":{}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","is_error":true,"content":"no file"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"{\"summary\": \"No screen.\", \"screens\": []}","session_id":"s-1","total_cost_usd":0.0016}"####;

    #[test]
    fn claude_codes_events_say_how_the_browser_started_and_how_its_calls_went() {
        let (result, seen) = stream(STREAM);
        assert!(result.starts_with(r#"{"type":"result""#), "{result}");
        let reply = agent::parse_claude_reply(result, None).unwrap();
        assert_eq!(reply.usd_micros, 1_600);
        let servers = ["browser", "grafana"];
        assert!(seen.started(&servers));
        assert_eq!(seen.not_started(&servers), ["grafana failed"]);
        // Only the servers' tools count; the agent's own Read does not.
        assert_eq!(
            seen.calls(&servers),
            (
                1,
                1,
                Some(
                    "Error: browserType.launchPersistentContext: Chromium distribution 'chrome' \
                     is not found"
                )
            )
        );
        let none = SecretEnv::default();
        assert_eq!(
            no_screen(
                &seen,
                &servers,
                &["screens is empty".to_owned()],
                "No screen.",
                &none
            ),
            "the survey's browser did not work on this runner: its one call failed, the first \
             with: Error: browserType.launchPersistentContext: Chromium distribution 'chrome' is \
             not found; Claude Code reports grafana failed"
        );

        // A browser that did not start, or gave no tools: Claude Code's own status.
        let failed = STREAM.replace(r#""status":"connected""#, r#""status":"failed""#);
        let (_, seen) = stream(&failed);
        assert!(!seen.started(&servers));
        assert_eq!(
            seen.not_started(&servers),
            ["browser failed", "grafana failed"]
        );
        let bare = r#"{"type":"system","subtype":"init","mcp_servers":[{"name":"browser","status":"connected"}],"tools":["Read"]}"#;
        let (_, seen) = stream(bare);
        assert!(!seen.started(&["browser"]));
        assert_eq!(
            no_screen(&seen, &["browser"], &[], "Nothing.", &none),
            "the survey's browser did not start on this runner: Claude Code reports browser \
             connected with no tools"
        );
        let pending = bare.replace("connected", "pending");
        assert!(stream(&pending).1.started(&["browser"]));

        // `--output-format json`, or no Claude Code: nothing said, the whole output is the
        // result.
        let json = r#"{"type":"result","subtype":"success","result":"x"}"#;
        assert_eq!(stream(json), (json, Mcp::default()));
        assert!(Mcp::default().started(&["browser"]));
        assert_eq!(
            no_screen(
                &Mcp::default(),
                &["browser"],
                &["screens is empty".to_owned()],
                "The stage sign-in page did not load.",
                &none
            ),
            "the survey answered no screen that holds: screens is empty; it said: The stage \
             sign-in page did not load."
        );
    }
}
