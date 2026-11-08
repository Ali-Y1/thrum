//! An org's stations: their definitions, the versions staff saved, the lessons
//! they follow, and whether runs get sent back less. Staff only.

use crate::store::{self};
use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use thrum_lifecycle::{Budget, Effort, State as Column, StationKind, Tools};
use uuid::Uuid;

use crate::AppState;
use crate::board::lessons::{self, Lesson, Status};
use crate::board::stations::{self, Definition, MAX_DEFINITION_CHARS, Version};
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;

#[derive(Debug, Serialize)]
pub struct StationView {
    station: StationKind,
    /// The column it runs in, when the workflow has it.
    column: Option<Column>,
    /// Its place among the column's stations, from 0.
    place: Option<usize>,
    /// What the workflow sets for it: the runner's default model and effort when absent.
    model: Option<String>,
    effort: Option<Effort>,
    budget: Option<Budget>,
    runner_labels: Vec<String>,
    /// What its agent may do; the runner enforces it.
    tools: Tools,
    definition: Definition,
    active_lessons: i64,
    proposed_lessons: i64,
    /// Its runs in the last 30 days.
    runs_30d: i64,
    /// How often staff sent its output back, in the last 30 days and the 30 before.
    sent_back_30d: i64,
    sent_back_previous_30d: i64,
}

#[derive(Debug, Serialize)]
pub struct StationDetail {
    #[serde(flatten)]
    view: StationView,
    /// The built-in definition, to compare with or return to.
    builtin: &'static str,
    versions: Vec<Version>,
    lessons: Vec<Lesson>,
}

async fn staff(conn: &mut PgConnection, user: &db::UserRow, key: &str) -> AppResult<Access> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    Ok(access)
}

fn kind_of(name: &str) -> AppResult<StationKind> {
    db::from_text(name).map_err(|_| AppError::not_found(format!("no station {name:?}")))
}

async fn view(
    conn: &mut PgConnection,
    access: &Access,
    kind: StationKind,
) -> AppResult<StationView> {
    let org = access.org.id;
    let (active, proposed): (i64, i64) =
        store::stations::lesson_counts(&mut *conn, org, kind.as_str()).await?;
    let runs: i64 = store::stations::recent_runs(&mut *conn, org, kind.as_str()).await?;
    let (recent, before): (i64, i64) =
        store::stations::sent_back_counts(&mut *conn, org, kind.as_str()).await?;
    let column = access.org.workflow.column_of(kind);
    let step = column.and_then(|c| access.org.workflow.step(c, kind));
    Ok(StationView {
        station: kind,
        column,
        place: step.map(|(place, _)| place),
        model: step.and_then(|(_, s)| s.model.clone()),
        effort: step.and_then(|(_, s)| s.effort),
        budget: step.map(|(_, s)| s.budget),
        runner_labels: step
            .map(|(_, s)| s.runner_labels.iter().cloned().collect())
            .unwrap_or_default(),
        tools: kind.tools(),
        definition: stations::definition(conn, org, kind).await?,
        active_lessons: active,
        proposed_lessons: proposed,
        runs_30d: runs,
        sent_back_30d: recent,
        sent_back_previous_30d: before,
    })
}

async fn detail(
    conn: &mut PgConnection,
    access: &Access,
    kind: StationKind,
) -> AppResult<StationDetail> {
    Ok(StationDetail {
        view: view(conn, access, kind).await?,
        builtin: stations::builtin(kind),
        versions: stations::versions(conn, access.org.id, kind).await?,
        lessons: lessons::list(conn, access.org.id, Some(kind), None).await?,
    })
}

/// Every station of the org, in life-cycle order.
pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<StationView>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    let mut out = Vec::new();
    for kind in StationKind::ALL {
        out.push(view(&mut conn, &access, kind).await?);
    }
    Ok(Json(out))
}

pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, station)): Path<(String, String)>,
) -> AppResult<Json<StationDetail>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    Ok(Json(detail(&mut conn, &access, kind_of(&station)?).await?))
}

#[derive(Debug, Deserialize)]
pub struct DefinitionBody {
    /// The new definition; `null` returns to the built-in one.
    body: Option<String>,
}

/// Save a new version of a station's definition in the org.
pub async fn put(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, station)): Path<(String, String)>,
    Json(new): Json<DefinitionBody>,
) -> AppResult<Json<StationDetail>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let kind = kind_of(&station)?;
    let body = new.body.as_deref().map(str::trim);
    if let Some(body) = body {
        if body.is_empty() {
            return Err(AppError::invalid(
                "a definition needs text; send null to return to the built-in one",
                Vec::new(),
            ));
        }
        if body.chars().count() > MAX_DEFINITION_CHARS {
            return Err(AppError::invalid(
                format!("a definition is at most {MAX_DEFINITION_CHARS} characters"),
                Vec::new(),
            ));
        }
        // Its frontmatter, when it has one, must fit the station.
        let problems = stations::definition_problems(kind, body);
        if !problems.is_empty() {
            return Err(AppError::invalid("the definition was refused", problems));
        }
    }
    stations::save(&mut tx, access.org.id, kind, body, user.id).await?;
    let out = detail(&mut tx, &access, kind).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct LessonsQuery {
    station: Option<StationKind>,
    status: Option<Status>,
}

pub async fn lessons(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<LessonsQuery>,
) -> AppResult<Json<Vec<Lesson>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    Ok(Json(
        lessons::list(&mut conn, access.org.id, q.station, q.status).await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct NewLesson {
    station: StationKind,
    text: String,
}

/// Staff write a lesson themselves; the station follows it from its next run.
pub async fn add_lesson(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(new): Json<NewLesson>,
) -> AppResult<Json<Lesson>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let lesson = lessons::write(&mut tx, access.org.id, new.station, &new.text, user.id).await?;
    tx.commit().await?;
    Ok(Json(lesson))
}

#[derive(Debug, Deserialize)]
pub struct Decision {
    status: Status,
    /// The text staff accept, when they edit the proposed one.
    #[serde(default)]
    text: Option<String>,
}

/// Staff accept, reject or retire a lesson.
pub async fn decide(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(d): Json<Decision>,
) -> AppResult<Json<Lesson>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let lesson = lessons::decide(
        &mut tx,
        access.org.id,
        id,
        d.status,
        d.text.as_deref(),
        user.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(lesson))
}
