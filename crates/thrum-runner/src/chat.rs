//! A board chat turn (docs/api.md "A turn"): the agent runs in an empty directory of
//! its own, finds items with the board's `search_items` and `read_item` (this runner's MCP
//! server on the chat token, [`crate::mcp`]) and reads the rest with `thrumctl` on the same
//! token, proposes writes with `thrumctl chat propose`, and the turn ends with exactly one
//! reply, a failure included.
//!
//! Claude Code keeps one session per chat on this runner: the chat's directory and a record of
//! its session stay between turns, so the next turn of the chat resumes it when the board names
//! that session. Any other turn starts a fresh session with the chat's history in its prompt.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use uuid::Uuid;

use crate::agent::{self, Format};
use crate::client::{Board, ChatLine, ChatReply, ChatTurn, LeasedChat};
use crate::run::{Outcome, RunnerConfig};

/// The longest reply the board takes (docs/api.md, 1–20 000 characters).
const MAX_REPLY_CHARS: usize = 20_000;

/// A chat's directory and session record older than this are removed: the longest
/// `idle_seconds` a chat file allows, after which the board never names the session again.
const KEEP_SECONDS: u64 = 86_400;

/// The fixed part of the prompt: how to read the board and how to propose.
const GUIDE: &str = include_str!("chat.md");

/// The tag the agent names a chat with on its first answer; the runner takes it out of the body.
const TITLE_OPEN: &str = "<chat-title>";
const TITLE_CLOSE: &str = "</chat-title>";
/// The longest title the agent is asked for.
const ASKED_TITLE_CHARS: usize = 60;
/// The longest title the board takes (docs/api.md, the turn's `reply`): a longer one is not sent.
const MAX_TITLE_CHARS: usize = 80;

/// Run the leased turn and answer it with its one reply.
pub(crate) async fn answer(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedChat,
) -> anyhow::Result<Outcome> {
    let turn = &leased.chat;
    let work = std::path::absolute(&cfg.work_dir)?;
    tokio::fs::create_dir_all(&work).await?;
    sweep(&work).await;
    let dir = work.join(format!("chat-{}", turn.chat_id));
    let record = work.join(format!("chat-{}.session", turn.chat_id));
    let kept = tokio::fs::read_to_string(&record).await.ok();
    let resumable = match (cfg.agent.format, &turn.session, kept.as_deref()) {
        (Format::Claude, Some(named), Some(kept)) => {
            named.trim() == kept.trim() && dir.is_dir() && Uuid::parse_str(named.trim()).is_ok()
        }
        _ => false,
    };
    let mut reply = if resumable {
        let session = turn
            .session
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let r = run(cfg, leased, &dir, Start::Resume(&session)).await;
        // Claude Code lost the session (its files were cleared): start again with the history.
        match &r.text {
            Err(e) if e.contains("No conversation found") => {
                tracing::info!(chat = %turn.chat_id, "the kept session is gone; starting a new one");
                fresh(cfg, leased, &dir).await
            }
            _ => r,
        }
    } else {
        fresh(cfg, leased, &dir).await
    };
    if let Err(e) = &reply.text {
        crate::run::note_trouble(cfg, e, &leased.connections.env).await;
    }
    match (&reply.text, &reply.session) {
        (Ok(_), Some(session)) => {
            if let Err(e) = tokio::fs::write(&record, session).await {
                tracing::warn!(error = %e, "could not keep the chat's session");
                reply.session = None;
            }
        }
        _ => {
            let _ = tokio::fs::remove_file(&record).await;
            reply.session = None;
        }
    }
    let (text, title) = settle(turn, reply.text);
    let error = text.is_err();
    let body = match text {
        Ok(text) => text,
        Err(reason) => format!("The assistant could not answer: {reason}"),
    };
    let answer = ChatReply {
        body: clip(&body, MAX_REPLY_CHARS),
        model: reply.model.or_else(|| Some(turn.model.clone())),
        cost_usd_micros: reply.usd_micros,
        session: reply.session,
        error,
        title,
    };
    board.chat_reply(leased, &answer).await?;
    Ok(Outcome::Chat {
        turn: turn.id,
        error,
    })
}

/// The answer's body without the `<chat-title>` line, which never reaches the person, and the
/// title it held, sent on the chat's first turn only. An answer that was only the tag is no
/// answer.
fn settle(
    turn: &ChatTurn,
    text: Result<String, String>,
) -> (Result<String, String>, Option<String>) {
    match text {
        Ok(text) => {
            let (body, title) = take_title(&text);
            if body.trim().is_empty() {
                (
                    Err("the assistant finished without an answer".to_owned()),
                    None,
                )
            } else {
                (Ok(body), title.filter(|_| first_turn(turn)))
            }
        }
        Err(reason) => (Err(reason), None),
    }
}

