//! How embedding stands for an org: staff see whether it is on, how many items hold
//! a current vector, and why the calls fail when they do.

use axum::Json;
use axum::extract::{Path, State};

use crate::AppState;
use crate::db;
use crate::error::AppResult;
use crate::identity::auth::Session;
use crate::triage::embeddings::{self, Status};

/// `GET /orgs/{key}/embeddings`, staff only.
pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Status>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    Ok(Json(
        embeddings::status(&state, &mut conn, access.org.id).await?,
    ))
}
