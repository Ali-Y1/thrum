//! `thrum-runner [options] [-- <agent command…>]`
//! `thrum-runner eval-review --repo <checkout> [options] [-- <agent command…>]`
//!
//! Without an agent command it runs Claude Code: `claude -p --output-format json`.

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use thrum_protocol::RunnerKind;
use thrum_runner::agent::{AgentSpec, Format};
use thrum_runner::{Outcome, RunnerConfig, run_forever, run_once};
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "thrum-runner",
    about = "Runs thrum station jobs and answers each with one artifact"
)]
struct Cli {
    /// The board, e.g. https://thrum.example.
    #[arg(long, env = "THRUM_SERVER")]
    server: String,
    /// The runner token staff created for this runner.
    #[arg(long, env = "THRUM_RUNNER_TOKEN", hide_env_values = true)]
    token: String,
    /// The name recorded on artifacts.
    #[arg(long, env = "THRUM_RUNNER_NAME", default_value = "runner")]
    name: String,
    /// Take one job and exit (code 3 when there was none).
    #[arg(long)]
    once: bool,
    /// Take exactly this job (implies --once); what a GitHub Actions run does.
    #[arg(long)]
    job: Option<Uuid>,
    /// Clone the item's repositories before the agent runs.
    #[arg(long)]
    checkout: bool,
    #[arg(long, env = "THRUM_WORK_DIR", default_value = ".thrum-runner")]
    work_dir: PathBuf,
    /// How the agent's output is read; `claude` when no agent command is given.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// The model recorded when the agent does not say, and passed to Claude Code.
    #[arg(long)]
    model: Option<String>,
    /// Seconds to sleep after a failed run, or between asks when --wait-seconds is 0.
    #[arg(long, default_value_t = 10)]
    poll_seconds: u64,
    /// Jobs at once; a conversation waits on a person and should not hold up the rest.
    #[arg(long, env = "THRUM_PARALLEL", default_value_t = 2)]
    parallel: usize,
    /// How long one lease waits on the board for a job (at most 30).
    #[arg(long, default_value_t = 25)]
    wait_seconds: u64,
    /// A command a building or checking agent may run, as Claude Code writes it
    /// (`Bash(cargo test:*)`); repeat it. Without any, the usual build and test commands. Each
    /// repository's own `.thrum/commands`, read from its default branch, stand beside these.
    #[arg(long = "allow")]
    allowed: Vec<String>,
    /// GitHub's API, where the build opens its draft pull requests.
    #[arg(
        long,
        env = "THRUM_GITHUB_API",
        default_value = "https://api.github.com"
    )]
    github_api: String,
    /// The token the build opens pull requests with; without one it only pushes its branch.
    #[arg(long, env = "THRUM_GITHUB_TOKEN", hide_env_values = true)]
    github_token: Option<String>,
    /// Take board chat turns too: the lease asks for them, and the runner answers
    /// each in an empty directory with the chat's own token. Off unless set.
    #[arg(long, env = "THRUM_RUNNER_CHAT")]
    chat: bool,
    /// How long one chat turn's agent may run before it is stopped.
    #[arg(long, env = "THRUM_RUNNER_CHAT_SECONDS", default_value_t = 300)]
    chat_seconds: u64,
    /// Take board tasks too, such as judging a related-items tuning, when there is
    /// no job and no chat turn. Off unless set.
    #[arg(long, env = "THRUM_RUNNER_TASKS")]
    tasks: bool,
    /// How long one agent run of a task may take before it is stopped.
    #[arg(long, env = "THRUM_RUNNER_TASK_SECONDS", default_value_t = 600)]
    task_seconds: u64,
    /// With --tasks, run the org's routines too: each starts the MCP servers its
    /// routine names on this host and reaches outside systems with the org's secrets. Off
    /// unless set.
    #[arg(long, env = "THRUM_RUNNER_ROUTINES")]
    routines: bool,
    /// Start the commands of the connections a run is granted: a connection that is
    /// a command runs on this host. Without it a run gets only connections reached over HTTP.
    #[arg(long, env = "THRUM_RUNNER_MCP_COMMANDS")]
    mcp_commands: bool,
    /// The least free space, in MB, a run needs on the work directory's and the home
    /// directory's file systems; below it the runner takes no job until there is.
    #[arg(long, env = "THRUM_RUNNER_MIN_FREE_MB", default_value_t = 1024)]
    min_free_mb: u64,
    /// The agent command; the prompt arrives on its standard input.
    #[arg(last = true)]
    agent: Vec<String>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // The board's tools for a station's agent or a chat turn's: an MCP
    // server on standard input and output, started by Claude Code from the job's or the turn's
    // config. Nothing may log to its output.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        return thrum_runner::mcp::serve(thrum_runner::mcp::ToolBoard::from_env()?).await;
    }
    // The review eval: its table goes to standard output, its log to standard error.
    if std::env::args().nth(1).as_deref() == Some("eval-review") {
        tracing_subscriber::fmt()
            .with_env_filter(
                EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
            )
            .with_writer(std::io::stderr)
            .init();
        let code = thrum_runner::eval_review::main(std::env::args_os().skip(1)).await?;
        std::process::exit(code);
    }
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    let agent = if cli.agent.is_empty() {
        AgentSpec::claude(cli.model.clone())
    } else {
        AgentSpec {
            argv: cli.agent.clone(),
            format: cli.format.unwrap_or(Format::Plain),
            model: cli.model.clone(),
        }
    };
    let in_actions = std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true");
    let run_url = match (
        std::env::var("GITHUB_SERVER_URL"),
        std::env::var("GITHUB_REPOSITORY"),
        std::env::var("GITHUB_RUN_ID"),
    ) {
        (Ok(server), Ok(repo), Ok(run)) if in_actions => {
            format!("{server}/{repo}/actions/runs/{run}").parse().ok()
        }
        _ => None,
    };
    let cfg = RunnerConfig {
        server: cli.server,
        token: cli.token,
        name: cli.name,
        kind: if in_actions {
            RunnerKind::Github
        } else {
            RunnerKind::Device
        },
        agent,
        checkout: cli.checkout,
        work_dir: cli.work_dir,
        run_url,
        parallel: cli.parallel,
        wait_seconds: cli.wait_seconds.min(30),
        allowed: if cli.allowed.is_empty() {
            thrum_runner::agent::DEFAULT_ALLOWED
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            cli.allowed
        },
        github_api: cli.github_api,
        github_token: cli
            .github_token
            .or_else(|| std::env::var("GITHUB_TOKEN").ok())
            .filter(|t| !t.is_empty()),
        chat: cli.chat,
        chat_seconds: cli.chat_seconds.max(1),
        tasks: cli.tasks,
        task_seconds: cli.task_seconds.max(1),
        routines: cli.routines,
        mcp_commands: cli.mcp_commands,
        health: thrum_runner::health::Health::default(),
        min_free_mb: cli.min_free_mb,
    };
    // Whether it can work, before its first lease; a job asked by id skips it.
    if cli.job.is_none() {
        thrum_runner::report_start(&cfg).await;
    }
    if cli.once || cli.job.is_some() {
        match run_once(&cfg, cli.job).await? {
            Outcome::Idle => std::process::exit(3),
            Outcome::Chat { turn, error } => {
                println!(
                    "chat turn {turn} {}",
                    if error { "error" } else { "answered" }
                );
                Ok(())
            }
            Outcome::Task { task, error } => {
                println!("task {task} {}", if error { "failed" } else { "done" });
                Ok(())
            }
            Outcome::Done {
                job,
                verdict,
                flags,
            } => {
                println!(
                    "{job} {verdict}{}",
                    if flags.is_empty() {
                        String::new()
                    } else {
                        format!(" {flags:?}")
                    }
                );
                Ok(())
            }
        }
    } else {
        run_forever(&cfg, Duration::from_secs(cli.poll_seconds)).await
    }
}