/// What one run of the agent left for the reply.
struct Ran {
    text: Result<String, String>,
    model: Option<String>,
    usd_micros: u64,
    /// The session to keep for the chat's next turn; only a Claude Code run has one.
    session: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum Start<'a> {
    /// A new session, with the chat's history in the prompt.
    Fresh(Uuid),
    Resume(&'a str),
}

/// A new session in an emptied directory.
async fn fresh(cfg: &RunnerConfig, leased: &LeasedChat, dir: &Path) -> Ran {
    let _ = tokio::fs::remove_dir_all(dir).await;
    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        return Ran {
            text: Err(format!("could not make the turn's directory: {e}")),
            model: None,
            usd_micros: 0,
            session: None,
        };
    }
    run(cfg, leased, dir, Start::Fresh(Uuid::new_v4())).await
}

async fn run(cfg: &RunnerConfig, leased: &LeasedChat, dir: &Path, start: Start<'_>) -> Ran {
    let turn = &leased.chat;
    let prompt = match start {
        Start::Fresh(_) => format!("{}{}", prompt(turn), leased.connections.prompt(None)),
        Start::Resume(_) => resumed(turn),
    };
    let board_url = if turn.board_url.trim().is_empty() {
        cfg.server.trim_end_matches('/').to_owned()
    } else {
        turn.board_url.trim().trim_end_matches('/').to_owned()
    };
    // The agent's own variables: the board and the chat token, so thrumctl acts as the chat's
    // owner. Nothing of the runner's own (its token, GitHub's, org secrets): `isolated`.
    let env = vec![
        ("THRUM_URL".to_owned(), board_url.clone()),
        ("THRUM_TOKEN".to_owned(), leased.chat_token.0.clone()),
        ("THRUM_CHAT_TURN".to_owned(), turn.id.to_string()),
    ];
    // The board's search and read when the turn may use them: this runner's own
    // binary as the MCP server, on the chat token, in an owner-only file beside the chat's
    // directory (which stays empty), removed when the run ends.
    // And the connections granted to the chat of its owner's role, in the same file.
    let board_tools = uses_board_tools(turn);
    let mcp = match cfg.agent.format {
        Format::Claude if board_tools || !leased.connections.is_empty() => {
            let path = mcp_path(dir);
            let config = match std::env::current_exe() {
                // A chat attaches no file: what a connection saves stays in the chat's directory.
                Ok(_) if !board_tools => leased.connections.config(None, dir),
                Ok(runner) => leased.connections.config(
                    Some(crate::mcp::chat_config(
                        &runner.display().to_string(),
                        &board_url,
                        &turn.org,
                        &leased.chat_token.0,
                    )),
                    dir,
                ),
                Err(e) => Err(format!("could not find the runner's own binary: {e}")),
            };
            match config {
                Ok(config) => match write_private(&path, &config.to_string()).await {
                    Ok(()) => Some(path),
                    Err(e) => {
                        return Ran {
                            text: Err(format!("could not write the board's tools: {e}")),
                            model: None,
                            usd_micros: 0,
                            session: None,
                        };
                    }
                },
                Err(e) => {
                    return Ran {
                        text: Err(e),
                        model: None,
                        usd_micros: 0,
                        session: None,
                    };
                }
            }
        }
        _ => None,
    };
    let args = match cfg.agent.format {
        Format::Claude => claude_args(turn, start, mcp.as_deref()),
        Format::Plain => Vec::new(),
    };
    let finished = agent::execute(
        &cfg.agent,
        agent::Run {
            prompt: &prompt,
            env,
            cwd: dir,
            timeout: Duration::from_secs(cfg.chat_seconds),
            args,
            isolated: true,
        },
    )
    .await;
    if let Some(path) = &mcp {
        let _ = tokio::fs::remove_file(path).await;
    }
    let started = match start {
        Start::Fresh(id) => id.to_string(),
        Start::Resume(s) => s.to_owned(),
    };
    let finished = match finished {
        Ok(f) => f,
        Err(e) => {
            return Ran {
                text: Err(e.reason),
                model: None,
                usd_micros: 0,
                session: None,
            };
        }
    };
    match cfg.agent.format {
        // Claude Code's result is read also when it exits non-zero: a run stopped at its budget
        // or step limit still reports its cost.
        Format::Claude => match agent::parse_claude_reply(&finished.stdout, Some(&turn.model)) {
            Some(r) => Ran {
                text: if finished.status.success() || r.text.is_err() {
                    r.text
                } else {
                    Err(finished.failure())
                },
                model: r.model,
                usd_micros: r.usd_micros,
                session: Some(r.session.unwrap_or(started)),
            },
            None if !finished.status.success() => Ran {
                text: Err(finished.failure()),
                model: None,
                usd_micros: 0,
                session: None,
            },
            None => Ran {
                text: Err("Claude Code's output is not its JSON result".to_owned()),
                model: None,
                usd_micros: 0,
                session: None,
            },
        },
        Format::Plain => Ran {
            text: if !finished.status.success() {
                Err(finished.failure())
            } else if finished.stdout.trim().is_empty() {
                Err("the assistant finished without an answer".to_owned())
            } else {
                Ok(finished.stdout.trim().to_owned())
            },
            model: None,
            usd_micros: 0,
            session: None,
        },
    }
}

