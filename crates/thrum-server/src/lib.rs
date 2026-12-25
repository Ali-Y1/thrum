//! The thrum board service.
//!
//! An axum application over PostgreSQL. [`router`] serves the API of `docs/api.md`;
//! [`background`] expires lost leases and dispatches GitHub jobs. The rules themselves
//! live in `thrum-lifecycle` and `thrum-protocol`; [`engine`] applies them.

pub mod automation;
pub mod board;
pub mod chat;
pub mod ci;
pub mod config;
pub mod db;
pub mod doctor;
pub mod drive;
pub mod error;
pub mod feature_map;
pub mod features;
pub mod files;
pub mod healing;
pub mod http;
pub mod identity;
pub mod insights;
pub mod integrations;
pub mod merge;
pub mod notices;
pub mod oauth;
pub mod review_findings;
pub mod saved_views;
pub mod store;
pub mod triage;
pub mod upkeep;
pub mod vault;

use std::sync::Arc;
use std::time::Duration;

use sqlx::PgPool;

use automation::routines;
use board::{context, decisions, engine, releases};
use identity::{auth, mfa};
use integrations::{dispatch, github_app, history};
use triage::{embeddings, related_tuning, sort, tuning};

pub use config::Config;
pub use files::FileStore;
pub use notices::Notices;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub files: FileStore,
    pub config: Arc<Config>,
    pub http: reqwest::Client,
    pub notices: Notices,
    /// Installation tokens of the GitHub App, by installation.
    pub github_tokens: github_app::Tokens,
    /// Orgs the board said it cannot read GitHub for, so it says so once.
    pub github_warned: Arc<std::sync::Mutex<std::collections::HashSet<uuid::Uuid>>>,
    /// The orgs a sort tuning run is going for.
    pub tuning: tuning::Running,
    /// How embedding fares: its pause after a failure, the orgs whose calls fail.
    pub embeddings: embeddings::Health,
    /// The orgs a root context proposal is being drafted for.
    pub context_running: context::Running,
}

impl AppState {
    pub fn new(db: PgPool, config: Config) -> AppState {
        AppState {
            files: FileStore::new(config.files_dir.clone()),
            db,
            config: Arc::new(config),
            http: reqwest::Client::builder()
                .user_agent("thrum")
                .timeout(Duration::from_secs(20))
                .build()
                .expect("a plain HTTP client builds"),
            notices: Notices::default(),
            github_tokens: github_app::Tokens::default(),
            github_warned: Arc::default(),
            tuning: Arc::default(),
            embeddings: embeddings::Health::default(),
            context_running: Arc::default(),
        }
    }
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// The longest message a conversation takes.
pub const MAX_MESSAGE_CHARS: usize = 8_000;

pub use http::router;

/// One pass of the background work: lost leases (of jobs and of chat turns),
/// GitHub dispatches, then the sort tuning runs that are due, started in the
/// background, the routines that are due and the scheduled surveys.
pub async fn tick(state: &AppState) -> anyhow::Result<()> {
    expire_leases(state).await?;
    chat::expire(state).await?;
    dispatch::dispatch_pending(state).await?;
    tuning::run_due(state).await?;
    context::run_due(state).await?;
    related_tuning::run_due(state).await?;
    routines::run_due(state).await?;
    feature_map::run_due(state).await?;
    upkeep::run_due(state).await?;
    decisions::settle_due(state).await?;
    drive::lapse_due(state).await?;
    merge::run_due(state).await?;
    auth::sweep(state).await?;
    mfa::sweep(state).await?;
    Ok(())
}

async fn expire_leases(state: &AppState) -> anyhow::Result<()> {
    let mut tx = state.db.begin().await?;
    let sql = format!(
        "SELECT {} FROM jobs WHERE status = 'leased' AND lease_expires_at < now() FOR UPDATE SKIP LOCKED",
        db::JOB_COLUMNS
    );
    let lost: Vec<db::JobRow> = sqlx::query_as(&sql).fetch_all(&mut *tx).await?;
    for job in &lost {
        engine::lease_lost(&mut tx, job, state.config.max_attempts)
            .await
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
    }
    tx.commit().await?;
    Ok(())
}

/// Runs [`tick`] every `every` until the process ends, sorts the items of held jobs every
/// second ([`sort::run_pending`]), reads the repositories' pull
/// requests and commits from GitHub every minute when they are due ([`history::sync_due`]),
/// catches up on the items standing in Ship every hour, from the start
/// ([`releases::catch_up_due`]), runs again the checks and reviews that cannot let the
/// board merge (older than its record, or a check that ran before CI finished) every quarter of
/// an hour, from the start ([`merge::rerun_due`]), and embeds the items whose vector
/// is missing or stale ([`embeddings::refresh`]).
pub fn background(state: AppState, every: Duration) -> tokio::task::JoinHandle<()> {
    let reader = state.clone();
    let embedder = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(embeddings::EVERY);
        loop {
            interval.tick().await;
            if let Err(e) = embeddings::refresh(&embedder).await {
                tracing::warn!(error = %e, "embedding items failed");
            }
        }
    });
    // Jobs waiting for their item's sort wait at most a second for the board.
    let sorter = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        loop {
            interval.tick().await;
            if let Err(e) = sort::run_pending(&sorter).await {
                tracing::warn!(error = %e, "sorting held jobs failed");
            }
        }
    });
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            if let Err(e) = history::sync_due(&reader).await {
                tracing::warn!(error = %e, "reading GitHub failed");
            }
        }
    });
    // What became of each review finding, outside the tick: GitHub's latency never
    // delays dispatch.
    let judge = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            if let Err(e) = review_findings::run_due(&judge).await {
                tracing::warn!(error = %e, "judging review findings failed");
            }
        }
    });
    let catcher = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(releases::CATCH_UP_EVERY);
        loop {
            interval.tick().await;
            if let Err(e) = releases::catch_up_due(&catcher).await {
                tracing::warn!(error = %e, "catching up on Ship failed");
            }
        }
    });
    // Checks and reviews that cannot let the board merge run again, a few at a time.
    let rerunner = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(merge::RERUN_EVERY);
        loop {
            interval.tick().await;
            if let Err(e) = merge::rerun_due(&rerunner).await {
                tracing::warn!(error = %e, "re-running older reviews failed");
            }
        }
    });
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(every);
        loop {
            interval.tick().await;
            if let Err(e) = tick(&state).await {
                tracing::warn!(error = %e, "background tick failed");
            }
        }
    })
}
