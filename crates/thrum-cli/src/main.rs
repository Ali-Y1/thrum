//! `thrumctl`: the thrum board from a terminal or a Claude Code session.

use std::io::Read as _;
use std::path::PathBuf;

use anyhow::Context;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use thrum_cli::{Answer, Api, Config};
use thrum_protocol::{Effort, Thinking, Verdict};

#[derive(Parser)]
#[command(
    name = "thrumctl",
    about = "The thrum board from a terminal or a Claude Code session"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in by approving this terminal in the app: a device session that lasts
    /// weeks, its token in the system keyring (else ~/.config/thrum/cli.json, or $THRUM_CONFIG).
    /// `--password` signs in here instead, for a session of hours that may also change what
    /// guards the account and the org.
    Login {
        #[arg(long, env = "THRUM_URL", default_value = "http://127.0.0.1:8095")]
        server: String,
        /// Sign in with the password (and a code) typed here, not in the app.
        #[arg(long)]
        password: bool,
        /// The account; implies `--password`.
        #[arg(long, required_if_eq("password", "true"))]
        email: Option<String>,
        /// Read the password from standard input instead of asking; implies `--password`.
        #[arg(long, requires = "email")]
        password_stdin: bool,
        /// What the app calls this terminal; `thrumctl on <host>` by default.
        #[arg(long)]
        name: Option<String>,
        /// Print the app's address without opening a browser.
        #[arg(long)]
        no_browser: bool,
    },
    /// Sign out: the session ends on the board, and its token leaves this machine.
    Logout,
    /// Every org you belong to, or one, with its items by state; `▶` marks what waits for you.
    Board {
        org: Option<String>,
        /// Only the items that wait for you.
        #[arg(long, alias = "mine")]
        needs_you: bool,
        /// Words every item holds in its key, title or body.
        #[arg(long, short = 'q', alias = "search")]
        q: Option<String>,
        /// Only these priorities, comma-separated: urgent,high,normal,low. Staff only.
        #[arg(long)]
        priority: Option<String>,
        /// Only the items holding every one of these labels, comma-separated. Staff only.
        #[arg(long)]
        label: Option<String>,
        /// Only these kinds, comma-separated: bug,feature,task,epic.
        #[arg(long)]
        kind: Option<String>,
        /// priority (staff's default), newest, oldest, updated or key.
        #[arg(long)]
        sort: Option<String>,
        /// One epic's card and its members (an epic key), or `none`: the items in no epic.
        #[arg(long)]
        epic: Option<String>,
    },
    /// One item: state, contract, stations, moves, the conversation.
    #[command(alias = "item")]
    Show { key: String },
    /// File a bug, a feature or a task; intake starts on it as in the apps. An epic is
    /// `thrumctl epic new`.
    New {
        /// bug, feature or task.
        kind: String,
        title: String,
        /// Markdown, what it is about; `-` reads standard input.
        #[arg(long)]
        body_file: PathBuf,
        /// The project's slug, when the org has several.
        #[arg(long)]
        project: Option<String>,
        /// The space it is filed for; none or `internal`: an internal item. Staff
        /// only: a reporter's or tester's item is their space's.
        #[arg(long)]
        space: Option<String>,
        /// urgent, high, normal or low. Staff only.
        #[arg(long)]
        priority: Option<String>,
        /// Labels, comma-separated or repeated. Staff only.
        #[arg(long = "label", value_delimiter = ',')]
        labels: Vec<String>,
        /// What the report adds beside its body, as NAME=VALUE (a page, a booking); repeat it.
        #[arg(long = "context", value_parser = parse_pair)]
        context: Vec<(String, String)>,
        /// A screenshot or other file; repeat it.
        #[arg(long = "file")]
        files: Vec<PathBuf>,
        /// The org, when you belong to several.
        #[arg(long)]
        org: Option<String>,
    },
    /// Change an item: move it (with its parts) to another project, or replace its contract's
    /// directive, context or verification from files (`-` reads standard input); a field not
    /// given keeps its text. Staff only.
    Edit {
        key: String,
        /// The project's slug; refused while a station runs on it.
        #[arg(long)]
        project: Option<String>,
        /// What should be true afterwards, and what is out of scope.
        #[arg(long)]
        directive_file: Option<PathBuf>,
        /// Where it happens, with pointers, not copies.
        #[arg(long)]
        context_file: Option<PathBuf>,
        /// How a tester proves it on stage.
        #[arg(long)]
        verification_file: Option<PathBuf>,
    },
    /// The org's root context, or a project's: print it, save a file as its next
    /// version, clear it, or ask the board to draft a proposal. Staff only.
    Context {
        org: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long, value_name = "FILE", conflicts_with_all = ["clear", "propose"])]
        set: Option<std::path::PathBuf>,
        #[arg(long, conflicts_with = "propose")]
        clear: bool,
        /// Draft a proposal of the org's next version now (it waits for staff in the app).
        #[arg(long)]
        propose: bool,
    },
    /// Score the related-items search on the org's marks: the words search and the
    /// search as built at each floor. Staff only.
    Eval {
        org: String,
        /// Comma-separated similarity floors; the board's own when left out.
        #[arg(long)]
        floor: Option<String>,
    },
    /// Load related-item marks from a JSON file (`{ "marks": [{ "item", "related", "verdict" }] }`)
    /// as `import` marks. Staff only.
    ImportMarks {
        org: String,
        file: std::path::PathBuf,
    },
    /// The items like one, as its stations get them. Staff only.
    Related { key: String },
    /// Related items tuning: the org's setting and its latest runs; start one now,
    /// or accept or reject what one proposed. Staff only.
    Tune {
        org: String,
        /// Start a run now (it judges, scores and proposes in the background).
        #[arg(long, conflicts_with_all = ["accept", "reject"])]
        start: bool,
        /// Accept the proposed run ID.
        #[arg(long, value_name = "ID", conflicts_with = "reject")]
        accept: Option<String>,
        /// Reject the proposed run ID.
        #[arg(long, value_name = "ID")]
        reject: Option<String>,
    },
    /// Take a station's job (build, plan, spec, …) into this session. Staff only.
    Claim {
        key: String,
        station: String,
        /// Where the job, the prompt and the files go (default ~/.cache/thrum/claims/KEY-station).
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Keep a claimed job a while longer.
    Heartbeat { dir: PathBuf },
    /// Answer a claimed job with exactly one artifact.
    Submit {
        dir: PathBuf,
        #[arg(long, value_parser = parse_verdict)]
        verdict: Verdict,
        #[arg(long)]
        summary: String,
        /// Markdown with the station's sections; `-` reads standard input.
        #[arg(long)]
        body_file: PathBuf,
        /// kind=url, e.g. pull_request=https://github.com/o/r/pull/1; repeat it.
        #[arg(long = "link")]
        links: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        /// A spec that splits its item: a JSON array of {title, repository, tasks, after?,
        /// thinking?}; `after` is [n | {part, wait: stack|merged}], a bare n waits for a merge.
        #[arg(long)]
        parts_file: Option<PathBuf>,
        /// The next station's model (haiku, sonnet, opus or a full name); a pass only.
        #[arg(long)]
        next_model: Option<String>,
        /// The next station's effort: low, medium, high, xhigh or max.
        #[arg(long, value_parser = parse_effort)]
        next_effort: Option<Effort>,
        /// The next station's thinking as a JSON file, {model?, effort?}.
        #[arg(long, conflicts_with_all = ["next_model", "next_effort"])]
        next_file: Option<PathBuf>,
        /// What you ask staff to choose, with needs_human or on a passing plan or
        /// spec: a JSON array of {id, question, why?, options: [{label, effect?, recommended?}],
        /// other?}.
        #[arg(long)]
        decisions_file: Option<PathBuf>,
        /// A review's findings: a JSON array of {severity: blocking|major|minor|nit,
        /// repository?, file, line?, problem, fix}. A blocking or major one fails the review.
        #[arg(long)]
        findings_file: Option<PathBuf>,
        /// A triage's ruling: the related item this one duplicates, with verdict
        /// fail (the board closes it as its duplicate) or needs_human (staff decide).
        #[arg(long, value_name = "KEY")]
        duplicate_of: Option<thrum_protocol::ItemKey>,
    },
    /// What the stations ask staff to choose: the open decisions of every org you are staff
    /// in, or of one.
    Decisions {
        org: Option<String>,
        /// The answered ones instead.
        #[arg(long, conflicts_with = "dropped")]
        answered: bool,
        /// The ones a new run made moot instead.
        #[arg(long)]
        dropped: bool,
    },
    /// Answer a decision of an item: ID is the start of its id or its key (adr-number). Staff
    /// only. The last open decision of a held run runs the station again.
    Decide {
        key: String,
        id: String,
        /// The option, counted from 1 as `show` prints them.
        #[arg(long, conflicts_with = "other", required_unless_present = "other")]
        choice: Option<usize>,
        /// Your own answer, when the decision allows one.
        #[arg(long)]
        other: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Propose a lesson for the station that asked: apply this to future items.
        #[arg(long)]
        lesson: bool,
    },
    /// Choose the model and effort a station runs with on an item, uncapped. Staff only.
    Think {
        key: String,
        /// triage, plan, spec, build, check, review, verify, release or close.
        station: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, value_parser = parse_effort)]
        effort: Option<Effort>,
        /// Clear what you do not set: the step's own, or what an artifact asked, applies again.
        #[arg(long)]
        clear: bool,
    },
    /// Write in an item's conversation, with files.
    Say {
        key: String,
        #[arg(default_value = "")]
        text: String,
        #[arg(long = "file")]
        files: Vec<PathBuf>,
    },
    /// Report a problem with an item in Ship or closed as done: files a bug that
    /// follows it up, in its project and space.
    Followup {
        key: String,
        title: String,
        /// Markdown, what is wrong; `-` reads standard input.
        #[arg(long)]
        body_file: PathBuf,
        /// A screenshot or other file; repeat it.
        #[arg(long = "file")]
        files: Vec<PathBuf>,
    },
    /// Move an item to a column: plan, spec, build, review, test, ship or close. Closing,
    /// failing a test and going back a column need a reason.
    Move {
        key: String,
        to: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Approve what the item waits for: its plan, or its spec.
    Approve { key: String },
    /// Send a station's output back with what should change; it runs again.
    Sendback {
        key: String,
        station: String,
        feedback: String,
    },
    /// Run a station again where the item stands.
    Run { key: String, station: String },
    /// An org's lessons: what its stations learnt from feedback.
    Lessons {
        org: String,
        #[arg(long)]
        station: Option<String>,
        /// proposed, active, rejected or retired.
        #[arg(long)]
        status: Option<String>,
    },
    /// Decide on a lesson, or write one.
    Lesson {
        #[command(subcommand)]
        action: LessonAction,
    },
    /// The org's secrets: list, set, delete, the audit log, the webhook secret.
    /// Staff only; a value is read from standard input or a prompt, never the command line.
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// The org's GitHub connection through the board's GitHub App: status, a
    /// connect link to open in a browser, or forgetting an installation. Staff only.
    Github {
        #[command(subcommand)]
        action: GithubAction,
    },
    /// A station's definition in an org: show it, replace it from a file, or reset it.
    Station {
        #[command(subcommand)]
        action: StationAction,
    },
    /// Skip a station that held the item, with the reason; the column's next one starts.
    Skip {
        key: String,
        station: String,
        #[arg(long)]
        reason: String,
    },
    /// Split an item into parts by hand (a JSON array; a part may take over a pull request).
    Split {
        key: String,
        #[arg(long)]
        parts_file: PathBuf,
    },
    /// Make an item's build wait for another item, or a part stack on another part.
    Block {
        key: String,
        #[arg(long)]
        by: String,
        /// stack (two parts of one item: it builds on the other's branch once that build
        /// passed), merged, verified or released.
        #[arg(long, default_value = "merged", value_parser = ["stack", "merged", "verified", "released"])]
        until: String,
    },
    /// Epics: a goal over items of one project, each keeping its own life cycle.
    /// Staff file and change them; `columns` and `group` set your own board.
    Epic {
        #[command(subcommand)]
        action: EpicAction,
    },
    /// Move an item (with its parts) to a space, or make it internal. Staff only.
    Space {
        key: String,
        /// The space's name, or `internal`.
        space: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Set how soon an item is worked on: urgent, high, normal or low. The board
    /// lists urgent first and runners take its jobs first. Staff only
    Priority {
        key: String,
        priority: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Add and remove an item's labels: `+money -refunds gdpr` (a bare word adds).
    /// Staff only
    Label {
        key: String,
        #[arg(required = true, allow_hyphen_values = true)]
        changes: Vec<String>,
    },
    /// The org's sort file and sort runs: Jev sets an item's type and module
    /// labels, its priority after triage, and the model and effort of its reasoning
    /// stations. Staff only.
    Sort {
        #[command(subcommand)]
        action: SortAction,
    },
    /// The org's board chat: its chat file (staff), and a chat turn's proposals.
    Chat {
        #[command(subcommand)]
        action: ChatCommand,
    },
    /// The org's routines: scheduled agent runs that check outside systems through
    /// MCP servers and propose what they find. Staff only.
    Routine {
        #[command(subcommand)]
        action: RoutineAction,
    },
    /// The org's connections: MCP servers (a Grafana, a GitHub) saved once and
    /// granted to station kinds, the chat and routines. Staff only.
    Connection {
        #[command(subcommand)]
        action: ConnectionAction,
    },
    /// The org's projects: the slug each item names, and its name.
    Projects { org: String },
    /// Drop a link that holds an item, with the reason it no longer holds.
    Unblock {
        key: String,
        blocker: String,
        #[arg(long)]
        reason: String,
    },
}

#[derive(Subcommand)]
enum ChatCommand {
    /// The org's chat file, its version, and whether the board holds Jev's key. Staff only.
    Show { org: String },
    /// Replace the org's chat file from a JSON file (`-` reads standard input); `--clear`
    /// removes it, and the org has no chat. Staff only.
    Set {
        org: String,
        file: Option<PathBuf>,
        #[arg(long, conflicts_with = "file")]
        clear: bool,
    },
    /// Propose a write in a chat turn, as its agent does with the chat token in THRUM_TOKEN:
    /// ACTION is one ChatAction as JSON (`-` reads standard input), e.g.
    /// '{"kind":"say","item":"SB-12","body":"…"}'. It is done only once the person confirms it.
    Propose { turn: uuid::Uuid, action: String },
    /// A member's chat limits: messages per chat, cost per chat, cost per day,
    /// over the chat file's defaults. Without a flag, shows them. A value is a number (0: no
    /// limit) or `default`; what is not given keeps its value. Staff only.
    Limits {
        org: String,
        /// The member's email, or their user id.
        email_or_id: String,
        /// How many messages they may send in one chat.
        #[arg(long, value_parser = thrum_cli::parse_count)]
        messages: Option<thrum_cli::LimitValue>,
        /// What one chat of theirs may cost, in US dollars (e.g. 2.50).
        #[arg(long, value_parser = thrum_cli::parse_usd)]
        chat_usd: Option<thrum_cli::LimitValue>,
        /// What their chats may cost in a day, in US dollars.
        #[arg(long, value_parser = thrum_cli::parse_usd)]
        daily_usd: Option<thrum_cli::LimitValue>,
        /// Every one back to the chat file's default.
        #[arg(long, conflicts_with_all = ["messages", "chat_usd", "daily_usd"])]
        default: bool,
    },
}

#[derive(Subcommand)]
enum SortAction {
    /// The org's sort file, its version, and whether the board holds the OpenRouter key.
    Show { org: String },
    /// Replace the org's sort file from a JSON file (`-` reads standard input); `--clear`
    /// removes it, and the org is no longer sorted.
    Set {
        org: String,
        file: Option<PathBuf>,
        #[arg(long, conflicts_with = "file")]
        clear: bool,
    },
    /// Sort an item now, and show what Jev answered and what changed.
    Run { key: String },
    /// Start a tuning run of the org's sort file now: a text model drafts a better
    /// file from staff's corrections, the examples are replayed through Jev, and a draft that
    /// scores higher becomes a proposal.
    Tune { org: String },
    /// The org's proposals, newest first: scores, regressions, reasons and the changed lines.
    Proposals { org: String },
    /// Accept a proposal (its id or a unique prefix): it becomes the org's next sort file.
    /// `--file` accepts your edit of the draft instead.
    Accept {
        org: String,
        id: String,
        #[arg(long)]
        file: Option<PathBuf>,
        #[arg(long)]
        note: Option<String>,
    },
    /// Reject a proposal (its id or a unique prefix).
    Reject {
        org: String,
        id: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
enum EpicAction {
    /// File an epic: its title, and its goal (the scope, what "done" means) from a file.
    New {
        title: String,
        /// Markdown; `-` reads standard input.
        #[arg(long)]
        body_file: PathBuf,
        /// The project's slug, when the org has several.
        #[arg(long)]
        project: Option<String>,
        /// The space whose reporters and testers may read it; none: internal.
        #[arg(long)]
        space: Option<String>,
        /// The org, when you belong to several.
        #[arg(long)]
        org: Option<String>,
    },
    /// Put items in an epic; with --reason, move them there from the epic they are in.
    Add {
        epic: String,
        #[arg(required = true)]
        keys: Vec<String>,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Take an item out of an epic, with the reason.
    Remove {
        epic: String,
        key: String,
        #[arg(long)]
        reason: String,
    },
    /// Close an epic as won't do, with the reason; its members keep their own life cycle.
    Close {
        epic: String,
        #[arg(long)]
        reason: String,
    },
    /// Reopen an epic closed as won't do.
    Reopen {
        epic: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Show these epics' members in the board's columns, tagged with their epic (the default;
    /// ADR-0041). Your own board only; anyone who reads the epic.
    Columns(EpicChoice),
    /// Keep these epics' members grouped on their epic's card, out of the columns.
    /// Your own board only; anyone who reads the epic.
    Group(EpicChoice),
}

#[derive(clap::Args)]
struct EpicChoice {
    #[arg(required_unless_present = "all", conflicts_with = "all")]
    keys: Vec<String>,
    /// Every epic of the org that you read.
    #[arg(long)]
    all: bool,
    /// The org for --all, when you belong to several.
    #[arg(long)]
    org: Option<String>,
}

#[derive(Subcommand)]
enum LessonAction {
    /// Accept a proposed lesson (by the start of its id), optionally with your own wording.
    Accept {
        org: String,
        id: String,
        #[arg(long)]
        text: Option<String>,
    },
    Reject {
        org: String,
        id: String,
    },
    /// Stop following an accepted lesson.
    Retire {
        org: String,
        id: String,
    },
    /// Write a lesson for a station yourself; it is followed from the next run.
    Add {
        org: String,
        station: String,
        text: String,
    },
}

#[derive(Subcommand)]
enum ConnectionAction {
    /// The org's connections: kind, health, who may use each.
    List { org: String },
    /// One connection: its health, its tools, who may use them, its body.
    Show { org: String, name: String },
    /// Create or replace a connection from a JSON file (docs/api.md `ConnectionBody`).
    Set {
        org: String,
        name: String,
        file: PathBuf,
    },
    /// Delete it; refused while a routine names it.
    Rm { org: String, name: String },
    /// Ask it for its tools now (a command's check waits for a runner with --mcp-commands).
    Check { org: String, name: String },
}

#[derive(Subcommand)]
enum RoutineAction {
    /// The org's routines: when each runs, its last run, what waits.
    List { org: String },
    /// One routine: its body and its latest runs.
    Show { org: String, name: String },
    /// Create or replace a routine from a JSON file (docs/api.md `RoutineBody`).
    Set {
        org: String,
        name: String,
        file: PathBuf,
    },
    /// Turn its schedule off; it still runs by hand.
    Pause { org: String, name: String },
    /// Turn its schedule on again.
    Resume { org: String, name: String },
    /// Delete it with its runs and findings; the items filed from them stay.
    Rm { org: String, name: String },
    /// Run it now.
    Run { org: String, name: String },
    /// A run's report and findings.
    Report { run: String },
    /// The org's findings: those that wait for staff, or of `--status`.
    Findings {
        org: String,
        /// proposed, filed, attached, dismissed or repeat; `all` for every one.
        #[arg(long, default_value = "proposed")]
        status: String,
    },
    /// File a proposed finding as an internal item, in your name.
    File {
        finding: String,
        /// Another project's slug than the routine's.
        #[arg(long)]
        project: Option<String>,
        /// bug, feature or task; the routine's own by default.
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Add a proposed finding to an item's conversation.
    Attach { finding: String, item: String },
    /// Dismiss a proposed finding: not a problem; a repeat of it is proposed no more.
    Dismiss { finding: String },
}

#[derive(Subcommand)]
enum SecretAction {
    /// Names, scope and who set each one; never a value.
    List { org: String },
    /// Set a secret, or rotate its value. The value comes from standard input when it is
    /// piped, else from a prompt.
    Set {
        org: String,
        /// An environment variable name, e.g. STAGE_TOKEN; THRUM_… and CAIRN_… names are the board's own.
        name: String,
        /// The station kinds whose jobs receive it (verify, build, …); repeat it.
        #[arg(long = "station")]
        stations: Vec<String>,
        /// Only this project's items, by slug; the org's of the same name is then shadowed.
        #[arg(long)]
        project: Option<String>,
        /// A job claimed into a person's session receives it too.
        #[arg(long)]
        sessions: bool,
        /// A connection may name it as ${NAME}.
        #[arg(long)]
        connections: bool,
        /// Change who receives it and keep the stored value.
        #[arg(long)]
        keep_value: bool,
    },
    Delete {
        org: String,
        name: String,
        #[arg(long)]
        project: Option<String>,
    },
    /// The org's audit events: secrets set, rotated, deleted, delivered, held back.
    Log {
        org: String,
        /// Only one kind, e.g. secrets_delivered.
        #[arg(long)]
        kind: Option<String>,
    },
    /// Show the org's webhook secret once (an org made by an earlier version), or rotate it.
    Webhook {
        org: String,
        #[arg(long)]
        rotate: bool,
    },
    /// Show the org's handoff secret once (an org made by an earlier version), or rotate it: the
    /// product that signs its reports needs the new one.
    Handoff {
        org: String,
        #[arg(long)]
        rotate: bool,
    },
    /// Seal every secret of the org again under the board's current key, after its host was
    /// given a new THRUM_SECRETS_KEY with the old one as THRUM_SECRETS_KEY_PREVIOUS.
    Rekey { org: String },
}

#[derive(Subcommand)]
enum GithubAction {
    /// The app, its installations, and how each repository is read.
    Status { org: String },
    /// Print the link that installs the app on a GitHub account and connects it to the org.
    Connect { org: String },
    /// Forget an installation; uninstall the app on GitHub too (the answer says where).
    Disconnect { org: String, installation_id: i64 },
}

#[derive(Subcommand)]
enum StationAction {
    Show {
        org: String,
        station: String,
    },
    /// Save the file as the org's new version of the station's definition.
    Set {
        org: String,
        station: String,
        #[arg(long)]
        file: PathBuf,
    },
    /// Go back to the built-in definition.
    Reset {
        org: String,
        station: String,
    },
}

/// A secret's value: standard input when it is piped (one trailing newline dropped), else a
/// prompt that does not echo. Never an argument, which the shell's history and `ps` keep.
fn read_secret(name: &str) -> anyhow::Result<String> {
    use std::io::IsTerminal as _;
    if std::io::stdin().is_terminal() {
        Ok(rpassword::prompt_password(format!("Value of {name}: "))?)
    } else {
        let mut value = String::new();
        std::io::stdin().read_to_string(&mut value)?;
        let value = value.strip_suffix('\n').unwrap_or(&value);
        Ok(value.strip_suffix('\r').unwrap_or(value).to_owned())
    }
}

fn parse_effort(text: &str) -> Result<Effort, String> {
    thrum_cli::parse_effort(text).map_err(|e| e.to_string())
}

fn parse_verdict(text: &str) -> Result<Verdict, String> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|_| "one of pass, fail, needs_human, error".to_owned())
}

fn parse_pair(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((name, value)) if !name.trim().is_empty() => {
            Ok((name.trim().to_owned(), value.trim().to_owned()))
        }
        _ => Err("NAME=VALUE".to_owned()),
    }
}

/// A file's text; `-` reads standard input.
fn read_text(path: &std::path::Path) -> anyhow::Result<String> {
    if path.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        Ok(text)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
    }
}

/// `thrumctl epic columns|group`: one choice for the epics named, or for every epic of the org.
async fn set_epic_board(api: &Api, choice: EpicChoice, in_columns: bool) -> anyhow::Result<()> {
    if choice.org.is_some() && !choice.all {
        anyhow::bail!("--org names the org for --all; with epic keys, leave it out");
    }
    let keys = if choice.all {
        thrum_cli::org_epics(api, choice.org.as_deref()).await?
    } else {
        choice.keys
    };
    let stored = thrum_cli::set_epic_board(api, &keys, in_columns).await?;
    print!("{}", thrum_cli::epic_board_text(&stored));
    Ok(())
}

/// Sign-in, typed here: the password, then a code on an account with a second factor.
async fn password_login(
    server: &str,
    email: &str,
    password_stdin: bool,
) -> anyhow::Result<thrum_cli::Config> {
    let password = if password_stdin {
        let mut p = String::new();
        std::io::stdin().read_to_string(&mut p)?;
        p.trim_end_matches(['\n', '\r']).to_owned()
    } else {
        rpassword::prompt_password(format!("Password for {email}: "))?
    };
    thrum_cli::login_with_factor(server, email, &password, |methods| {
        let totp = methods.iter().any(|m| m == "totp");
        let ask = if totp {
            "Code from your authenticator, or a recovery code: "
        } else {
            "A recovery code: "
        };
        Ok(rpassword::prompt_password(ask)?)
    })
    .await
}

/// This machine's name, for what the app calls the terminal.
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "this machine".to_owned())
}

/// Opens `url` in the person's browser where the system can; the address is printed anyway.
fn open_browser(url: &str) {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        std::process::Command::new("xdg-open")
    };
    let _ = command
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // A setup from before the rename reads its CAIRN_* variables.
    let cli = Cli::from_arg_matches(&thrum_runner::legacy_env::adopt(Cli::command()).get_matches())
        .unwrap_or_else(|e| e.exit());
    match cli.command {
        Command::Login {
            server,
            password,
            email,
            password_stdin,
            name,
            no_browser,
        } => {
            let config = if password || password_stdin || email.is_some() {
                let email = email.context("--password needs --email")?;
                password_login(&server, &email, password_stdin).await?
            } else {
                let name = name.unwrap_or_else(|| format!("thrumctl on {}", host_name()));
                thrum_cli::device_login(&server, &name, |prompt| {
                    eprintln!(
                        "To sign in, approve this terminal in the app:\n\n    {}\n\n\
                         and check that it shows the code  {}\n\n\
                         Waiting (the request expires in {} minutes)…",
                        prompt.url,
                        prompt.user_code,
                        prompt.expires_in / 60
                    );
                    if !no_browser {
                        open_browser(&prompt.url);
                    }
                })
                .await?
            };
            // Replacing a sign-in ends the old session, so it does not linger on the board.
            if let Ok(old) = Config::load()
                && !old.from_env
                && old.token != config.token
            {
                let _ = thrum_cli::logout(&old).await;
            }
            let (path, kept) = config.save()?;
            let who = if config.email.is_empty() {
                String::new()
            } else {
                format!(" as {}", config.email)
            };
            match kept {
                thrum_cli::Kept::Keyring => println!(
                    "Signed in to {}{who}; the token is in the system keyring ({} says so)",
                    config.server,
                    path.display()
                ),
                thrum_cli::Kept::File(why) => {
                    if let Some(why) = why {
                        eprintln!("note: no keyring to keep the token in ({why})");
                    }
                    println!(
                        "Signed in to {}{who}; kept in {} (only you can read it)",
                        config.server,
                        path.display()
                    );
                }
            }
        }
        Command::Logout => {
            let config = Config::load()?;
            if config.from_env {
                anyhow::bail!("THRUM_TOKEN is set: unset it to sign out of the saved sign-in");
            }
            let ended = thrum_cli::logout(&config).await;
            config.forget()?;
            ended?;
            println!("Signed out of {}", config.server);
        }
        Command::Board {
            org,
            needs_you,
            q,
            priority,
            label,
            kind,
            sort,
            epic,
        } => {
            let api = Api::from(&Config::load()?);
            let find = thrum_cli::Find {
                q,
                priority,
                label,
                kind,
                sort,
                epic: epic
                    .as_deref()
                    .map(thrum_cli::EpicFilter::parse)
                    .unwrap_or_default(),
            };
            print!(
                "{}",
                thrum_cli::board(&api, org.as_deref(), needs_you, &find).await?
            );
        }
        Command::Show { key } => {
            let api = Api::from(&Config::load()?);
            print!(
                "{}",
                thrum_cli::show(&api, &thrum_cli::normalize_key(&key)).await?
            );
        }
        Command::Context {
            org,
            project,
            set,
            clear,
            propose,
        } => {
            let api = Api::from(&Config::load()?);
            let change = match (set, clear, propose) {
                (Some(file), _, _) => thrum_cli::ContextChange::Set(std::fs::read_to_string(file)?),
                (None, true, _) => thrum_cli::ContextChange::Clear,
                (None, false, true) => thrum_cli::ContextChange::Propose,
                _ => thrum_cli::ContextChange::Show,
            };
            print!(
                "{}",
                thrum_cli::context(&api, &org, project.as_deref(), change).await?
            );
        }
        Command::Eval { org, floor } => {
            let api = Api::from(&Config::load()?);
            print!("{}", thrum_cli::eval(&api, &org, floor.as_deref()).await?);
        }
        Command::ImportMarks { org, file } => {
            let api = Api::from(&Config::load()?);
            print!("{}", thrum_cli::import_marks(&api, &org, &file).await?);
        }
        Command::Related { key } => {
            let api = Api::from(&Config::load()?);
            print!(
                "{}",
                thrum_cli::related(&api, &thrum_cli::normalize_key(&key)).await?
            );
        }
        Command::Tune {
            org,
            start,
            accept,
            reject,
        } => {
            let api = Api::from(&Config::load()?);
            let action = match (start, accept, reject) {
                (true, _, _) => thrum_cli::TuneAction::Start,
                (_, Some(id), _) => thrum_cli::TuneAction::Decide(id, true),
                (_, _, Some(id)) => thrum_cli::TuneAction::Decide(id, false),
                _ => thrum_cli::TuneAction::Show,
            };
            print!("{}", thrum_cli::tune(&api, &org, action).await?);
        }
        Command::Claim { key, station, dir } => {
            let config = Config::load()?;
            let key = thrum_cli::normalize_key(&key);
            let dir = dir.unwrap_or_else(|| thrum_cli::claim_dir(&key, &station));
            let prompt = thrum_cli::claim(&config, &key, &station, &dir).await?;
            println!(
                "Took the {station} job on {key}. Its brief: {}\nAnswer with: thrumctl submit {} --verdict … --summary … --body-file …",
                prompt.display(),
                dir.display()
            );
        }
        Command::Heartbeat { dir } => {
            thrum_cli::heartbeat(&dir, &Config::load()?).await?;
            println!("Kept.");
        }
        Command::Submit {
            dir,
            verdict,
            summary,
            body_file,
            links,
            model,
            parts_file,
            next_model,
            next_effort,
            next_file,
            decisions_file,
            findings_file,
            duplicate_of,
        } => {
            let body = if body_file.as_os_str() == "-" {
                let mut b = String::new();
                std::io::stdin().read_to_string(&mut b)?;
                b
            } else {
                std::fs::read_to_string(&body_file)
                    .with_context(|| format!("reading {}", body_file.display()))?
            };
            let links = links
                .iter()
                .map(|l| thrum_cli::parse_link(l))
                .collect::<anyhow::Result<Vec<_>>>()?;
            let parts = match &parts_file {
                Some(path) => thrum_cli::plan_parts(thrum_cli::read_parts(path)?)?,
                None => Vec::new(),
            };
            let next = match &next_file {
                Some(path) => {
                    let text = std::fs::read_to_string(path)
                        .with_context(|| format!("reading {}", path.display()))?;
                    Some(
                        serde_json::from_str::<Thinking>(&text)
                            .with_context(|| format!("{}: {{model?, effort?}}", path.display()))?,
                    )
                }
                None if next_model.is_some() || next_effort.is_some() => Some(Thinking {
                    model: next_model,
                    effort: next_effort,
                }),
                None => None,
            };
            let decisions = match &decisions_file {
                Some(path) => thrum_cli::read_decisions(path)?,
                None => Vec::new(),
            };
            let findings = match &findings_file {
                Some(path) => thrum_cli::read_findings(path)?,
                None => Vec::new(),
            };
            let flags = thrum_cli::submit(
                &dir,
                &Config::load()?,
                Answer {
                    verdict,
                    summary,
                    body,
                    links,
                    parts,
                    model,
                    next,
                    decisions,
                    findings,
                    duplicate_of,
                },
            )
            .await?;
            if flags.is_empty() {
                println!("Accepted.");
            } else {
                println!("Accepted, with flags: {}", flags.join("; "));
            }
        }
        Command::Decisions {
            org,
            answered,
            dropped,
        } => {
            let api = Api::from(&Config::load()?);
            let status = match (answered, dropped) {
                (true, _) => "answered",
                (_, true) => "dropped",
                _ => "open",
            };
            print!(
                "{}",
                thrum_cli::decisions(&api, org.as_deref(), status).await?
            );
        }
        Command::Decide {
            key,
            id,
            choice,
            other,
            note,
            lesson,
        } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::decide(
                &api,
                &key,
                &id,
                thrum_cli::Decide {
                    choice,
                    other,
                    note,
                    lesson,
                },
            )
            .await?;
            let open = item["decisions_open"].as_i64().unwrap_or(0);
            let runs = item["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|j| j["station"].as_str())
                .collect::<Vec<_>>();
            println!(
                "Answered.{}{}{}",
                if open > 0 {
                    format!(" {key} has {open} open decision(s) left.")
                } else {
                    String::new()
                },
                if runs.is_empty() {
                    String::new()
                } else {
                    format!(" Queued: {}.", runs.join(", "))
                },
                if lesson {
                    " A lesson is proposed (thrumctl lessons ORG --status proposed)."
                } else {
                    ""
                }
            );
        }
        Command::New {
            kind,
            title,
            body_file,
            project,
            space,
            priority,
            labels,
            context,
            files,
            org,
        } => {
            let api = Api::from(&Config::load()?);
            let item = thrum_cli::new_item(
                &api,
                &thrum_cli::NewItem {
                    org,
                    kind,
                    title,
                    body: read_text(&body_file)?,
                    project,
                    space,
                    priority,
                    labels,
                    context: context.into_iter().collect(),
                    files,
                },
            )
            .await?;
            let key = item["key"].as_str().unwrap_or("?");
            println!(
                "Filed {key} {} in {}; its intake starts: thrumctl show {key}",
                item["title"].as_str().unwrap_or(""),
                item["project"]["slug"].as_str().unwrap_or("its project"),
            );
        }
        Command::Edit {
            key,
            project,
            directive_file,
            context_file,
            verification_file,
        } => {
            let files = [&directive_file, &context_file, &verification_file];
            if files
                .iter()
                .filter(|f| f.as_ref().is_some_and(|p| p.as_os_str() == "-"))
                .count()
                > 1
            {
                anyhow::bail!("only one contract field can read standard input");
            }
            let read = |f: &Option<PathBuf>| f.as_deref().map(read_text).transpose();
            let edit = thrum_cli::ItemEdit {
                project,
                directive: read(&directive_file)?,
                context: read(&context_file)?,
                verification: read(&verification_file)?,
            };
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::edit_item(&api, &key, &edit).await?;
            let mut done = Vec::new();
            if edit.project.is_some() {
                done.push(format!(
                    "is in project {}",
                    item["project"]["slug"].as_str().unwrap_or("?")
                ));
            }
            if edit.directive.is_some() || edit.context.is_some() || edit.verification.is_some() {
                done.push("has its new contract".to_owned());
            }
            println!("{key} {}.", done.join(" and "));
        }
        Command::Say { key, text, files } => {
            let api = Api::from(&Config::load()?);
            thrum_cli::say(&api, &thrum_cli::normalize_key(&key), &text, &files).await?;
            println!("Sent.");
        }
        Command::Followup {
            key,
            title,
            body_file,
            files,
        } => {
            let body = if body_file.as_os_str() == "-" {
                let mut b = String::new();
                std::io::stdin().read_to_string(&mut b)?;
                b
            } else {
                std::fs::read_to_string(&body_file)
                    .with_context(|| format!("reading {}", body_file.display()))?
            };
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::follow_up(&api, &key, &title, &body, &files).await?;
            println!(
                "Filed {} {}, a follow-up of {key}; its chat starts: thrumctl show {}",
                item["key"].as_str().unwrap_or("?"),
                item["title"].as_str().unwrap_or(""),
                item["key"].as_str().unwrap_or("?")
            );
        }
        Command::Move { key, to, reason } => {
            let api = Api::from(&Config::load()?);
            let item = thrum_cli::move_to(
                &api,
                &thrum_cli::normalize_key(&key),
                &to,
                reason.as_deref(),
            )
            .await?;
            println!(
                "{} is {}.",
                item["key"].as_str().unwrap_or(&key),
                item["state"].as_str().unwrap_or("?")
            );
        }
        Command::Approve { key } => {
            let api = Api::from(&Config::load()?);
            let item = thrum_cli::approve(&api, &thrum_cli::normalize_key(&key)).await?;
            println!(
                "{} is {}.",
                item["key"].as_str().unwrap_or(&key),
                item["state"].as_str().unwrap_or("?")
            );
        }
        Command::Sendback {
            key,
            station,
            feedback,
        } => {
            let api = Api::from(&Config::load()?);
            thrum_cli::rerun(
                &api,
                &thrum_cli::normalize_key(&key),
                &station,
                Some(&feedback),
            )
            .await?;
            println!("Sent back; the {station} runs again with your feedback.");
        }
        Command::Split { key, parts_file } => {
            let api = Api::from(&Config::load()?);
            let item = thrum_cli::split(
                &api,
                &thrum_cli::normalize_key(&key),
                thrum_cli::read_parts(&parts_file)?,
            )
            .await?;
            let parts: Vec<&str> = item["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["key"].as_str())
                .collect();
            println!(
                "{} is split into {}.",
                item["key"].as_str().unwrap_or(&key),
                parts.join(", ")
            );
        }
        Command::Think {
            key,
            station,
            model,
            effort,
            clear,
        } => {
            if model.is_none() && effort.is_none() && !clear {
                anyhow::bail!("give --model, --effort or --clear");
            }
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            // A half not given stays as it is, or with --clear goes back to the step's.
            let item = thrum_cli::think(
                &api,
                &key,
                &station,
                thrum_cli::half(model, clear),
                thrum_cli::half(effort, clear),
            )
            .await?;
            match thrum_cli::thinking_of(&item, &station) {
                Some(line) => println!("{key}{line}", line = line.trim_start_matches('-')),
                None => println!("{key}: the {station} thinking is set."),
            }
        }
        Command::Block { key, by, until } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let by = thrum_cli::normalize_key(&by);
            thrum_cli::block(&api, &key, &by, &until).await?;
            if until == "stack" {
                println!("{key} stacks on {by}: its build starts once {by}'s build passed.");
            } else {
                println!("{key}'s build waits for {by} to be {until}.");
            }
        }
        Command::Unblock {
            key,
            blocker,
            reason,
        } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::unblock(&api, &key, &thrum_cli::normalize_key(&blocker), &reason)
                .await?;
            let started = item["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|j| j["station"] == "build");
            println!(
                "{key} no longer waits for {}{}.",
                thrum_cli::normalize_key(&blocker),
                if started { "; its build is queued" } else { "" }
            );
        }
        Command::Priority {
            key,
            priority,
            reason,
        } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::set_priority(&api, &key, &priority, reason.as_deref()).await?;
            println!(
                "{key} is {}.",
                item["priority"].as_str().unwrap_or(&priority)
            );
        }
        Command::Label { key, changes } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::change_labels(&api, &key, &changes).await?;
            let labels: Vec<&str> = item["labels"]
                .as_array()
                .map(|l| l.iter().filter_map(serde_json::Value::as_str).collect())
                .unwrap_or_default();
            if labels.is_empty() {
                println!("{key} has no labels.");
            } else {
                println!("{key}: {}", labels.join(", "));
            }
        }
        Command::Sort { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                SortAction::Show { org } => {
                    let org = org.trim().to_uppercase();
                    print!(
                        "{}",
                        thrum_cli::sort_text(&org, &thrum_cli::sort_show(&api, &org).await?)
                    );
                }
                SortAction::Set { org, file, clear } => {
                    let org = org.trim().to_uppercase();
                    let body = match (file, clear) {
                        (_, true) => serde_json::Value::Null,
                        (None, false) => anyhow::bail!("give the sort file, or --clear"),
                        (Some(path), false) => {
                            let text = if path.as_os_str() == "-" {
                                let mut text = String::new();
                                std::io::stdin().read_to_string(&mut text)?;
                                text
                            } else {
                                std::fs::read_to_string(&path)
                                    .with_context(|| format!("reading {}", path.display()))?
                            };
                            serde_json::from_str(&text).context("the sort file is not JSON")?
                        }
                    };
                    let saved = thrum_cli::sort_set(&api, &org, body).await?;
                    match saved["file"].is_null() {
                        true => println!("{org} has no sort file now: its items are not sorted."),
                        false => println!(
                            "{org} sorts with version {}{}.",
                            saved["version"],
                            if saved["key"] == true {
                                ""
                            } else {
                                "; the board holds no THRUM_OPENROUTER_KEY for it yet"
                            }
                        ),
                    }
                }
                SortAction::Run { key } => {
                    let key = thrum_cli::normalize_key(&key);
                    let run = thrum_cli::sort_run(&api, &key).await?;
                    print!("{}", thrum_cli::sort_run_text(&key, &run));
                }
                SortAction::Tune { org } => {
                    let org = org.trim().to_uppercase();
                    thrum_cli::sort_tune(&api, &org).await?;
                    println!(
                        "A tuning run of {org}'s sort file started; `thrumctl sort proposals {org}` \
                         shows its proposal when the draft scores higher."
                    );
                }
                SortAction::Proposals { org } => {
                    let org = org.trim().to_uppercase();
                    let list = thrum_cli::sort_proposals(&api, &org).await?;
                    print!("{}", thrum_cli::sort_proposals_text(&org, &list));
                }
                SortAction::Accept {
                    org,
                    id,
                    file,
                    note,
                } => {
                    let org = org.trim().to_uppercase();
                    let file = match file {
                        None => None,
                        Some(path) => {
                            let text = std::fs::read_to_string(&path)
                                .with_context(|| format!("reading {}", path.display()))?;
                            Some(serde_json::from_str(&text).context("the sort file is not JSON")?)
                        }
                    };
                    let p = thrum_cli::sort_decide(&api, &org, &id, true, note, file).await?;
                    println!(
                        "Accepted{}: {org} sorts with version {} now.",
                        if p["edited"] == true {
                            " as edited"
                        } else {
                            ""
                        },
                        p["accepted_version"]
                    );
                }
                SortAction::Reject { org, id, note } => {
                    let org = org.trim().to_uppercase();
                    thrum_cli::sort_decide(&api, &org, &id, false, note, None).await?;
                    println!("Rejected; {org}'s sort file stays as it is.");
                }
            }
        }
        Command::Chat { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                ChatCommand::Show { org } => {
                    let org = org.trim().to_uppercase();
                    let view = thrum_cli::chat_show(&api, &org).await?;
                    print!("{}", thrum_cli::chat_text(&org, view.as_ref()));
                }
                ChatCommand::Set { org, file, clear } => {
                    let org = org.trim().to_uppercase();
                    let body = match (file, clear) {
                        (_, true) => serde_json::Value::Null,
                        (None, false) => anyhow::bail!("give the chat file, or --clear"),
                        (Some(path), false) => {
                            let text = read_text(&path)?;
                            serde_json::from_str(&text).context("the chat file is not JSON")?
                        }
                    };
                    let removing = body.is_null();
                    let saved = thrum_cli::chat_set(&api, &org, body).await?;
                    if removing {
                        println!("{org} has no chat file now: its members have no chat.");
                    } else {
                        println!(
                            "{org}'s chat runs on version {}{}.",
                            saved["version"],
                            if saved["key"] == true {
                                ""
                            } else {
                                "; the board holds no THRUM_OPENROUTER_KEY, so every turn runs \
                                 on the file's default"
                            }
                        );
                    }
                }
                ChatCommand::Propose { turn, action } => {
                    let text = if action == "-" {
                        let mut text = String::new();
                        std::io::stdin().read_to_string(&mut text)?;
                        text
                    } else {
                        action
                    };
                    let action: serde_json::Value = serde_json::from_str(&text).context(
                        "the action is not JSON: one object such as \
                         {\"kind\":\"say\",\"item\":\"SB-12\",\"body\":\"…\"}",
                    )?;
                    let proposal = thrum_cli::chat_propose(&api, turn, action).await?;
                    print!("{}", thrum_cli::proposal_text(&proposal));
                }
                ChatCommand::Limits {
                    org,
                    email_or_id,
                    messages,
                    chat_usd,
                    daily_usd,
                    default,
                } => {
                    let org = org.trim().to_uppercase();
                    let change = thrum_cli::LimitsChange {
                        messages,
                        chat_usd,
                        daily_usd,
                        reset: default,
                    };
                    let view = thrum_cli::chat_limits(&api, &org, &email_or_id, change).await?;
                    print!(
                        "{}",
                        thrum_cli::chat_limits_text(&org, email_or_id.trim(), &view)
                    );
                }
            }
        }
        Command::Projects { org } => {
            let api = Api::from(&Config::load()?);
            print!(
                "{}",
                thrum_cli::projects(&api, &org.trim().to_uppercase()).await?
            );
        }
        Command::Space { key, space, reason } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::set_space(&api, &key, &space, reason.as_deref()).await?;
            println!(
                "{key} is {}.",
                match item["space"]["name"].as_str() {
                    Some(name) => format!("in space {name}"),
                    None => "internal".to_owned(),
                }
            );
        }
        Command::Epic { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                EpicAction::New {
                    title,
                    body_file,
                    project,
                    space,
                    org,
                } => {
                    let body = if body_file.as_os_str() == "-" {
                        let mut b = String::new();
                        std::io::stdin().read_to_string(&mut b)?;
                        b
                    } else {
                        std::fs::read_to_string(&body_file)
                            .with_context(|| format!("reading {}", body_file.display()))?
                    };
                    let epic = thrum_cli::new_epic(
                        &api,
                        org.as_deref(),
                        &title,
                        &body,
                        project.as_deref(),
                        space.as_deref(),
                    )
                    .await?;
                    println!(
                        "Filed {} {}; add its members with: thrumctl epic add {} KEY…",
                        epic["key"].as_str().unwrap_or("?"),
                        epic["title"].as_str().unwrap_or(""),
                        epic["key"].as_str().unwrap_or("?")
                    );
                }
                EpicAction::Add { epic, keys, reason } => {
                    let epic = thrum_cli::normalize_key(&epic);
                    let added = thrum_cli::epic_add(&api, &epic, &keys, reason.as_deref()).await?;
                    println!("{} in {epic}.", added.join(", "));
                }
                EpicAction::Remove { epic, key, reason } => {
                    let (epic, key) = (
                        thrum_cli::normalize_key(&epic),
                        thrum_cli::normalize_key(&key),
                    );
                    thrum_cli::epic_remove(&api, &epic, &key, &reason).await?;
                    println!("{key} is out of {epic}.");
                }
                EpicAction::Close { epic, reason } => {
                    let epic = thrum_cli::normalize_key(&epic);
                    thrum_cli::move_to(&api, &epic, "close", Some(&reason)).await?;
                    println!("{epic} is closed as won't do.");
                }
                EpicAction::Reopen { epic, reason } => {
                    let epic = thrum_cli::normalize_key(&epic);
                    let item = thrum_cli::move_to(&api, &epic, "open", reason.as_deref()).await?;
                    println!(
                        "{epic} is {}.",
                        item["state"].as_str().unwrap_or("open").replace('_', " ")
                    );
                }
                EpicAction::Columns(choice) => set_epic_board(&api, choice, true).await?,
                EpicAction::Group(choice) => set_epic_board(&api, choice, false).await?,
            }
        }
        Command::Lessons {
            org,
            station,
            status,
        } => {
            let api = Api::from(&Config::load()?);
            print!(
                "{}",
                thrum_cli::lessons(
                    &api,
                    &org.to_uppercase(),
                    station.as_deref(),
                    status.as_deref()
                )
                .await?
            );
        }
        Command::Lesson { action } => {
            let api = Api::from(&Config::load()?);
            let (org, done) = match action {
                LessonAction::Accept { org, id, text } => {
                    let p = org.to_uppercase();
                    let l =
                        thrum_cli::decide_lesson(&api, &p, &id, "active", text.as_deref()).await?;
                    (p, format!("Accepted: {}", l["text"].as_str().unwrap_or("")))
                }
                LessonAction::Reject { org, id } => {
                    let p = org.to_uppercase();
                    thrum_cli::decide_lesson(&api, &p, &id, "rejected", None).await?;
                    (p, "Rejected.".to_owned())
                }
                LessonAction::Retire { org, id } => {
                    let p = org.to_uppercase();
                    thrum_cli::decide_lesson(&api, &p, &id, "retired", None).await?;
                    (p, "Retired; the station no longer follows it.".to_owned())
                }
                LessonAction::Add { org, station, text } => {
                    let p = org.to_uppercase();
                    thrum_cli::add_lesson(&api, &p, &station, &text).await?;
                    (
                        p,
                        format!("The {station} station follows it from its next run."),
                    )
                }
            };
            println!("{org}: {done}");
        }
        Command::Github { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                GithubAction::Status { org } => {
                    print!(
                        "{}",
                        thrum_cli::github_status(&api, &org.to_uppercase()).await?
                    );
                }
                GithubAction::Connect { org } => {
                    let org = org.to_uppercase();
                    let (url, expires) = thrum_cli::github_connect(&api, &org).await?;
                    println!(
                        "Open this link to install the board's GitHub App and connect it to {org} \
                         (good until {expires}):\n{url}"
                    );
                }
                GithubAction::Disconnect {
                    org,
                    installation_id,
                } => {
                    let org = org.to_uppercase();
                    println!(
                        "{}",
                        thrum_cli::github_disconnect(&api, &org, installation_id).await?
                    );
                }
            }
        }
        Command::Connection { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                ConnectionAction::List { org } => {
                    print!(
                        "{}",
                        thrum_cli::connections(&api, &org.trim().to_uppercase()).await?
                    );
                }
                ConnectionAction::Show { org, name } => {
                    let org = org.trim().to_uppercase();
                    print!("{}", thrum_cli::connection_show(&api, &org, &name).await?);
                }
                ConnectionAction::Set { org, name, file } => {
                    let org = org.trim().to_uppercase();
                    let text = read_text(&file)?;
                    let body: serde_json::Value =
                        serde_json::from_str(&text).context("the connection is not JSON")?;
                    thrum_cli::connection_set(&api, &org, &name, body).await?;
                    println!(
                        "{org}: {name} is saved. `thrumctl connection check {org} {name}` asks it \
                         for its tools."
                    );
                }
                ConnectionAction::Rm { org, name } => {
                    let org = org.trim().to_uppercase();
                    thrum_cli::connection_delete(&api, &org, &name).await?;
                    println!("{org}: {name} is deleted.");
                }
                ConnectionAction::Check { org, name } => {
                    let org = org.trim().to_uppercase();
                    let c = thrum_cli::connection_check(&api, &org, &name).await?;
                    print!("{}", thrum_cli::connection_text(&c));
                }
            }
        }
        Command::Routine { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                RoutineAction::List { org } => {
                    print!(
                        "{}",
                        thrum_cli::routines(&api, &org.trim().to_uppercase()).await?
                    );
                }
                RoutineAction::Show { org, name } => {
                    let org = org.trim().to_uppercase();
                    print!("{}", thrum_cli::routine_show(&api, &org, &name).await?);
                }
                RoutineAction::Set { org, name, file } => {
                    let org = org.trim().to_uppercase();
                    let text = read_text(&file)?;
                    let body: serde_json::Value =
                        serde_json::from_str(&text).context("the routine is not JSON")?;
                    let saved = thrum_cli::routine_set(&api, &org, &name, body).await?;
                    println!(
                        "{org}: {name} is saved; next run {}.",
                        saved["next_run_at"].as_str().unwrap_or("only by hand")
                    );
                }
                RoutineAction::Pause { org, name } => {
                    let org = org.trim().to_uppercase();
                    thrum_cli::routine_enable(&api, &org, &name, false).await?;
                    println!("{org}: {name} is paused; it runs only by hand.");
                }
                RoutineAction::Resume { org, name } => {
                    let org = org.trim().to_uppercase();
                    let saved = thrum_cli::routine_enable(&api, &org, &name, true).await?;
                    println!(
                        "{org}: {name} runs again; next {}.",
                        saved["next_run_at"].as_str().unwrap_or("?")
                    );
                }
                RoutineAction::Rm { org, name } => {
                    let org = org.trim().to_uppercase();
                    thrum_cli::routine_delete(&api, &org, &name).await?;
                    println!("{org}: {name} is deleted.");
                }
                RoutineAction::Run { org, name } => {
                    let org = org.trim().to_uppercase();
                    let run = thrum_cli::routine_run(&api, &org, &name).await?;
                    let id = run["id"].as_str().unwrap_or("?");
                    println!(
                        "{org}: {name} is queued for a runner that runs routines; \
                         `thrumctl routine report {id}` shows it."
                    );
                }
                RoutineAction::Report { run } => {
                    print!("{}", thrum_cli::routine_report(&api, run.trim()).await?);
                }
                RoutineAction::Findings { org, status } => {
                    let org = org.trim().to_uppercase();
                    let status = Some(status.trim()).filter(|s| *s != "all");
                    print!("{}", thrum_cli::routine_findings(&api, &org, status).await?);
                }
                RoutineAction::File {
                    finding,
                    project,
                    kind,
                    title,
                } => {
                    let f = thrum_cli::finding_file(
                        &api,
                        finding.trim(),
                        project.as_deref(),
                        kind.as_deref(),
                        title.as_deref(),
                    )
                    .await?;
                    println!(
                        "Filed {}: {}",
                        f["item"]["key"].as_str().unwrap_or("?"),
                        f["item"]["title"].as_str().unwrap_or("?")
                    );
                }
                RoutineAction::Attach { finding, item } => {
                    let item = item.trim().to_uppercase();
                    thrum_cli::finding_attach(&api, finding.trim(), &item).await?;
                    println!("Added to {item}'s conversation.");
                }
                RoutineAction::Dismiss { finding } => {
                    thrum_cli::finding_dismiss(&api, finding.trim()).await?;
                    println!("Dismissed.");
                }
            }
        }
        Command::Secret { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                SecretAction::List { org } => {
                    print!("{}", thrum_cli::secrets(&api, &org.to_uppercase()).await?);
                }
                SecretAction::Set {
                    org,
                    name,
                    stations,
                    project,
                    sessions,
                    connections,
                    keep_value,
                } => {
                    let value = if keep_value {
                        None
                    } else {
                        Some(read_secret(&name)?)
                    };
                    let org = org.to_uppercase();
                    let s = thrum_cli::set_secret(
                        &api,
                        &org,
                        &name,
                        project.as_deref(),
                        &stations,
                        sessions,
                        connections,
                        value.as_deref(),
                    )
                    .await?;
                    println!(
                        "{org}: {name} is set for {}{}.",
                        s["project"].as_str().unwrap_or("every project"),
                        if s["board_own"].as_bool() == Some(true) {
                            ", for the board itself".to_owned()
                        } else if s["connections"].as_bool() == Some(true) {
                            format!(", given to {} and connections", s["stations"])
                        } else {
                            format!(", given to {}", s["stations"])
                        }
                    );
                }
                SecretAction::Delete { org, name, project } => {
                    let org = org.to_uppercase();
                    thrum_cli::delete_secret(&api, &org, &name, project.as_deref()).await?;
                    println!("{org}: {name} is deleted.");
                }
                SecretAction::Log { org, kind } => {
                    print!(
                        "{}",
                        thrum_cli::org_events(&api, &org.to_uppercase(), kind.as_deref()).await?
                    );
                }
                SecretAction::Webhook { org, rotate } => {
                    let org = org.to_uppercase();
                    let secret = thrum_cli::org_hmac(&api, &org, "webhook", rotate).await?;
                    println!("{org}'s webhook secret (shown this once): {secret}");
                }
                SecretAction::Handoff { org, rotate } => {
                    let org = org.to_uppercase();
                    let secret = thrum_cli::org_hmac(&api, &org, "handoff", rotate).await?;
                    println!("{org}'s handoff secret (shown this once): {secret}");
                }
                SecretAction::Rekey { org } => {
                    let org = org.to_uppercase();
                    print!("{}", thrum_cli::rekey(&api, &org).await?);
                }
            }
        }
        Command::Station { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                StationAction::Show { org, station } => {
                    print!(
                        "{}",
                        thrum_cli::station(&api, &org.to_uppercase(), &station).await?
                    );
                }
                StationAction::Set { org, station, file } => {
                    let body = std::fs::read_to_string(&file)
                        .with_context(|| format!("reading {}", file.display()))?;
                    let s =
                        thrum_cli::set_station(&api, &org.to_uppercase(), &station, Some(&body))
                            .await?;
                    println!(
                        "The {station} station now runs version {}.",
                        s["definition"]["version"].as_str().unwrap_or("?")
                    );
                }
                StationAction::Reset { org, station } => {
                    thrum_cli::set_station(&api, &org.to_uppercase(), &station, None).await?;
                    println!("The {station} station runs its built-in definition again.");
                }
            }
        }
        Command::Skip {
            key,
            station,
            reason,
        } => {
            let api = Api::from(&Config::load()?);
            thrum_cli::skip(&api, &thrum_cli::normalize_key(&key), &station, &reason).await?;
            println!("Skipped the {station}; the column's next station runs.");
        }
        Command::Run { key, station } => {
            let api = Api::from(&Config::load()?);
            thrum_cli::rerun(&api, &thrum_cli::normalize_key(&key), &station, None).await?;
            println!("The {station} is queued.");
        }
    }
    Ok(())
}
