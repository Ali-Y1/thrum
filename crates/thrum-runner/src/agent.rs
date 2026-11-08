//! Running the agent that does a station's work, and reading its answer.
//!
//! The agent is any command. It gets the prompt on standard input and, in its environment,
//! `THRUM_JOB_FILE` (the job document, `job/v2` or `job/v3`), `THRUM_OUT_DIR` (files to attach go here),
//! `THRUM_WORKDIR` (the checkouts), `THRUM_ITEM_KEY` and `THRUM_STATION`, each also under its
//! `CAIRN_*` name for station files written before the rename. It answers with
//! one JSON object: the [`StationOutput`], or in a conversation `{"reply": …}` to say
//! something and wait for the person ([`Answer`]). Directly on standard output (`plain`),
//! or as the `result` of Claude Code's `--output-format json` (`claude`), whose usage and
//! cost are then recorded too.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use thrum_protocol::{Effort, LinkKind, StationKind, Verdict};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// How the agent's standard output is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// Standard output is the station output JSON.
    Plain,
    /// Standard output is Claude Code's JSON result; its `result` holds the station output.
    Claude,
}

#[derive(Debug, Clone)]
pub struct AgentSpec {
    pub argv: Vec<String>,
    pub format: Format,
    /// Recorded on the artifact when the agent does not say which model ran.
    pub model: Option<String>,
}

impl AgentSpec {
    /// Claude Code in print mode. `model` is the default when a station names none; it goes
    /// on each run with the station's own options ([`claude_args`]).
    pub fn claude(model: Option<String>) -> AgentSpec {
        let argv: Vec<String> = ["claude", "-p", "--output-format", "json"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        AgentSpec {
            argv,
            format: Format::Claude,
            model,
        }
    }
}

/// Claude Code's session for one turn: a conversation starts one and resumes it after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    None,
    Start(uuid::Uuid),
    Resume(uuid::Uuid),
}

/// Git commands the build's agent may run; never a push, which is the runner's.
/// The commands a building or checking station may run when the runner names none: the
/// usual build, lint and test commands. They run the repository's own code.
pub const DEFAULT_ALLOWED: [&str; 12] = [
    "Bash(cargo build:*)",
    "Bash(cargo check:*)",
    "Bash(cargo test:*)",
    "Bash(cargo clippy:*)",
    "Bash(cargo fmt:*)",
    "Bash(flutter analyze:*)",
    "Bash(flutter test:*)",
    "Bash(dart format:*)",
    "Bash(pnpm install:*)",
    "Bash(pnpm test:*)",
    "Bash(pnpm lint:*)",
    "Bash(npm test:*)",
];

/// What a station asks of the model, else the runner's defaults: the model and the effort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Thinking<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<Effort>,
}

/// What every station run of Claude Code starts with, whatever the station: none of the
/// device's MCP servers, and only the repository's own settings, so the runner
/// user's `~/.claude` (their settings and its env, hooks, plugins, skills, CLAUDE.md and
/// apiKeyHelper) never shapes a station working on someone else's item. The
/// repository's `.claude/` skills and the built-in ones still load, and so does the
/// subscription sign-in, which `--bare` would refuse.
pub const ISOLATION: [&str; 3] = ["--strict-mcp-config", "--setting-sources", "project"];

/// Claude Code's options for one turn of a `kind` station: the [`ISOLATION`] options, the
/// model and effort, only the tools the station may use, and the conversation's session.
pub fn claude_args(
    kind: StationKind,
    allowed: &[String],
    session: Session,
    thinking: Thinking<'_>,
) -> Vec<String> {
    let mut args: Vec<String> = ISOLATION.iter().map(|s| (*s).to_owned()).collect();
    if let Some(model) = thinking.model {
        args.extend(["--model".to_owned(), model.to_owned()]);
    }
    if let Some(effort) = thinking.effort {
        args.extend(["--effort".to_owned(), effort.to_string()]);
    }
    match session {
        Session::None => {}
        Session::Start(id) => args.extend(["--session-id".to_owned(), id.to_string()]),
        Session::Resume(id) => args.extend(["--resume".to_owned(), id.to_string()]),
    }
    // What the station may do comes from the life cycle, the one place the board shows it.
    let policy = kind.tools();
    args.extend(["--tools".to_owned(), policy.tools.join(",")]);
    if policy.edits {
        args.extend(["--permission-mode".to_owned(), "acceptEdits".to_owned()]);
    }
    if !policy.refused.is_empty() {
        args.push("--disallowedTools".to_owned());
        args.extend(policy.refused.iter().map(|c| format!("Bash({c}:*)")));
    }
    if !policy.git.is_empty() || policy.commands {
        args.push("--allowedTools".to_owned());
        args.extend(policy.git.iter().map(|c| format!("Bash({c}:*)")));
        if policy.commands {
            args.extend(allowed.iter().cloned());
        }
    }
    args
}

