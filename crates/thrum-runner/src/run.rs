use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use thrum_protocol::{
    Artifact, ArtifactError, Cause, Cost, FileRef, Inputs, Link, ModelRef, Repository, RunnerKind,
    RunnerRef, Sha256, StationKind, StationRef, Verdict,
};
use uuid::Uuid;

use crate::agent::{
    self, AgentResult, AgentSpec, Answer, Format, Session, StationOutput, Thinking,
};
use crate::attachments::{self, Saved};
use crate::client::{Board, Lease, Leased, LeasedChat, LeasedTask, SecretEnv, Submitted};
use crate::{
    build, chat, ci, commands, contract, conversation, doctor, existing, prompt, review, verify,
};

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
    /// Whether the runner can work, shared by its slots and its checker.
    pub health: crate::health::Health,
    /// The least free space, in MB, a run needs on the work directory's and the home
    /// directory's file systems.
    pub min_free_mb: u64,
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
    run_leased(cfg, leased).await
}

/// Answer a job this process holds, heartbeating while it runs: one a runner leased, or one a
/// person claimed and runs in a fresh session (`cfg.kind` is then `Session`).
pub async fn run_leased(cfg: &RunnerConfig, mut leased: Leased) -> anyhow::Result<Outcome> {
    let board = Board::new(&cfg.server, &cfg.token);
    // A git error may echo a URL: the runner's own tokens never leave in a report either.
    for (name, value) in [
        ("THRUM_GITHUB_TOKEN", cfg.github_token.as_deref()),
        ("THRUM_RUNNER_TOKEN", Some(cfg.token.as_str())),
    ] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            leased.redact.0.insert(name.to_owned(), value.to_owned());
        }
    }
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
            env: SecretEnv::default(),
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
    // The runner checks itself again while it cannot work.
    {
        let cfg = cfg.clone();
        slots.spawn(async move { checker(&cfg).await });
    }
    for slot in 0..cfg.parallel.max(1) {
        let cfg = cfg.clone();
        slots.spawn(async move {
            loop {
                // An unhealthy runner leases nothing until it recovers.
                cfg.health.wait_healthy().await;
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

/// What a runner that starts tells the board: whether Claude Code's stored sign-in
/// and its disk let it work, so a restart clears an older report. A GitHub Actions runner,
/// started per job, reports nothing.
pub async fn report_start(cfg: &RunnerConfig) {
    if cfg.kind != RunnerKind::Device {
        return;
    }
    let board = Board::new(&cfg.server, &cfg.token);
    match crate::health::at_start(cfg).await {
        Some((cause, why)) => {
            tracing::warn!(%cause, %why, "the runner cannot work; it checks itself again");
            let u = cfg.health.fail(cause, &why, None);
            report(&board, Some(&u)).await;
        }
        None => report(&board, None).await,
    }
}

/// Tell the board how the runner is; an older board, which has no health, is told nothing.
async fn report(board: &Board, unhealthy: Option<&crate::health::Unhealthy>) {
    if let Err(e) = board.health(unhealthy).await {
        tracing::warn!(error = %e, "telling the board the runner's health failed");
    }
}

/// A board task's or a chat turn's run that broke for the runner's own trouble stops the runner
/// as a job's does: it tells the board, and its checker takes it from there. The
/// task's and the turn's own retries stand; `secrets` are taken out of what the board is told.
pub(crate) async fn note_trouble(
    cfg: &RunnerConfig,
    reason: &str,
    secrets: &crate::client::SecretEnv,
) {
    let Some(cause) = crate::health::classify(reason).filter(|c| c.is_infrastructure()) else {
        return;
    };
    let mut redact = secrets.clone();
    for (name, value) in [
        ("THRUM_GITHUB_TOKEN", cfg.github_token.as_deref()),
        ("THRUM_RUNNER_TOKEN", Some(cfg.token.as_str())),
    ] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            redact.0.insert(name.to_owned(), value.to_owned());
        }
    }
    let u = cfg.health.fail(cause, &redact.redact(reason), None);
    tracing::warn!(%cause, "the runner stops taking work until it checks out");
    if cfg.kind == RunnerKind::Device {
        report(&Board::new(&cfg.server, &cfg.token), Some(&u)).await;
    }
}

/// While the runner cannot work, check it again after each wait, by its cause's check, and
/// tell the board how it went; once a check passes the slots lease again.
async fn checker(cfg: &RunnerConfig) {
    let board = Board::new(&cfg.server, &cfg.token);
    loop {
        let Some(u) = cfg.health.current() else {
            cfg.health.changed().await;
            continue;
        };
        if u.cause == thrum_protocol::Cause::AgentSignIn && u.login.is_none() {
            // The stored login the failure happened with: a person's new sign-in differs.
            if let Some(Ok(status)) = crate::health::sign_in(cfg).await {
                cfg.health.remember_login(status.expires);
            }
        }
        let wait = (u.next_check - Utc::now()).to_std().unwrap_or_default();
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = cfg.health.changed() => continue,
        }
        let Some(u) = cfg.health.current() else {
            continue;
        };
        match crate::health::check(cfg, &u).await {
            Ok(()) => {
                tracing::info!(cause = %u.cause, "the runner works again");
                cfg.health.recover();
                if cfg.kind == RunnerKind::Device {
                    report(&board, None).await;
                }
            }
            Err(why) => {
                tracing::warn!(cause = %u.cause, %why, "the runner still cannot work");
                if let Some(u) = cfg.health.still(&why) {
                    if cfg.kind == RunnerKind::Device {
                        report(&board, Some(&u)).await;
                    }
                }
            }
        }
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

    let produced = produce(
        cfg,
        board,
        leased,
        &dir,
        &out_dir,
        &checkout_dir,
        Reach::Board,
    )
    .await;
    // The repository a failed clone could not reach, for the runner's own check.
    let mut reach = None;
    let Produced {
        result,
        pulls,
        read,
        corrected,
        said,
    } = match produced {
        Ok(p) => p,
        Err(e) => {
            let found = crate::health::cause_of(&e);
            reach = found.as_ref().and_then(|(_, url)| url.clone());
            Produced {
                result: AgentResult::failed(format!("{e:#}"), cfg.agent.model.clone())
                    .because(found.map(|(cause, _)| cause)),
                pulls: Vec::new(),
                read: Vec::new(),
                corrected: false,
                said: String::new(),
            }
        }
    };
    // A verify's observations of the app's screens go with its files as `feature-map.json`; what of
    // them does not hold is left out and said in the body.
    let map_notes = match (&result.output, job.station.kind) {
        (Ok(Answer::Final(out)), StationKind::Verify) => {
            match out.feature_map.as_ref().map(|v| feature_map(v, &out_dir)) {
                Some((Some(report), notes)) => {
                    let path = out_dir.join(thrum_protocol::FEATURE_MAP_FILE);
                    tokio::fs::write(&path, serde_json::to_vec_pretty(&report)?).await?;
                    notes
                }
                Some((None, notes)) => notes,
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    // What a verify proved of the features its job names goes with its files as
    // `feature-results.json`; what of it does not hold is left out and said.
    let (results, results_notes) = match (&result.output, job.station.kind) {
        (Ok(Answer::Final(out)), StationKind::Verify) => match out.feature_results.as_ref() {
            Some(given) => {
                let (results, said) = thrum_protocol::FeatureResults::salvage(given);
                if let Some(r) = &results {
                    let path = out_dir.join(thrum_protocol::FEATURE_RESULTS_FILE);
                    tokio::fs::write(&path, serde_json::to_vec_pretty(r)?).await?;
                }
                (results, said)
            }
            None => (None, Vec::new()),
        },
        _ => (None, Vec::new()),
    };
    // A binary file that holds a secret is refused, and with it the answer.
    let (files, too_big, refused) = match upload_outputs(board, leased, &out_dir).await {
        Ok(Ok((files, too_big))) => (files, too_big, None),
        Ok(Err(reason)) => (Vec::new(), Vec::new(), Some(reason)),
        Err(e) => {
            tracing::warn!(error = %e, "attaching files failed");
            (Vec::new(), Vec::new(), None)
        }
    };
    let mut artifact = build(cfg, leased, started_at, result, files, read);
    // What a check or a review read, for the board's merge: `v3` only, and never on
    // an error, which reads nothing the board may act on.
    if job.schema == thrum_protocol::JobSchema::V3 && artifact.verdict != Verdict::Error {
        artifact.pull_requests = pulls;
    }
    if job.station.kind == StationKind::Verify {
        follow_features(&mut artifact, job, results.as_ref(), &results_notes);
    }
    if !map_notes.is_empty() {
        artifact.body.push_str(&format!(
            "\n\nLeft out of the feature map:\n\n- {}\n",
            map_notes.join("\n- ")
        ));
    }
    // The lines of the repositories' `.thrum/commands` it was not granted.
    artifact.body.push_str(&said);
    // A file the board would refuse for its size is left out, and the others still go: one long
    // recording must not cost a run its screenshots. The tester reads which.
    if !too_big.is_empty() {
        artifact.body.push_str(&format!(
            "\n\nNot attached (over the board's {} MB per file): {}.\n",
            FILE_LIMIT / (1024 * 1024),
            too_big.join(", ")
        ));
    }
    if let Some(reason) = refused {
        artifact = errored(
            &artifact,
            &format!("The run's files were not stored: {reason}."),
        );
    }
    // The runner's own trouble: it stops leasing and tells the board before the
    // artifact, so the job the board queues again goes to another runner.
    if let Some(cause) = artifact.cause.filter(|c| c.is_infrastructure()) {
        let reason = thrum_protocol::section_text(&artifact.body, "Error").unwrap_or_default();
        let u = cfg
            .health
            .fail(cause, &leased.redact.redact(&reason), reach.clone());
        tracing::warn!(job = %job.id, %cause, "the runner stops taking jobs until it checks out");
        if cfg.kind == RunnerKind::Device {
            report(board, Some(&u)).await;
        }
    }
    // Never submit what the board would refuse for its shape: say so instead. The agent was
    // already asked once to correct it (`produce`).
    let artifact = standing(job, artifact, corrected);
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

/// `artifact`, or an error saying why the board would refuse it for its shape or for statuses
/// that do not answer `job`'s last review; `corrected` when the agent was already
/// asked once to correct its answer.
fn standing(job: &thrum_protocol::Job, artifact: Artifact, corrected: bool) -> Artifact {
    let mut reasons: Vec<String> = match artifact.validate() {
        Ok(()) => Vec::new(),
        Err(errors) => errors.iter().map(ToString::to_string).collect(),
    };
    reasons.extend(
        artifact
            .previous_findings_problems(job)
            .iter()
            .map(ToString::to_string),
    );
    if reasons.is_empty() {
        return artifact;
    }
    errored(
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
    )
}

/// A review job replayed for an eval, in `dir`: checked out, prompted, run and
/// post-processed as a leased one is, and its artifact built and checked as one is, but
/// nothing leaves the runner: no board is asked or told anything, no GitHub review is posted.
/// The job's checkouts stay in `dir/checkouts` for the caller, who removes `dir`.
pub(crate) async fn replay(
    cfg: &RunnerConfig,
    leased: &Leased,
    dir: &Path,
) -> anyhow::Result<Artifact> {
    let out_dir = dir.join("out");
    let checkout_dir = dir.join("checkouts");
    tokio::fs::create_dir_all(&out_dir).await?;
    tokio::fs::create_dir_all(&checkout_dir).await?;
    let started_at = Utc::now();
    // Never called: a replay's job reads no artifact and holds no conversation, and its agent
    // gets no board tools.
    let board = Board::new(&cfg.server, &cfg.token);
    let produced = produce(
        cfg,
        &board,
        leased,
        dir,
        &out_dir,
        &checkout_dir,
        Reach::Replay,
    )
    .await;
    let Produced {
        result,
        pulls,
        read,
        corrected,
        said,
    } = match produced {
        Ok(p) => p,
        Err(e) => Produced {
            result: AgentResult::failed(format!("{e:#}"), cfg.agent.model.clone()),
            pulls: Vec::new(),
            read: Vec::new(),
            corrected: false,
            said: String::new(),
        },
    };
    let mut artifact = build(cfg, leased, started_at, result, Vec::new(), read);
    if artifact.verdict != Verdict::Error {
        artifact.pull_requests = pulls;
    }
    artifact.body.push_str(&said);
    Ok(standing(&leased.job, artifact, corrected))
}

/// What a run of the agent left, before it becomes an artifact.
struct Produced {
    result: AgentResult,
    /// The pull requests a check or a review read, as the runner checked them out.
    pulls: Vec<thrum_protocol::PullRead>,
    /// The artifacts the station read.
    read: Vec<Uuid>,
    /// The agent's first answer was malformed and it was asked once to correct it.
    corrected: bool,
    /// What the runner adds to the artifact's body, after the agent's answer.
    said: String,
}

/// Where a run's answer goes: a leased job's to the board and to GitHub; a replay's, an eval's,
/// nowhere, and its agent gets no board tools, there being no board item to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Board,
    Replay,
}

async fn produce(
    cfg: &RunnerConfig,
    board: &Board,
    leased: &Leased,
    dir: &Path,
    out_dir: &Path,
    checkout_dir: &Path,
    reach: Reach,
) -> anyhow::Result<Produced> {
    let job = &leased.job;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(job.budget.seconds);
    // A review keeps a share of its step for its verifiers.
    let finder_deadline = verify::finder_deadline(job, deadline);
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
    // Verify's doctor: what stage runs must contain the item's merges before any
    // agent drives it; what it could not read is said, and verify runs anyway.
    let mut doctor_said = String::new();
    if job.station.kind == StationKind::Verify {
        if let Some(d) = doctor::check(&reqwest::Client::new(), job, &checkouts).await {
            tokio::fs::write(
                out_dir.join(thrum_protocol::DOCTOR_FILE),
                serde_json::to_vec_pretty(&d.report)?,
            )
            .await?;
            doctor_said = doctor::unread_section(&d.unread);
            if !d.waiting.is_empty() {
                return Ok(Produced {
                    result: AgentResult {
                        output: Err(doctor::waiting_body(&d.waiting)),
                        cause: Some(Cause::NotDeployed),
                        model: None,
                        tokens_in: 0,
                        tokens_out: 0,
                        usd_micros: 0,
                    },
                    pulls: Vec::new(),
                    read: Vec::new(),
                    corrected: false,
                    said: doctor_said,
                });
            }
        }
    }
    let mut prepared = if job.station.kind == StationKind::Build {
        Some(build::prepare(job, &earlier, &checkouts).await?)
    } else {
        None
    };
    let key = job.item.key.to_string();
    if let Some(handover) = prepared.as_ref().and_then(|p| p.handover(&key)) {
        // A person resolves the merges; the agent does not run.
        return Ok(Produced {
            result: AgentResult {
                output: Ok(Answer::Final(handover)),
                cause: None,
                model: cfg.agent.model.clone(),
                tokens_in: 0,
                tokens_out: 0,
                usd_micros: 0,
            },
            pulls: Vec::new(),
            read: job.readable_artifacts.clone(),
            corrected: false,
            said: String::new(),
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
    // The check and the review work on the pull request's head; the review is told
    // the contract files it touches.
    let checked = if matches!(job.station.kind, StationKind::Check | StationKind::Review) {
        review::checkout(job, &checkouts).await
    } else {
        review::Checkout::default()
    };
    if let Some(why) = checked.refused {
        anyhow::bail!(why);
    }
    notes.extend(checked.notes.iter().cloned());
    let pulls = checked.reads();
    let (reviewed, contract) = (checked.start, checked.contract);
    let feature_findings = checked.features;
    let heads = checked.heads;
    let mut base = prompt::build(job, &earlier, &refs, &notes);
    base.push_str(&contract::prompt_section(&contract));
    // The check is told what CI said on the head it checks, each failed job's log read for it: its
    // agent has no token for GitHub. Saved beside the checkouts, where its tools
    // may read them.
    let ci = if job.station.kind == StationKind::Check {
        ci::read(
            cfg,
            &leased.github_tokens,
            &heads,
            &checkout_dir.join(ci::DIR),
        )
        .await
    } else {
        Vec::new()
    };
    base.push_str(&ci::prompt_section(&ci));
    // A run that carries on from one stopped at its budget is told what it had done.
    if let Some(stopped) = job
        .continues
        .and_then(|id| earlier.iter().find(|a| a.id == id))
    {
        prompt::lead(&mut base, &prompt::continues(job, stopped));
    }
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
    // The commands the build's and the check's repositories list, read from each one's default
    // branch: the checkout the agent starts in, or each one it starts beside.
    let in_scope: Vec<(String, &Path)> = refs
        .iter()
        .filter(|(_, p)| agent_dir.is_none_or(|dir| dir == *p))
        .cloned()
        .collect();
    let grants = commands::grants(job.station.kind, &in_scope, agent_dir.is_none()).await;
    base.push_str(&grants.prompt_section());
    let granted = grants.args();
    // A merge the agent finishes comes first in its brief.
    if let Some(p) = &prepared {
        prompt::lead(&mut base, &p.merge_brief(false, agent_dir.is_none()));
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
    let board_tools = reach == Reach::Board && agent::uses_board_tools(job.station.kind);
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
            // A command's `${THRUM_OUT_DIR}` is this job's: a browser's screenshots
            // land where the run's files are attached from.
            let config = leased
                .connections
                .config(base, out_dir)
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
        base.push_str(&leased.connections.prompt(Some(out_dir)));
    }
    // A station that runs commands is told its secrets by name and how to send one without
    // reading it; a sign-in's cookies go in a directory that is not attached.
    if job.station.kind.tools().commands && !leased.env.0.is_empty() {
        let private = dir.join("private");
        let mut make = tokio::fs::DirBuilder::new();
        #[cfg(unix)]
        make.mode(0o700);
        make.create(&private).await?;
        let names: Vec<&str> = leased.env.0.keys().map(String::as_str).collect();
        base.push_str(&prompt::secrets(&names, &private));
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
            out_dir,
            &beside,
            &granted,
            mcp_config.as_deref(),
            &leased.connections.tools,
            Session::Start(session),
            finder_deadline,
            verify::finder_dollars(job, 0),
        )
        .await;
        (r, false)
    };
    clear_verifications(job, &mut result);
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
        let left = finder_deadline.saturating_duration_since(tokio::time::Instant::now());
        let dollars = verify::finder_dollars(job, result.usd_micros);
        if !left.is_zero() && dollars != Some(0) {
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
                out_dir,
                &beside,
                &granted,
                mcp_config.as_deref(),
                &leased.connections.tools,
                session,
                finder_deadline,
                dollars,
            )
            .await;
            result = after_correction(result, again, &reasons);
            clear_verifications(job, &mut result);
        }
    }
    // A run stopped at its budget leaves what it had done for the run that carries on: the files it
    // saved and, for a build, its work, kept off the branch.
    let mut progress = String::new();
    if result.output.is_err() && result.cause.is_some_and(Cause::is_budget) {
        let mut lines = Vec::new();
        if let Some(p) = &prepared {
            lines.extend(build::keep_unfinished(job, p).await);
        }
        let saved = saved_files(out_dir).await;
        if !saved.is_empty() {
            lines.push(format!("- Saved, and attached: {}.", saved.join(", ")));
        }
        if lines.is_empty() {
            lines.push("- Nothing the runner could see.".to_owned());
        }
        progress = format!("\n## Progress\n\n{}\n", lines.join("\n"));
    }
    let stands = match &result.output {
        Ok(Answer::Final(out)) => problems(cfg, leased, out, prepared.is_some()).is_empty(),
        _ => false,
    };
    if let (true, Ok(Answer::Final(out))) = (stands, &result.output) {
        if farewell {
            conversation::farewell(board, leased, out).await;
        }
        if let Some(p) = prepared.as_mut() {
            let published = match build::publish(cfg, job, p, out.clone(), true).await {
                build::Published::Done(done) => done,
                // Pushing found the branch moved, and merging it conflicts outside the contract
                // files: the agent resolves it in the same session, once.
                build::Published::Resolve(so_far) => {
                    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                    if left.is_zero() {
                        build::unresolved_on_push(
                            p,
                            so_far,
                            &key,
                            "The run had no time left to ask the agent to resolve it.",
                        )
                        .await
                    } else {
                        let ask = p.merge_brief(true, agent_dir.is_none());
                        let (text, session) = match cfg.agent.format {
                            Format::Claude => (ask, Session::Resume(session)),
                            Format::Plain => (format!("{single}\n\n{ask}"), Session::None),
                        };
                        let mut env = env.clone();
                        env.push(("THRUM_RESOLVE".to_owned(), "1".to_owned()));
                        let again = once(
                            cfg,
                            job,
                            &text,
                            env,
                            agent_dir.unwrap_or(checkout_dir),
                            agent_dir.map(|_| checkout_dir),
                            out_dir,
                            &beside,
                            &granted,
                            mcp_config.as_deref(),
                            &leased.connections.tools,
                            session,
                            deadline,
                            dollars_left(job, result.usd_micros),
                        )
                        .await;
                        let answered = match &again.output {
                            Ok(Answer::Final(o)) if problems(cfg, leased, o, true).is_empty() => {
                                Ok(o.clone())
                            }
                            Ok(Answer::Final(o)) => Err(problems(cfg, leased, o, true).join("; ")),
                            Ok(Answer::Reply(_) | Answer::Unshaped(_)) => {
                                Err("it answered with no station output".to_owned())
                            }
                            Err(e) => Err(e.clone()),
                        };
                        result.model = again.model.or(result.model.take());
                        result.tokens_in = result.tokens_in.saturating_add(again.tokens_in);
                        result.tokens_out = result.tokens_out.saturating_add(again.tokens_out);
                        result.usd_micros = result.usd_micros.saturating_add(again.usd_micros);
                        match answered {
                            Ok(o) => match build::publish(cfg, job, p, o, false).await {
                                build::Published::Done(done) => done,
                                build::Published::Resolve(o) => {
                                    build::unresolved_on_push(
                                        p,
                                        o,
                                        &key,
                                        "The agent was asked once to resolve a conflict on \
                                         pushing; this is another.",
                                    )
                                    .await
                                }
                            },
                            Err(why) => {
                                build::unresolved_on_push(
                                    p,
                                    so_far,
                                    &key,
                                    &format!(
                                        "The agent was asked to resolve it, and its answer did \
                                         not stand: {why}."
                                    ),
                                )
                                .await
                            }
                        }
                    }
                }
            };
            result.output = Ok(Answer::Final(published));
        } else if job.station.kind == StationKind::Review {
            let code = verify::Code {
                heads: &heads,
                checkouts: &checkouts,
                beside: checkout_dir,
            };
            let dollars = dollars_left(job, result.usd_micros);
            let verified = verify::pass(cfg, job, out.clone(), &code, deadline, dollars).await;
            result.tokens_in = result.tokens_in.saturating_add(verified.tokens_in);
            result.tokens_out = result.tokens_out.saturating_add(verified.tokens_out);
            result.usd_micros = result.usd_micros.saturating_add(verified.usd_micros);
            let held = review::post_process(job, &contract, verified.out, &feature_findings);
            result.output = Ok(Answer::Final(match reach {
                Reach::Board => {
                    review::publish(cfg, job, &leased.github_tokens, &heads, held).await
                }
                Reach::Replay => held,
            }));
        }
    }
    Ok(Produced {
        result,
        pulls,
        read: job.readable_artifacts.clone(),
        corrected,
        said: format!(
            "{doctor_said}{}{}{progress}",
            ci::artifact_section(&ci),
            grants.artifact_section()
        ),
    })
}

/// Verify's verdict follows what it proved of the features its job names: a named
/// sub-feature that failed fails the run; a pass with any not proved is `needs_human`, saying
/// which. The body says each one's result, and what of the report was left out.
pub fn follow_features(
    artifact: &mut Artifact,
    job: &thrum_protocol::Job,
    results: Option<&thrum_protocol::FeatureResults>,
    left_out: &[String],
) {
    let named = job
        .features
        .as_ref()
        .map(thrum_protocol::JobFeatures::to_prove)
        .unwrap_or_default();
    if !left_out.is_empty() {
        artifact.body.push_str(&format!(
            "\n\nLeft out of the feature results:\n\n- {}\n",
            left_out.join("\n- ")
        ));
    }
    if named.is_empty() || artifact.verdict == Verdict::Error {
        return;
    }
    let (failed, unproved) = thrum_protocol::verdict_problems(&named, results);
    let mut lines = Vec::new();
    for (repository, id, subs) in &named {
        for sub in subs.iter() {
            let status = results
                .and_then(|r| r.of(repository, id, sub))
                .map_or("not reported", |r| r.status.as_str());
            lines.push(format!("- `{id}` › `{sub}`: {status}"));
        }
    }
    artifact.body.push_str(&format!(
        "\n\n## Features\n\nThe named sub-features, as this run reported them:\n\n{}\n",
        lines.join("\n")
    ));
    let has = |body: &str, section: &str| thrum_protocol::body_sections(body).contains(&section);
    if !failed.is_empty() {
        if artifact.verdict != Verdict::Fail {
            artifact.verdict = Verdict::Fail;
            artifact.summary = format!(
                "A named sub-feature failed: {}.",
                failed[0].chars().take(600).collect::<String>()
            );
        }
        for section in ["Steps", "Evidence"] {
            if !has(&artifact.body, section) {
                artifact
                    .body
                    .push_str(&format!("\n\n## {section}\n\nSee Features.\n"));
            }
        }
    } else if !unproved.is_empty() && artifact.verdict == Verdict::Pass {
        artifact.verdict = Verdict::NeedsHuman;
        artifact.summary = format!(
            "Not every named sub-feature was proved: {} of {} are not.",
            unproved.len(),
            named.iter().map(|(_, _, s)| s.len()).sum::<usize>()
        );
        artifact.body.push_str(&format!(
            "\n\n## Handover\n\nThe run passed its steps, but these named sub-features were not \
             proved; a person decides:\n\n- {}\n",
            unproved.join("\n- ")
        ));
    }
}

/// A run's answer about the app as a `feature-map/v2` report: a list of
/// screens, or `{ screens, flows }`, read leniently ([`thrum_protocol::feature_map::lenient`]).
/// A screen is left out only when what identifies it does not hold; anything else of it that
/// does not hold is left out of that screen, and a screenshot that is none of the run's files
/// is dropped from its screen. Returns the report and a note for each thing left out; `None`
/// when no screen is left.
pub(crate) fn feature_map(
    given: &serde_json::Value,
    out_dir: &Path,
) -> (Option<thrum_protocol::FeatureMapReport>, Vec<String>) {
    use thrum_protocol::{FeatureMapReport, Salvaged};
    let (screens, flows) = match given {
        serde_json::Value::Object(answer) if answer.contains_key("screens") => {
            (&answer["screens"], answer.get("flows"))
        }
        serde_json::Value::Array(_) => (given, None),
        _ => {
            return (
                None,
                vec!["feature_map is not a list of screens".to_owned()],
            );
        }
    };
    let Salvaged {
        mut report,
        left_out: mut notes,
    } = FeatureMapReport::salvage(screens, flows);
    for screen in report.iter_mut().flat_map(|r| r.screens.iter_mut()) {
        if let Some(name) = screen.screenshot.clone()
            && !out_dir.join(&name).is_file()
        {
            notes.push(format!(
                "{}: screenshot {name} is none of the run's pictures",
                screen.slug
            ));
            screen.screenshot = None;
        }
    }
    (report, notes)
}

/// The names of the files a run saved in `out_dir`, sorted.
async fn saved_files(out_dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(out_dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_type().await.is_ok_and(|t| t.is_file()) {
                if let Some(name) = entry.file_name().to_str() {
                    names.push(format!("`{name}`"));
                }
            }
        }
    }
    names.sort();
    names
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
    out_dir: &Path,
    beside: &[&Path],
    granted: &[String],
    mcp: Option<&Path>,
    connection_tools: &[String],
    session: Session,
    deadline: tokio::time::Instant,
    dollars: Option<u64>,
) -> AgentResult {
    let args = match cfg.agent.format {
        Format::Claude => {
            let mut args =
                agent::claude_args(job.station.kind, &cfg.allowed, session, thinking(cfg, job));
            // The step's dollars hold as its seconds do: what is left of them.
            args.extend(dollar_budget(dollars));
            if let Some(dir) = readable {
                args.extend(["--add-dir".to_owned(), dir.display().to_string()]);
            }
            // The run reads what it saved, a browser's screenshots included.
            args.extend(["--add-dir".to_owned(), out_dir.display().to_string()]);
            args.extend(agent::git_in_checkouts(job.station.kind, beside));
            // The repository's own commands, beside the runner's `--allow` ones.
            args.extend(granted.iter().cloned());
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

/// What is left of the job's dollars once `spent` is: `None` when the job sets none (0), so
/// nothing limits the run's spend.
pub(crate) fn dollars_left(job: &thrum_protocol::Job, spent: u64) -> Option<u64> {
    let budget = job.budget.usd_micros;
    (budget > 0).then(|| budget.saturating_sub(spent))
}

/// Claude Code's `--max-budget-usd` for the dollars left of the job's budget; none when the
/// job sets no dollars.
pub(crate) fn dollar_budget(micros: Option<u64>) -> Vec<String> {
    match micros {
        Some(m) if m > 0 => vec!["--max-budget-usd".to_owned(), chat::dollars(m)],
        _ => Vec::new(),
    }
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
            cause: None,
            model: cfg.agent.model.clone(),
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        },
        Vec::new(),
        Vec::new(),
    );
    let mut reasons: Vec<String> = match draft.validate() {
        Ok(()) => Vec::new(),
        Err(errors) => errors
            .into_iter()
            .filter(|e| !(builds && *e == ArtifactError::BuildWithoutPullRequest))
            .map(|e| e.to_string())
            .collect(),
    };
    // A fix round's statuses answer the job's last review.
    reasons.extend(
        draft
            .previous_findings_problems(&leased.job)
            .iter()
            .map(ToString::to_string),
    );
    reasons
}

/// A review's answer without the verifications its finder wrote: only the runner's verifier
/// sets one.
fn clear_verifications(job: &thrum_protocol::Job, result: &mut AgentResult) {
    if let (StationKind::Review, Ok(Answer::Final(out))) = (job.station.kind, &mut result.output) {
        verify::clear(out);
    }
}

/// The corrected run, costed with the first: both runs are paid for.
fn after_correction(first: AgentResult, again: AgentResult, reasons: &[String]) -> AgentResult {
    // A corrected run that broke for the runner's trouble or its budget says so.
    let cause = again.output.is_err().then_some(again.cause).flatten();
    let output = match again.output {
        Ok(Answer::Unshaped(e)) | Err(e) => Err(uncorrected(reasons, &e)),
        Ok(answer) => Ok(answer),
    };
    AgentResult {
        output,
        cause,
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

/// Clone `url`'s default branch into `target`, as a job's checkout is.
pub(crate) async fn clone_default(url: &str, target: &Path) -> anyhow::Result<()> {
    clone(url, None, target).await
}

async fn clone(url: &str, git_ref: Option<&str>, target: &Path) -> anyhow::Result<()> {
    let mut tries = 0;
    loop {
        let out = tokio::process::Command::new("git")
            // No terminal answers a credential prompt: fail at once with git's reason.
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "clone",
                "--quiet",
                // Kept in the clone's config: git's background maintenance after a fetch may
                // rewrite `.git/shallow` under the next fetch, which then fails.
                "--config",
                "maintenance.auto=false",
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
            let reason = format!(
                "git clone of {url} failed {} times; the last time with {}: {said}",
                tries + 1,
                out.status
            );
            // The runner's own credentials or network, or its disk.
            if let Some(cause) = crate::health::classify_git(&said) {
                return Err(crate::health::Trouble {
                    cause,
                    reason,
                    url: Some(url.to_owned()),
                }
                .into());
            }
            anyhow::bail!(reason);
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

pub(crate) fn media_type(name: &str) -> &'static str {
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
        // A browser's recording: Playwright writes WebM.
        "webm" => "video/webm",
        "mp4" => "video/mp4",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "md" => "text/markdown",
        "html" => "text/html",
        "txt" | "log" => "text/plain",
        "csv" => "text/csv",
        _ => "application/octet-stream",
    }
}

/// The most the board stores of one file (docs/api.md, `POST /runner/jobs/{id}/files`).
pub const FILE_LIMIT: u64 = 20 * 1024 * 1024;

/// Upload the files of `out_dir`: those attached, and each one left out for its size, named
/// with it; or why none may be stored. A runner's job and a job claimed into a person's session
/// attach their files the same way.
pub async fn upload_outputs(
    board: &Board,
    leased: &Leased,
    out_dir: &Path,
) -> anyhow::Result<Result<(Vec<FileRef>, Vec<String>), String>> {
    let mut names = Vec::new();
    let mut too_big = Vec::new();
    let mut entries = tokio::fs::read_dir(out_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_file() {
            if let Some(name) = entry.file_name().to_str() {
                let size = entry.metadata().await?.len();
                if size > FILE_LIMIT {
                    too_big.push((name.to_owned(), size));
                } else {
                    names.push(name.to_owned());
                }
            }
        }
    }
    names.sort();
    too_big.sort();
    let too_big: Vec<String> = too_big
        .into_iter()
        .map(|(name, size)| format!("`{name}` ({} MB)", size.div_ceil(1024 * 1024)))
        .collect();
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
    Ok(Ok((files, too_big)))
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
    let cause = result.cause;
    let output = match result.output {
        Ok(Answer::Final(out)) => Ok(out),
        Ok(Answer::Reply(_)) => Err("the agent never finished its answer".to_owned()),
        Ok(Answer::Unshaped(reason)) => Err(reason),
        Err(e) => Err(e),
    };
    let v3 = job.schema == thrum_protocol::JobSchema::V3;
    let (
        verdict,
        summary,
        body,
        links,
        parts,
        next,
        decisions,
        (findings, previous_findings),
        duplicate_of,
        (waits_for, features),
    ) = match output {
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
            // And a review's findings, and a fix round's statuses.
            if v3 {
                (out.findings, out.previous_findings)
            } else {
                (Vec::new(), Vec::new())
            },
            // And a triage's duplicate; the board checks where it may stand.
            out.duplicate_of.filter(|_| v3),
            // And what a plan or spec says the build waits for, and the features a
            // passing spec's change touches.
            (
                if v3 { out.waits_for } else { Vec::new() },
                if v3 && out.verdict == Verdict::Pass && job.station.kind == StationKind::Spec {
                    out.features
                } else {
                    Vec::new()
                },
            ),
        ),
        Err(reason) => (
            Verdict::Error,
            // A verify waiting for a deploy says what it waits for.
            if cause == Some(Cause::NotDeployed) {
                let line = reason
                    .split(". No agent ran")
                    .next()
                    .unwrap_or("Waiting for deploy");
                let short: String = line
                    .chars()
                    .take(thrum_protocol::SUMMARY_MAX_CHARS - 1)
                    .collect();
                format!("{short}.")
            } else {
                "The station could not finish; see the error.".to_owned()
            },
            format!("## Error\n\n{reason}\n"),
            Vec::new(),
            Vec::new(),
            None,
            Vec::new(),
            (Vec::new(), Vec::new()),
            None,
            (Vec::new(), Vec::new()),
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
            fresh: v3 && cfg.kind == RunnerKind::Session,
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
        previous_findings,
        duplicate_of,
        waits_for,
        features,
        // Only an error names one.
        cause: cause.filter(|_| verdict == Verdict::Error),
        // The runner's own record of what it checked out, set after the agent.
        pull_requests: Vec::new(),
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
    a.previous_findings.clear();
    a.duplicate_of = None;
    a.waits_for.clear();
    a.pull_requests.clear();
    // A board that does not know `cause` refused it: the error goes again without.
    a.cause = None;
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn statuses_that_miss_a_previous_finding_are_not_submitted() {
        let job: thrum_protocol::Job = serde_json::from_str(include_str!(
            "../../../schemas/examples/job.v3.review-round.json"
        ))
        .unwrap();
        let answered: Artifact = serde_json::from_str(include_str!(
            "../../../schemas/examples/artifact.v3.review-round.json"
        ))
        .unwrap();
        assert_eq!(standing(&job, answered.clone(), false), answered);
        let mut missing = answered;
        missing.previous_findings.truncate(1);
        let refused = standing(&job, missing, true);
        assert_eq!(refused.verdict, Verdict::Error);
        assert!(refused.previous_findings.is_empty());
        assert_eq!(
            refused.body,
            "## Error\n\nThe agent's answer was malformed, also after it was asked once to \
             correct it:\n\n- previous finding 2 has no status\n"
        );
    }

    #[test]
    fn a_screen_with_empty_notes_stays_in_the_map() {
        let out = std::env::temp_dir();
        let given = json!([
            { "slug": "suppliers", "reached": true, "title": "Suppliers", "url": "/suppliers",
              "menu": ["Purchases", "Suppliers"], "fields": ["Name"],
              "actions": ["New supplier"], "notes": "" },
            { "slug": "journal-entries", "reached": true, "title": "Journal entries", "notes": " " }
        ]);
        let (report, notes) = feature_map(&given, &out);
        assert!(notes.is_empty(), "{notes:?}");
        let report = report.unwrap();
        assert_eq!(report.screens.len(), 2);
        // Kept as it came: nothing is written in its place.
        assert_eq!(report.screens[0].notes.as_deref(), Some(""));
    }

    #[test]
    fn a_verify_map_keeps_the_screens_that_hold_and_says_why_of_the_others() {
        let out = std::env::temp_dir().join(format!("thrum-map-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(out.join("01-invoices.png"), b"png").unwrap();
        let given = json!([
            { "slug": "invoices", "reached": true, "title": "Invoices", "url": "/invoices",
              "screenshot": "01-invoices.png" },
            { "slug": "statement", "reached": true, "screenshot": "09-gone.png" },
            { "slug": "aging", "reached": false },
            { "slug": "Bad Slug", "reached": true },
            { "slug": "x", "reached": true, "colour": "red" },
            "not a screen"
        ]);
        let (report, notes) = feature_map(&given, &out);
        let report = report.unwrap();
        let kept: Vec<(&str, Option<&str>)> = report
            .screens
            .iter()
            .map(|s| (s.slug.as_str(), s.screenshot.as_deref()))
            .collect();
        // A field the format does not have costs its screen nothing.
        assert_eq!(
            kept,
            [
                ("invoices", Some("01-invoices.png")),
                ("statement", None),
                ("x", None)
            ]
        );
        assert_eq!(
            notes,
            [
                "screens[2] (aging): a screen not reached says why in reason",
                "screens[3]: slug \"Bad Slug\" is not lower-case letters, digits and -, starting \
                 with a letter or digit, at most 64",
                "x: colour left out: the format has no such field",
                "screens[5]: not a screen but a text",
                "statement: screenshot 09-gone.png is none of the run's pictures",
            ]
        );
        assert_eq!(
            feature_map(&json!("two screens"), &out),
            (
                None,
                vec!["feature_map is not a list of screens".to_owned()]
            )
        );
        assert_eq!(
            feature_map(&json!([]), &out),
            (None, vec!["screens is empty".to_owned()])
        );
        std::fs::remove_dir_all(&out).unwrap();
    }

    #[test]
    fn an_answer_names_screens_and_the_flow_it_walked() {
        let out = std::env::temp_dir();
        // The Help screen of the second live survey: one shortcut too long, and the screen
        // stays.
        let given = json!({
            "screens": [
                { "slug": "help", "reached": true, "title": "Help",
                  "shortcuts": [{ "keys": "k".repeat(41), "does": "search" },
                                { "keys": "?", "does": "open this page" }] },
                { "slug": "invoices-new", "reached": true, "title": "New Invoice",
                  "actions": ["Cancel",
                              { "label": "Ticket", "kind": "tile", "to": "invoices-new-ticket" },
                              { "label": "Save as Draft", "changes_data": true }] },
                { "slug": "invoices-new-ticket", "reached": true, "title": "Ticket",
                  "kind": "form", "parent": "invoices-new",
                  "step": "click the \"Ticket\" tile" }
            ],
            "flows": [
                { "slug": "add-a-ticket", "title": "Add a ticket",
                  "steps": [{ "entry": "invoices-new", "action": "Ticket" }] },
                { "slug": "broken", "steps": [{ "entry": "invoices-new" }] }
            ]
        });
        let (report, notes) = feature_map(&given, &out);
        let report = report.unwrap();
        assert_eq!(report.validate(), Ok(()));
        assert_eq!(report.screens.len(), 3);
        assert_eq!(report.screens[0].shortcuts.len(), 1);
        assert_eq!(report.screens[1].actions.len(), 3);
        assert_eq!(report.screens[1].actions[2].changes_data, Some(true));
        assert_eq!(report.screens[2].parent.as_deref(), Some("invoices-new"));
        assert_eq!(report.flows.len(), 1);
        assert_eq!(
            notes,
            [
                "help: 1 of its shortcuts left out: one's keys are longer than 40 characters",
                "flows[1] (broken): step 1 names no action and says nothing in note",
            ]
        );
        let written = serde_json::to_value(&report).unwrap();
        assert_eq!(written["schema"], "feature-map/v2");
    }
}

#[cfg(test)]
mod feature_tests {
    use serde_json::json;
    use thrum_protocol::{Artifact, Job, Verdict};

    use super::follow_features;

    fn job() -> Job {
        serde_json::from_str(include_str!(
            "../../../schemas/examples/job.v3.verify-features.json"
        ))
        .unwrap()
    }

    fn passed(job: &Job) -> Artifact {
        let mut a: Artifact = serde_json::from_str(include_str!(
            "../../../schemas/examples/artifact.v3.spec-features.json"
        ))
        .unwrap();
        a.job = job.id;
        a.station.kind = thrum_protocol::StationKind::Verify;
        a.features.clear();
        a.verdict = Verdict::Pass;
        a.body = "## Steps\n1. Opened it.\n\n## Evidence\n1. It holds.\n".to_owned();
        a
    }

    #[test]
    fn the_verdict_follows_the_named_sub_features() {
        let job = job();
        let results = |status: &str| {
            thrum_protocol::FeatureResults::salvage(&json!([{ "id": "statement-totals",
                "sub_features": [{ "id": "totals-in-box", "status": status,
                                   "evidence": ["01.png"], "reason": "the box is too small" }] }]))
            .0
        };
        // Proved: the pass stands, and the body says so.
        let mut a = passed(&job);
        follow_features(&mut a, &job, results("proved").as_ref(), &[]);
        assert_eq!(a.verdict, Verdict::Pass);
        assert!(a.body.contains("## Features\n\nThe named sub-features, as this run reported them:\n\n- `statement-totals` › `totals-in-box`: proved"));
        // Failed: the run fails.
        let mut a = passed(&job);
        follow_features(&mut a, &job, results("failed").as_ref(), &[]);
        assert_eq!(a.verdict, Verdict::Fail);
        assert!(
            a.summary
                .contains("totals-in-box: failed (the box is too small)"),
            "{}",
            a.summary
        );
        // Not reported: a pass needs a person.
        let mut a = passed(&job);
        follow_features(&mut a, &job, None, &["note 1 does not hold".to_owned()]);
        assert_eq!(a.verdict, Verdict::NeedsHuman);
        assert!(a.body.contains("## Handover"));
        assert!(
            a.body
                .contains("Left out of the feature results:\n\n- note 1 does not hold")
        );
        assert_eq!(a.validate(), Ok(()));
        // Without named features nothing changes.
        let mut bare = job.clone();
        bare.features = None;
        let mut a = passed(&bare);
        follow_features(&mut a, &bare, None, &[]);
        assert_eq!(a.verdict, Verdict::Pass);
        assert!(!a.body.contains("## Features"));
    }
}
