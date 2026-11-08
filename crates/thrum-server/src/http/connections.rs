//! Connections, staff only: an org's MCP servers, their checks and who may use them.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;

use crate::AppState;
use crate::automation::connections::{self, ConnectionBody, ConnectionView};
use crate::db::{self, Access};
use crate::error::AppResult;
use crate::identity::auth::Session;

async fn staff(conn: &mut sqlx::PgConnection, user: &db::UserRow, key: &str) -> AppResult<Access> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    Ok(access)
}

/// `GET /orgs/{key}/connections`.
pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<ConnectionView>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    let rows = connections::all(&mut conn, access.org.id).await?;
    let mut out = Vec::new();
    for row in &rows {
        out.push(connections::view(&mut conn, row).await?);
    }
    Ok(Json(out))
}

/// `GET /orgs/{key}/connections/{name}`.
pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<Json<ConnectionView>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    let row = connections::by_name(&mut conn, access.org.id, &name, false).await?;
    Ok(Json(connections::view(&mut conn, &row).await?))
}

/// `PUT /orgs/{key}/connections/{name}`: create or replace it; every problem at once (422).
pub async fn put(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
    Json(body): Json<ConnectionBody>,
) -> AppResult<Json<ConnectionView>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let row = connections::save(&mut tx, &access.org, &name, body, user.id).await?;
    let view = connections::view(&mut tx, &row).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /orgs/{key}/connections/{name}`; 409 while a routine names it.
pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    connections::delete(&mut tx, &access.org, &name, user.id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /orgs/{key}/connections/{name}/check`: ask it for its tools now (an HTTP server), or
/// queue the check for a runner that may start commands (a command's).
pub async fn check(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
) -> AppResult<Json<ConnectionView>> {
    let access = {
        let mut conn = state.db.acquire().await?;
        staff(&mut conn, &user, &key).await?
    };
    let row = connections::check(&state, access.org.id, &name).await?;
    let mut conn = state.db.acquire().await?;
    Ok(Json(connections::view(&mut conn, &row).await?))
}