/// The job's MCP config and the tools allowed: the board's for the stations that
/// decide what an item is and how it is done, and the review; and `connections`, the tools of
/// the connections granted to the station's kind. Nothing when it has neither.
/// Claude Code's `--strict-mcp-config` stays: no device server joins.
pub fn mcp_args(kind: StationKind, config: &Path, connections: &[String]) -> Vec<String> {
    let board = uses_board_tools(kind);
    if !board && connections.is_empty() {
        return Vec::new();
    }
    let mut args = vec![
        "--mcp-config".to_owned(),
        config.display().to_string(),
        "--allowedTools".to_owned(),
    ];
    if board {
        args.extend(crate::mcp::allowed_tools());
    }
    args.extend(connections.iter().cloned());
    args
}

/// Whether `kind` gets the board's tools; the board refuses the others too.
pub fn uses_board_tools(kind: StationKind) -> bool {
    kind.uses_board_tools()
}

/// The station's git commands written against each of `dirs`, for an agent that starts beside
/// several checkouts: Claude Code matches `Bash(git status:*)` only when the command starts
/// with `git status`, so `git -C <dir> status` needs its own rule, one per checkout. The
/// refused commands get the same treatment, so a push stays refused in that form too.
pub fn git_in_checkouts(kind: StationKind, dirs: &[&Path]) -> Vec<String> {
    let policy = kind.tools();
    if policy.git.is_empty() || dirs.is_empty() {
        return Vec::new();
    }
    let rule = |dir: &Path, command: &str| {
        let sub = command.strip_prefix("git ").unwrap_or(command);
        format!("Bash(git -C {} {sub}:*)", dir.display())
    };
    let mut args = Vec::new();
    let refused: Vec<&str> = policy
        .refused
        .iter()
        .copied()
        .filter(|c| c.starts_with("git "))
        .collect();
    if !refused.is_empty() {
        args.push("--disallowedTools".to_owned());
        for dir in dirs {
            args.extend(refused.iter().map(|c| rule(dir, c)));
        }
    }
    args.push("--allowedTools".to_owned());
    for dir in dirs {
        args.extend(policy.git.iter().map(|c| rule(dir, c)));
    }
    args
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OutputLink {
    pub kind: LinkKind,
    pub url: String,
    #[serde(default)]
    pub title: Option<String>,
}

/// The pull request a build asks for; the runner opens it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PullRequestText {
    pub title: String,
    #[serde(default)]
    pub body: String,
}

/// What the agent answers when it is done.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StationOutput {
    pub verdict: Verdict,
    pub summary: String,
    pub body: String,
    #[serde(default)]
    pub links: Vec<OutputLink>,
    /// In a conversation, the last message to the person.
    #[serde(default)]
    pub reply: Option<String>,
    /// For the build station: the title and description of its pull request.
    #[serde(default)]
    pub pull_request: Option<PullRequestText>,
    /// For the spec station: the parts the item splits into, when it needs more than one
    /// pull request. A bare number in `after` waits for a merge, as in
    /// `v2`; `{part, wait}` says how.
    #[serde(default)]
    pub parts: Vec<thrum_protocol::PartAsk>,
    /// The model and effort it asks for the next station on the item.
    #[serde(default)]
    pub next: Option<thrum_protocol::Thinking>,
    /// What it asks staff to choose: with verdict needs_human, or on a passing plan
    /// or spec. A `v2` job's artifact cannot carry them.
    #[serde(default)]
    pub decisions: Vec<thrum_protocol::Decision>,
    /// For the review station: what it found, each with its severity. A `v2` job's
    /// artifact cannot carry them.
    #[serde(default)]
    pub findings: Vec<thrum_protocol::Finding>,
    /// For the triage station: the related item this one duplicates, with verdict
    /// fail or needs_human. A `v2` job's artifact cannot carry it.
    #[serde(default)]
    pub duplicate_of: Option<thrum_protocol::ItemKey>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Turn {
    reply: String,
}

