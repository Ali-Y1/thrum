use crate::store::{self, runner::AnsweredRow};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::types::Json as Jsonb;
use thrum_protocol::{Artifact, Job, Scope};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::board::messages;
use crate::error::{AppError, AppResult};
use crate::http::extract::leased_job;
use crate::identity::auth::RunnerAuth;
use crate::notices::{self, Notice};
use crate::{AppState, db};

#[derive(Debug, Default, Deserialize)]
pub struct LeaseBody {
    job_id: Option<Uuid>,
    /// Seconds to wait for a job when none is queued, at most 30.
    #[serde(default)]
    wait: Option<u64>,
    /// The runner runs chat turns too: it may get one instead of a job.
    #[serde(default)]
    chat: bool,
    /// The runner runs board tasks too: it may get one when it has no job and no
    /// chat turn to take.
    #[serde(default)]
    tasks: bool,
    /// With `tasks`, the runner runs routines too.
    #[serde(default)]
    routines: bool,
    /// The runner may start a connection's command.
    #[serde(default)]
    mcp_commands: bool,
}

#[derive(Debug, Serialize)]
pub struct Leased {
    job: Job,
    job_token: String,
    lease_seconds: i64,
    /// The org secrets this run receives as environment variables; never part
    /// of the job document the board stores.
    env: crate::vault::Env,
    /// For a review job: short-lived GitHub App installation tokens that may write pull
    /// requests, by repository (`owner/name`), so the review is posted as the app.
    /// Minted for this lease, never stored; absent when the org's app is not installed there.
    #[serde(skip_serializing_if = "crate::integrations::github_app::RunTokens::is_empty")]
    github_tokens: crate::integrations::github_app::RunTokens,
    /// The connections granted to the job's station kind; never part of the job.
    #[serde(skip_serializing_if = "crate::automation::connections::Delivery::is_empty")]
    connections: crate::automation::connections::Delivery,
}

/// A chat turn leased instead of a job.
#[derive(Debug, Serialize)]
pub struct LeasedChat {
    chat: crate::chat::ChatTurn,
    chat_token: String,
    lease_seconds: i64,
    /// The connections granted to the chat of its owner's role.
    #[serde(skip_serializing_if = "crate::automation::connections::Delivery::is_empty")]
    connections: crate::automation::connections::Delivery,
}

/// A board task leased instead of a job.
#[derive(Debug, Serialize)]
pub struct LeasedTask {
    task: crate::automation::board_tasks::Task,
    task_token: String,
    lease_seconds: i64,
    /// A routine's connections, or the one a check asks for its tools; never part
    /// of the task the board stores.
    #[serde(skip_serializing_if = "crate::automation::connections::Delivery::is_empty")]
    connections: crate::automation::connections::Delivery,
}

enum Got {
    Job(
        Box<Job>,
        String,
        crate::vault::Env,
        crate::automation::connections::Delivery,
    ),
    Chat(
        Box<crate::chat::ChatTurn>,
        String,
        crate::automation::connections::Delivery,
    ),
    Task(
        Box<crate::automation::board_tasks::Task>,
        String,
        crate::automation::connections::Delivery,
    ),
}

/// The oldest board task `runner` may take, with a routine's connections or the one a check
/// asks; a routine's run that cannot go (a connection left out) is failed and the next task is
/// tried.
async fn lease_task(
    tx: &mut sqlx::PgConnection,
    state: &AppState,
    runner: &crate::db::RunnerRow,
    routines: bool,
    commands: bool,
) -> AppResult<Option<Got>> {
    use crate::automation::board_tasks::Kind;
    loop {
        let Some((task, token)) = crate::automation::board_tasks::lease(
            tx,
            runner,
            state.config.lease_seconds,
            routines,
            commands,
        )
        .await?
        else {
            return Ok(None);
        };
        let keys = crate::vault::Keys::of(&state.config);
        match task.kind {
            Kind::RelatedJudge => {
                return Ok(Some(Got::Task(
                    Box::new(task),
                    token,
                    crate::automation::connections::Delivery::default(),
                )));
            }
            Kind::Routine => {
                if let Some(d) =
                    crate::automation::routines::leased(tx, keys, &task, runner, commands).await?
                {
                    return Ok(Some(Got::Task(Box::new(task), token, d)));
                }
            }
            Kind::ConnectionCheck => {
                if let Some(d) =
                    crate::automation::connections::check_leased(tx, keys, &task).await?
                {
                    return Ok(Some(Got::Task(Box::new(task), token, d)));
                }
            }
        }
    }
}

