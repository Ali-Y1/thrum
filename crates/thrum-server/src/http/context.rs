//! Root context: the org's and each project's, their proposals. Staff only.

use crate::store::{self};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AppState;
use crate::board::context::{self, Document, Proposal};
use crate::db;
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::vault::By;

#[derive(Debug, Serialize)]
pub struct ProjectContext {
    slug: String,
    name: String,
    context: Document,
}

#[derive(Debug, Serialize)]
pub struct ContextView {
    org: Document,
    projects: Vec<ProjectContext>,
    /// Proposals waiting for staff.
    open_proposals: i64,
}

/// `GET /orgs/{key}/context`: the org's context and each project's.
pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ContextView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let org = context::latest(&mut conn, access.org.id, None).await?;
    let rows: Vec<(Uuid, String, String)> =
        store::context::projects_of(&mut *conn, access.org.id).await?;
    let mut projects = Vec::new();
    for (id, slug, name) in rows {
        let context = context::latest(&mut conn, access.org.id, Some(id)).await?;
        projects.push(ProjectContext {
            slug,
            name,
            context,
        });
    }
    let open_proposals: i64 = store::context::open_proposals(&mut *conn, access.org.id).await?;
    Ok(Json(ContextView {
        org,
        projects,
        open_proposals,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveBody {
    /// `null` clears it.
    body: Option<String>,
}

/// `PUT /orgs/{key}/context`: the org's next version.
pub async fn put_org(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<SaveBody>,
) -> AppResult<Json<Document>> {
    save(&state, &user, &key, None, body).await
}

/// `PUT /orgs/{key}/projects/{slug}/context`: the project's next version.
pub async fn put_project(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, slug)): Path<(String, String)>,
    Json(body): Json<SaveBody>,
) -> AppResult<Json<Document>> {
    save(&state, &user, &key, Some(&slug), body).await
}

async fn save(
    state: &AppState,
    user: &db::UserRow,
    key: &str,
    slug: Option<&str>,
    body: SaveBody,
) -> AppResult<Json<Document>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, user, key).await?;
    access.require_staff()?;
    let project = match slug {
        Some(slug) => Some(db::project_by_slug(&mut tx, access.org.id, slug).await?.id),
        None => None,
    };
    context::save(
        &mut tx,
        access.org.id,
        project,
        body.body.as_deref(),
        Some(user.id),
    )
    .await?;
    let saved = context::latest(&mut tx, access.org.id, project).await?;
    tx.commit().await?;
    Ok(Json(saved))
}

/// `POST /orgs/{key}/context/propose`: draft a proposal now, in the background; it ends as a
/// `context_proposed` org event, and a proposal when it drafted one.
pub async fn propose(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<(StatusCode, Json<serde_json::Value>)> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    drop(conn);
    if state
        .context_running
        .lock()
        .is_ok_and(|r| r.contains(&access.org.id))
    {
        return Err(AppError::conflict("a context proposal is being drafted"));
    }
    let org_id = access.org.id;
    let by = By::Staff(user.id);
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = context::run(&state, org_id, by).await {
            tracing::warn!(%org_id, error = %e.message, "a context proposal did not start");
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "started": true })),
    ))
}

/// `GET /orgs/{key}/context/proposals`: newest first, at most 50.
pub async fn proposals(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<Proposal>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    Ok(Json(context::proposals(&mut conn, access.org.id).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideBody {
    /// `accepted` or `rejected`.
    status: String,
    #[serde(default)]
    note: Option<String>,
    /// Staff's edit, accepted instead of the draft.
    #[serde(default)]
    body: Option<String>,
}

/// `PATCH /orgs/{key}/context/proposals/{id}`: accept (edited or not) or reject.
pub async fn decide(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<DecideBody>,
) -> AppResult<Json<Proposal>> {
    let accept = match body.status.as_str() {
        "accepted" => true,
        "rejected" => false,
        other => {
            return Err(AppError::invalid(
                format!("status {other:?} is neither accepted nor rejected"),
                Vec::new(),
            ));
        }
    };
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let decided = context::decide(
        &mut tx,
        access.org.id,
        id,
        accept,
        body.body.as_deref(),
        body.note.as_deref(),
        user.id,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(decided))
}
