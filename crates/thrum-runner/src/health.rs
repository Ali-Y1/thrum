//! Whether this runner can work: what cause a failure names, the runner's own state
//! once a run failed for an infrastructure cause, and how it checks itself again.
//!
//! - **Causes** are read only from what says why a run broke: Claude Code's own error and its
//!   standard error ([`classify`]), the runner's git and file system ([`classify_git`]). An
//!   answer the agent gave is never read for one.
//! - **Unhealthy**, the runner leases nothing (every slot waits, [`Health::wait_healthy`]) and
//!   tells the board. It checks itself again after 1 minute, then 2, 4, 8, 16 and every 30
//!   ([`wait_before`]), by the cause's cheapest real check ([`check`]), and resumes once it
//!   passes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chrono::{DateTime, Utc};
use thrum_protocol::Cause;
use tokio::process::Command;
use tokio::sync::Notify;

use crate::agent::Format;
use crate::run::RunnerConfig;

/// How much of a failure's reason the board is told.
pub const DETAIL_CHARS: usize = 500;

/// The shortest and the longest wait before the runner checks itself again.
pub const FIRST_WAIT: Duration = Duration::from_secs(60);
pub const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// How long one check may take.
const CHECK_SECONDS: u64 = 30;
/// How long the sign-in's probe, one tiny Claude Code run, may take.
const PROBE_SECONDS: u64 = 120;

/// What Claude Code's own error says about why a run broke: its sign-in, a full disk, or the
/// model provider. `None` for anything else: a work failure stays one.
pub fn classify(text: &str) -> Option<Cause> {
    let t = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if disk_full(&t) {
        return Some(Cause::DiskFull);
    }
    if any(&[
        "failed to authenticate",
        "authentication_error",
        "oauth session",
        "oauth token",
        "not logged in",
        "please run /login",
        "run /login",
        "invalid api key",
        "invalid x-api-key",
        "api error: 401",
        "credit balance is too low",
    ]) {
        return Some(Cause::AgentSignIn);
    }
    if any(&[
        "overloaded",
        "api error: 429",
        "api error: 500",
        "api error: 502",
        "api error: 503",
        "api error: 504",
        "api error: 529",
        "rate_limit",
        "rate limit",
        "usage limit",
        "request timed out",
        "connection error",
        "econnreset",
        "econnrefused",
        "etimedout",
        "enotfound",
        "eai_again",
        "socket hang up",
        "fetch failed",
        "service unavailable",
        "bad gateway",
        "gateway timeout",
    ]) {
        return Some(Cause::ModelProvider);
    }
    None
}

/// What the runner's own git said about why it could not reach a repository: refused or
/// missing credentials, a host that did not answer, or a full disk.
pub fn classify_git(text: &str) -> Option<Cause> {
    let t = text.to_lowercase();
    if disk_full(&t) {
        return Some(Cause::DiskFull);
    }
    let access = [
        "could not read username",
        "could not read password",
        "terminal prompts disabled",
        "authentication failed",
        "permission denied (publickey)",
        "host key verification failed",
        "repository not found",
        "could not resolve host",
        "unable to access",
        "connection timed out",
        "connection refused",
        "the requested url returned error: 401",
        "the requested url returned error: 403",
    ];
    access
        .iter()
        .any(|w| t.contains(w))
        .then_some(Cause::RepositoryAccess)
}

