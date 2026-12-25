//! `thrumctl`: the thrum board from a terminal or a Claude Code session.

use std::io::Read as _;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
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
        /// Every finished epic and every closed item: by default the board leaves out done and
        /// won't do epics and items closed longer ago than the org's window.
        #[arg(long)]
        closed: bool,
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
        /// Drive it from this session from the start: no runner takes its triage or
        /// any later job; answer each with `thrumctl post`. Staff only.
        #[arg(long)]
        drive: bool,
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
        /// Draft a proposal of the org's next version now (it waits for staff).
        #[arg(long, conflicts_with_all = ["proposals", "accept", "reject"])]
        propose: bool,
        /// The org's proposals, newest first, each open one's draft in full.
        #[arg(long, conflicts_with_all = ["set", "clear", "accept", "reject"])]
        proposals: bool,
        /// Accept the proposal whose id starts with ID: it becomes the org's next version.
        #[arg(long, value_name = "ID", conflicts_with_all = ["set", "clear", "reject"])]
        accept: Option<String>,
        /// With --accept: your edit of the draft instead (`-` reads standard input).
        #[arg(long, value_name = "FILE", requires = "accept")]
        file: Option<PathBuf>,
        /// Reject the proposal whose id starts with ID.
        #[arg(long, value_name = "ID", conflicts_with_all = ["set", "clear"])]
        reject: Option<String>,
        /// Why, with --accept or --reject.
        #[arg(long)]
        note: Option<String>,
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
    /// An item's review findings and what became of each. Staff only.
    Findings { key: String },
    /// Mark a review finding wrong, or restore it. Staff only.
    Finding {
        #[command(subcommand)]
        action: FindingAction,
    },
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
    /// Drive an item from this session: no runner takes its jobs, nor its parts',
    /// while the drive holds. Your claims, answers, approvals and moves on it renew it; four
    /// hours without one and it lapses, and the runners continue. Staff only.
    Drive {
        key: String,
        /// Hand it back to the runners now.
        #[arg(long)]
        release: bool,
    },
    /// Answer a station's job from this session, with `submit`'s options: the job
    /// this session took with `thrumctl claim` when it started the work, or else claim it and
    /// answer at once. With --approve, a passing plan or spec is approved too. Staff only.
    Post {
        key: String,
        station: String,
        /// Approve what the answer passed (a plan or a spec) once it is accepted.
        #[arg(long)]
        approve: bool,
        #[command(flatten)]
        answer: AnswerArgs,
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
    /// Answer a claimed job with exactly one artifact. The files in DIR/out (screenshots,
    /// logs) are attached to it.
    Submit {
        dir: PathBuf,
        #[command(flatten)]
        answer: AnswerArgs,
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
    /// only. The last open decision of a held run runs the station again. With --recommended
    /// and no ID: every open decision of the item that has a recommended option, at once.
    Decide {
        key: String,
        #[arg(required_unless_present = "recommended")]
        id: Option<String>,
        /// The option, counted from 1 as `show` prints them.
        #[arg(
            long,
            conflicts_with = "other",
            required_unless_present_any = ["other", "recommended"]
        )]
        choice: Option<usize>,
        /// Your own answer, when the decision allows one.
        #[arg(long)]
        other: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Propose a lesson for the station that asked: apply this to future items.
        #[arg(long)]
        lesson: bool,
        /// Answer every open decision of the item that has a recommended option with that
        /// option: the ordinary answer, one per decision, as you. Prints each question → the
        /// option taken, and lists the decisions left open because none is recommended.
        #[arg(long, conflicts_with_all = ["id", "choice", "other", "note", "lesson"])]
        recommended: bool,
        /// With --recommended: print what would be answered, and answer nothing.
        #[arg(long, conflicts_with_all = ["id", "choice", "other", "note", "lesson"])]
        dry_run: bool,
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
    /// failing a test and going back a column need a reason. Staff ship work done outside
    /// the board from any open column with `ship --reason`, naming its pull requests (a link,
    /// owner/name#12 or api#12); once they are released it closes as done. Staff
    /// send work built in a session of their own from Plan or Spec to Review with `review
    /// --reason "api#12, web#3"`: the check and the review run on those pull requests, one part
    /// per pull request when it names several; give it a Verification with `edit
    /// KEY --verification-file F`.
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
    /// Run a station again where the item stands. With --here, the check, the review or the
    /// verify runs on this machine as a runner runs it: a fresh Claude Code session
    /// that knows nothing of this one, the verifiers, the review on GitHub, and the answer.
    Run {
        key: String,
        station: String,
        #[arg(long)]
        here: bool,
        /// A command --here's agent may run, as Claude Code writes it (`Bash(cargo test:*)`);
        /// repeat it. Without any, the rules in `~/.config/thrum/allow` (one per line), else a
        /// runner's defaults. Give it what your runners have: a verify needs the stage sign-in's.
        #[arg(long = "allow", requires = "here")]
        allowed: Vec<String>,
        /// GitHub's API, where --here posts the review.
        #[arg(
            long,
            env = "THRUM_GITHUB_API",
            default_value = "https://api.github.com",
            hide = true
        )]
        github_api: String,
        /// The token --here reads CI and posts the review with; without one, `gh`'s own login.
        #[arg(long, env = "THRUM_GITHUB_TOKEN", hide_env_values = true, hide = true)]
        github_token: Option<String>,
    },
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
    /// How you see the board, on every app and device: `flat` puts every epic's
    /// members in their columns with no epic cards, `epics` shows the epic cards first; with
    /// neither, what it is.
    View { mode: Option<String> },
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
    /// A project's feature map: its app's screens (some inside others),
    /// how to reach each, the actions that lead from one to the next, and named flows through
    /// them, kept by verify runs and surveys; the stations read it. Staff only.
    Map {
        #[command(subcommand)]
        action: MapAction,
    },
    /// A project's features: what each repository defines in `.thrum/features/`,
    /// read from its default branch, with their problems and what verify last proved of each
    /// sub-feature; and the upkeep that keeps them honest. Staff only.
    Features {
        #[command(subcommand)]
        action: FeaturesAction,
    },
    /// The project interface: what a repository holds under `.thrum/`. Reads the
    /// checkout only, never the board.
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// The org's workflow: its columns' stations and its moves.
    Workflow {
        #[command(subcommand)]
        action: WorkflowAction,
    },
    /// The org's projects: the slug each item names, and its name.
    Projects { org: String },
    /// One project's settings: how much of an item's way staff hold. `set` is staff's.
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// Drop a link that holds an item, with the reason it no longer holds.
    Unblock {
        key: String,
        blocker: String,
        #[arg(long)]
        reason: String,
    },
    /// Read a station's artifact in full (a plan, a spec, a review and its findings): by its
    /// id, or by an item key and a station for its latest one (`thrumctl artifact AC-12 spec`).
    Artifact {
        /// An artifact id, or an item key.
        what: String,
        /// The station, with an item key: plan, spec, build, review, …
        station: Option<String>,
        /// The artifact as the board holds it, in JSON.
        #[arg(long)]
        json: bool,
    },
    /// Search an org's items like a text you write, by meaning and by words, best first.
    Search {
        org: String,
        /// What to look for: a problem, a fix, an identifier such as AC-12.
        query: Vec<String>,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// Save a file of an item's conversation (`KEY MESSAGE N`, N from 0, as `show` lists
    /// them), or of an artifact (`--artifact ID NAME`).
    Download {
        /// An item key, or with --artifact the artifact's id.
        what: String,
        /// The message's id, or with --artifact the file's name.
        which: String,
        /// Which of the message's files, from 0.
        n: Option<u32>,
        #[arg(long)]
        artifact: bool,
        /// Where to save it: a file, or a directory (the current one by default).
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
    },
    /// Rule an item a duplicate of another, as a triage does: an open one closes as won't do
    /// with the link; one closed as done follows the original up. Staff only.
    Duplicate { key: String, of: String },
    /// Where the org's jobs labelled `github` start: a GitHub Actions workflow with input
    /// `job_id`. Without flags, shows it. Staff only.
    Dispatch {
        org: String,
        /// owner/name of the repository holding the workflow.
        #[arg(long, requires_all = ["workflow", "git_ref", "token_env"], conflicts_with = "clear")]
        repo: Option<String>,
        /// The workflow file, e.g. thrum-station.yml.
        #[arg(long, requires = "repo")]
        workflow: Option<String>,
        /// The branch or tag it runs on.
        #[arg(long = "ref", requires = "repo")]
        git_ref: Option<String>,
        /// The GitHub token's name: an org secret, else the board host's variable.
        #[arg(long, requires = "repo")]
        token_env: Option<String>,
        /// Start no workflow: jobs labelled github wait for a runner with the label.
        #[arg(long)]
        clear: bool,
    },
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Check the checkout's `.thrum/` (config.toml, commands, contract-paths, features,
    /// review-eval): every problem, one per line, and exit 1 when there is any.
    Check {
        /// The checkout; the current directory by default.
        dir: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum FeaturesAction {
    /// The features by area: a mark per sub-feature (✓ proved, ✗ failed, ! unreachable, - not
    /// run, · untested), when each was last proved and by which item, and every problem.
    List { org: String, project: String },
    /// One feature: its sub-features' latest results, the notes verify runs proposed, its
    /// file.
    Show {
        org: String,
        project: String,
        id: String,
        /// Its repository, when two define it.
        #[arg(long)]
        repository: Option<String>,
    },
    /// Read every repository's features from its default branch now.
    Refresh { org: String, project: String },
    /// Start an upkeep now: it reads the source and the live app and opens a draft pull
    /// request with corrected feature files.
    Upkeep { org: String, project: String },
    /// The project's upkeeps, newest first, with their pull requests and findings.
    Upkeeps { org: String, project: String },
}

#[derive(Subcommand)]
enum FlowAction {
    /// One flow's steps, each with where its action leads and why it no longer holds.
    Show {
        org: String,
        project: String,
        flow: String,
    },
    /// Change a flow, or add one (with --title and its steps). A field you change is yours: a
    /// run that walks it otherwise proposes instead.
    Edit {
        org: String,
        project: String,
        flow: String,
        #[arg(long)]
        title: Option<String>,
        /// What it does; "" clears it.
        #[arg(long)]
        summary: Option<String>,
        /// Its steps, all of them, in order, one per flag: 'invoices: + Travel Invoice',
        /// 'invoices-new: | Choose a Branch' (a step that takes no action), 'invoice: Refund |
        /// only on a submitted invoice'.
        #[arg(long = "step", value_name = "STEP")]
        steps: Vec<String>,
    },
    /// Remove a flow; its screens and their actions stay.
    Rm {
        org: String,
        project: String,
        flow: String,
    },
    /// Take what a run walked of a field (title, summary, steps): it replaces yours.
    Accept {
        org: String,
        project: String,
        flow: String,
        field: String,
    },
    /// Drop what a run walked of a field: yours stays.
    Dismiss {
        org: String,
        project: String,
        flow: String,
        field: String,
    },
    /// What changed of the flow, newest first.
    History {
        org: String,
        project: String,
        flow: String,
    },
}

#[derive(Subcommand)]
enum MapAction {
    /// Each entry's status, title, how to reach it and its last run, each screen under the
    /// one it lives in, and what the last survey did not open; or one entry in full, with its
    /// actions and where each leads.
    Show {
        org: String,
        project: String,
        entry: Option<String>,
    },
    /// Change an entry, or add one (with --title). A field you change is yours: a run that sees
    /// it otherwise proposes its value instead. An empty value clears a field.
    Edit {
        org: String,
        project: String,
        entry: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        area: Option<String>,
        /// Its path from the app's base address: /accounting/invoices.
        #[arg(long)]
        url: Option<String>,
        /// The labels clicked to reach it: "Accounting > Invoices".
        #[arg(long)]
        menu: Option<String>,
        /// What it shows.
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        notes: Option<String>,
        /// page, record, tab, dialog or form.
        #[arg(long)]
        kind: Option<String>,
        /// The entry it lives in, by its slug; "" makes it a screen of its own.
        #[arg(long)]
        parent: Option<String>,
        /// How it is reached from its parent: 'click the "Ticket" tile'.
        #[arg(long)]
        step: Option<String>,
        /// Its actions, all of them, one per flag: 'Save as Draft ! → invoice: saved as a
        /// draft | Customer is disabled until a Branch is chosen'. Only the label is needed;
        /// [kind] names the control (menu, button, tab, tile, row, link, shortcut), ! one that
        /// changes data, → where it leads and in what state, | what a person must know first.
        #[arg(long = "action", value_name = "ACTION")]
        actions: Vec<String>,
        /// More fields as a JSON file of docs/api.md `EntryEdit` (fields, actions, shortcuts,
        /// api); the flags above win over it.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Mark an entry seen, or stale with why.
    Mark {
        org: String,
        project: String,
        entry: String,
        /// seen or stale.
        status: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Take a run's proposal of a field: it replaces yours, and runs keep the field again.
    Accept {
        org: String,
        project: String,
        entry: String,
        field: String,
    },
    /// Drop a run's proposal of a field: yours stays.
    Dismiss {
        org: String,
        project: String,
        entry: String,
        field: String,
    },
    /// Remove an entry; a run that reaches it again adds it anew.
    Rm {
        org: String,
        project: String,
        entry: String,
    },
    /// What changed, newest first: of one entry, or of the whole map.
    History {
        org: String,
        project: String,
        entry: Option<String>,
    },
    /// The project's flows: named paths through the screens' actions, recorded by
    /// the verify that walked them and named by staff.
    Flows { org: String, project: String },
    /// One flow: show, write, remove it, or take or drop what a run walked otherwise.
    Flow {
        #[command(subcommand)]
        action: FlowAction,
    },
    /// Walk the project's app now (looking only, exploring first) with verify's browser and
    /// sign-in, on a
    /// runner that takes tasks and carries the schedule's runner labels (never set: those of
    /// the workflow's verify step).
    Survey { org: String, project: String },
    /// The project's surveys, newest first.
    Surveys { org: String, project: String },
    /// One survey's report.
    Report { survey: String },
    /// When surveys run by themselves and what one may spend; the settings not named keep
    /// their value.
    Schedule {
        org: String,
        project: String,
        /// Five cron fields, at most daily: "0 6 * * 1".
        #[arg(long, conflicts_with = "by_hand")]
        cron: Option<String>,
        /// Surveys only when started by hand.
        #[arg(long)]
        by_hand: bool,
        /// An IANA time zone for the schedule.
        #[arg(long)]
        timezone: Option<String>,
        /// The ceiling of one survey in US dollars (2.50).
        #[arg(long)]
        max_usd: Option<String>,
        /// The most turns one survey may take, 1 to 400 (150 by default).
        #[arg(long)]
        max_turns: Option<u32>,
        /// The labels a runner needs to take a survey, comma-separated (`stage-access`);
        /// `none` for any runner that takes tasks. Never set, a survey takes the labels of the
        /// workflow's verify step, since it reaches stage as verify does.
        #[arg(long)]
        runner_labels: Option<String>,
    },
}

#[derive(Subcommand)]
enum WorkflowAction {
    /// Who files, each column's stations in order, and every move with who makes it.
    Show { org: String },
    /// Add every move of the board's standard workflow the org's lacks (same from and to),
    /// keeping its stations, budgets, models and own moves; prints what it added, and changes
    /// nothing when it lacks none. Staff only. A deploy never changes an org's workflow: this
    /// is how it gets the standard's new moves.
    AddStandardMoves { org: String },
    /// What one run of a station may spend. With --usd, --minutes or --tokens: change what is
    /// named on STATION's step, keep the rest of the workflow, and print the step's budget
    /// before and after (staff only). With none of them: the budgets of every step. A runner
    /// stops a run at its dollars and at its minutes.
    Budget {
        org: String,
        /// triage, plan, spec, build, check, review, verify, release or close.
        station: Option<String>,
        /// Dollars for one run (10, 2.50); 0 is no dollar ceiling.
        #[arg(long, value_name = "DOLLARS", value_parser = thrum_cli::parse_budget_usd, requires = "station")]
        usd: Option<u64>,
        /// Minutes for one run, at least 1.
        #[arg(long, value_parser = thrum_cli::parse_budget_minutes, requires = "station")]
        minutes: Option<u64>,
        /// Tokens for one run, at least 1.
        #[arg(long, value_parser = thrum_cli::parse_budget_tokens, requires = "station")]
        tokens: Option<u64>,
    },
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Its settings and repositories.
    Show { org: String, slug: String },
    /// Change the settings given, each `true` or `false`; the others keep their value.
    Set {
        org: String,
        slug: String,
        /// Staff approve each plan; `false`: a plan that passes with no open decision takes
        /// the item to Spec by itself, and staff approve the spec only.
        #[arg(long, value_name = "true|false")]
        approve_plans: Option<bool>,
        /// The board marks a passing build's draft pull requests ready for review, and the
        /// item moves to Review.
        #[arg(long, value_name = "true|false")]
        ready_after_build: Option<bool>,
        /// A failing review sends the item back to Build by itself.
        #[arg(long, value_name = "true|false")]
        auto_fix: Option<bool>,
        /// A passing verification moves the item from Test to Ship.
        #[arg(long, value_name = "true|false")]
        ship_on_verify: Option<bool>,
        /// The build's agent resolves a merge conflict that touches no contract file; off, a
        /// person resolves every one.
        #[arg(long, value_name = "true|false")]
        agent_resolves_conflicts: Option<bool>,
        /// The board merges a pull request whose check and review passed on its head and that
        /// touches no contract file; off, a person merges every one.
        #[arg(long, value_name = "true|false")]
        merge_after_review: Option<bool>,
        /// Where a repository's stage says what commit it runs, so verify waits for the
        /// deploy: `repository=url#/json/pointer` (the pointer `/git_sha` when left
        /// out); `repository=` removes it. Give it once per repository.
        #[arg(long, value_name = "REPOSITORY=URL#POINTER")]
        doctor: Vec<String>,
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
    /// '{"kind":"say","item":"AC-12","body":"…"}'. It is done only once the person confirms it.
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
    /// Show these epics' members in the board's columns, tagged with their epic (the
    /// default). Your own board only; anyone who reads the epic.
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
enum FindingAction {
    /// The finding was wrong: its outcome is `wrong` whatever the board judged.
    Wrong {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Clear a wrong mark: the board's judgment counts again.
    Restore { id: String },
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
        /// An environment variable name, e.g. STAGE_TOKEN; THRUM_… names are the board's own.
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
/// What a claimed job is answered with: `submit` and `post` take the same.
#[derive(clap::Args, Debug)]
struct AnswerArgs {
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
    /// other?, answered?}. `answered: {answer, note?}` records the person's answer given in
    /// this session: an option's label, or their own words when `other` allows.
    #[arg(long)]
    decisions_file: Option<PathBuf>,
    /// A review's findings: a JSON array of {severity: blocking|major|minor|nit,
    /// repository?, file, line?, locations?: [{file, line?}], problem, fix}; `locations` are the
    /// other places of the same problem. A blocking or major one fails the review. A
    /// session's findings are not verified, and `verification` is the runner's alone.
    #[arg(long)]
    findings_file: Option<PathBuf>,
    /// A fix round's review: one status for each of the job's last-review findings,
    /// a JSON array of {finding: n from 1, status: fixed|not_fixed|not_applicable, reason?};
    /// a reason unless fixed, and the body needs a `## Previous findings` section.
    #[arg(long, value_name = "FILE")]
    previous_findings: Option<PathBuf>,
    /// A triage's ruling: the related item this one duplicates, with verdict
    /// fail (the board closes it as its duplicate) or needs_human (staff decide).
    #[arg(long, value_name = "KEY")]
    duplicate_of: Option<thrum_protocol::ItemKey>,
    /// A verify's observations of the app: `{ "screens": [{slug,
    /// reached, title?, kind?, parent?, step?, url?, menu?, summary?, fields?, actions?:
    /// [{label, kind?, to?, state?, changes_data?, condition?}], …}], "flows"?: [{slug,
    /// title?, steps: [{entry, action?, note?}]}] }`, the screens alone as an array, or a
    /// whole feature-map/v2 (or v1) file, attached as feature-map.json; the board keeps
    /// the project's feature map with it.
    #[arg(long)]
    feature_map_file: Option<PathBuf>,
    /// What a passing plan or spec says the item's build waits for: a JSON
    /// array of {key, until?: merged|verified|released, reason}. The board holds the build
    /// until each item gets there; staff see the wait and may drop it.
    #[arg(long)]
    waits_file: Option<PathBuf>,
    /// What a verify proved of the features its job names: `{ "features": [{id,
    /// repository?, sub_features: [{id, status: proved|failed|unreachable|not_run,
    /// entry_points?, evidence?, requests?, second_view?, reason?}]}], "notes"?: [{feature,
    /// kind: drift|gotcha, text}] }`, attached as feature-results.json; the verdict follows
    /// it.
    #[arg(long)]
    feature_results_file: Option<PathBuf>,
    /// The features a passing spec's change touches: a JSON array of {id,
    /// repository?, change: add|change|remove|uses, sub_features?}.
    #[arg(long)]
    features_file: Option<PathBuf>,
}
/// Answer the job claimed in `dir` with `args`, its out directory's files attached: the flags
/// the board raised.
async fn submit_answer(
    dir: &std::path::Path,
    config: &Config,
    args: AnswerArgs,
) -> anyhow::Result<Vec<String>> {
    let AnswerArgs {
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
        previous_findings,
        duplicate_of,
        feature_map_file,
        waits_file,
        feature_results_file,
        features_file,
    } = args;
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
    let previous_findings = match &previous_findings {
        Some(path) => thrum_cli::read_previous_findings(path)?,
        None => Vec::new(),
    };
    let feature_map = match &feature_map_file {
        Some(path) => Some(thrum_cli::feature_map_file(&read_text(path)?)?),
        None => None,
    };
    let waits_for = match &waits_file {
        Some(path) => thrum_cli::read_waits(path)?,
        None => Vec::new(),
    };
    let feature_results = match &feature_results_file {
        Some(path) => Some(thrum_cli::feature_results_file(&read_text(path)?)?),
        None => None,
    };
    let features = match &features_file {
        Some(path) => thrum_cli::read_feature_changes(path)?,
        None => Vec::new(),
    };
    let flags = thrum_cli::submit_with_files(
        dir,
        config,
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
            previous_findings,
            duplicate_of,
            waits_for,
            features,
        },
        feature_map,
        feature_results,
    )
    .await?;
    Ok(flags)
}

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
    // The board's tools for the agent of `run --here`, started by Claude Code as a runner's are.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return thrum_runner::mcp::serve(thrum_runner::mcp::ToolBoard::from_env()?).await;
    }
    let cli = Cli::parse();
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
            closed,
        } => {
            let api = Api::from(&Config::load()?);
            let find = thrum_cli::Find {
                closed,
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
        Command::Config {
            action: ConfigAction::Check { dir },
        } => {
            let dir = dir.unwrap_or_else(|| PathBuf::from("."));
            match thrum_runner::project::check(&dir) {
                Ok(()) => println!("ok: .thrum/ holds"),
                Err(problems) => {
                    for p in &problems {
                        println!("{p}");
                    }
                    std::process::exit(1);
                }
            }
        }
        Command::View { mode } => {
            let api = Api::from(&Config::load()?);
            let flat = match mode.as_deref().map(str::to_lowercase).as_deref() {
                None => thrum_cli::board_flat(&api).await?,
                Some("flat") => thrum_cli::set_board_flat(&api, true).await?,
                Some("epics") => thrum_cli::set_board_flat(&api, false).await?,
                Some(other) => anyhow::bail!("{other}: say flat or epics"),
            };
            print!("{}", thrum_cli::board_view_text(flat));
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
            proposals,
            accept,
            file,
            reject,
            note,
        } => {
            let api = Api::from(&Config::load()?);
            if proposals {
                print!("{}", thrum_cli::context_proposals(&api, &org).await?);
                return Ok(());
            }
            let decided = match (accept, reject) {
                (Some(id), _) => Some((
                    id,
                    thrum_cli::ProposalDecision::Accept {
                        body: file.as_deref().map(read_text).transpose()?,
                    },
                )),
                (None, Some(id)) => Some((id, thrum_cli::ProposalDecision::Reject)),
                (None, None) => None,
            };
            if let Some((id, decision)) = decided {
                print!(
                    "{}",
                    thrum_cli::decide_context(&api, &org, &id, decision, note.as_deref()).await?
                );
                return Ok(());
            }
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
        Command::Findings { key } => {
            let api = Api::from(&Config::load()?);
            print!(
                "{}",
                thrum_cli::review_findings(&api, &thrum_cli::normalize_key(&key)).await?
            );
        }
        Command::Finding { action } => {
            let api = Api::from(&Config::load()?);
            let f = match action {
                FindingAction::Wrong { id, reason } => {
                    thrum_cli::review_finding_wrong(&api, id.trim(), reason.as_deref()).await?
                }
                FindingAction::Restore { id } => {
                    thrum_cli::review_finding_restore(&api, id.trim()).await?
                }
            };
            print!("{}", thrum_cli::review_finding_line(&f));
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
                "Took the {station} job on {key}. Its brief: {}\nFiles to attach (screenshots, logs) go in: {}\nAnswer with: thrumctl submit {} --verdict … --summary … --body-file …",
                prompt.display(),
                dir.join(thrum_cli::OUT_DIR).display(),
                dir.display()
            );
        }
        Command::Drive { key, release } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::drive(&api, &key, release).await?;
            if release {
                println!("{key} is the runners' again.");
            } else {
                println!(
                    "Driving {key} from this session until {}: answer its stations with `thrumctl post {key} STATION …`.",
                    item["driven"]["until"].as_str().unwrap_or("?")
                );
            }
        }
        Command::Post {
            key,
            station,
            approve,
            answer,
        } => {
            let config = Config::load()?;
            let key = thrum_cli::normalize_key(&key);
            if matches!(station.as_str(), "check" | "review") {
                anyhow::bail!(
                    "the session that wrote the work does not {station} it: run \
                     `thrumctl run {key} {station} --here`. A person who did it by hand answers \
                     with `thrumctl claim` and `thrumctl submit`"
                );
            }
            let dir = thrum_cli::claim_dir(&key, &station);
            let passed = answer.verdict == Verdict::Pass;
            // Claimed when the work started, the station showed running while it was done.
            if thrum_cli::holds_claim(&dir, &config).await? {
                println!("{key}: answering the {station} job this session claimed.");
            } else {
                thrum_cli::claim(&config, &key, &station, &dir).await?;
            }
            let flags = submit_answer(&dir, &config, answer).await?;
            if flags.is_empty() {
                println!("{key}: the {station} answer is accepted.");
            } else {
                println!(
                    "{key}: the {station} answer is accepted, with flags: {}",
                    flags.join("; ")
                );
            }
            if approve {
                if !passed || !matches!(station.as_str(), "plan" | "spec") {
                    anyhow::bail!("--approve approves a passing plan or spec; nothing approved");
                }
                let item = thrum_cli::approve(&Api::from(&config), &key).await?;
                println!(
                    "Approved: {key} is in {}.",
                    item["state"].as_str().unwrap_or("?")
                );
            }
        }
        Command::Heartbeat { dir } => {
            thrum_cli::heartbeat(&dir, &Config::load()?).await?;
            println!("Kept.");
        }
        Command::Submit { dir, answer } => {
            let flags = submit_answer(&dir, &Config::load()?, answer).await?;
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
            recommended: true,
            dry_run,
            ..
        } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let done = thrum_cli::decide_recommended(&api, &key, dry_run).await?;
            print!("{}", thrum_cli::recommended_text(&key, &done, dry_run));
        }
        Command::Decide {
            key,
            id,
            choice,
            other,
            note,
            lesson,
            ..
        } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let id = id.context("give the decision's ID, or --recommended")?;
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
            drive,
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
                    drive,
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
                         {\"kind\":\"say\",\"item\":\"AC-12\",\"body\":\"…\"}",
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
        Command::Workflow { action } => {
            let api = Api::from(&Config::load()?);
            match action {
                WorkflowAction::Show { org } => {
                    let org = org.trim().to_uppercase();
                    let workflow = thrum_cli::workflow_show(&api, &org).await?;
                    print!("{}", thrum_cli::workflow_text(&org, &workflow));
                }
                WorkflowAction::AddStandardMoves { org } => {
                    let org = org.trim().to_uppercase();
                    let added = thrum_cli::workflow_add_standard_moves(&api, &org).await?;
                    print!("{}", thrum_cli::added_moves_text(&org, &added));
                }
                WorkflowAction::Budget {
                    org,
                    station,
                    usd,
                    minutes,
                    tokens,
                } => {
                    let org = org.trim().to_uppercase();
                    let change = thrum_cli::BudgetChange {
                        usd_micros: usd,
                        seconds: minutes.map(|m| m * 60),
                        tokens,
                    };
                    match station {
                        Some(station) if !change.is_empty() => {
                            let changed =
                                thrum_cli::workflow_budget(&api, &org, &station, &change).await?;
                            print!(
                                "{}",
                                thrum_cli::budget_changed_text(&org, &station, &changed)
                            );
                        }
                        station => {
                            // A station named with nothing to change is still checked.
                            if let Some(station) = station {
                                thrum_cli::workflow_budget(&api, &org, &station, &change).await?;
                            }
                            let workflow = thrum_cli::workflow_show(&api, &org).await?;
                            print!("{}", thrum_cli::budgets_text(&org, &workflow));
                        }
                    }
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
        Command::Features { action } => {
            let api = Api::from(&Config::load()?);
            let text = match action {
                FeaturesAction::List { org, project } => thrum_cli::features_text(
                    &thrum_cli::features_list(&api, &org, project.trim()).await?,
                ),
                FeaturesAction::Show {
                    org,
                    project,
                    id,
                    repository,
                } => thrum_cli::feature_text(
                    &thrum_cli::feature_show(
                        &api,
                        &org,
                        project.trim(),
                        id.trim(),
                        repository.as_deref(),
                    )
                    .await?,
                ),
                FeaturesAction::Refresh { org, project } => thrum_cli::refreshed_text(
                    &thrum_cli::features_refresh(&api, &org, project.trim()).await?,
                ),
                FeaturesAction::Upkeep { org, project } => {
                    let run = thrum_cli::upkeep_start(&api, &org, project.trim()).await?;
                    format!(
                        "Upkeep {} queued; `thrumctl features upkeeps {org} {project}` follows it.\n",
                        run["id"].as_str().unwrap_or("?")
                    )
                }
                FeaturesAction::Upkeeps { org, project } => thrum_cli::upkeeps_text(
                    &thrum_cli::upkeeps_list(&api, &org, project.trim()).await?,
                ),
            };
            print!("{text}");
        }
        Command::Project { action } => {
            let api = Api::from(&Config::load()?);
            let (org, project) = match action {
                ProjectAction::Show { org, slug } => {
                    let org = org.trim().to_uppercase();
                    let project = thrum_cli::project_show(&api, &org, slug.trim()).await?;
                    (org, project)
                }
                ProjectAction::Set {
                    org,
                    slug,
                    approve_plans,
                    ready_after_build,
                    auto_fix,
                    ship_on_verify,
                    agent_resolves_conflicts,
                    merge_after_review,
                    doctor,
                } => {
                    let org = org.trim().to_uppercase();
                    let settings = thrum_cli::ProjectSettings {
                        approve_plans,
                        ready_after_build,
                        auto_fix,
                        ship_on_verify,
                        agent_resolves_conflicts,
                        merge_after_review,
                        doctor: doctor
                            .iter()
                            .map(|d| thrum_cli::parse_doctor(d))
                            .collect::<anyhow::Result<_>>()?,
                    };
                    let project =
                        thrum_cli::project_set(&api, &org, slug.trim(), &settings).await?;
                    (org, project)
                }
            };
            print!("{}", thrum_cli::project_text(&org, &project));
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
        Command::Map { action } => {
            let api = Api::from(&Config::load()?);
            map_command(&api, action).await?;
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
        Command::Run {
            key,
            station,
            here: true,
            allowed,
            github_api,
            github_token,
        } => {
            // The runner's warnings (a file not attached, a clone tried again).
            tracing_subscriber::fmt()
                .with_max_level(tracing_subscriber::filter::LevelFilter::WARN)
                .with_writer(std::io::stderr)
                .init();
            let config = Config::load()?;
            let key = thrum_cli::normalize_key(&key);
            let dir = thrum_cli::claim_dir(&key, &station);
            eprintln!(
                "Running the {station} of {key} here in a fresh session, as a runner does. It \
                 can take as long as the station's budget."
            );
            let allowed = thrum_cli::allowed_here(
                allowed,
                &Config::path().with_file_name(thrum_cli::ALLOW_FILE),
            )?;
            eprintln!(
                "Allow rules for its commands: {}, {}.",
                allowed.rules.len(),
                allowed.from
            );
            let here = thrum_cli::Here {
                allowed: allowed.rules,
                github_api,
                github_token: github_token.filter(|t| !t.is_empty()),
                ..Default::default()
            };
            thrum_cli::run_here(&config, &key, &station, &dir, here).await?;
            let a = thrum_cli::artifact(&Api::from(&config), &key, Some(&station)).await?;
            print!("{}", thrum_cli::artifact_text(&a));
        }
        Command::Run { key, station, .. } => {
            let api = Api::from(&Config::load()?);
            thrum_cli::rerun(&api, &thrum_cli::normalize_key(&key), &station, None).await?;
            println!("The {station} is queued.");
        }
        Command::Artifact {
            what,
            station,
            json,
        } => {
            let api = Api::from(&Config::load()?);
            let a = thrum_cli::artifact(&api, &what, station.as_deref()).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&a)?);
            } else {
                print!("{}", thrum_cli::artifact_text(&a));
            }
        }
        Command::Search { org, query, limit } => {
            let api = Api::from(&Config::load()?);
            let query = query.join(" ");
            if query.trim().is_empty() {
                anyhow::bail!("say what to look for");
            }
            let found = thrum_cli::search(&api, &org, &query, limit).await?;
            print!("{}", thrum_cli::search_text(&found));
        }
        Command::Download {
            what,
            which,
            n,
            artifact,
            output,
        } => {
            let api = Api::from(&Config::load()?);
            let file = if artifact {
                if n.is_some() {
                    anyhow::bail!("an artifact's file is named: --artifact ID NAME");
                }
                thrum_cli::Download::Artifact {
                    id: what,
                    name: which,
                }
            } else {
                let message = which
                    .parse()
                    .with_context(|| format!("{which:?} is not a message id"))?;
                thrum_cli::Download::Message {
                    key: thrum_cli::normalize_key(&what),
                    message,
                    n: n.context("say which of the message's files, from 0")?,
                }
            };
            let saved = thrum_cli::download(&api, &file, output.as_deref()).await?;
            println!("Saved {}.", saved.display());
        }
        Command::Duplicate { key, of } => {
            let api = Api::from(&Config::load()?);
            let key = thrum_cli::normalize_key(&key);
            let item = thrum_cli::duplicate(&api, &key, &thrum_cli::normalize_key(&of)).await?;
            match item["state"].as_str() {
                Some("close") => println!(
                    "{key} is closed as a duplicate of {}.",
                    item["duplicate_of"]["key"].as_str().unwrap_or("?")
                ),
                _ => println!(
                    "{key} follows up {} as a possible regression.",
                    item["duplicate_of"]["key"].as_str().unwrap_or("?")
                ),
            }
        }
        Command::Dispatch {
            org,
            repo,
            workflow,
            git_ref,
            token_env,
            clear,
        } => {
            let api = Api::from(&Config::load()?);
            let set = match (repo, workflow, git_ref, token_env, clear) {
                (_, _, _, _, true) => Some(None),
                (Some(repo), Some(workflow), Some(git_ref), Some(token_env), false) => {
                    Some(Some(thrum_cli::DispatchSet {
                        repo,
                        workflow,
                        git_ref,
                        token_env,
                    }))
                }
                _ => None,
            };
            print!("{}", thrum_cli::dispatch(&api, &org, set).await?);
        }
    }
    Ok(())
}

/// `thrumctl map …`.
async fn flow_command(api: &Api, action: FlowAction) -> anyhow::Result<()> {
    match action {
        FlowAction::Show { org, project, flow } => print!(
            "{}",
            thrum_cli::map_flow_show(api, &org, &project, &flow).await?
        ),
        FlowAction::Edit {
            org,
            project,
            flow,
            title,
            summary,
            steps,
        } => {
            let mut edit = serde_json::json!({});
            if let Some(t) = title {
                edit["title"] = serde_json::json!(t);
            }
            if let Some(s) = summary {
                edit["summary"] = serde_json::json!(s);
            }
            if !steps.is_empty() {
                let mut read = Vec::new();
                for (n, line) in steps.iter().enumerate() {
                    read.push(thrum_cli::parse_step_line(line).with_context(|| {
                        format!(
                            "--step {}: write 'screen-slug: Action label', or 'screen-slug: | \
                             what is done there'",
                            n + 1
                        )
                    })?);
                }
                edit["steps"] = serde_json::json!(read);
            }
            let saved = thrum_cli::map_flow_edit(api, &org, &project, &flow, edit).await?;
            print!("{}", thrum_cli::flow_text(&saved));
        }
        FlowAction::Rm { org, project, flow } => {
            thrum_cli::map_flow_delete(api, &org, &project, &flow).await?;
            println!("The flow {flow} is removed from {project}'s feature map.");
        }
        FlowAction::Accept {
            org,
            project,
            flow,
            field,
        } => {
            let saved =
                thrum_cli::map_flow_decide(api, &org, &project, &flow, &field, true).await?;
            print!("{}", thrum_cli::flow_text(&saved));
        }
        FlowAction::Dismiss {
            org,
            project,
            flow,
            field,
        } => {
            let saved =
                thrum_cli::map_flow_decide(api, &org, &project, &flow, &field, false).await?;
            print!("{}", thrum_cli::flow_text(&saved));
        }
        FlowAction::History { org, project, flow } => print!(
            "{}",
            thrum_cli::map_flow_history(api, &org, &project, &flow).await?
        ),
    }
    Ok(())
}

async fn map_command(api: &Api, action: MapAction) -> anyhow::Result<()> {
    match action {
        MapAction::Show {
            org,
            project,
            entry,
        } => print!(
            "{}",
            thrum_cli::map_show(api, &org, &project, entry.as_deref()).await?
        ),
        MapAction::Edit {
            org,
            project,
            entry,
            title,
            area,
            url,
            menu,
            summary,
            notes,
            kind,
            parent,
            step,
            actions,
            file,
        } => {
            let mut edit = match &file {
                Some(path) => serde_json::from_str::<serde_json::Value>(&read_text(path)?)
                    .context("the entry is not JSON")?,
                None => serde_json::json!({}),
            };
            for (field, value) in [
                ("title", title),
                ("area", area),
                ("url", url),
                ("summary", summary),
                ("notes", notes),
                ("kind", kind),
                ("parent", parent),
                ("step", step),
            ] {
                if let Some(v) = value {
                    edit[field] = serde_json::json!(v);
                }
            }
            if !actions.is_empty() {
                let mut read = Vec::new();
                for (n, line) in actions.iter().enumerate() {
                    read.push(thrum_cli::parse_action_line(line).with_context(|| {
                        format!("--action {}: start with the control's label", n + 1)
                    })?);
                }
                edit["actions"] = serde_json::json!(read);
            }
            if let Some(m) = menu {
                let labels: Vec<&str> = m
                    .split(['>', '›'])
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect();
                edit["menu"] = serde_json::json!(labels);
            }
            let saved = thrum_cli::map_edit(api, &org, &project, &entry, edit).await?;
            print!("{}", thrum_cli::entry_text(&saved));
        }
        MapAction::Mark {
            org,
            project,
            entry,
            status,
            reason,
        } => {
            let saved =
                thrum_cli::map_mark(api, &org, &project, &entry, &status, reason.as_deref())
                    .await?;
            print!("{}", thrum_cli::entry_text(&saved));
        }
        MapAction::Accept {
            org,
            project,
            entry,
            field,
        } => {
            let saved = thrum_cli::map_decide(api, &org, &project, &entry, &field, true).await?;
            print!("{}", thrum_cli::entry_text(&saved));
        }
        MapAction::Dismiss {
            org,
            project,
            entry,
            field,
        } => {
            let saved = thrum_cli::map_decide(api, &org, &project, &entry, &field, false).await?;
            print!("{}", thrum_cli::entry_text(&saved));
        }
        MapAction::Rm {
            org,
            project,
            entry,
        } => {
            thrum_cli::map_delete(api, &org, &project, &entry).await?;
            println!("{entry} is removed from {project}'s feature map.");
        }
        MapAction::History {
            org,
            project,
            entry,
        } => print!(
            "{}",
            thrum_cli::map_history(api, &org, &project, entry.as_deref()).await?
        ),
        MapAction::Flows { org, project } => {
            print!("{}", thrum_cli::map_flows(api, &org, &project).await?);
        }
        MapAction::Flow { action } => flow_command(api, action).await?,
        MapAction::Survey { org, project } => {
            let run = thrum_cli::map_survey(api, &org, &project).await?;
            println!(
                "A survey of {project} is queued for a runner that takes tasks; \
                 `thrumctl map report {}` shows it.",
                run["id"].as_str().unwrap_or("?")
            );
        }
        MapAction::Surveys { org, project } => {
            print!("{}", thrum_cli::map_surveys(api, &org, &project).await?);
        }
        MapAction::Report { survey } => {
            print!("{}", thrum_cli::survey_report(api, &survey).await?);
        }
        MapAction::Schedule {
            org,
            project,
            cron,
            by_hand,
            timezone,
            max_usd,
            max_turns,
            runner_labels,
        } => {
            let max_usd_micros = match max_usd {
                Some(text) => match thrum_cli::parse_usd(&text).map_err(anyhow::Error::msg)? {
                    thrum_cli::LimitValue::Set(micros) => Some(micros),
                    thrum_cli::LimitValue::Default => anyhow::bail!("--max-usd takes an amount"),
                },
                None => None,
            };
            let runner_labels = runner_labels.map(|l| {
                l.split(',')
                    .map(str::trim)
                    .filter(|l| !l.is_empty() && *l != "none")
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            });
            let change = thrum_cli::ScheduleChange {
                cron: if by_hand { Some(None) } else { cron.map(Some) },
                timezone,
                max_usd_micros,
                max_turns,
                runner_labels,
            };
            let survey = thrum_cli::map_schedule(api, &org, &project, &change).await?;
            println!(
                "{project}'s surveys: {}; next {}.",
                survey["schedule_text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("by hand only"),
                survey["next_at"].as_str().unwrap_or("none")
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser};

    use super::{Cli, Command, WorkflowAction};

    fn parse(args: &[&str]) -> Result<Command, String> {
        Cli::try_parse_from(std::iter::once(&"thrumctl").chain(args))
            .map(|cli| cli.command)
            .map_err(|e| e.to_string())
    }

    #[test]
    fn the_commands_are_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn decide_takes_one_decision_or_every_recommended_one() {
        assert!(matches!(
            parse(&["decide", "AC-1", "width", "--choice", "2"]),
            Ok(Command::Decide {
                id: Some(_),
                choice: Some(2),
                recommended: false,
                ..
            })
        ));
        assert!(matches!(
            parse(&["decide", "AC-1", "--recommended", "--dry-run"]),
            Ok(Command::Decide {
                id: None,
                choice: None,
                recommended: true,
                dry_run: true,
                ..
            })
        ));
        // One decision still needs its id and an answer.
        assert!(parse(&["decide", "AC-1"]).is_err());
        assert!(parse(&["decide", "AC-1", "width"]).is_err());
        // Every recommended one is that and nothing else; a dry run is of it only.
        for extra in [
            &["width"][..],
            &["--choice", "1"],
            &["--other", "Mine"],
            &["--note", "All of them"],
            &["--lesson"],
        ] {
            let args = [&["decide", "AC-1", "--recommended"][..], extra].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
        assert!(parse(&["decide", "AC-1", "width", "--choice", "1", "--dry-run"]).is_err());
        assert!(parse(&["decide", "AC-1", "--dry-run"]).is_err());
    }

    #[test]
    fn workflow_budget_reads_dollars_minutes_and_tokens() {
        let Ok(Command::Workflow {
            action:
                WorkflowAction::Budget {
                    org,
                    station,
                    usd,
                    minutes,
                    tokens,
                },
        }) = parse(&[
            "workflow",
            "budget",
            "AC",
            "verify",
            "--usd",
            "10",
            "--minutes",
            "30",
            "--tokens",
            "4_000_000",
        ])
        else {
            panic!("workflow budget did not parse");
        };
        assert_eq!((org.as_str(), station.as_deref()), ("AC", Some("verify")));
        assert_eq!(
            (usd, minutes, tokens),
            (Some(10_000_000), Some(30), Some(4_000_000))
        );
        // Nothing named: a read, of every step, with or without a station.
        assert!(parse(&["workflow", "budget", "AC"]).is_ok());
        assert!(parse(&["workflow", "budget", "AC", "verify"]).is_ok());
        // A change names its station, and amounts that a budget can hold.
        assert!(parse(&["workflow", "budget", "AC", "--usd", "10"]).is_err());
        for bad in [
            &["--usd", "ten"][..],
            &["--usd", "default"],
            &["--minutes", "0"],
            &["--minutes", "1.5"],
            &["--tokens", "0"],
        ] {
            let args = [&["workflow", "budget", "AC", "verify"][..], bad].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
}