/// Claude Code's options for a chat turn: none of the device's MCP servers, only the board's
/// (`mcp`, when the turn's tools name it), the turn's model, effort, budget (none when it is 0)
/// and step limit, its
/// session, and exactly the turn's tools (the built-in tools they name; an MCP tool is allowed,
/// never a built-in). Never a flag that skips permissions: a tool the turn does not allow is
/// refused.
///
/// Nothing of the runner's own user reaches the turn: `--setting-sources project` leaves out
/// the user's settings (their hooks, plugins, permissions and `~/.claude/CLAUDE.md`), and the
/// turn's directory is empty, so there is no project to read either; `--disable-slash-commands`
/// leaves out their skills. Claude Code's sign-in is untouched (`--bare` would refuse it).
fn claude_args(turn: &ChatTurn, start: Start<'_>, mcp: Option<&Path>) -> Vec<String> {
    let mut args: Vec<String> = vec!["--strict-mcp-config".to_owned()];
    if let Some(config) = mcp {
        args.extend(["--mcp-config".to_owned(), config.display().to_string()]);
    }
    args.extend([
        "--setting-sources".to_owned(),
        "project".to_owned(),
        "--disable-slash-commands".to_owned(),
    ]);
    args.extend(["--model".to_owned(), turn.model.clone()]);
    args.extend(["--effort".to_owned(), turn.effort.clone()]);
    // 0: the turn has no dollar ceiling; its chat's and its owner's day's caps
    // are the board's to keep.
    if turn.max_usd_micros > 0 {
        args.extend([
            "--max-budget-usd".to_owned(),
            dollars(turn.max_usd_micros.unsigned_abs()),
        ]);
    }
    args.extend(["--max-turns".to_owned(), turn.max_steps.max(1).to_string()]);
    match start {
        Start::Fresh(id) => args.extend(["--session-id".to_owned(), id.to_string()]),
        Start::Resume(id) => args.extend(["--resume".to_owned(), id.to_owned()]),
    }
    let mut builtins: Vec<&str> = Vec::new();
    for t in &turn.tools {
        let name = t.split_once('(').map_or(t.as_str(), |(n, _)| n).trim();
        if !name.is_empty() && !name.starts_with("mcp__") && !builtins.contains(&name) {
            builtins.push(name);
        }
    }
    args.extend(["--tools".to_owned(), builtins.join(",")]);
    if !turn.tools.is_empty() {
        args.push("--allowedTools".to_owned());
        args.extend(turn.tools.iter().cloned());
    }
    args
}

/// Whether the turn's tools name one of the board's (`mcp__thrum__…`): only then does the runner
/// start its MCP server for the turn.
fn uses_board_tools(turn: &ChatTurn) -> bool {
    turn.tools.iter().any(|t| allows_board_tool(turn, t))
}

/// Whether `tool` is one of the board's chat tools the turn allows.
fn allows_board_tool(turn: &ChatTurn, tool: &str) -> bool {
    crate::mcp::CHAT_TOOLS.contains(&tool.trim())
        && turn.tools.iter().any(|t| t.trim() == tool.trim())
}

/// Where a chat's MCP config is written: beside its directory, never in it.
pub(crate) fn mcp_path(dir: &Path) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(".mcp.json");
    dir.with_file_name(name)
}

/// Write `text` readable and writable by its owner only: it holds the chat token.
pub(crate) async fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    tokio::io::AsyncWriteExt::write_all(&mut file, text.as_bytes()).await
}