/// A full disk, in any of the ways a program says it.
fn disk_full(lower: &str) -> bool {
    [
        "enospc",
        "no space left on device",
        "disk is full",
        "disk full",
        "os error 28",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

/// A failure of the runner itself (a clone it could not make), with its cause: carried through
/// `anyhow` so the run's error artifact names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub cause: Cause,
    pub reason: String,
    /// The repository a check should reach again, for `repository_access`.
    pub url: Option<String>,
}

impl std::fmt::Display for Trouble {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for Trouble {}

/// The cause an error of the runner names: its own [`Trouble`], else a full disk anywhere in
/// its chain.
pub fn cause_of(e: &anyhow::Error) -> Option<(Cause, Option<String>)> {
    if let Some(t) = e.chain().find_map(|c| c.downcast_ref::<Trouble>()) {
        return Some((t.cause, t.url.clone()));
    }
    disk_full(&format!("{e:#}").to_lowercase()).then_some((Cause::DiskFull, None))
}

/// Why the runner cannot work now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unhealthy {
    pub cause: Cause,
    /// The failure's reason, redacted, at most [`DETAIL_CHARS`].
    pub detail: String,
    pub since: DateTime<Utc>,
    pub next_check: DateTime<Utc>,
    /// The checks that failed since.
    pub tries: u32,
    /// For `agent_sign_in`: the stored login when the run failed (`loginExpiresAt`), so a
    /// person's new sign-in is told from the one that failed.
    pub login: Option<String>,
    /// For `repository_access`: the repository to reach again.
    pub url: Option<String>,
}

/// The wait before the check after `tries` failed ones: 1 minute, doubling, at most 30.
pub fn wait_before(tries: u32) -> Duration {
    FIRST_WAIT
        .saturating_mul(2u32.saturating_pow(tries.min(16)))
        .min(LONGEST_WAIT)
}

/// The runner's health, shared by its slots and its checker.
#[derive(Debug, Clone, Default)]
pub struct Health {
    state: Arc<Mutex<Option<Unhealthy>>>,
    changed: Arc<Notify>,
}

impl Health {
    pub fn current(&self) -> Option<Unhealthy> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A run failed for `cause`: the runner stops leasing. An earlier failure of the same cause
    /// keeps its start and its checks.
    pub fn fail(&self, cause: Cause, detail: &str, url: Option<String>) -> Unhealthy {
        let now = Utc::now();
        let detail: String = detail.trim().chars().take(DETAIL_CHARS).collect();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let next = match state.take() {
            Some(mut u) if u.cause == cause => {
                u.detail = detail;
                u.url = url.or(u.url);
                u
            }
            _ => Unhealthy {
                cause,
                detail,
                since: now,
                next_check: now + chrono::Duration::from_std(FIRST_WAIT).unwrap_or_default(),
                tries: 0,
                login: None,
                url,
            },
        };
        *state = Some(next.clone());
        drop(state);
        self.changed.notify_waiters();
        next
    }

    /// A check failed again: the next one waits longer.
    pub fn still(&self, detail: &str) -> Option<Unhealthy> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let u = state.as_mut()?;
        u.tries = u.tries.saturating_add(1);
        u.detail = detail.trim().chars().take(DETAIL_CHARS).collect();
        u.next_check =
            Utc::now() + chrono::Duration::from_std(wait_before(u.tries)).unwrap_or_default();
        Some(u.clone())
    }

    /// Remember the stored login a sign-in failure happened with.
    pub fn remember_login(&self, login: Option<String>) {
        if let Some(u) = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            u.login = login;
        }
    }

    /// The runner works again.
    pub fn recover(&self) {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.changed.notify_waiters();
    }

    /// Wait until the runner is healthy.
    pub async fn wait_healthy(&self) {
        loop {
            let changed = self.changed.notified();
            if self.current().is_none() {
                return;
            }
            changed.await;
        }
    }

    /// Wait until the health changes.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }
}

/// Claude Code's stored sign-in, as `claude auth status --json` reports it without the network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    pub logged_in: bool,
    /// When the stored login stops refreshing (`loginExpiresAt`), as Claude Code writes it.
    pub expires: Option<String>,
}

impl SignIn {
    /// Why it cannot run, when it cannot: signed out, or a login past its end.
    pub fn problem(&self, now: DateTime<Utc>) -> Option<String> {
        if !self.logged_in {
            return Some("Claude Code is signed out".to_owned());
        }
        let ended = self
            .expires
            .as_deref()
            .and_then(|t| t.parse::<DateTime<Utc>>().ok())
            .is_some_and(|t| t <= now);
        ended.then(|| {
            format!(
                "Claude Code's sign-in ended at {}",
                self.expires.as_deref().unwrap_or("?")
            )
        })
    }
}

/// `claude auth status --json`'s answer, or why it gave none.
pub fn parse_sign_in(stdout: &str) -> Result<SignIn, String> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("claude auth status said no JSON: {e}"))?;
    Ok(SignIn {
        logged_in: v["loggedIn"].as_bool().unwrap_or(false),
        expires: v["loginExpiresAt"].as_str().map(str::to_owned),
    })
}

/// The Claude Code program the runner runs, when its agent is Claude Code.
fn claude_program(cfg: &RunnerConfig) -> Option<&str> {
    match cfg.agent.format {
        Format::Claude => cfg.agent.argv.first().map(String::as_str),
        Format::Plain => None,
    }
}

