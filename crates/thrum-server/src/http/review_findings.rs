//! Review finding outcomes, staff only: an item's findings with what became of
//! them, and staff's wrong marks.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;
use uuid::Uuid;

use crate::AppState;
use crate::error::AppResult;
use crate::identity::auth::Session;
use crate::review_findings::{self, ReviewFindingView};

/// `GET /items/{key}/review-findings`: the item's and its parts' findings, newest review first.
pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<ReviewFindingView>>> {
    let mut conn = state.db.acquire().await?;
    let (access, item) = crate::http::items::visible_item(&mut conn, &user, &key, false).await?;
    access.require_staff()?;
    Ok(Json(review_findings::list(&mut conn, item.id).await?))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WrongBody {
    reason: Option<String>,
}

/// `POST /review-findings/{id}/wrong`: staff say the finding was wrong.
pub async fn wrong(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    body: Option<Json<WrongBody>>,
) -> AppResult<Json<ReviewFindingView>> {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let mut tx = state.db.begin().await?;
    let (access, is_wrong) = review_findings::finding_for_staff(&mut tx, &user, id).await?;
    review_findings::mark_wrong(&mut tx, &access, id, is_wrong, body.reason.as_deref()).await?;
    let view = review_findings::view(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `POST /review-findings/{id}/restore`: the wrong mark is cleared.
pub async fn restore(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ReviewFindingView>> {
    let mut tx = state.db.begin().await?;
    let (_, is_wrong) = review_findings::finding_for_staff(&mut tx, &user, id).await?;
    review_findings::restore(&mut tx, id, is_wrong).await?;
    let view = review_findings::view(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(view))
}
