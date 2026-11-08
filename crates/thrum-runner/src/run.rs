use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use thrum_protocol::{
    Artifact, ArtifactError, Cost, FileRef, Inputs, Link, ModelRef, Repository, RunnerKind,
    RunnerRef, Sha256, StationKind, StationRef, Verdict,
};
use uuid::Uuid;

use crate::agent::{
    self, AgentResult, AgentSpec, Answer, Format, Session, StationOutput, Thinking,
};
use crate::attachments::{self, Saved};
use crate::client::{Board, Lease, Leased, LeasedChat, LeasedTask, SecretEnv, Submitted};
use crate::{build, chat, conversation, existing, prompt, review};

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub server: String,
    pub token: String,
    /// Recorded on every artifact as the runner's id.
    pub name: String,
    pub kind: RunnerKind,
    pub agent: AgentSpec,
    /// Clone the item's repositories into the job's work directory first.
    pub checkout: bool,
    /// Each job gets a fresh directory under it, removed afterwards.
    pub work_dir: PathBuf,
    /// The GitHub Actions run, when the runner is inside one.
    pub run_url: Option<url::Url>,
    /// Jobs run at once: a conversation waits on a person and should not hold up the rest.
    pub parallel: usize,
    /// How long one lease waits for a job to be queued, at most 30 s; 0 asks once.
    pub wait_seconds: u64,
    /// Commands a building or checking station's agent may run (`Bash(cargo test:*)`).
    pub allowed: Vec<String>,
    /// GitHub's API, where the build opens its pull requests.
    pub github_api: String,
    /// The token the build opens pull requests with; none means it only pushes.
    pub github_token: Option<String>,
    /// Take board chat turns too: the lease asks for them. Off unless configured.
    pub chat: bool,
    /// How long one chat turn's agent may run before it is stopped.
    pub chat_seconds: u64,
    /// Take board tasks too, when there is no job and no chat turn. Off unless
    /// configured.
    pub tasks: bool,
    /// How long one agent run of a task may take before it is stopped.
    pub task_seconds: u64,
    /// With `tasks`, run routines too: their MCP servers start on this host and
    /// reach outside systems with the org's secrets. Off unless configured.
    pub routines: bool,
    /// Start the commands of the connections a run is granted; without it a run gets
    /// only the connections reached over HTTP. Off unless configured.
    pub mcp_commands: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No job was waiting.
    Idle,
    Done {
        job: Uuid,
        verdict: Verdict,
        flags: Vec<String>,
    },
    /// A chat turn was answered with its one reply; `error` when the run failed.
    Chat { turn: Uuid, error: bool },
    /// A board task ended; `error` when it failed.
    Task { task: Uuid, error: bool },
}

/// Take one job (or exactly `only`) and answer it.
pub async fn run_once(cfg: &RunnerConfig, only: Option<Uuid>) -> anyhow::Result<Outcome> {
    let board = Board::new(&cfg.server, &cfg.token);
    let wait = if only.is_some() { 0 } else { cfg.wait_seconds };
    let leased = match board
        .lease(
            only,
            wait,
            cfg.chat,
            cfg.tasks,
            cfg.routines,
            cfg.mcp_commands,
        )
        .await?
    {
        None => return Ok(Outcome::Idle),
        Some(Lease::Chat(chat)) => return answer_chat(cfg, &board, &chat).await,
        Some(Lease::Task(task)) => return answer_task(cfg, &board, &task).await,
        Some(Lease::Job(leased)) => *leased,
    };
    tracing::info!(job = %leased.job.id, item = %leased.job.item.key, station = %leased.job.station.kind, "leased");
    let beat = {
        let board = board.clone();
        let leased = Leased {
            job: leased.job.clone(),
            job_token: leased.job_token.clone(),
            lease_seconds: leased.lease_seconds,
            env: SecretEnv::default(),
            github_tokens: Default::default(),
            connections: Default::default(),
            redact: SecretEnv::default(),
        };
        let every =
            Duration::from_secs(u64::try_from(leased.lease_seconds / 3).unwrap_or(10).max(1));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                if let Err(e) = board.heartbeat(&leased).await {
                    tracing::warn!(error = %e, "heartbeat failed");
                }
            }
        })
    };
    let result = answer(cfg, &board, &leased).await;
    beat.abort();
    result
}