/// One answer of the agent: done, (in a conversation) a message and a wait, or text that holds
/// neither, with why it was not read. One per agent turn, so the size of its larger variant does
/// not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Final(StationOutput),
    Reply(String),
    /// The agent finished its run but wrote no JSON object of the asked shape (prose to the
    /// reporter, say): the work may stand, so the runner asks once again for the shape.
    Unshaped(String),
}

/// What a run of the agent produced, before it becomes an artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentResult {
    pub output: Result<Answer, String>,
    pub model: Option<String>,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub usd_micros: u64,
}

impl AgentResult {
    fn failed(reason: impl Into<String>, model: Option<String>) -> AgentResult {
        AgentResult {
            output: Err(reason.into()),
            model,
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        }
    }
}

pub struct Run<'a> {
    pub prompt: &'a str,
    /// The run's variables: the org secrets of the lease, then the runner's own.
    pub env: Vec<(String, String)>,
    pub cwd: &'a Path,
    pub timeout: Duration,
    /// Added after the agent command: Claude Code's session and tool options.
    pub args: Vec<String>,
    /// Start the agent with only [`PASSED_ENV`] of the runner's own environment, then
    /// `env`: a chat turn's agent never sees the runner's tokens. A station's agent
    /// inherits the runner's environment.
    pub isolated: bool,
}

/// What an isolated agent keeps of the runner's environment: the shell's basics, the locale,
/// proxies and certificates, and Claude Code's own sign-in and settings (`ANTHROPIC_*`,
/// `CLAUDE_*`). Never a `THRUM_*`, `CAIRN_*` or `GITHUB_*` variable.
pub const PASSED_ENV: [&str; 26] = [
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TERM",
    "TMPDIR",
    "TZ",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
];

/// The prefixes an isolated agent keeps: Claude Code's sign-in and settings.
pub const PASSED_PREFIXES: [&str; 2] = ["ANTHROPIC_", "CLAUDE_"];

