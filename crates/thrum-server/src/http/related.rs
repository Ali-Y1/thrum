//! The related-items search scored on the org's marks and tuned by itself: staff load marks from elsewhere, score the search, watch the tuning runs and
//! accept or reject what they propose. Staff only.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::AppState;
use crate::db;
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::triage::embeddings;
use crate::triage::eval::{self, Eval, ImportMark, Imported};
use crate::triage::related;
use crate::triage::related_tuning::{self, Tuning};
use crate::vault::By;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportBody {
    marks: Vec<ImportMark>,
}

/// `POST /orgs/{key}/related/marks`: keep marks from elsewhere as `import` marks.
pub async fn import(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<ImportBody>,
) -> AppResult<Json<Imported>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let imported = eval::import(&mut tx, access.org.id, &body.marks, user.id).await?;
    tx.commit().await?;
    Ok(Json(imported))
}

#[derive(Debug, Deserialize)]
pub struct EvalQuery {
    /// Comma-separated similarity floors; the board's own when left out.
    floor: Option<String>,
}

/// The most floors one eval scores.
const MAX_FLOORS: usize = 10;

/// `GET /orgs/{key}/related/eval?floor=0.6,0.7`: the words search and the search as built at
/// each floor, scored on the org's marks.
pub async fn run(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<EvalQuery>,
) -> AppResult<Json<Eval>> {
    let asked = match q.floor.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
        None => None,
        Some(list) => Some(floors(list)?),
    };
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    // The org's own floor when none is asked for.
    let floors = match asked {
        Some(f) => f,
        None => {
            let default = embeddings::min_similarity(&state.config);
            vec![
                related::tuned(&mut conn, access.org.id, default)
                    .await?
                    .min_similarity,
            ]
        }
    };
    let searches = eval::searches(&floors);
    Ok(Json(eval::run(&mut conn, access.org.id, &searches).await?))
}

/// The floors of `list`, each between -1 and 1; every refused one is named at once.
fn floors(list: &str) -> AppResult<Vec<f64>> {
    let mut found = Vec::new();
    let mut refused = Vec::new();
    for part in list.split(',').map(str::trim) {
        match part.parse::<f64>() {
            Ok(f) if (-1.0..=1.0).contains(&f) => found.push(f),
            _ => refused.push(format!(
                "floor {part:?} is not a similarity between -1 and 1"
            )),
        }
    }
    if found.len() > MAX_FLOORS {
        refused.push(format!("at most {MAX_FLOORS} floors"));
    }
    if refused.is_empty() {
        Ok(found)
    } else {
        Err(AppError::invalid("the floors were refused", refused))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_are_similarities() {
        assert_eq!(floors("0.6, 0.7").unwrap(), [0.6, 0.7]);
        let refused = floors("0.6,x,2").unwrap_err();
        assert_eq!(refused.details.len(), 2, "{:?}", refused.details);
    }
}

/// Where related items stand for an org.
#[derive(Debug, Serialize)]
pub struct TuningView {
    /// Whether embeddings are on: without them there is nothing to tune.
    pub embeddings: bool,
    /// The setting every search of the org uses now.
    pub setting: related::Tuned,
    /// The board's own floor, what an org uses before it accepts a tuning.
    pub default_min_similarity: f64,
    /// The runs, newest first, at most 20; a `running` one carries its progress.
    pub tunings: Vec<Tuning>,
}

/// `GET /orgs/{key}/related/tuning`.
pub async fn tuning(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<TuningView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let default = embeddings::min_similarity(&state.config);
    Ok(Json(TuningView {
        embeddings: embeddings::Settings::of(&state.config).is_some(),
        setting: related::tuned(&mut conn, access.org.id, default).await?,
        default_min_similarity: default,
        tunings: related_tuning::list(&mut conn, access.org.id).await?,
    }))
}

/// `POST /orgs/{key}/related/tune`: start a run now; it carries on in the background and ends
/// as a `related_tuned` org event. 409 when one is running or embeddings are off.
pub async fn tune(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<(StatusCode, Json<serde_json::Value>)> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    drop(conn);
    let id = related_tuning::spawn(&state, access.org.id, By::Staff(user.id)).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({ "tuning_id": id })),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecideBody {
    /// `accepted` or `rejected`.
    status: String,
}

/// `PATCH /orgs/{key}/related/tunings/{id}`: accept or reject what a run proposed.
pub async fn decide(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<DecideBody>,
) -> AppResult<Json<Tuning>> {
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
    let default = embeddings::min_similarity(&state.config);
    let decided =
        related_tuning::decide(&mut tx, access.org.id, id, accept, default, user.id).await?;
    tx.commit().await?;
    Ok(Json(decided))
}