/// Run a leased chat turn, heartbeating while it runs.
async fn answer_chat(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedChat,
) -> anyhow::Result<Outcome> {
    tracing::info!(turn = %leased.chat.id, chat = %leased.chat.chat_id, org = %leased.chat.org, "leased a chat turn");
    let beat = {
        let board = board.clone();
        let leased = LeasedChat {
            chat: leased.chat.clone(),
            chat_token: leased.chat_token.clone(),
            lease_seconds: leased.lease_seconds,
            connections: Default::default(),
        };
        let every =
            Duration::from_secs(u64::try_from(leased.lease_seconds / 3).unwrap_or(10).max(1));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                if let Err(e) = board.chat_heartbeat(&leased).await {
                    tracing::warn!(error = %e, "chat heartbeat failed");
                }
            }
        })
    };
    let result = chat::answer(cfg, board, leased).await;
    beat.abort();
    result
}

/// Do a leased board task, heartbeating while it runs.
async fn answer_task(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &LeasedTask,
) -> anyhow::Result<Outcome> {
    tracing::info!(task = %leased.task.id, kind = %leased.task.kind, org = %leased.task.org, "leased a task");
    let beat = {
        let board = board.clone();
        let leased = LeasedTask {
            task: leased.task.clone(),
            task_token: leased.task_token.clone(),
            lease_seconds: leased.lease_seconds,
            connections: crate::connections::Connections::default(),
        };
        let every =
            Duration::from_secs(u64::try_from(leased.lease_seconds / 3).unwrap_or(10).max(1));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                if let Err(e) = board.task_heartbeat(&leased).await {
                    tracing::warn!(error = %e, "task heartbeat failed");
                }
            }
        })
    };
    let result = crate::tasks::answer(cfg, board, leased).await;
    beat.abort();
    result
}

/// Take jobs until the process ends, `cfg.parallel` at a time. Each slot waits on the board
/// for its next job (`cfg.wait_seconds`), and sleeps `poll` only when the board does not wait
/// or a run failed.
pub async fn run_forever(cfg: &RunnerConfig, poll: Duration) -> anyhow::Result<()> {
    let mut slots = tokio::task::JoinSet::new();
    for slot in 0..cfg.parallel.max(1) {
        let cfg = cfg.clone();
        slots.spawn(async move {
            loop {
                match run_once(&cfg, None).await {
                    Ok(Outcome::Idle) if cfg.wait_seconds == 0 => tokio::time::sleep(poll).await,
                    Ok(Outcome::Idle) => {}
                    Ok(Outcome::Done {
                        job,
                        verdict,
                        flags,
                    }) => {
                        tracing::info!(slot, %job, %verdict, ?flags, "answered");
                    }
                    Ok(Outcome::Chat { turn, error }) => {
                        tracing::info!(slot, %turn, error, "answered a chat turn");
                    }
                    Ok(Outcome::Task { task, error }) => {
                        tracing::info!(slot, %task, error, "ended a task");
                    }
                    Err(e) => {
                        tracing::warn!(slot, error = %e, "run failed");
                        tokio::time::sleep(poll).await;
                    }
                }
            }
        });
    }
    // A slot never returns; one that panics ends the runner, so its supervisor restarts it.
    match slots.join_next().await {
        Some(Err(e)) => Err(anyhow::anyhow!("a runner slot stopped: {e}")),
        _ => Ok(()),
    }
}

