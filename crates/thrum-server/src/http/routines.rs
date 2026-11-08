//! Routines, staff only: an org's routines, their runs and the findings that wait.

use crate::store::{self};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AppState;
use crate::automation::routines::{
    self, FileFinding, FindingView, RoutineBody, RoutineView, RunSummary, RunView,
};
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;

async fn staff(conn: &mut sqlx::PgConnection, user: &db::UserRow, key: &str) -> AppResult<Access> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    Ok(access)
}

/// `GET /orgs/{key}/routines`.
pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<RoutineView>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    Ok(Json(routines::list(&mut conn, access.org.id).await?))
}

/// docs/api.md `RoutineDetail`.
#[derive(Debug, Serialize)]
pub struct RoutineDetail {
    routine: RoutineView,
    runs: Vec<RunSummary>,
}

/// `GET /orgs/{key}/routines/{name}`: the routine and its latest runs.
pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<Json<RoutineDetail>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    let row = routines::by_name(&mut conn, access.org.id, &name, false).await?;
    Ok(Json(RoutineDetail {
        routine: routines::view(&mut conn, &row).await?,
        runs: routines::runs(&mut conn, row.id).await?,
    }))
}

/// `PUT /orgs/{key}/routines/{name}`: create or replace it; every problem at once (422).
pub async fn put(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
    Json(body): Json<RoutineBody>,
) -> AppResult<Json<RoutineView>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let row = routines::save(&mut tx, &access.org, &name, body, user.id).await?;
    let view = routines::view(&mut tx, &row).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /orgs/{key}/routines/{name}`.
pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    routines::delete(&mut tx, &access.org, &name, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /orgs/{key}/routines/{name}/run`: run it now, also while it is disabled; 409 while its
/// last run is going or the org's monthly cap is reached.
pub async fn run(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<(StatusCode, Json<RunSummary>)> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let row = routines::by_name(&mut tx, access.org.id, &name, true).await?;
    let run = routines::start(
        &mut tx,
        &access.org,
        &row,
        routines::Trigger::Manual(user.id),
    )
    .await?;
    let summary = routines::runs(&mut tx, row.id)
        .await?
        .into_iter()
        .find(|r| r.id == run.id)
        .ok_or_else(|| AppError::internal("a run just started is not listed"))?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(summary)))
}

/// `GET /routine-runs/{id}`: the run, its report and its findings, each proposed one with the
/// org's items most like it.
pub async fn get_run(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<RunView>> {
    let mut conn = state.db.acquire().await?;
    let (access, run) = routines::run_for_staff(&mut conn, &user, id).await?;
    let ids: Vec<Uuid> = routines::run_findings(&mut conn, run.id)
        .await?
        .iter()
        .map(|f| f.id)
        .collect();
    drop(conn);
    routines::fill_matches(&state, access.org.id, &ids).await?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(routines::run_view(&mut conn, &access, run).await?))
}

#[derive(Debug, Deserialize)]
pub struct FindingsQuery {
    /// `proposed`, `filed`, `attached`, `dismissed` or `repeat`; none: all.
    status: Option<String>,
}

const STATUSES: [&str; 5] = ["proposed", "filed", "attached", "dismissed", "repeat"];

/// `GET /orgs/{key}/routine-findings?status=`: the org's findings, newest first.
pub async fn findings(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(query): Query<FindingsQuery>,
) -> AppResult<Json<Vec<FindingView>>> {
    let status = query.status.as_deref().map(str::trim);
    if let Some(s) = status.filter(|s| !STATUSES.contains(s)) {
        return Err(AppError::invalid(
            "the query was refused",
            vec![format!("status {s:?} is none of {}", STATUSES.join(", "))],
        ));
    }
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    let ids: Vec<Uuid> = routines::org_findings(&mut conn, access.org.id, status)
        .await?
        .iter()
        .map(|f| f.id)
        .collect();
    drop(conn);
    routines::fill_matches(&state, access.org.id, &ids).await?;
    let mut conn = state.db.acquire().await?;
    let rows = routines::org_findings(&mut conn, access.org.id, status).await?;
    Ok(Json(routines::finding_views(&mut conn, rows).await?))
}

async fn finding_view(conn: &mut sqlx::PgConnection, id: Uuid) -> AppResult<FindingView> {
    let row = store::routines::finding_row(&mut *conn, id).await?;
    routines::finding_views(conn, vec![row])
        .await?
        .pop()
        .ok_or_else(|| AppError::internal("a finding has no view"))
}

/// `POST /routine-findings/{id}/file`: file it as an internal item, in the caller's name.
pub async fn file(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    body: Option<Json<FileFinding>>,
) -> AppResult<Json<FindingView>> {
    let with = body.map(|Json(b)| b).unwrap_or_default();
    let mut tx = state.db.begin().await?;
    let (access, finding) = routines::finding_for_staff(&mut tx, &user, id).await?;
    let item = routines::file(&mut tx, &access, &finding, with).await?;
    let view = finding_view(&mut tx, id).await?;
    tx.commit().await?;
    // Sorted and embedded once stored, as a filing by hand.
    crate::triage::sort::spawn(&state, item.id);
    crate::triage::embeddings::spawn(&state, item.id);
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachBody {
    /// The item's key.
    item: String,
}

/// `POST /routine-findings/{id}/attach`: add it to an item's conversation.
pub async fn attach(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    Json(body): Json<AttachBody>,
) -> AppResult<Json<FindingView>> {
    let mut tx = state.db.begin().await?;
    let (access, finding) = routines::finding_for_staff(&mut tx, &user, id).await?;
    routines::attach(&mut tx, &access, &finding, body.item.trim()).await?;
    let view = finding_view(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST /routine-findings/{id}/dismiss`: not a problem.
pub async fn dismiss(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<FindingView>> {
    let mut tx = state.db.begin().await?;
    let (access, finding) = routines::finding_for_staff(&mut tx, &user, id).await?;
    routines::dismiss(&mut tx, &access, &finding).await?;
    let view = finding_view(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}