/// Micro-dollars as Claude Code's `--max-budget-usd` takes dollars, without a float:
/// 50 000 is `0.05`, 1 000 000 is `1`.
pub(crate) fn dollars(micros: u64) -> String {
    let whole = micros / 1_000_000;
    let frac = micros % 1_000_000;
    if frac == 0 {
        return whole.to_string();
    }
    let frac = format!("{frac:06}");
    format!("{whole}.{}", frac.trim_end_matches('0'))
}

/// The whole prompt of a fresh session.
fn prompt(turn: &ChatTurn) -> String {
    let mut p = String::new();
    let _ = writeln!(
        p,
        "You are the assistant of the thrum board of the org {}, in a chat with one person. \
         This is turn {} of the chat.\n",
        turn.org, turn.id
    );
    if !turn.instructions.trim().is_empty() {
        let _ = writeln!(
            p,
            "# The org's instructions\n\n{}\n",
            turn.instructions.trim()
        );
    }
    p.push_str(&owner(turn));
    p.push_str(&guide(turn));
    if !turn.history.is_empty() {
        let _ = writeln!(p, "# The chat so far\n");
        for line in &turn.history {
            p.push_str(&history_line(line));
        }
        p.push('\n');
    }
    p.push_str(&naming(turn));
    let _ = writeln!(p, "# The person's message\n\n{}", turn.message.body.trim());
    p
}

/// Whether the assistant is asked to name the chat: while the board says it has no title, so a
/// chat whose first answer failed is named by a later one. A board that does not say is read
/// as before: a turn with no history is the chat's first.
fn first_turn(turn: &ChatTurn) -> bool {
    match turn.titled {
        Some(titled) => !titled,
        None => turn.history.is_empty(),
    }
}

/// On the chat's first turn, the ask to name it with one tagged last line; nothing after.
fn naming(turn: &ChatTurn) -> String {
    if !first_turn(turn) {
        return String::new();
    }
    format!(
        "# Naming the chat\n\nThe chat has no name yet. End your answer with one more \
         line, {TITLE_OPEN}…{TITLE_CLOSE}, without backticks: a few words naming what the person asked, at most \
         {ASKED_TITLE_CHARS} characters, no item key needed. The board shows it as the chat's \
         name and takes the line out of your answer.\n\n"
    )
}

/// The agent's answer without its `<chat-title>` line, and the title it held: the last
/// well-formed tag's text, trimmed, 1 to 80 characters on one line; `None` for a missing or
/// malformed tag. No tag text is left in the body, a malformed one included: the text from a
/// lone opening tag to its line's end, and up to a lone closing tag, goes with it.
fn take_title(text: &str) -> (String, Option<String>) {
    if !text.contains(TITLE_OPEN) && !text.contains(TITLE_CLOSE) {
        return (text.to_owned(), None);
    }
    let mut title = None;
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        if !line.contains(TITLE_OPEN) && !line.contains(TITLE_CLOSE) {
            lines.push(line.to_owned());
            continue;
        }
        let mut kept = String::new();
        let mut rest = line;
        loop {
            let open = rest.find(TITLE_OPEN);
            let close = rest.find(TITLE_CLOSE);
            match (open, close) {
                (Some(o), Some(c)) if o < c => {
                    kept.push_str(&rest[..o]);
                    let inner = rest[o + TITLE_OPEN.len()..c].trim();
                    if !inner.is_empty()
                        && inner.chars().count() <= MAX_TITLE_CHARS
                        && !inner.contains(TITLE_OPEN)
                    {
                        title = Some(inner.to_owned());
                    }
                    rest = &rest[c + TITLE_CLOSE.len()..];
                }
                // A closing tag before any opening one: drop up to it.
                (_, Some(c)) => rest = &rest[c + TITLE_CLOSE.len()..],
                // An opening tag never closed on its line: drop it and the rest of the line.
                (Some(o), None) => {
                    kept.push_str(&rest[..o]);
                    rest = "";
                }
                (None, None) => {
                    kept.push_str(rest);
                    break;
                }
            }
        }
        // What is left of a tag line, unless only the backticks the tag stood in.
        if !kept
            .trim_matches(|c: char| c.is_whitespace() || c == '`')
            .is_empty()
        {
            lines.push(kept.trim_end().to_owned());
        }
    }
    (lines.join("\n").trim_end().to_owned(), title)
}

