//! A project's feature map: its entries and flows, staff's edits, its
//! surveys. Staff only.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use thrum_protocol::{MapStatus, Sha256};
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, ProjectRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::feature_map::flows::{self, FlowEdit, FlowView};
use crate::feature_map::{
    self, Change, EntryEdit, EntryView, MapView, SurveyRun, SurveySettings, SurveyView,
};
use crate::identity::auth::Session;

/// The project `slug` of org `key`, for a staff member.
async fn staff_project(
    conn: &mut sqlx::PgConnection,
    user: &UserRow,
    key: &str,
    slug: &str,
) -> AppResult<(db::Access, ProjectRow)> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    let project = db::project_by_slug(conn, access.org.id, slug).await?;
    Ok((access, project))
}

/// `GET /orgs/{key}/projects/{slug}/feature-map`.
pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<MapView>> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    Ok(Json(feature_map::view(&mut conn, &project).await?))
}

/// `PUT /orgs/{key}/projects/{slug}/feature-map/entries/{entry}`: staff's edit, or a new entry.
pub async fn put_entry(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, entry)): Path<(String, String, String)>,
    Json(body): Json<EntryEdit>,
) -> AppResult<Json<EntryView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let view = feature_map::edit(&mut tx, &project, &entry, &body, user.id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /orgs/{key}/projects/{slug}/feature-map/entries/{entry}`.
pub async fn delete_entry(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, entry)): Path<(String, String, String)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    feature_map::delete(&mut tx, &project, &entry, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarkBody {
    status: MapStatus,
    #[serde(default)]
    reason: Option<String>,
}

/// `POST …/entries/{entry}/mark`: staff mark it seen, or stale with why.
pub async fn mark(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, entry)): Path<(String, String, String)>,
    Json(body): Json<MarkBody>,
) -> AppResult<Json<EntryView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let view = feature_map::mark(
        &mut tx,
        &project,
        &entry,
        body.status,
        body.reason.as_deref(),
        user.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(view))
}

async fn decide(
    state: &AppState,
    user: &UserRow,
    (key, slug, entry, field): (String, String, String, String),
    accept: bool,
) -> AppResult<Json<EntryView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, user, &key, &slug).await?;
    let view = feature_map::decide(&mut tx, &project, &entry, &field, accept, user.id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST …/entries/{entry}/proposals/{field}/accept`.
pub async fn accept(
    State(state): State<AppState>,
    Session(user): Session,
    Path(path): Path<(String, String, String, String)>,
) -> AppResult<Json<EntryView>> {
    decide(&state, &user, path, true).await
}

/// `POST …/entries/{entry}/proposals/{field}/dismiss`.
pub async fn dismiss(
    State(state): State<AppState>,
    Session(user): Session,
    Path(path): Path<(String, String, String, String)>,
) -> AppResult<Json<EntryView>> {
    decide(&state, &user, path, false).await
}

/// `GET …/entries/{entry}/screenshot`: the entry's picture.
pub async fn screenshot(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, entry)): Path<(String, String, String)>,
) -> AppResult<Response> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    let shot = feature_map::screenshot(&mut conn, &project, &entry).await?;
    let digest = Sha256::try_from(shot.sha256.clone()).map_err(AppError::internal)?;
    let bytes = state
        .files
        .get(&digest)
        .await
        .map_err(|_| AppError::not_found(format!("{entry}'s screenshot is not stored")))?;
    Ok(([(header::CONTENT_TYPE, shot.media_type)], bytes).into_response())
}

/// `PUT /orgs/{key}/projects/{slug}/feature-map/flows/{flow}`: staff's edit, or a new flow.
pub async fn put_flow(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, flow)): Path<(String, String, String)>,
    Json(body): Json<FlowEdit>,
) -> AppResult<Json<FlowView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let view = flows::edit(&mut tx, &project, &flow, &body, user.id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /orgs/{key}/projects/{slug}/feature-map/flows/{flow}`.
pub async fn delete_flow(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, flow)): Path<(String, String, String)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    flows::delete(&mut tx, &project, &flow, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn decide_flow(
    state: &AppState,
    user: &UserRow,
    (key, slug, flow, field): (String, String, String, String),
    accept: bool,
) -> AppResult<Json<FlowView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, user, &key, &slug).await?;
    let view = flows::decide(&mut tx, &project, &flow, &field, accept, user.id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST …/flows/{flow}/proposals/{field}/accept`.
pub async fn accept_flow(
    State(state): State<AppState>,
    Session(user): Session,
    Path(path): Path<(String, String, String, String)>,
) -> AppResult<Json<FlowView>> {
    decide_flow(&state, &user, path, true).await
}

/// `POST …/flows/{flow}/proposals/{field}/dismiss`.
pub async fn dismiss_flow(
    State(state): State<AppState>,
    Session(user): Session,
    Path(path): Path<(String, String, String, String)>,
) -> AppResult<Json<FlowView>> {
    decide_flow(&state, &user, path, false).await
}

/// A query's slug, when it names one.
fn named(given: &Option<String>) -> Option<&str> {
    given.as_deref().map(str::trim).filter(|e| !e.is_empty())
}

#[derive(Debug, Deserialize)]
pub struct ChangesQuery {
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    flow: Option<String>,
}

/// `GET /orgs/{key}/projects/{slug}/feature-map/changes`.
pub async fn changes(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Query(q): Query<ChangesQuery>,
) -> AppResult<Json<Vec<Change>>> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    Ok(Json(
        feature_map::changes(&mut conn, &project, named(&q.entry), named(&q.flow)).await?,
    ))
}