async fn answer(cfg: &RunnerConfig, board: &Board, leased: &Leased) -> anyhow::Result<Outcome> {
    let job = &leased.job;
    // Absolute: the agent may start inside a checkout, and the prompt names these paths.
    let dir = std::path::absolute(cfg.work_dir.join(format!("job-{}", job.id)))?;
    let out_dir = dir.join("out");
    let checkout_dir = dir.join("checkouts");
    tokio::fs::create_dir_all(&out_dir).await?;
    tokio::fs::create_dir_all(&checkout_dir).await?;
    let started_at = Utc::now();

    let produced = produce(cfg, board, leased, &dir, &out_dir, &checkout_dir).await;
    let Produced {
        result,
        read,
        corrected,
    } = match produced {
        Ok(p) => p,
        Err(e) => Produced {
            result: AgentResult {
                output: Err(format!("{e:#}")),
                model: cfg.agent.model.clone(),
                tokens_in: 0,
                tokens_out: 0,
                usd_micros: 0,
            },
            read: Vec::new(),
            corrected: false,
        },
    };
    // A binary file that holds a secret is refused, and with it the answer.
    let (files, refused) = match upload_outputs(board, leased, &out_dir).await {
        Ok(Ok(files)) => (files, None),
        Ok(Err(reason)) => (Vec::new(), Some(reason)),
        Err(e) => {
            tracing::warn!(error = %e, "attaching files failed");
            (Vec::new(), None)
        }
    };
    let mut artifact = build(cfg, leased, started_at, result, files, read);
    if let Some(reason) = refused {
        artifact = errored(
            &artifact,
            &format!("The run's files were not stored: {reason}."),
        );
    }
    // Never submit what the board would refuse for its shape: say so instead. The agent was
    // already asked once to correct it (`produce`).
    if let Err(errors) = artifact.validate() {
        let reasons: Vec<String> = errors.iter().map(ToString::to_string).collect();
        artifact = errored(
            &artifact,
            &format!(
                "The agent's answer was malformed{}:\n\n- {}",
                if corrected {
                    ", also after it was asked once to correct it"
                } else {
                    ""
                },
                reasons.join("\n- ")
            ),
        );
    }
    let outcome = match board.submit(leased, &artifact).await? {
        Submitted::Accepted { flags } => Outcome::Done {
            job: job.id,
            verdict: artifact.verdict,
            flags,
        },
        Submitted::Refused { details } => {
            let fallback = errored(
                &artifact,
                &format!(
                    "The board refused the artifact:\n\n- {}",
                    details.join("\n- ")
                ),
            );
            match board.submit(leased, &fallback).await? {
                Submitted::Accepted { flags } => Outcome::Done {
                    job: job.id,
                    verdict: Verdict::Error,
                    flags,
                },
                Submitted::Refused { details } => {
                    anyhow::bail!("the board refused even the error artifact: {details:?}")
                }
            }
        }
    };
    if let Err(e) = tokio::fs::remove_dir_all(&dir).await {
        tracing::warn!(error = %e, dir = %dir.display(), "could not remove the work directory");
    }
    Ok(outcome)
}

/// What a run of the agent left, before it becomes an artifact.
struct Produced {
    result: AgentResult,
    /// The artifacts the station read.
    read: Vec<Uuid>,
    /// The agent's first answer was malformed and it was asked once to correct it.
    corrected: bool,
}