/// Whether an isolated agent keeps the runner's variable `name`.
pub fn passed(name: &str) -> bool {
    PASSED_ENV.contains(&name)
        || name == "NODE_EXTRA_CA_CERTS"
        || PASSED_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// How the agent's process ended, when it ran to the end.
#[derive(Debug)]
pub struct Finished {
    pub status: std::process::ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

impl Finished {
    /// Why a process that did not succeed failed: its status and the last lines it wrote on
    /// standard error.
    pub fn failure(&self) -> String {
        let tail: String = self
            .stderr
            .lines()
            .rev()
            .take(5)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("\n");
        format!("the agent exited with {}\n\n{}", self.status, tail.trim())
    }
}

pub async fn run(spec: &AgentSpec, run: Run<'_>) -> AgentResult {
    let finished = match execute(spec, run).await {
        Ok(f) => f,
        Err(reason) => return AgentResult::failed(reason, spec.model.clone()),
    };
    if !finished.status.success() {
        return AgentResult::failed(finished.failure(), spec.model.clone());
    }
    match spec.format {
        Format::Plain => AgentResult {
            output: Ok(parse_answer(&finished.stdout)),
            model: spec.model.clone(),
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        },
        Format::Claude => parse_claude(&finished.stdout, spec.model.clone()),
    }
}

/// Start the agent on `run.prompt` and wait for it until `run.timeout`; why it could not
/// start or finish, else what it left.
pub async fn execute(spec: &AgentSpec, run: Run<'_>) -> Result<Finished, String> {
    let Some((program, args)) = spec.argv.split_first() else {
        return Err("no agent command is configured".to_owned());
    };
    let mut command = Command::new(program);
    if run.isolated {
        command
            .env_clear()
            .envs(std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(passed)));
    }
    command
        .args(args)
        .args(&run.args)
        .current_dir(run.cwd)
        .envs(run.env.iter().flat_map(|(k, v)| {
            std::iter::once((k.clone(), v.as_str()))
                .chain(thrum_protocol::env::twin(k).map(|t| (t, v.as_str())))
        }))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .map_err(|e| format!("could not start `{program}`: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // An agent that ignores its input closes the pipe early; that is not a failure.
        let _ = stdin.write_all(run.prompt.as_bytes()).await;
    }
    let output = match tokio::time::timeout(run.timeout, child.wait_with_output()).await {
        Err(_) => {
            return Err(format!(
                "the agent ran past its budget of {} s and was stopped",
                run.timeout.as_secs()
            ));
        }
        Ok(Err(e)) => return Err(format!("waiting for the agent failed: {e}")),
        Ok(Ok(output)) => output,
    };
    Ok(Finished {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

/// The answer in `text`: a station output, or a conversation's `{"reply": …}`, as the whole
/// text, a fenced ```json block, or the outermost `{…}` in it; else why neither was read.
pub fn parse_answer(text: &str) -> Answer {
    for candidate in candidates(text) {
        if let Ok(turn) = serde_json::from_str::<Turn>(&candidate) {
            return if turn.reply.trim().is_empty() {
                Answer::Unshaped("the agent's reply is empty".to_owned())
            } else {
                Answer::Reply(turn.reply)
            };
        }
    }
    parse_output(text).map_or_else(Answer::Unshaped, Answer::Final)
}

fn candidates(text: &str) -> Vec<String> {
    let text = text.trim();
    let mut candidates = vec![text.to_owned()];
    if let Some(start) = text.find("```json") {
        let rest = &text[start + 7..];
        if let Some(end) = rest.find("```") {
            candidates.push(rest[..end].trim().to_owned());
        }
    }
    if let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) {
        if start < end {
            candidates.push(text[start..=end].to_owned());
        }
    }
    candidates
}

/// The station output in `text`: the whole text, a fenced ```json block, or the outermost
/// `{…}` in it.
pub fn parse_output(text: &str) -> Result<StationOutput, String> {
    let mut last_error = String::from("the agent's answer is empty");
    for candidate in candidates(text) {
        match serde_json::from_str::<StationOutput>(&candidate) {
            Ok(out) => return Ok(out),
            Err(e) => last_error = format!("the agent's answer is not a station output: {e}"),
        }
    }
    Err(last_error)
}

#[derive(Debug, Deserialize)]
struct ClaudeUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct ClaudeResult {
    #[serde(default)]
    subtype: String,
    #[serde(default)]
    result: String,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    total_cost_usd: f64,
    usage: Option<ClaudeUsage>,
    #[serde(default, rename = "modelUsage")]
    model_usage: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Claude Code's `--output-format json` result. Its cost arrives as a float in dollars;
/// it is turned into micro-dollars here, at the edge, and nowhere else.
pub fn parse_claude(stdout: &str, model: Option<String>) -> AgentResult {
    let parsed: ClaudeResult = match serde_json::from_str(stdout.trim()) {
        Ok(p) => p,
        Err(e) => {
            return AgentResult::failed(
                format!("Claude Code's output is not its JSON result: {e}"),
                model,
            );
        }
    };
    let model = parsed
        .model_usage
        .as_ref()
        .and_then(|m| m.keys().next().cloned())
        .or(model);
    let usage = parsed.usage.unwrap_or(ClaudeUsage {
        input_tokens: 0,
        output_tokens: 0,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: 0,
    });
    let output = if parsed.is_error {
        Err(format!(
            "Claude Code reported an error: {}",
            parsed.result.trim()
        ))
    } else {
        Ok(parse_answer(&parsed.result))
    };
    AgentResult {
        output,
        model,
        tokens_in: usage
            .input_tokens
            .saturating_add(usage.cache_creation_input_tokens)
            .saturating_add(usage.cache_read_input_tokens),
        tokens_out: usage.output_tokens,
        usd_micros: usd_micros(parsed.total_cost_usd),
    }
}

/// Claude Code's cost in dollars as micro-dollars: the one place a float holds money, at the
/// edge where Claude Code reports it.
fn usd_micros(dollars: f64) -> u64 {
    let micros = (dollars.max(0.0) * 1_000_000.0).round();
    // A float in [0, 1e15) rounds to an exact u64; anything beyond is clamped.
    if micros >= u64::MAX as f64 {
        u64::MAX
    } else {
        micros as u64
    }
}

/// What a chat turn's Claude Code left: its final text as it is, or why it has
/// none; the model, the cost and the session, also when the run failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeReply {
    pub text: Result<String, String>,
    /// The model that answered: `prefer` when Claude Code used it, else the first it names.
    pub model: Option<String>,
    pub usd_micros: u64,
    pub session: Option<String>,
}

/// Claude Code's `--output-format json` result of a chat turn; `None` when `stdout` is not
/// one. A result whose `subtype` is an `error_…` (the step limit, the budget, a crash during
/// the run) has no text, and says which.
pub fn parse_claude_reply(stdout: &str, prefer: Option<&str>) -> Option<ClaudeReply> {
    let parsed: ClaudeResult = serde_json::from_str(stdout.trim()).ok()?;
    let used: Vec<&String> = parsed
        .model_usage
        .as_ref()
        .map(|m| m.keys().collect())
        .unwrap_or_default();
    let model = match prefer {
        Some(p) if used.is_empty() || used.iter().any(|u| *u == p) => Some(p.to_owned()),
        _ => used.first().map(|m| (*m).clone()),
    };
    let text = match parsed.subtype.as_str() {
        "error_max_turns" => Err("the assistant used up its steps for this turn".to_owned()),
        "error_max_budget_usd" => Err("the assistant used up its budget for this turn".to_owned()),
        s if s.starts_with("error") => Err(format!("Claude Code stopped with {s}")),
        _ if parsed.is_error => Err(format!(
            "Claude Code reported an error: {}",
            parsed.result.trim()
        )),
        _ if parsed.result.trim().is_empty() => {
            Err("the assistant finished without an answer".to_owned())
        }
        _ => Ok(parsed.result.trim().to_owned()),
    };
    Some(ClaudeReply {
        text,
        model,
        usd_micros: usd_micros(parsed.total_cost_usd),
        session: parsed.session_id.filter(|s| !s.trim().is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: &str = r###"{"verdict":"pass","summary":"Defined.","body":"## Directive\nx","links":[{"kind":"pull_request","url":"https://example.com/pr/1"}]}"###;

    #[test]
    fn plain_output_in_its_three_shapes() {
        let direct = parse_output(OUT).unwrap();
        assert_eq!(direct.verdict, Verdict::Pass);
        assert_eq!(direct.links[0].kind, LinkKind::PullRequest);
        let fenced = format!("Here you go:\n```json\n{OUT}\n```\nDone.");
        assert_eq!(parse_output(&fenced).unwrap(), direct);
        let loose = format!("Answer: {OUT} (end)");
        assert_eq!(parse_output(&loose).unwrap(), direct);
        assert!(parse_output("no json here").is_err());
        assert!(parse_output(r#"{"verdict":"maybe","summary":"","body":""}"#).is_err());
    }

    #[test]
    fn a_reply_or_a_final_answer() {
        assert_eq!(
            parse_answer("```json\n{\"reply\": \"Which statement?\"}\n```"),
            Answer::Reply("Which statement?".to_owned())
        );
        assert_eq!(
            parse_answer(r#"{"reply": "  "}"#),
            Answer::Unshaped("the agent's reply is empty".to_owned())
        );
        // Prose to the reporter is neither a reply nor a station output.
        let Answer::Unshaped(why) = parse_answer("Thanks. Which box did you mean?") else {
            panic!()
        };
        assert!(
            why.starts_with("the agent's answer is not a station output"),
            "{why}"
        );
        let with_reply = r###"{"verdict":"pass","summary":"Defined.","body":"## Directive\nx","reply":"Thank you, it is on the board."}"###;
        let Answer::Final(out) = parse_answer(with_reply) else {
            panic!()
        };
        assert_eq!(out.reply.as_deref(), Some("Thank you, it is on the board."));
        let build = r###"{"verdict":"pass","summary":"Built.","body":"## Changes\nx\n## Tests\ny","pull_request":{"title":"fix(statement): keep the totals inside"}}"###;
        let Answer::Final(out) = parse_answer(build) else {
            panic!()
        };
        assert_eq!(
            out.pull_request.unwrap().title,
            "fix(statement): keep the totals inside"
        );
    }

    #[test]
    fn a_spec_answer_in_the_v3_shape_and_the_v2_one() {
        let spec = r###"{"verdict":"pass","summary":"Two parts.","body":"## Why\nx",
            "parts":[{"title":"a","repository":"api","tasks":"- [ ] a"},
                     {"title":"b","repository":"api","tasks":"- [ ] b","after":[{"part":1}],
                      "thinking":{"effort":"low"}},
                     {"title":"c","repository":"web","tasks":"- [ ] c","after":[1, {"part":2,"wait":"merged"}]}],
            "next":{"model":"sonnet","effort":"medium"}}"###;
        let out = parse_output(spec).unwrap();
        let plans: Vec<thrum_protocol::PartPlan> = out.parts.into_iter().map(Into::into).collect();
        use thrum_protocol::After;
        assert_eq!(plans[1].after, [After::stack(1)], "stack is the default");
        assert_eq!(
            plans[1].thinking.as_ref().and_then(|t| t.effort),
            Some(Effort::Low)
        );
        assert_eq!(
            plans[2].after,
            [After::merged(1), After::merged(2)],
            "a bare number waits for a merge, as in v2"
        );
        let next = out.next.unwrap();
        assert_eq!(
            (next.model.as_deref(), next.effort),
            (Some("sonnet"), Some(Effort::Medium))
        );
        assert!(
            parse_output(r#"{"verdict":"pass","summary":"s","body":"b","next":{"speed":1}}"#)
                .is_err(),
            "next is read strictly"
        );
    }

    #[test]
    fn claude_result_with_usage_and_cost() {
        let stdout = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "result": format!("```json\n{OUT}\n```"),
            "total_cost_usd": 0.123_456_7,
            "usage": { "input_tokens": 10, "cache_creation_input_tokens": 5,
                       "cache_read_input_tokens": 100, "output_tokens": 42 },
            "modelUsage": { "claude-opus-5-5": { "inputTokens": 10 } },
        })
        .to_string();
        let r = parse_claude(&stdout, None);
        let Ok(Answer::Final(out)) = r.output else {
            panic!("{:?}", r.output)
        };
        assert_eq!(out.summary, "Defined.");
        assert_eq!(
            (r.tokens_in, r.tokens_out, r.usd_micros),
            (115, 42, 123_457)
        );
        assert_eq!(r.model.as_deref(), Some("claude-opus-5-5"));

        let failed = parse_claude(
            r#"{"is_error":true,"result":"Credit balance is too low"}"#,
            Some("m".into()),
        );
        assert_eq!(
            failed.output.unwrap_err(),
            "Claude Code reported an error: Credit balance is too low"
        );
        assert!(parse_claude("not json", None).output.is_err());
    }

    #[test]
    fn a_chat_turns_result_keeps_its_cost_and_session_also_when_it_failed() {
        let ok = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": false,
            "result": "  Nothing is filed.\n", "total_cost_usd": 0.0042,
            "session_id": "s-1",
            "modelUsage": { "claude-haiku-5-5": {}, "claude-sonnet-5-5": {} },
        })
        .to_string();
        assert_eq!(
            parse_claude_reply(&ok, Some("claude-sonnet-5-5")),
            Some(ClaudeReply {
                text: Ok("Nothing is filed.".to_owned()),
                model: Some("claude-sonnet-5-5".to_owned()),
                usd_micros: 4_200,
                session: Some("s-1".to_owned()),
            })
        );
        let r = parse_claude_reply(&ok, Some("claude-opus-5-5")).unwrap();
        assert_eq!(r.model.as_deref(), Some("claude-haiku-5-5"), "what ran");
        let steps = r#"{"subtype":"error_max_turns","is_error":false,"total_cost_usd":0.01}"#;
        let r = parse_claude_reply(steps, None).unwrap();
        assert_eq!(
            r.text.unwrap_err(),
            "the assistant used up its steps for this turn"
        );
        assert_eq!((r.usd_micros, r.session), (10_000, None));
        assert!(parse_claude_reply("not json", None).is_none());
    }

    #[test]
    fn an_isolated_agent_keeps_no_token_of_the_runner() {
        for kept in [
            "PATH",
            "HOME",
            "ANTHROPIC_API_KEY",
            "CLAUDE_CONFIG_DIR",
            "LANG",
        ] {
            assert!(passed(kept), "{kept}");
        }
        for dropped in [
            "THRUM_RUNNER_TOKEN",
            "CAIRN_RUNNER_TOKEN",
            "THRUM_GITHUB_TOKEN",
            "GITHUB_TOKEN",
            "THRUM_SERVER",
            "DATABASE_URL",
            "AWS_SECRET_ACCESS_KEY",
        ] {
            assert!(!passed(dropped), "{dropped}");
        }
    }

    #[test]
    fn each_station_gets_its_tools() {
        let id = uuid::Uuid::from_u128(5);
        let allowed = vec!["Bash(cargo test:*)".to_owned()];
        let none = Thinking::default();
        assert_eq!(
            claude_args(StationKind::Triage, &allowed, Session::Start(id), none),
            [
                "--strict-mcp-config",
                "--setting-sources",
                "project",
                "--session-id",
                &id.to_string(),
                "--tools",
                "Read,Grep,Glob"
            ]
        );
        let resumed = claude_args(StationKind::Triage, &allowed, Session::Resume(id), none);
        assert_eq!(resumed[3..5], ["--resume".to_owned(), id.to_string()]);
        let chosen = claude_args(
            StationKind::Plan,
            &allowed,
            Session::None,
            Thinking {
                model: Some("sonnet"),
                effort: Some(Effort::Medium),
            },
        );
        assert_eq!(
            chosen[..7],
            [
                "--strict-mcp-config",
                "--setting-sources",
                "project",
                "--model",
                "sonnet",
                "--effort",
                "medium"
            ]
        );
        let build = claude_args(StationKind::Build, &allowed, Session::None, none);
        assert_eq!(
            build[..9],
            [
                "--strict-mcp-config",
                "--setting-sources",
                "project",
                "--tools",
                "Read,Grep,Glob,Edit,Write,Bash",
                "--permission-mode",
                "acceptEdits",
                "--disallowedTools",
                "Bash(git push:*)"
            ]
        );
        assert_eq!(build.last().unwrap(), "Bash(cargo test:*)");
        assert!(build.contains(&"Bash(git commit:*)".to_owned()));
        let check = claude_args(StationKind::Check, &allowed, Session::None, none);
        assert!(!check.contains(&"Bash(git commit:*)".to_owned()));
        assert!(!check.iter().any(|a| a.contains("Edit")));
        // The review reads the diff with read-only git, and runs nothing else.
        let review = claude_args(StationKind::Review, &allowed, Session::None, none);
        assert_eq!(
            review[ISOLATION.len()..],
            [
                "--tools",
                "Read,Grep,Glob,Bash",
                "--allowedTools",
                "Bash(git status:*)",
                "Bash(git diff:*)",
                "Bash(git log:*)",
                "Bash(git show:*)",
            ]
        );
    }

    /// Every kind of run starts without the runner user's own setup: a fresh
    /// station, a conversation's first turn and its resumed turns, with or without a chosen
    /// model, for every station kind the runner runs.
    #[test]
    fn every_run_leaves_the_runner_users_setup_out() {
        let id = uuid::Uuid::from_u128(7);
        let allowed = vec!["Bash(cargo test:*)".to_owned()];
        let chosen = Thinking {
            model: Some("opus"),
            effort: Some(Effort::High),
        };
        for kind in StationKind::ALL {
            for session in [Session::None, Session::Start(id), Session::Resume(id)] {
                for thinking in [Thinking::default(), chosen] {
                    let args = claude_args(kind, &allowed, session, thinking);
                    assert_eq!(args[..3], ISOLATION, "{kind:?} {session:?}");
                    assert_eq!(
                        args.iter().filter(|a| *a == "--setting-sources").count(),
                        1,
                        "{kind:?} {session:?}"
                    );
                    assert!(!args.iter().any(|a| a == "--bare"), "{kind:?}");
                    assert!(
                        !args.iter().any(|a| a == "--disable-slash-commands"),
                        "the repository's own skills stay: {kind:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn beside_several_checkouts_git_is_allowed_per_checkout() {
        let api = Path::new("/w/checkouts/api");
        let web = Path::new("/w/checkouts/web");
        let build = git_in_checkouts(StationKind::Build, &[api, web]);
        assert_eq!(
            build[..4],
            [
                "--disallowedTools",
                "Bash(git -C /w/checkouts/api push:*)",
                "Bash(git -C /w/checkouts/web push:*)",
                "--allowedTools",
            ]
        );
        assert!(build.contains(&"Bash(git -C /w/checkouts/api commit:*)".to_owned()));
        assert!(build.contains(&"Bash(git -C /w/checkouts/web add:*)".to_owned()));
        assert_eq!(build.iter().filter(|a| a.contains(" push:")).count(), 2);
        let check = git_in_checkouts(StationKind::Check, &[api, web]);
        assert_eq!(check[0], "--allowedTools");
        assert!(check.contains(&"Bash(git -C /w/checkouts/web status:*)".to_owned()));
        assert!(!check.iter().any(|a| a.contains("commit")));
        assert!(git_in_checkouts(StationKind::Plan, &[api, web]).is_empty());
        assert!(git_in_checkouts(StationKind::Build, &[]).is_empty());
    }

    #[tokio::test]
    async fn a_command_that_overruns_is_stopped() {
        let spec = AgentSpec {
            argv: vec!["sleep".into(), "5".into()],
            format: Format::Plain,
            model: None,
        };
        let dir = std::env::temp_dir();
        let r = run(
            &spec,
            Run {
                prompt: "",
                env: vec![],
                cwd: &dir,
                timeout: Duration::from_millis(200),
                args: Vec::new(),
                isolated: false,
            },
        )
        .await;
        assert_eq!(
            r.output.unwrap_err(),
            "the agent ran past its budget of 0 s and was stopped"
        );
    }

    #[tokio::test]
    async fn a_failing_command_reports_its_stderr() {
        let spec = AgentSpec {
            argv: vec!["sh".into(), "-c".into(), "echo boom >&2; exit 3".into()],
            format: Format::Plain,
            model: None,
        };
        let dir = std::env::temp_dir();
        let r = run(
            &spec,
            Run {
                prompt: "",
                env: vec![],
                cwd: &dir,
                timeout: Duration::from_secs(5),
                args: Vec::new(),
                isolated: false,
            },
        )
        .await;
        let err = r.output.unwrap_err();
        assert!(
            err.starts_with("the agent exited with exit status: 3"),
            "{err}"
        );
        assert!(err.ends_with("boom"), "{err}");
    }

    #[test]
    fn the_reasoning_stations_and_the_review_get_the_boards_tools() {
        let config = Path::new("/tmp/job/mcp.json");
        let triage = mcp_args(StationKind::Triage, config, &[]);
        assert_eq!(
            triage,
            [
                "--mcp-config",
                "/tmp/job/mcp.json",
                "--allowedTools",
                "mcp__thrum__search_items",
                "mcp__thrum__read_item",
                "mcp__thrum__list_decisions",
            ]
        );
        for kind in [StationKind::Plan, StationKind::Spec, StationKind::Review] {
            assert!(!mcp_args(kind, config, &[]).is_empty(), "{kind}");
        }
        for kind in [StationKind::Build, StationKind::Check, StationKind::Verify] {
            assert!(mcp_args(kind, config, &[]).is_empty(), "{kind}");
        }
        // A connection granted to the verify station: its tools only.
        assert_eq!(
            mcp_args(
                StationKind::Verify,
                config,
                &["mcp__grafana__query_loki_logs".to_owned()]
            ),
            [
                "--mcp-config",
                "/tmp/job/mcp.json",
                "--allowedTools",
                "mcp__grafana__query_loki_logs",
            ]
        );
        // No device server joins them.
        let none = Thinking::default();
        assert_eq!(
            claude_args(StationKind::Triage, &[], Session::None, none)[0],
            "--strict-mcp-config"
        );
    }
}
