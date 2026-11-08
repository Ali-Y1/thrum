//! Decisions: what stations ask staff to choose. Staff only: a reporter or tester
//! gets 403 for the org's list, and an item they cannot see is not found.

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::board::decisions::{self, AnswerBody, Listed, Status};
use crate::board::engine::Actor;
use crate::board::views::ItemView;
use crate::db;
use crate::error::AppResult;
use crate::http::items::mutate;
use crate::identity::auth::Session;

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    /// `open` (the default), `answered` or `dropped`.
    #[serde(default)]
    status: Status,
}

/// The org's decisions in one status, newest first, at most 200.
pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Vec<Listed>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    Ok(Json(
        decisions::list(&mut conn, access.org.id, q.status).await?,
    ))
}

/// Staff answer one decision of the item; the item's fresh view comes back.
pub async fn answer(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<AnswerBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        decisions::answer(
            conn,
            &access.org,
            item,
            id,
            &body,
            Actor::person(access.role.actor(), access.user.id),
        )
        .await
    })
    .await
}