async fn produce(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &Leased,
    dir: &Path,
    out_dir: &Path,
    checkout_dir: &Path,
) -> anyhow::Result<Produced> {
    let job = &leased.job;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(job.budget.seconds);
    let mut earlier = Vec::new();
    for id in &job.readable_artifacts {
        earlier.push(board.artifact(leased, *id).await?);
    }
    let mut checkouts: Vec<(Repository, PathBuf)> = Vec::new();
    if cfg.checkout {
        for repo in &job.item.repositories {
            let target = checkout_dir.join(&repo.name);
            clone(repo.url.as_str(), repo.git_ref.as_deref(), &target).await?;
            checkouts.push((repo.clone(), target));
        }
    }
    let prepared = if job.station.kind == StationKind::Build {
        Some(build::prepare(job, &earlier, &checkouts).await?)
    } else {
        None
    };
    if let Some(conflict) = prepared.as_ref().and_then(|p| p.conflict.as_ref()) {
        // A person resolves the merge; the agent does not run.
        return Ok(Produced {
            result: AgentResult {
                output: Ok(Answer::Final(conflict.handover(&job.item.key.to_string()))),
                model: cfg.agent.model.clone(),
                tokens_in: 0,
                tokens_out: 0,
                usd_micros: 0,
            },
            read: job.readable_artifacts.clone(),
            corrected: false,
        });
    }
    let refs: Vec<(String, &Path)> = checkouts
        .iter()
        .map(|(r, p)| (r.name.clone(), p.as_path()))
        .collect();
    let mut notes = prepared
        .as_ref()
        .map(build::Prepared::notes)
        .unwrap_or_default();
    // The check and the review work on the pull request's head.
    let reviewed = if matches!(job.station.kind, StationKind::Check | StationKind::Review) {
        let (said, start) = review::checkout(job, &checkouts).await;
        notes.extend(said);
        start
    } else {
        None
    };
    let mut base = prompt::build(job, &earlier, &refs, &notes);
    // The triage and the plan see what someone already started for the item.
    if matches!(job.station.kind, StationKind::Triage | StationKind::Plan) {
        let found = existing::search(cfg, job, &checkouts).await;
        base.push_str(&existing::section(&existing::keys(job), &found));
    }
    // The agent starts inside the one repository it works on: Claude Code holds
    // `cd <dir> && git …` and `git -C <dir> …` for an approval no runner can give, so git
    // run from beside the checkouts never runs. The rest stays readable through `--add-dir`.
    // A job over several repositories that changes no single one starts beside them, with
    // git allowed per checkout in the `git -C <dir>` form; a review starts in the PR it reads.
    let agent_dir = working_repository(prepared.as_ref(), &checkouts).or(reviewed.as_deref());
    let beside: Vec<&Path> = match agent_dir {
        Some(_) => Vec::new(),
        None => checkouts.iter().map(|(_, p)| p.as_path()).collect(),
    };
    if let Some(repo) = agent_dir {
        base.push_str(&prompt::working_directory(repo));
    } else if !agent::git_in_checkouts(job.station.kind, &beside).is_empty() {
        base.push_str(&prompt::beside_checkouts(&beside));
    }
    // Inside the agent's working directory, beside the checkouts, so its tools may read them.
    let attachments_dir = checkout_dir.join(attachments::DIR);
    let talks = job.station.kind == StationKind::Triage && job.conversation.is_some();
    if let (false, Some(c)) = (talks, &job.conversation) {
        let mut saved = Saved::new();
        attachments::fetch(board, leased, &c.messages, &attachments_dir, &mut saved).await;
        base.push_str(&prompt::read_conversation(&c.messages, &saved));
    }
    let job_file = dir.join("job.json");
    tokio::fs::write(&job_file, serde_json::to_vec_pretty(job)?).await?;
    // The board's tools for the stations that may use them: this runner's own binary
    // as an MCP server, calling the board with the job's token; and the connections granted to
    // the station's kind, their secrets filled in. Readable by its owner only.
    let board_tools = agent::uses_board_tools(job.station.kind);
    let mcp_config = match cfg.agent.format {
        Format::Claude if board_tools || !leased.connections.is_empty() => {
            let path = dir.join("mcp.json");
            let base = if board_tools {
                let runner = std::env::current_exe()?;
                Some(crate::mcp::config(
                    &runner.display().to_string(),
                    &cfg.server,
                    &job.id.to_string(),
                    &leased.job_token,
                ))
            } else {
                None
            };
            let config = leased
                .connections
                .config(base)
                .map_err(|e| anyhow::anyhow!(e))?;
            write_private(&path, &serde_json::to_vec_pretty(&config)?).await?;
            Some(path)
        }
        _ => None,
    };
    // The org secrets this station receives: this run's environment only, never
    // the prompt, the job file or a log.
    let mut env: Vec<(String, String)> = leased
        .env
        .0
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (name, value) in [
        ("THRUM_JOB_FILE", job_file.display().to_string()),
        ("THRUM_OUT_DIR", out_dir.display().to_string()),
        ("THRUM_WORKDIR", checkout_dir.display().to_string()),
        ("THRUM_ITEM_KEY", job.item.key.to_string()),
        ("THRUM_STATION", job.station.kind.to_string()),
    ] {
        env.push((name.to_owned(), value));
    }
    if let Some(p) = &prepared {
        env.push(("THRUM_BRANCH".to_owned(), p.branch.clone()));
    }
    if mcp_config.is_some() && board_tools {
        base.push_str(&prompt::board_tools());
    }
    if mcp_config.is_some() {
        base.push_str(&leased.connections.prompt());
    }
    // One session for the run, so a correction resumes it (Claude Code).
    let session = Uuid::new_v4();
    let single = format!("{base}{}", prompt::answer(job));
    let (mut result, farewell) = if talks {
        conversation::talk(
            cfg,
            board,
            leased,
            &base,
            &env,
            checkout_dir,
            session,
            mcp_config.as_deref(),
        )
        .await
    } else {
        let r = once(
            cfg,
            job,
            &single,
            env.clone(),
            agent_dir.unwrap_or(checkout_dir),
            agent_dir.map(|_| checkout_dir),
            &beside,
            mcp_config.as_deref(),
            &leased.connections.tools,
            Session::Start(session),
            deadline,
        )
        .await;
        (r, false)
    };
    // An answer the board would refuse for its shape (a summary over its limit, a missing
    // section) gets one correction in the same session, with the exact reasons; so does one
    // that held no JSON object of its shape (a conversation asks that itself, turn by turn).
    let mut corrected = false;
    let correction = match &result.output {
        Ok(Answer::Final(out)) => {
            let reasons = problems(cfg, leased, out, prepared.is_some());
            (!reasons.is_empty()).then(|| (prompt::correction(&reasons), reasons))
        }
        Ok(Answer::Unshaped(reason)) => {
            Some((prompt::unshaped(reason, false), vec![reason.clone()]))
        }
        _ => None,
    };
    if let Some((ask, reasons)) = correction {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if !left.is_zero() {
            tracing::info!(job = %job.id, ?reasons, "the answer is malformed; asking once to correct it");
            corrected = true;
            let (text, session) = match cfg.agent.format {
                Format::Claude => (ask, Session::Resume(session)),
                // No session to resume: the whole prompt again, then the reasons.
                Format::Plain => (format!("{single}\n\n{ask}"), Session::None),
            };
            let mut env = env.clone();
            env.push(("THRUM_RETRY".to_owned(), "1".to_owned()));
            let again = once(
                cfg,
                job,
                &text,
                env,
                agent_dir.unwrap_or(checkout_dir),
                agent_dir.map(|_| checkout_dir),
                &beside,
                mcp_config.as_deref(),
                &leased.connections.tools,
                session,
                deadline,
            )
            .await;
            result = after_correction(result, again, &reasons);
        }
    }
    let stands = match &result.output {
        Ok(Answer::Final(out)) => problems(cfg, leased, out, prepared.is_some()).is_empty(),
        _ => false,
    };
    if let (true, Ok(Answer::Final(out))) = (stands, &result.output) {
        if farewell {
            conversation::farewell(board, leased, out).await;
        }
        if let Some(p) = &prepared {
            let published = build::publish(cfg, job, p, out.clone()).await;
            result.output = Ok(Answer::Final(published));
        } else if job.station.kind == StationKind::Review {
            let held = review::last_round(job, out.clone());
            result.output = Ok(Answer::Final(
                review::publish(cfg, job, &leased.github_tokens, held).await,
            ));
        }
    }
    Ok(Produced {
        result,
        read: job.readable_artifacts.clone(),
        corrected,
    })
}