/// The prompt of a resumed session: it knows the rest; what changed since its last answer, the
/// new turn's id and the person's message.
fn resumed(turn: &ChatTurn) -> String {
    let mut p = String::new();
    let since: Vec<&ChatLine> = turn
        .history
        .iter()
        .rev()
        .take_while(|l| l.author != "assistant")
        .collect();
    if let Some(last) = turn.history.iter().rev().find(|l| l.author == "assistant") {
        if !last.proposals.is_empty() {
            let _ = writeln!(p, "Your last answer's proposals now stand:");
            for pr in &last.proposals {
                let _ = writeln!(p, "  - {}", proposal_line(pr));
            }
            p.push('\n');
        }
    }
    if !since.is_empty() {
        let _ = writeln!(p, "Since your last answer:");
        for line in since.into_iter().rev() {
            p.push_str(&history_line(line));
        }
        p.push('\n');
    }
    let _ = writeln!(
        p,
        "This is turn {} of the chat: propose with `thrumctl chat propose {} '<action as JSON>'`, \
         as before, and only what the person asks for.\n",
        turn.id, turn.id
    );
    p.push_str(&naming(turn));
    let _ = writeln!(p, "# The person's message\n\n{}", turn.message.body.trim());
    p
}

fn owner(turn: &ChatTurn) -> String {
    let o = &turn.owner;
    let sees = match (o.role.as_str(), &o.space) {
        ("staff", _) => "staff: they see every item of the org".to_owned(),
        (role, Some(space)) => format!(
            "a {role} of {}: they see that space's items only, never an internal one",
            space.name
        ),
        (role, None) => format!("a {role}: they see their space's items only"),
    };
    format!("# Who you talk with\n\n{}, {sees}.\n\n", o.name)
}

fn guide(turn: &ChatTurn) -> String {
    let org = &turn.org;
    let actions = if turn.actions.is_empty() {
        "This chat may propose nothing. When the person asks to change the board, say they \
         can do it themselves on the board."
            .to_owned()
    } else {
        let mut a = String::from("The actions this chat may propose:\n\n");
        for kind in &turn.actions {
            let _ = writeln!(a, "{}", action_line(kind, org));
        }
        a
    };
    tools_block(GUIDE, turn)
        .replace("{org}", org)
        .replace("{turn}", &turn.id.to_string())
        .replace("{actions}", actions.trim_end())
        + "\n"
}

/// The guide with its board-tools block (`<!-- board tools -->` … `<!-- end board tools -->`)
/// kept, without its markers, when the turn may use one of them, and left out otherwise. Inside
/// it, a tool's part starts with its own line `<!-- tool mcp__thrum__… -->` and is kept only when
/// the turn allows that tool.
fn tools_block(guide: &str, turn: &ChatTurn) -> String {
    const OPEN: &str = "<!-- board tools -->\n";
    const CLOSE: &str = "<!-- end board tools -->\n";
    let (Some(start), Some(end)) = (guide.find(OPEN), guide.find(CLOSE)) else {
        return guide.to_owned();
    };
    let mut out = guide[..start].to_owned();
    let mut rest = &guide[end + CLOSE.len()..];
    if uses_board_tools(turn) {
        let mut keep = true;
        for line in guide[start + OPEN.len()..end].split_inclusive('\n') {
            match line
                .trim_end()
                .strip_prefix("<!-- tool ")
                .and_then(|l| l.strip_suffix(" -->"))
            {
                Some(tool) => keep = allows_board_tool(turn, tool),
                None if keep => out.push_str(line),
                None => {}
            }
        }
    } else {
        // The block's own blank line goes with it.
        rest = rest.strip_prefix('\n').unwrap_or(rest);
    }
    out.push_str(rest);
    out
}

fn action_line(kind: &str, org: &str) -> String {
    match kind {
        "file_item" => "- File a new item: `{\"kind\":\"file_item\",\"project\":\"<slug>\",\
             \"item_kind\":\"bug\",\"title\":\"…\",\"body\":\"…\"}` (`item_kind` bug, feature \
             or task). Search first for an item that already describes it, and offer to write \
             in that one instead. A reporter's or tester's item goes to their space."
            .to_owned(),
        "say" => format!(
            "- Write in an item's conversation, as the person: `{{\"kind\":\"say\",\
             \"item\":\"{org}-12\",\"body\":\"…\"}}`."
        ),
        "follow_up" => format!(
            "- Report a problem with an item in Ship or closed as done, as a bug that follows \
             it up: `{{\"kind\":\"follow_up\",\"item\":\"{org}-12\",\"title\":\"…\",\
             \"body\":\"…\"}}`."
        ),
        "move" => format!(
            "- Move an item to a column (plan, spec, build, review, test, ship or close): \
             `{{\"kind\":\"move\",\"item\":\"{org}-12\",\"to\":\"build\"}}`."
        ),
        "priority" => format!(
            "- Set an item's priority (urgent, high, normal or low): `{{\"kind\":\"priority\",\
             \"item\":\"{org}-12\",\"priority\":\"high\"}}`."
        ),
        "labels" => format!(
            "- Add and remove an item's labels: `{{\"kind\":\"labels\",\"item\":\"{org}-12\",\
             \"add\":[\"money\"],\"remove\":[]}}`."
        ),
        other => format!("- `{other}`."),
    }
}

