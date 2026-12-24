//! `/orgs/{key}/views`: the caller's saved views of the board, and for staff the
//! org's shared ones.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::db;
use crate::error::AppResult;
use crate::identity::auth::Session;
use crate::saved_views::{self, Filter, NewView, SavedView, ViewPatch};

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<SavedView>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    Ok(Json(saved_views::list(&mut conn, &access, user.id).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateBody {
    name: String,
    filter: Filter,
    #[serde(default)]
    shared: bool,
}

pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<CreateBody>,
) -> AppResult<Json<SavedView>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    let view = saved_views::create(
        &mut tx,
        &access,
        user.id,
        NewView {
            name: body.name,
            filter: body.filter,
            shared: body.shared,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchBody {
    name: Option<String>,
    filter: Option<Filter>,
    shared: Option<bool>,
    position: Option<i32>,
}

pub async fn update(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<PatchBody>,
) -> AppResult<Json<SavedView>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    let view = saved_views::update(
        &mut tx,
        &access,
        user.id,
        id,
        ViewPatch {
            name: body.name,
            filter: body.filter,
            shared: body.shared,
            position: body.position,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(view))
}

pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    saved_views::delete(&mut tx, &access, user.id, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