/// The checkout the agent starts in: a part's repository, else the only one checked out.
/// None when the job has several and changes no single one; the agent then starts beside
/// them.
fn working_repository<'a>(
    prepared: Option<&build::Prepared>,
    checkouts: &'a [(Repository, PathBuf)],
) -> Option<&'a Path> {
    if let Some(name) = prepared.and_then(|p| p.only.as_deref()) {
        return checkouts
            .iter()
            .find(|(r, _)| r.name == name)
            .map(|(_, p)| p.as_path());
    }
    match checkouts {
        [(_, path)] => Some(path.as_path()),
        _ => None,
    }
}

/// One run of the agent on `prompt`, until `deadline`.
#[allow(clippy::too_many_arguments)]
async fn once(
    cfg: &RunnerConfig,
    job: &thrum_protocol::Job,
    prompt: &str,
    env: Vec<(String, String)>,
    cwd: &Path,
    readable: Option<&Path>,
    beside: &[&Path],
    mcp: Option<&Path>,
    connection_tools: &[String],
    session: Session,
    deadline: tokio::time::Instant,
) -> AgentResult {
    let args = match cfg.agent.format {
        Format::Claude => {
            let mut args =
                agent::claude_args(job.station.kind, &cfg.allowed, session, thinking(cfg, job));
            if let Some(dir) = readable {
                args.extend(["--add-dir".to_owned(), dir.display().to_string()]);
            }
            args.extend(agent::git_in_checkouts(job.station.kind, beside));
            if let Some(config) = mcp {
                args.extend(agent::mcp_args(job.station.kind, config, connection_tools));
            }
            args
        }
        Format::Plain => Vec::new(),
    };
    let mut r = agent::run(
        &cfg.agent,
        agent::Run {
            prompt,
            env,
            cwd,
            timeout: deadline.saturating_duration_since(tokio::time::Instant::now()),
            args,
            isolated: false,
        },
    )
    .await;
    if matches!(r.output, Ok(Answer::Reply(_))) {
        r.output =
            Err("the agent replied as in a conversation, but this station has none".to_owned());
    }
    r
}