async fn lease_job(
    tx: &mut sqlx::PgConnection,
    state: &AppState,
    runner: &crate::db::RunnerRow,
    only: Option<Uuid>,
    commands: bool,
) -> AppResult<Option<Got>> {
    let leased = engine::lease(
        &mut *tx,
        runner,
        only,
        state.config.lease_seconds,
        state.config.chat_idle_seconds,
        crate::triage::embeddings::min_similarity(&state.config),
    )
    .await?;
    Ok(match leased {
        Some((job, token)) => {
            let env = crate::vault::deliver(
                tx,
                crate::vault::Keys::of(&state.config),
                job.id,
                engine::Holder::Runner(runner.id),
            )
            .await?;
            let project: Option<Uuid> = store::runner::project_of_job(&mut *tx, job.id).await?;
            let connections = crate::automation::connections::deliver(
                tx,
                crate::vault::Keys::of(&state.config),
                runner.org_id,
                project,
                crate::automation::connections::Target::Station(job.station.kind),
                runner,
                commands,
            )
            .await?;
            Some(Got::Job(Box::new(job), token, env, connections))
        }
        None => None,
    })
}

async fn lease_chat(
    tx: &mut sqlx::PgConnection,
    state: &AppState,
    runner: &crate::db::RunnerRow,
    commands: bool,
) -> AppResult<Option<Got>> {
    let board_url = state.config.public_url.clone().unwrap_or_default();
    let Some((mut turn, token)) =
        crate::chat::lease_turn(tx, runner, state.config.lease_seconds, &board_url).await?
    else {
        return Ok(None);
    };
    let connections = crate::automation::connections::deliver(
        tx,
        crate::vault::Keys::of(&state.config),
        runner.org_id,
        None,
        crate::automation::connections::Target::Chat(turn.owner.role),
        runner,
        commands,
    )
    .await?;
    // The turn may call the connections' tools beside the chat file's own.
    turn.tools.extend(connections.tools.iter().cloned());
    Ok(Some(Got::Chat(Box::new(turn), token, connections)))
}

