//! An org's sort file and a sort run by hand, its tuning runs and their proposals. Staff only.

use crate::store::{self};
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Jsonb;
use thrum_protocol::Artifact;
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};
use crate::http::items::visible_item;
use crate::identity::auth::Session;
use crate::triage::sort::{self, SortFile};
use crate::triage::tuning;
use crate::vault::{self, By};

/// The org's sort file as `GET /orgs/{key}/sort` shows it.
#[derive(Debug, Serialize)]
pub struct SortView {
    /// The saved version; `None` when staff never saved one.
    version: Option<i32>,
    /// The file; `None` when the org has none, and is never sorted.
    file: Option<SortFile>,
    created_at: Option<DateTime<Utc>>,
    created_by: Option<String>,
    /// The board holds `THRUM_OPENROUTER_KEY` for the org (an org secret or the host's).
    key: bool,
    /// Proposals waiting for staff: the sort needs them.
    open_proposals: i64,
}

async fn view(state: &AppState, access: &Access) -> AppResult<SortView> {
    let mut conn = state.db.acquire().await?;
    let saved = sort::latest(&mut conn, access.org.id).await?;
    let open_proposals = tuning::open_count(&mut conn, access.org.id).await?;
    drop(conn);
    let key = vault::board_value(state, access.org.id, sort::KEY_NAME)
        .await
        .is_some();
    Ok(match saved {
        Some(s) => SortView {
            version: Some(s.version),
            file: s.body.map(|Jsonb(b)| b),
            created_at: Some(s.created_at),
            created_by: s.created_by,
            key,
            open_proposals,
        },
        None => SortView {
            version: None,
            file: None,
            created_at: None,
            created_by: None,
            key,
            open_proposals,
        },
    })
}

pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<SortView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    drop(conn);
    Ok(Json(view(&state, &access).await?))
}

/// Replace the org's sort file; `null` removes it, and the org is no longer sorted.
pub async fn put(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<Option<SortFile>>,
) -> AppResult<Json<SortView>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    sort::save(&mut tx, access.org.id, body.as_ref(), user.id).await?;
    tx.commit().await?;
    Ok(Json(view(&state, &access).await?))
}

/// What `POST /items/{key}/sort` answers: the run's artifact, `None` when nothing was left to
/// ask (every mark pinned).
#[derive(Debug, Serialize)]
pub struct RunView {
    artifact: Option<Artifact>,
}

/// Staff sort an item now.
pub async fn run(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<RunView>> {
    let mut conn = state.db.acquire().await?;
    let (access, item) = visible_item(&mut conn, &user, &key, false).await?;
    access.require_staff()?;
    if item.is_epic() || item.is_part() {
        return Err(AppError::invalid(
            format!(
                "{} is an epic or a part: neither is sorted (a part has its parent's marks)",
                item.key
            ),
            Vec::new(),
        ));
    }
    if sort::file(&mut conn, access.org.id).await?.is_none() {
        return Err(AppError::conflict(format!(
            "{} has no sort file: PUT /orgs/{}/sort first",
            access.org.key, access.org.key
        )));
    }
    drop(conn);
    let id: Option<Uuid> = sort::run(&state, item.id).await?;
    let artifact = match id {
        Some(id) => {
            let mut conn = state.db.acquire().await?;
            let Jsonb(a): Jsonb<Artifact> = store::sort::artifact_payload(&mut *conn, id).await?;
            Some(a)
        }
        None => None,
    };
    Ok(Json(RunView { artifact }))
}

/// Staff start a tuning run of the org's sort file now: 202, it runs in the
/// background and ends as an org event, and as a proposal when the draft scores higher. 409
/// when the org has no sort file, has tuning off, or a run is going.
pub async fn tune(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<(StatusCode, Json<serde_json::Value>)> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let Some((_, file)) = sort::file(&mut conn, access.org.id).await? else {
        return Err(AppError::conflict(format!(
            "{} has no sort file to tune",
            access.org.key
        )));
    };
    drop(conn);
    if file.tuning == Some(false) {
        return Err(AppError::conflict(format!(
            "{}'s sort file says \"tuning\": false",
            access.org.key
        )));
    }
    if state
        .tuning
        .lock()
        .is_ok_and(|r| r.contains(&access.org.id))
    {
        return Err(AppError::conflict(format!(
            "a tuning run of {} is going",
            access.org.key
        )));
    }
    let (org_id, by) = (access.org.id, By::Staff(user.id));
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = tuning::run(&state, org_id, by).await {
            tracing::warn!(%org_id, error = %e.message, "a sort tuning run did not start");
        }
    });
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "started": true })),
    ))
}

/// The org's proposals, newest first.
pub async fn proposals(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<tuning::Proposal>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    Ok(Json(tuning::proposals(&mut conn, access.org.id).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideBody {
    /// `accepted` or `rejected`.
    status: String,
    #[serde(default)]
    note: Option<String>,
    /// Staff's edit of the draft, accepted instead of it.
    #[serde(default)]
    file: Option<SortFile>,
}

/// Staff accept or reject a proposal.
pub async fn decide(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<DecideBody>,
) -> AppResult<Json<tuning::Proposal>> {
    let accept = match body.status.as_str() {
        "accepted" => true,
        "rejected" => false,
        other => {
            return Err(AppError::invalid(
                format!("status {other:?}: accepted or rejected"),
                Vec::new(),
            ));
        }
    };
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    tuning::decide(
        &mut tx,
        access.org.id,
        id,
        accept,
        body.note.as_deref(),
        body.file,
        user.id,
    )
    .await?;
    let p = tuning::proposal(&mut tx, access.org.id, id).await?;
    tx.commit().await?;
    Ok(Json(p))
}