/// Why the board would refuse `out` as this job's artifact, before the runner publishes it.
/// A build's pull request is the runner's to open, so its absence is not the agent's fault.
fn problems(cfg: &RunnerConfig, leased: &Leased, out: &StationOutput, builds: bool) -> Vec<String> {
    let draft = build(
        cfg,
        leased,
        Utc::now(),
        AgentResult {
            output: Ok(Answer::Final(out.clone())),
            model: cfg.agent.model.clone(),
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        },
        Vec::new(),
        Vec::new(),
    );
    match draft.validate() {
        Ok(()) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .filter(|e| !(builds && *e == ArtifactError::BuildWithoutPullRequest))
            .map(|e| e.to_string())
            .collect(),
    }
}

/// The corrected run, costed with the first: both runs are paid for.
fn after_correction(first: AgentResult, again: AgentResult, reasons: &[String]) -> AgentResult {
    let output = match again.output {
        Ok(Answer::Unshaped(e)) | Err(e) => Err(uncorrected(reasons, &e)),
        Ok(answer) => Ok(answer),
    };
    AgentResult {
        output,
        model: again.model.or(first.model),
        tokens_in: first.tokens_in.saturating_add(again.tokens_in),
        tokens_out: first.tokens_out.saturating_add(again.tokens_out),
        usd_micros: first.usd_micros.saturating_add(again.usd_micros),
    }
}

/// Why a run asked once to correct its answer still has none: the first `reasons`, then `again`.
pub(crate) fn uncorrected(reasons: &[String], again: &str) -> String {
    format!(
        "The agent's answer was malformed:\n\n- {}\n\nAsked once to correct it, it failed: \
         {again}",
        reasons.join("\n- ")
    )
}

/// How often a clone is tried before the run gives up, and the waits between tries: a
/// network that drops for a few seconds must not end a conversation before it starts.
const CLONE_WAITS: [Duration; 2] = [Duration::from_secs(3), Duration::from_secs(10)];

/// The station's model and effort, else the runner's default model.
pub(crate) fn thinking<'a>(cfg: &'a RunnerConfig, job: &'a thrum_protocol::Job) -> Thinking<'a> {
    Thinking {
        model: job.station.model.as_deref().or(cfg.agent.model.as_deref()),
        effort: job.station.effort,
    }
}