pub async fn lease(
    State(state): State<AppState>,
    RunnerAuth(runner): RunnerAuth,
    body: Option<Json<LeaseBody>>,
) -> AppResult<Response> {
    let (only, wait, chat, tasks, routines, commands) =
        body.map_or((None, None, false, false, false, false), |Json(b)| {
            (
                b.job_id,
                b.wait,
                b.chat,
                b.tasks,
                b.routines,
                b.mcp_commands,
            )
        });
    // A runner asking for one job never gets a chat turn or a task.
    let chat = chat && only.is_none();
    let tasks = tasks && only.is_none();
    let until = notices::deadline(wait);
    let mut rx = state.notices.subscribe();
    let leased = loop {
        let mut tx = state.db.begin().await?;
        let leased = if chat {
            crate::chat::seen(&mut tx, &runner).await?;
            if crate::chat::turn_goes_first(&mut tx, &runner).await? {
                match lease_chat(&mut tx, &state, &runner, commands).await? {
                    Some(got) => Some(got),
                    None => lease_job(&mut tx, &state, &runner, only, commands).await?,
                }
            } else {
                match lease_job(&mut tx, &state, &runner, only, commands).await? {
                    Some(got) => Some(got),
                    None => lease_chat(&mut tx, &state, &runner, commands).await?,
                }
            }
        } else {
            lease_job(&mut tx, &state, &runner, only, commands).await?
        };
        // A task only when there is nothing else to take.
        let leased = match leased {
            None if tasks => lease_task(&mut tx, &state, &runner, routines, commands).await?,
            other => other,
        };
        tx.commit().await?;
        if leased.is_some() || tokio::time::Instant::now() >= until {
            break leased;
        }
        let org = runner.org_id;
        if !notices::wait(&mut rx, until, |n| n == Notice::Jobs(org)).await {
            break None;
        }
    };
    Ok(match leased {
        Some(Got::Job(job, job_token, env, connections)) => {
            let github_tokens = if job.station.kind == thrum_lifecycle::StationKind::Review {
                let repositories: Vec<String> = job
                    .item
                    .repositories
                    .iter()
                    .filter_map(|r| r.github.clone())
                    .collect();
                crate::integrations::github_app::RunTokens(
                    crate::integrations::github_app::review_tokens(
                        &state,
                        runner.org_id,
                        &repositories,
                    )
                    .await,
                )
            } else {
                crate::integrations::github_app::RunTokens::default()
            };
            Json(Leased {
                job: *job,
                job_token,
                lease_seconds: state.config.lease_seconds,
                env,
                github_tokens,
                connections,
            })
            .into_response()
        }
        Some(Got::Chat(turn, chat_token, connections)) => Json(LeasedChat {
            chat: *turn,
            chat_token,
            lease_seconds: state.config.lease_seconds,
            connections,
        })
        .into_response(),
        Some(Got::Task(task, task_token, connections)) => Json(LeasedTask {
            task: *task,
            task_token,
            lease_seconds: state.config.lease_seconds,
            connections,
        })
        .into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

pub async fn heartbeat(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    leased_job(&mut tx, id, &headers).await?;
    // A person's session holds its job longer than a runner (`engine::CLAIM_SECONDS`).
    let seconds: f64 = store::runner::extend_lease(
        &mut *tx,
        id,
        state.config.lease_seconds as f64,
        engine::CLAIM_SECONDS as f64,
    )
    .await?;
    store::runner::mark_runner_seen(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(Json(json!({ "lease_seconds": seconds as i64 })))
}

fn require_scope(job: &Job, scope: Scope) -> AppResult<()> {
    if job.scopes.contains(&scope) {
        Ok(())
    } else {
        Err(AppError::forbidden(format!(
            "this job has no {scope:?} scope"
        )))
    }
}

/// The item whose conversation a job on `item_id` reads: a part shares its parent's.
async fn conversation(conn: &mut sqlx::PgConnection, item_id: Uuid) -> AppResult<Uuid> {
    Ok(crate::board::parts::conversation_of(
        &crate::db::item_by_id(conn, item_id, false).await?,
    ))
}

pub async fn read_artifact(
    State(state): State<AppState>,
    Path((id, artifact_id)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
) -> AppResult<Json<Artifact>> {
    let mut tx = state.db.begin().await?;
    let job = leased_job(&mut tx, id, &headers).await?;
    require_scope(&job.payload, Scope::ReadArtifacts)?;
    if !job.payload.readable_artifacts.contains(&artifact_id) {
        return Err(AppError::forbidden("this job may not read that artifact"));
    }
    let Jsonb(artifact): Jsonb<Artifact> =
        store::runner::job_artifact(&mut *tx, artifact_id, job.item_id)
            .await?
            .ok_or_else(|| AppError::not_found("artifact not found"))?;
    tx.commit().await?;
    Ok(Json(artifact))
}

#[derive(Debug, Deserialize)]
pub struct FileQuery {
    name: String,
    media_type: String,
}

pub async fn upload_file(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
    bytes: Bytes,
) -> AppResult<Json<serde_json::Value>> {
    let plain = !q.name.trim().is_empty()
        && q.name != "."
        && q.name != ".."
        && !q.name.contains(['/', '\\'])
        && !q.name.chars().any(char::is_control);
    if !plain || q.media_type.trim().is_empty() {
        return Err(AppError::invalid(
            "a file needs a plain name and a media type",
            Vec::new(),
        ));
    }
    let mut tx = state.db.begin().await?;
    let job = leased_job(&mut tx, id, &headers).await?;
    require_scope(&job.payload, Scope::WriteArtifact)?;
    let digest = state.files.put(&bytes).await.map_err(AppError::internal)?;
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    store::runner::save_job_file(&mut *tx, id, &q.name, &q.media_type, digest.as_str(), size)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({
        "name": q.name, "media_type": q.media_type, "sha256": digest, "bytes": size,
    })))
}

#[derive(Debug, Deserialize)]
pub struct MessageBody {
    body: String,
}

/// The agent writes in the item's conversation.
pub async fn post_message(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<MessageBody>,
) -> AppResult<Json<thrum_protocol::Message>> {
    let mut tx = state.db.begin().await?;
    let job = leased_job(&mut tx, id, &headers).await?;
    require_scope(&job.payload, Scope::WriteMessage)?;
    let item = conversation(&mut tx, job.item_id).await?;
    let message =
        messages::post(&mut tx, item, Actor::agent(), Some(job.id), &body.body, &[]).await?;
    tx.commit().await?;
    Ok(Json(message))
}

/// A file of the item's conversation, for the agent to look at.
pub async fn message_file(
    State(state): State<AppState>,
    Path((id, message_id, n)): Path<(Uuid, i64, usize)>,
    headers: HeaderMap,
) -> AppResult<Response> {
    let mut conn = state.db.acquire().await?;
    let job = leased_job(&mut conn, id, &headers).await?;
    require_scope(&job.payload, Scope::ReadMessages)?;
    let item = conversation(&mut conn, job.item_id).await?;
    let file = messages::file_of(&mut conn, item, message_id, n).await?;
    crate::http::items::serve(&state, &file).await
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    #[serde(default)]
    after: i64,
    #[serde(default)]
    wait: Option<u64>,
}

/// The conversation after message `after`, waiting up to `wait` seconds for more.
pub async fn messages(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<MessagesQuery>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let item_id = {
        let mut conn = state.db.acquire().await?;
        let job = leased_job(&mut conn, id, &headers).await?;
        require_scope(&job.payload, Scope::ReadMessages)?;
        conversation(&mut conn, job.item_id).await?
    };
    let (found, _) = messages::wait_after(&state, item_id, q.after, q.wait).await?;
    Ok(Json(json!({ "messages": found })))
}

/// The stations that may use the board's tools: the ones that decide what an item
/// is and how it is done, and the review.
fn uses_tools(job: &Job) -> AppResult<()> {
    if job.station.kind.uses_board_tools() {
        Ok(())
    } else {
        Err(AppError::forbidden(format!(
            "the {} station has no board tools",
            job.station.kind
        )))
    }
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    q: String,
}

/// `GET /runner/jobs/{id}/search?q=`: the items of the job's scope like the text,
/// as related items with their similarity.
pub async fn search(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<SearchQuery>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let text = query.q.trim().chars().take(2_000).collect::<String>();
    if text.is_empty() {
        return Err(AppError::invalid("q is empty", Vec::new()));
    }
    let item = {
        let mut conn = state.db.acquire().await?;
        let job = leased_job(&mut conn, id, &headers).await?;
        require_scope(&job.payload, Scope::ReadItem)?;
        uses_tools(&job.payload)?;
        db::item_by_id(&mut conn, job.item_id, false).await?
    };
    // The text embedded by the board's model, outside any transaction; words when it fails.
    let vector = crate::triage::embeddings::query_vector(&state, item.org_id, &text).await;
    let mut conn = state.db.acquire().await?;
    let found = crate::triage::related::search(
        &mut conn,
        &item,
        &text,
        vector.as_ref().map(|(m, v)| (m.as_str(), v.as_slice())),
        crate::triage::embeddings::min_similarity(&state.config),
    )
    .await?;
    Ok(Json(json!(
        found
            .into_iter()
            .map(|(r, similarity)| json!({ "item": r, "similarity": similarity }))
            .collect::<Vec<_>>()
    )))
}

/// How much of a plan's or spec's body a station reads through the tool.
const READ_BODY_CHARS: usize = 6_000;

/// `GET /runner/jobs/{id}/items/{key}`: an item the job may read: its report and its
/// latest passing triage, plan, spec and close. Another space's is not found.
pub async fn read_item(
    State(state): State<AppState>,
    Path((id, key)): Path<(Uuid, String)>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let mut conn = state.db.acquire().await?;
    let job = leased_job(&mut conn, id, &headers).await?;
    require_scope(&job.payload, Scope::ReadItem)?;
    uses_tools(&job.payload)?;
    let item = db::item_by_id(&mut conn, job.item_id, false).await?;
    let Some(found) = crate::triage::related::readable(&mut conn, &item, &key).await? else {
        return Err(AppError::not_found(format!("item {key} not found")));
    };
    let read = db::item_by_id(&mut conn, found, false).await?;
    let artifacts: Vec<(String, String, String)> =
        store::runner::passing_artifacts(&mut *conn, found).await?;
    Ok(Json(json!({
        "key": read.key,
        "title": read.title,
        "body": read.body,
        "state": read.state,
        "outcome": read.outcome,
        "stations": artifacts.into_iter().map(|(station, summary, body)| json!({
            "station": station,
            "summary": summary,
            "body": body.chars().take(READ_BODY_CHARS).collect::<String>(),
        })).collect::<Vec<_>>(),
    })))
}

/// An answered decision: its item, question, options, choice or own words, and when.

#[derive(Debug, Deserialize)]
pub struct DecisionsQuery {
    #[serde(default)]
    q: Option<String>,
}

/// `GET /runner/jobs/{id}/decisions?q=`: the decisions staff answered on the items of the
/// job's scope and on its own, newest first, at most 30, the question or answer
/// containing `q` when given.
pub async fn decisions(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<DecisionsQuery>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let mut conn = state.db.acquire().await?;
    let job = leased_job(&mut conn, id, &headers).await?;
    require_scope(&job.payload, Scope::ReadItem)?;
    uses_tools(&job.payload)?;
    let item = db::item_by_id(&mut conn, job.item_id, false).await?;
    let filter = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(|q| {
            format!(
                "%{}%",
                q.replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            )
        });
    let rows: Vec<AnsweredRow> =
        store::runner::answered_decisions(&mut *conn, item.org_id, item.id, item.space_id, filter)
            .await?;
    Ok(Json(json!(
        rows.into_iter()
            .map(|(key, question, options, choice, other, at)| {
                let answer = other.or_else(|| {
                    choice.and_then(|c| {
                        options
                            .get(usize::try_from(c).ok()?)?
                            .get("label")?
                            .as_str()
                            .map(str::to_owned)
                    })
                });
                json!({ "item": key, "question": question, "answer": answer, "answered_at": at })
            })
            .collect::<Vec<_>>()
    )))
}

pub async fn submit_artifact(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Json<serde_json::Value>> {
    let artifact: Artifact = serde_json::from_slice(&body)
        .map_err(|e| AppError::invalid("not an artifact/v1 document", vec![e.to_string()]))?;
    let mut tx = state.db.begin().await?;
    let job = leased_job(&mut tx, id, &headers).await?;
    require_scope(&job.payload, Scope::WriteArtifact)?;
    let flags = engine::accept_artifact(&mut tx, &job, &artifact).await?;
    tx.commit().await?;
    Ok(Json(json!({ "accepted": true, "flags": flags })))
}

// ---------------------------------------------------------------------------------------
// Board tasks, on the task's own token

/// The leased task `id` whose token the request holds, locked.
async fn leased_task(
    conn: &mut sqlx::PgConnection,
    id: Uuid,
    headers: &HeaderMap,
) -> AppResult<crate::automation::board_tasks::TaskRow> {
    let token = crate::http::extract::bearer(headers).ok_or_else(AppError::unauthenticated)?;
    crate::automation::board_tasks::leased(conn, id, token, true).await
}

/// `POST /runner/tasks/{id}/heartbeat`: the runner is still at it.
pub async fn task_heartbeat(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    leased_task(&mut tx, id, &headers).await?;
    crate::automation::board_tasks::heartbeat(&mut tx, id, state.config.lease_seconds).await?;
    tx.commit().await?;
    Ok(Json(json!({ "lease_seconds": state.config.lease_seconds })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerdictsBody {
    verdicts: Vec<crate::triage::related_tuning::Verdict>,
}

/// `POST /runner/tasks/{id}/verdicts`: a `related_judge` task's verdicts so far;
/// they extend its lease. Answers how many items of the run are judged.
pub async fn task_verdicts(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<VerdictsBody>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    let task = leased_task(&mut tx, id, &headers).await?;
    if task.kind != crate::automation::board_tasks::Kind::RelatedJudge.as_str() {
        return Err(AppError::conflict("this task takes no verdicts"));
    }
    let judged = crate::triage::related_tuning::record(&mut tx, &task, &body.verdicts).await?;
    crate::automation::board_tasks::heartbeat(&mut tx, id, state.config.lease_seconds).await?;
    tx.commit().await?;
    Ok(Json(json!({ "judged": judged })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishBody {
    /// Why the run failed; none when it did its work.
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    cost_usd_micros: i64,
}

/// `POST /runner/tasks/{id}/finish`: the task ended, done or failed; its token is spent.
pub async fn task_finish(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<FinishBody>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    leased_task(&mut tx, id, &headers).await?;
    let error = body
        .error
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(|e| e.chars().take(500).collect::<String>());
    crate::automation::board_tasks::finish(&mut tx, id, error.as_deref(), body.cost_usd_micros)
        .await?;
    crate::automation::routines::task_finished(&mut tx, id).await?;
    crate::automation::connections::settle(&mut tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogBody {
    tools: Vec<crate::automation::connections::Tool>,
}

/// `POST /runner/tasks/{id}/catalog`: a `connection_check` task's tools, once.
pub async fn task_catalog(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<CatalogBody>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    let task = leased_task(&mut tx, id, &headers).await?;
    let n = crate::automation::connections::task_report(&mut tx, &task, body.tools).await?;
    tx.commit().await?;
    Ok(Json(json!({ "tools": n })))
}

/// `POST /runner/tasks/{id}/report`: a `routine` task's report and findings, once;
/// it extends its lease. Answers how many findings it proposed.
pub async fn task_report(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    headers: HeaderMap,
    Json(body): Json<crate::automation::routines::Report>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    let task = leased_task(&mut tx, id, &headers).await?;
    let proposed = crate::automation::routines::report(&mut tx, &task, &body).await?;
    crate::automation::board_tasks::heartbeat(&mut tx, id, state.config.lease_seconds).await?;
    tx.commit().await?;
    Ok(Json(json!({ "proposed": proposed })))
}