fn history_line(line: &ChatLine) -> String {
    let mut s = format!("**{}**: {}\n", line.author, line.body.trim());
    for pr in &line.proposals {
        let _ = writeln!(s, "  - {}", proposal_line(pr));
    }
    s
}

/// A proposal as one line: its action, and where it stands.
fn proposal_line(p: &Value) -> String {
    let a = &p["action"];
    let mut s = format!("proposed {}", a["kind"].as_str().unwrap_or("?"));
    if let Some(item) = a["item"].as_str() {
        let _ = write!(s, " on {item}");
    }
    if let Some(title) = a["title"].as_str() {
        let _ = write!(s, " \"{title}\"");
    }
    let _ = write!(s, ": {}", p["status"].as_str().unwrap_or("?"));
    if let Some(item) = p["item"].as_str() {
        let _ = write!(s, ", {item}");
    }
    if let Some(result) = p["result"]
        .as_str()
        .filter(|r| Some(*r) != p["item"].as_str())
    {
        let _ = write!(s, " ({result})");
    }
    s
}

/// `text` within `max` characters.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut s: String = text.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// Remove the chats' directories and session records no turn will resume any more.
async fn sweep(work: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(work).await else {
        return;
    };
    let old = |p: &PathBuf| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > KEEP_SECONDS)
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(rest) = name.strip_prefix("chat-") else {
            continue;
        };
        if rest.ends_with(".mcp.json") {
            // A run that died before removing it: the chat token in it is dead too.
            if old(&path) {
                let _ = tokio::fs::remove_file(&path).await;
            }
        } else if let Some(id) = rest.strip_suffix(".session") {
            if old(&path) {
                let _ = tokio::fs::remove_file(&path).await;
                let _ = tokio::fs::remove_dir_all(work.join(format!("chat-{id}"))).await;
            }
        } else if path.is_dir() && !work.join(format!("{name}.session")).exists() && old(&path) {
            let _ = tokio::fs::remove_dir_all(&path).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn turn() -> ChatTurn {
        serde_json::from_value(json!({
            "id": "00000000-0000-0000-0000-000000000007",
            "chat_id": "00000000-0000-0000-0000-000000000001",
            "org": "AC",
            "owner": { "name": "Ana", "role": "reporter", "space": { "id": "x", "name": "Acme" } },
            "message": { "id": 3, "author": "person", "body": "And refunds?", "proposals": [] },
            "history": [
                { "id": 1, "author": "person", "body": "File the totals bug", "proposals": [] },
                { "id": 2, "author": "assistant", "body": "Proposed.", "proposals": [
                    { "action": { "kind": "file_item", "project": "app", "item_kind": "bug",
                                  "title": "Totals overflow", "body": "" },
                      "status": "confirmed", "result": "AC-4", "item": "AC-4" } ] },
                { "id": 3, "author": "board", "body": "Filed AC-4.", "proposals": [] }
            ],
            "session": null, "model": "claude-sonnet-5-5", "effort": "medium",
            "max_usd_micros": 50000, "max_steps": 12,
            "tools": ["mcp__thrum__search_items", "mcp__thrum__read_item", "Bash(thrumctl:*)"],
            "instructions": "Be brief.", "actions": ["file_item", "say"], "board_url": "",
            "later_field": true
        }))
        .unwrap()
    }

    #[test]
    fn budgets_are_dollars_without_a_float() {
        assert_eq!(dollars(50_000), "0.05");
        assert_eq!(dollars(1_000_000), "1");
        assert_eq!(dollars(1_234_567), "1.234567");
        assert_eq!(dollars(100_000), "0.1");
        assert_eq!(dollars(0), "0");
    }

    #[test]
    fn a_turn_runs_with_its_limits_and_exactly_its_tools() {
        let t = turn();
        let id = Uuid::from_u128(9);
        let config = Path::new("/work/chat-1.mcp.json");
        assert!(uses_board_tools(&t));
        let args = claude_args(&t, Start::Fresh(id), Some(config));
        assert_eq!(
            args,
            [
                "--strict-mcp-config",
                "--mcp-config",
                "/work/chat-1.mcp.json",
                "--setting-sources",
                "project",
                "--disable-slash-commands",
                "--model",
                "claude-sonnet-5-5",
                "--effort",
                "medium",
                "--max-budget-usd",
                "0.05",
                "--max-turns",
                "12",
                "--session-id",
                &id.to_string(),
                "--tools",
                "Bash",
                "--allowedTools",
                "mcp__thrum__search_items",
                "mcp__thrum__read_item",
                "Bash(thrumctl:*)",
            ]
        );
        assert!(
            !args
                .iter()
                .any(|a| a.contains("skip") || a.contains("bypass"))
        );
        // A turn without a dollar ceiling (0) runs without `--max-budget-usd`.
        let mut open = turn();
        open.max_usd_micros = 0;
        let unbounded = claude_args(&open, Start::Fresh(id), Some(config));
        assert!(!unbounded.iter().any(|a| a == "--max-budget-usd"));
        let mut expected = args.clone();
        let at = expected
            .iter()
            .position(|a| a == "--max-budget-usd")
            .unwrap();
        expected.drain(at..at + 2);
        assert_eq!(unbounded, expected);

        let resumed = claude_args(&t, Start::Resume("sess"), Some(config));
        assert!(resumed.windows(2).any(|w| w == ["--resume", "sess"]));
        assert!(resumed.windows(2).any(|w| w[0] == "--mcp-config"));

        // A chat file without the board's tools: no MCP server, thrumctl only.
        let mut t = turn();
        t.tools = vec!["Bash(thrumctl:*)".to_owned()];
        assert!(!uses_board_tools(&t));
        let args = claude_args(&t, Start::Fresh(id), None);
        assert!(!args.iter().any(|a| a == "--mcp-config"));
        assert_eq!(args[0], "--strict-mcp-config");
        assert!(args.ends_with(&[
            "--tools".to_owned(),
            "Bash".to_owned(),
            "--allowedTools".to_owned(),
            "Bash(thrumctl:*)".to_owned()
        ]));
        // Another server's tool never starts the board's.
        t.tools = vec!["mcp__other__search_items".to_owned()];
        assert!(!uses_board_tools(&t));
        assert_eq!(
            mcp_path(Path::new("/work/chat-1")),
            Path::new("/work/chat-1.mcp.json")
        );
    }

    #[test]
    fn the_prompt_says_who_what_and_how_to_propose() {
        let t = turn();
        let p = prompt(&t);
        assert!(p.contains("# The org's instructions\n\nBe brief."));
        assert!(p.contains(
            "Ana, a reporter of Acme: they see that space's items only, never an internal one."
        ));
        assert!(p.contains("thrumctl board AC -q \"words\""));
        assert!(p.contains("**Find items with the board's tools first.**"));
        assert!(p.contains("- `search_items` — the items they may see most like what you write"));
        assert!(p.contains("It searches\n  by meaning as well as by words"));
        assert!(p.contains("({org}-12".replace("{org}", "AC").as_str()));
        assert!(p.contains("- `read_item` — one item by its key"));
        assert!(!p.contains("<!--"), "no marker reaches the agent");
        assert!(p.contains("Run it with Bash for the rest:"));
        assert!(p.contains("thrumctl show KEY"));
        assert!(p.contains(&format!("thrumctl chat propose {} '", t.id)));
        assert!(p.contains("\"kind\":\"say\",\"item\":\"AC-12\""));
        assert!(!p.contains("\"kind\":\"move\""), "only the allowed actions");
        assert!(p.contains(
            "They see each proposal as a card\nunder your answer, with Confirm and Reject and \
             when it expires, so say in one short sentence\nwhat you proposed"
        ));
        assert!(p.contains("do not restate the expiry, the time\nin UTC, or \"confirm it below\""));
        assert!(p.contains("Keep your answer short and plain."));
        assert!(p.contains("Use Markdown only for lists and bold labels"));
        assert!(p.contains("Write item keys bare, as AC-12, never as a link or in backticks"));
        assert!(!p.contains("confirm it below to file it"));
        assert!(p.contains(
            "  - proposed file_item \"Totals overflow\": confirmed, AC-4\n**board**: Filed AC-4."
        ));
        assert!(p.ends_with("# The person's message\n\nAnd refunds?\n"));

        let r = resumed(&t);
        assert!(r.contains("Since your last answer:\n**board**: Filed AC-4.\n"));
        assert!(r.contains(&format!("thrumctl chat propose {} '", t.id)));
        assert!(
            !r.contains("The org's instructions"),
            "the session has them"
        );
    }

    #[test]
    fn the_prompt_names_only_the_board_tools_the_turn_allows() {
        let mut t = turn();
        t.tools = vec![
            "mcp__thrum__search_items".to_owned(),
            "Bash(thrumctl:*)".to_owned(),
        ];
        let p = prompt(&t);
        assert!(p.contains("- `search_items`"));
        assert!(!p.contains("`read_item`"));
        t.tools = vec!["Bash(thrumctl:*)".to_owned()];
        let p = prompt(&t);
        assert!(
            !p.contains("search_items") && !p.contains("board's tools"),
            "{p}"
        );
        assert!(!p.contains("<!--"));
        assert!(p.contains(
            "You read the board as the person, read only: you see what they may see, nothing \
             more.\n\n`thrumctl` is signed in as the person too."
        ));
    }

    #[test]
    fn only_the_first_turn_asks_for_a_title() {
        let later = turn();
        assert!(!prompt(&later).contains("chat-title"));
        assert!(!resumed(&later).contains("chat-title"));

        let mut first = turn();
        first.history.clear();
        let p = prompt(&first);
        assert!(p.contains(
            "# Naming the chat\n\nThe chat has no name yet. End your answer with one \
             more line, <chat-title>…</chat-title>, without backticks: a few words naming what \
             the person asked, at most 60 characters, no item key needed."
        ));
        assert!(
            p.ends_with("# The person's message\n\nAnd refunds?\n"),
            "the message stays last"
        );

        // The board's word wins over the history: a chat whose first answer failed is still
        // untitled on its second turn, and a chat its owner named needs no title.
        let mut unnamed = turn();
        unnamed.titled = Some(false);
        assert!(prompt(&unnamed).contains("# Naming the chat"));
        let mut named = turn();
        named.history.clear();
        named.titled = Some(true);
        assert!(!prompt(&named).contains("chat-title"));
    }

    #[test]
    fn the_title_is_taken_out_of_the_answer() {
        assert_eq!(
            take_title("Nothing is filed yet.\n\n<chat-title> Invoice bug state </chat-title>\n"),
            (
                "Nothing is filed yet.".to_owned(),
                Some("Invoice bug state".to_owned())
            )
        );
        assert_eq!(
            take_title("Done. <chat-title>Refunds</chat-title>"),
            ("Done.".to_owned(), Some("Refunds".to_owned()))
        );
        assert_eq!(
            take_title("Done.\n`<chat-title>Refunds</chat-title>`"),
            ("Done.".to_owned(), Some("Refunds".to_owned()))
        );
        // No tag: the answer as it was.
        assert_eq!(
            take_title("- **AC-1**: in build\n"),
            ("- **AC-1**: in build\n".to_owned(), None)
        );
        // Malformed: no title, and no tag text left.
        let long = format!("Done.\n<chat-title>{}</chat-title>", "x".repeat(81));
        for bad in [
            "Done.\n<chat-title>Refunds",
            "Done.\n<chat-title></chat-title>",
            "Done.\n<chat-title>   </chat-title>",
            "Done.\n<chat-title>Two\nlines</chat-title>",
            "Done.\nRefunds</chat-title>",
            long.as_str(),
        ] {
            let (body, title) = take_title(bad);
            assert_eq!(body, "Done.", "{bad:?}");
            assert_eq!(title, None, "{bad:?}");
        }
        assert_eq!(
            take_title(&format!(
                "Done.\n<chat-title>{}</chat-title>",
                "x".repeat(80)
            ))
            .1,
            Some("x".repeat(80)),
            "the board's own bound"
        );
    }

    #[test]
    fn the_title_is_sent_on_the_first_turn_only() {
        let answer = "Nothing yet.\n<chat-title>Refund bugs</chat-title>".to_owned();
        let mut first = turn();
        first.history.clear();
        assert_eq!(
            settle(&first, Ok(answer.clone())),
            (
                Ok("Nothing yet.".to_owned()),
                Some("Refund bugs".to_owned())
            )
        );
        assert_eq!(
            settle(&turn(), Ok(answer)),
            (Ok("Nothing yet.".to_owned()), None),
            "stripped, not sent"
        );
        assert_eq!(
            settle(&first, Ok("Nothing yet.".to_owned())),
            (Ok("Nothing yet.".to_owned()), None),
            "no tag, no title"
        );
        assert_eq!(
            settle(
                &first,
                Ok("<chat-title>Refund bugs</chat-title>".to_owned())
            ),
            (
                Err("the assistant finished without an answer".to_owned()),
                None
            )
        );
        assert_eq!(
            settle(&first, Err("boom".to_owned())),
            (Err("boom".to_owned()), None)
        );
    }
}