/// Claude Code's stored sign-in on this host; `None` when the agent is not Claude Code.
pub async fn sign_in(cfg: &RunnerConfig) -> Option<Result<SignIn, String>> {
    let program = claude_program(cfg)?;
    let out = tokio::time::timeout(
        Duration::from_secs(CHECK_SECONDS),
        Command::new(program)
            .args(["auth", "status", "--json"])
            .kill_on_drop(true)
            .output(),
    )
    .await;
    Some(match out {
        Err(_) => Err("claude auth status did not answer".to_owned()),
        Ok(Err(e)) => Err(format!("could not start `{program}`: {e}")),
        Ok(Ok(o)) => parse_sign_in(&String::from_utf8_lossy(&o.stdout)),
    })
}

/// One tiny Claude Code run that needs a working sign-in and provider: haiku, no tools, one
/// turn, at most five cents.
async fn probe(cfg: &RunnerConfig, program: &str) -> Result<(), String> {
    let mut child = Command::new(program)
        .args([
            "-p",
            "--output-format",
            "json",
            "--strict-mcp-config",
            "--setting-sources",
            "project",
            "--model",
            "haiku",
            "--tools",
            "",
            "--max-turns",
            "1",
            "--max-budget-usd",
            "0.05",
        ])
        .current_dir(&cfg.work_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("could not start `{program}`: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = tokio::io::AsyncWriteExt::write_all(&mut stdin, b"Reply with the word OK.").await;
    }
    let out = tokio::time::timeout(Duration::from_secs(PROBE_SECONDS), child.wait_with_output())
        .await
        .map_err(|_| "the sign-in probe did not finish".to_owned())?
        .map_err(|e| format!("the sign-in probe failed: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    match crate::agent::parse_claude_reply(&stdout, None) {
        Some(r) => r.text.map(|_| ()),
        None => Err(format!(
            "the sign-in probe exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

/// Free bytes on the file system holding `dir`, by POSIX `df -Pk`.
pub async fn free_bytes(dir: &Path) -> Result<u64, String> {
    let out = tokio::time::timeout(
        Duration::from_secs(CHECK_SECONDS),
        Command::new("df").arg("-Pk").arg(dir).output(),
    )
    .await
    .map_err(|_| "df did not answer".to_owned())?
    .map_err(|e| format!("could not start df: {e}"))?;
    parse_df(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| format!("df gave nothing to read for {}", dir.display()))
}

/// The available kilobytes of `df -Pk`'s one line, in bytes.
pub fn parse_df(stdout: &str) -> Option<u64> {
    let line = stdout.lines().nth(1)?;
    let available: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(available.saturating_mul(1024))
}

/// The directories whose file systems must have room: the work directory and the home
/// directory, where Claude Code keeps its transcripts.
fn disk_dirs(cfg: &RunnerConfig) -> Vec<PathBuf> {
    let mut dirs = vec![cfg.work_dir.clone()];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home));
    }
    dirs
}

async fn check_disk(cfg: &RunnerConfig) -> Result<(), String> {
    let need = cfg.min_free_mb.saturating_mul(1024 * 1024);
    for dir in disk_dirs(cfg) {
        if !dir.exists() {
            continue;
        }
        let free = free_bytes(&dir).await?;
        if free < need {
            return Err(format!(
                "{} has {} MB free, under the {} MB a run needs",
                dir.display(),
                free / (1024 * 1024),
                cfg.min_free_mb
            ));
        }
    }
    Ok(())
}

async fn check_repository(url: &str) -> Result<(), String> {
    let out = tokio::time::timeout(
        Duration::from_secs(CHECK_SECONDS),
        Command::new("git")
            .args(["ls-remote", "--quiet", url, "HEAD"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "git ls-remote did not answer".to_owned())?
    .map_err(|e| format!("could not start git: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git ls-remote failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Check again what `u` says is wrong: `Ok` when the runner may work.
pub async fn check(cfg: &RunnerConfig, u: &Unhealthy) -> Result<(), String> {
    match u.cause {
        Cause::AgentSignIn => {
            let Some(status) = sign_in(cfg).await else {
                // Another agent: nothing to check; it is tried again after the wait.
                return Ok(());
            };
            let status = status?;
            if let Some(problem) = status.problem(Utc::now()) {
                return Err(problem);
            }
            if status.expires.is_some() && status.expires != u.login {
                // A person signed in again.
                return Ok(());
            }
            match claude_program(cfg) {
                Some(program) => probe(cfg, program).await,
                None => Ok(()),
            }
        }
        Cause::DiskFull => check_disk(cfg).await,
        Cause::RepositoryAccess => match &u.url {
            Some(url) => check_repository(url).await,
            None => Ok(()),
        },
        // No probe: it would spend, and add to the load. The wait is the check.
        Cause::ModelProvider | Cause::TimeBudget | Cause::DollarBudget | Cause::NotDeployed => {
            Ok(())
        }
    }
}

/// What a runner that starts checks before its first lease: Claude Code's stored sign-in
/// (without the network) and its disk. The first cause found, with why.
pub async fn at_start(cfg: &RunnerConfig) -> Option<(Cause, String)> {
    if let Some(Ok(status)) = sign_in(cfg).await {
        if let Some(problem) = status.problem(Utc::now()) {
            return Some((Cause::AgentSignIn, problem));
        }
    }
    check_disk(cfg)
        .await
        .err()
        .map(|why| (Cause::DiskFull, why))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_codes_own_errors_name_their_cause() {
        for (text, cause) in [
            (
                "Claude Code reported an error: Failed to authenticate: OAuth session expired \
                 and could not be refreshed",
                Cause::AgentSignIn,
            ),
            ("Invalid API key · Please run /login", Cause::AgentSignIn),
            ("Credit balance is too low", Cause::AgentSignIn),
            (
                "Claude Code could not save all of this session's transcript under \
                 /home/a/.claude because the disk is full (ENOSPC)",
                Cause::DiskFull,
            ),
            (
                "Error: No space left on device (os error 28)",
                Cause::DiskFull,
            ),
            (
                "API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\"}}",
                Cause::ModelProvider,
            ),
            (
                "Claude AI usage limit reached|1795100000",
                Cause::ModelProvider,
            ),
            ("API Error: Connection error.", Cause::ModelProvider),
            ("API Error: Request timed out.", Cause::ModelProvider),
        ] {
            assert_eq!(classify(text), Some(cause), "{text}");
        }
        // A crash that names none of them is the work's.
        for text in [
            "the agent exited with exit status: 1\n\nthread 'main' panicked",
            "the agent's answer is not a station output: missing field `verdict`",
            "",
        ] {
            assert_eq!(classify(text), None, "{text}");
        }
    }

    #[test]
    fn the_runners_git_names_access_or_a_full_disk() {
        assert_eq!(
            classify_git(
                "fatal: could not read Username for 'https://github.com': terminal prompts \
                 disabled"
            ),
            Some(Cause::RepositoryAccess)
        );
        assert_eq!(
            classify_git("remote: Repository not found.\nfatal: repository '…' not found"),
            Some(Cause::RepositoryAccess)
        );
        assert_eq!(
            classify_git("fatal: Could not resolve host: github.com"),
            Some(Cause::RepositoryAccess)
        );
        assert_eq!(
            classify_git("error: unable to write file x: No space left on device"),
            Some(Cause::DiskFull)
        );
        assert_eq!(
            classify_git("error: pathspec 'v9' did not match any file(s) known to git"),
            None
        );
    }

    #[test]
    fn a_trouble_is_found_in_its_chain_and_a_full_disk_anywhere() {
        let e = anyhow::Error::new(Trouble {
            cause: Cause::RepositoryAccess,
            reason: "git clone failed".to_owned(),
            url: Some("https://example.com/r.git".to_owned()),
        })
        .context("preparing the job");
        assert_eq!(
            cause_of(&e),
            Some((
                Cause::RepositoryAccess,
                Some("https://example.com/r.git".to_owned())
            ))
        );
        let io = anyhow::anyhow!("writing job.json: No space left on device (os error 28)");
        assert_eq!(cause_of(&io), Some((Cause::DiskFull, None)));
        assert_eq!(cause_of(&anyhow::anyhow!("the spec is missing")), None);
    }

    #[test]
    fn the_wait_doubles_from_a_minute_to_half_an_hour() {
        let minutes: Vec<u64> = (0..8).map(|n| wait_before(n).as_secs() / 60).collect();
        assert_eq!(minutes, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(wait_before(u32::MAX), LONGEST_WAIT);
    }

    #[test]
    fn a_sign_in_is_read_from_claude_auth_status() {
        let now: DateTime<Utc> = "2026-11-19T12:00:00Z".parse().unwrap();
        let ok = parse_sign_in(
            r#"{"loggedIn": true, "authMethod": "claude.ai", "loginExpiresAt": "2026-11-27T11:55:42.937Z"}"#,
        )
        .unwrap();
        assert_eq!(ok.problem(now), None);
        assert_eq!(ok.expires.as_deref(), Some("2026-11-27T11:55:42.937Z"));
        let ended =
            parse_sign_in(r#"{"loggedIn": true, "loginExpiresAt": "2026-11-18T13:00:00Z"}"#)
                .unwrap();
        assert_eq!(
            ended.problem(now).as_deref(),
            Some("Claude Code's sign-in ended at 2026-11-18T13:00:00Z")
        );
        let out = parse_sign_in(r#"{"loggedIn": false}"#).unwrap();
        assert_eq!(
            out.problem(now).as_deref(),
            Some("Claude Code is signed out")
        );
        assert!(parse_sign_in("Not logged in").is_err());
    }

    #[test]
    fn df_reads_the_available_kilobytes() {
        let out = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n\
                   /dev/nvme0n1p2   959786032 712345678 198765432      79% /\n";
        assert_eq!(parse_df(out), Some(198_765_432 * 1024));
        assert_eq!(parse_df("garbage"), None);
    }

    fn cfg(work_dir: PathBuf, min_free_mb: u64) -> RunnerConfig {
        RunnerConfig {
            server: "http://127.0.0.1:9".to_owned(),
            token: "t".to_owned(),
            name: "test".to_owned(),
            kind: thrum_protocol::RunnerKind::Device,
            agent: crate::agent::AgentSpec {
                argv: vec!["true".to_owned()],
                format: Format::Plain,
                model: None,
            },
            checkout: false,
            work_dir,
            run_url: None,
            parallel: 1,
            wait_seconds: 0,
            allowed: Vec::new(),
            github_api: String::new(),
            github_token: None,
            chat: false,
            chat_seconds: 1,
            tasks: false,
            task_seconds: 1,
            routines: false,
            mcp_commands: false,
            health: Health::default(),
            min_free_mb,
        }
    }

    fn unhealthy(cause: Cause, url: Option<String>) -> Unhealthy {
        Unhealthy {
            cause,
            detail: String::new(),
            since: Utc::now(),
            next_check: Utc::now(),
            tries: 0,
            login: None,
            url,
        }
    }

    /// Each cause's check, run for real: the disk by `df`, a repository by `git ls-remote`, and
    /// what an agent other than Claude Code cannot check passes after the wait.
    #[tokio::test]
    async fn each_cause_is_checked_again_for_real() {
        let dir = std::env::temp_dir().join(format!("thrum-health-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let disk = unhealthy(Cause::DiskFull, None);
        assert_eq!(check(&cfg(dir.clone(), 0), &disk).await, Ok(()));
        let why = check(&cfg(dir.clone(), u64::MAX / (2 * 1024 * 1024)), &disk)
            .await
            .unwrap_err();
        assert!(why.contains("MB free, under the"), "{why}");

        let bare = dir.join("r.git");
        let init = std::process::Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(&bare)
            .status()
            .unwrap();
        assert!(init.success());
        let reachable = unhealthy(
            Cause::RepositoryAccess,
            Some(format!("file://{}", bare.display())),
        );
        assert_eq!(check(&cfg(dir.clone(), 0), &reachable).await, Ok(()));
        let gone = unhealthy(
            Cause::RepositoryAccess,
            Some(format!("file://{}", dir.join("missing.git").display())),
        );
        let why = check(&cfg(dir.clone(), 0), &gone).await.unwrap_err();
        assert!(why.starts_with("git ls-remote failed"), "{why}");

        // A plain agent has no sign-in to read; the model provider is never probed.
        for cause in [Cause::AgentSignIn, Cause::ModelProvider] {
            assert_eq!(
                check(&cfg(dir.clone(), 0), &unhealthy(cause, None)).await,
                Ok(())
            );
        }
        // A starting runner with room and no Claude Code finds nothing wrong.
        assert_eq!(at_start(&cfg(dir.clone(), 0)).await, None);
        assert_eq!(
            at_start(&cfg(dir.clone(), u64::MAX / (2 * 1024 * 1024)))
                .await
                .map(|(c, _)| c),
            Some(Cause::DiskFull)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_failure_of_the_same_cause_keeps_its_start() {
        let h = Health::default();
        let first = h.fail(Cause::DiskFull, "full", None);
        assert_eq!(first.tries, 0);
        let again = h.still("still full").unwrap();
        assert_eq!(again.tries, 1);
        let same = h.fail(Cause::DiskFull, "full again", None);
        assert_eq!((same.since, same.tries), (first.since, 1));
        let other = h.fail(Cause::AgentSignIn, "signed out", None);
        assert_eq!(other.tries, 0);
        h.recover();
        assert_eq!(h.current(), None);
    }
}