async fn clone(url: &str, git_ref: Option<&str>, target: &Path) -> anyhow::Result<()> {
    let mut tries = 0;
    loop {
        let out = tokio::process::Command::new("git")
            .args([
                "clone",
                "--quiet",
                "--depth",
                &build::CLONE_DEPTH.to_string(),
                url,
            ])
            .arg(target)
            .output()
            .await?;
        if out.status.success() {
            break;
        }
        let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let Some(wait) = CLONE_WAITS.get(tries) else {
            anyhow::bail!(
                "git clone of {url} failed {} times; the last time with {}: {said}",
                tries + 1,
                out.status
            );
        };
        tracing::warn!(%url, error = %said, "git clone failed; trying again");
        let _ = tokio::fs::remove_dir_all(target).await;
        tokio::time::sleep(*wait).await;
        tries += 1;
    }
    if let Some(r) = git_ref {
        let out = tokio::process::Command::new("git")
            .current_dir(target)
            .args(["checkout", "--quiet", r])
            .output()
            .await?;
        anyhow::ensure!(
            out.status.success(),
            "git checkout {r} in {url} failed with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn media_type(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "md" => "text/markdown",
        "html" => "text/html",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        _ => "application/octet-stream",
    }
}

async fn upload_outputs(
    board: &Board,
    leased: &Leased,
    out_dir: &Path,
) -> anyhow::Result<Result<Vec<FileRef>, String>> {
    let mut names = Vec::new();
    let mut entries = tokio::fs::read_dir(out_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_file() {
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();
    // Every file is screened before any is uploaded: a text file leaves redacted, a binary
    // one that holds a secret refuses them all.
    let mut screened = Vec::new();
    for name in names {
        let bytes = tokio::fs::read(out_dir.join(&name)).await?;
        match leased.redact.screen(&name, bytes) {
            Ok(bytes) => screened.push((name, bytes)),
            Err(reason) => return Ok(Err(reason)),
        }
    }
    let mut files = Vec::new();
    for (name, bytes) in screened {
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let sha256 = Sha256::of(&bytes);
        let media_type = media_type(&name);
        board.upload(leased, &name, media_type, bytes).await?;
        files.push(FileRef {
            name,
            media_type: media_type.to_owned(),
            sha256,
            bytes: size,
        });
    }
    Ok(Ok(files))
}

fn build(
    cfg: &RunnerConfig,
    leased: &Leased,
    started_at: chrono::DateTime<Utc>,
    result: AgentResult,
    files: Vec<FileRef>,
    read: Vec<Uuid>,
) -> Artifact {
    let job = &leased.job;
    let output = match result.output {
        Ok(Answer::Final(out)) => Ok(out),
        Ok(Answer::Reply(_)) => Err("the agent never finished its answer".to_owned()),
        Ok(Answer::Unshaped(reason)) => Err(reason),
        Err(e) => Err(e),
    };
    let v3 = job.schema == thrum_protocol::JobSchema::V3;
    let (verdict, summary, body, links, parts, next, decisions, findings, duplicate_of) =
        match output {
            Ok(out) => (
                out.verdict,
                out.summary,
                out.body,
                out.links
                    .into_iter()
                    .filter_map(|l| {
                        Some(Link {
                            kind: l.kind,
                            url: l.url.parse().ok()?,
                            title: l.title,
                        })
                    })
                    .collect(),
                out.parts.into_iter().map(Into::into).collect(),
                // Only a pass names the next station's thinking, and only `v3` carries it.
                out.next.filter(|_| out.verdict == Verdict::Pass && v3),
                // Decisions too are `v3` only; the board checks where they may stand.
                if v3 { out.decisions } else { Vec::new() },
                // And a review's findings.
                if v3 { out.findings } else { Vec::new() },
                // And a triage's duplicate; the board checks where it may stand.
                out.duplicate_of.filter(|_| v3),
            ),
            Err(reason) => (
                Verdict::Error,
                "The station could not finish; see the error.".to_owned(),
                format!("## Error\n\n{reason}\n"),
                Vec::new(),
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                None,
            ),
        };
    Artifact {
        schema: job.schema.artifact(),
        id: Uuid::new_v4(),
        job: job.id,
        item: job.item.key.clone(),
        column: job.column,
        step: job.step,
        station: StationRef {
            kind: job.station.kind,
            name: job.station.name.clone(),
            version: job.station.version.clone(),
        },
        runner: RunnerRef {
            kind: cfg.kind,
            id: cfg.name.clone(),
            run_url: cfg.run_url.clone(),
        },
        model: result.model.map(|name| ModelRef {
            name,
            settings: job
                .station
                .effort
                .map(|e| {
                    std::collections::BTreeMap::from([(
                        "effort".to_owned(),
                        serde_json::json!(e.as_str()),
                    )])
                })
                .unwrap_or_default(),
        }),
        started_at,
        finished_at: Utc::now(),
        verdict,
        summary,
        body,
        files,
        links,
        parts,
        next,
        decisions,
        findings,
        duplicate_of,
        inputs: Inputs {
            item_digest: job.item.digest(),
            artifacts: read,
        },
        cost: Cost {
            tokens_in: result.tokens_in,
            tokens_out: result.tokens_out,
            usd_micros: result.usd_micros,
        },
    }
}

/// The same run, recorded as an error with `reason`, keeping its cost and files.
fn errored(artifact: &Artifact, reason: &str) -> Artifact {
    let mut a = artifact.clone();
    a.verdict = Verdict::Error;
    a.summary = "The station could not finish; see the error.".to_owned();
    a.body = format!("## Error\n\n{reason}\n");
    a.links.clear();
    a.parts.clear();
    a.next = None;
    a.decisions.clear();
    a.findings.clear();
    a.duplicate_of = None;
    a.finished_at = Utc::now().max(a.started_at);
    a
}

/// Write `bytes` to `path`, readable and writable by its owner only: it holds the job's token.
async fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(path).await?;
    tokio::io::AsyncWriteExt::write_all(&mut file, bytes).await?;
    Ok(())
}