/// `PUT /orgs/{key}/projects/{slug}/feature-map/survey`: the survey's settings.
pub async fn put_survey(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Json(body): Json<SurveySettings>,
) -> AppResult<Json<SurveyView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let view = feature_map::put_settings(&mut tx, &project, body).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST /orgs/{key}/projects/{slug}/feature-map/surveys`: a survey now.
pub async fn start_survey(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<(StatusCode, Json<SurveyRun>)> {
    let mut tx = state.db.begin().await?;
    let (access, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let run = feature_map::start(
        &mut tx,
        &access.org,
        &project,
        feature_map::Trigger::Manual(user.id),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// `GET /orgs/{key}/projects/{slug}/feature-map/surveys`.
pub async fn surveys(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<Vec<SurveyRun>>> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    Ok(Json(feature_map::surveys(&mut conn, &project).await?))
}

/// `GET /feature-surveys/{id}`: one survey with its report.
pub async fn get_survey(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<SurveyRun>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(
        feature_map::survey_for_staff(&mut conn, &user, id).await?,
    ))
}

// ---------------------------------------------------------------------------------------
// Features

/// `GET …/feature-map/features`: the project's features as the board last read them, read
/// again first when a repository was not read within the hour.
pub async fn features(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<crate::features::ProjectFeatures>> {
    let project = {
        let mut conn = state.db.acquire().await?;
        staff_project(&mut conn, &user, &key, &slug).await?.1
    };
    crate::features::read_if_stale(&state, project.id).await?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(crate::features::view(&mut conn, &project).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeatureQuery {
    #[serde(default)]
    repository: Option<String>,
}

/// `GET …/feature-map/features/{id}`: one feature with its text, results and notes.
pub async fn feature(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug, id)): Path<(String, String, String)>,
    Query(q): Query<FeatureQuery>,
) -> AppResult<Json<crate::features::FeatureView>> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    Ok(Json(
        crate::features::feature_view(&mut conn, &project, &id, q.repository.as_deref()).await?,
    ))
}

#[derive(Debug, serde::Serialize)]
pub struct Refreshed {
    refreshed: Vec<crate::features::Refreshed>,
    features: crate::features::ProjectFeatures,
}

/// `POST …/feature-map/features/refresh`: read every repository's features now.
pub async fn refresh_features(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<Refreshed>> {
    let project = {
        let mut conn = state.db.acquire().await?;
        staff_project(&mut conn, &user, &key, &slug).await?.1
    };
    let refreshed =
        crate::features::refresh_project(&state, project.id, crate::features::Trigger::Refresh)
            .await?;
    let mut conn = state.db.acquire().await?;
    let features = crate::features::view(&mut conn, &project).await?;
    Ok(Json(Refreshed {
        refreshed,
        features,
    }))
}

/// `GET /items/{key}/features`: what the item's spec named of the project's features, what its
/// verify runs proved, and what its verify waits for. Staff only.
pub async fn item_features(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<crate::features::ItemFeatures>> {
    let mut conn = state.db.acquire().await?;
    let (access, item) = crate::http::items::visible_item(&mut conn, &user, &key, false).await?;
    access.require_staff()?;
    Ok(Json(
        crate::features::item_features(&mut conn, &item).await?,
    ))
}

// ---------------------------------------------------------------------------------------
// Upkeep

/// `PUT …/feature-map/upkeep`: the upkeep's settings.
pub async fn put_upkeep(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Json(body): Json<SurveySettings>,
) -> AppResult<Json<crate::upkeep::UpkeepView>> {
    let mut tx = state.db.begin().await?;
    let (_, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let view = crate::upkeep::put_settings(&mut tx, &project, body).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST …/feature-map/upkeeps`: an upkeep now.
pub async fn start_upkeep(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<(StatusCode, Json<crate::upkeep::UpkeepRun>)> {
    let mut tx = state.db.begin().await?;
    let (access, project) = staff_project(&mut tx, &user, &key, &slug).await?;
    let run = crate::upkeep::start(
        &mut tx,
        &access.org,
        &project,
        feature_map::Trigger::Manual(user.id),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(run)))
}

/// `GET …/feature-map/upkeeps`: the project's upkeeps.
pub async fn upkeeps(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
) -> AppResult<Json<Vec<crate::upkeep::UpkeepRun>>> {
    let mut conn = state.db.acquire().await?;
    let (_, project) = staff_project(&mut conn, &user, &key, &slug).await?;
    Ok(Json(crate::upkeep::list(&mut conn, &project).await?))
}

/// `GET /feature-upkeeps/{id}`: one upkeep with its report.
pub async fn get_upkeep(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<crate::upkeep::UpkeepRun>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(crate::upkeep::for_staff(&mut conn, &user, id).await?))
}
