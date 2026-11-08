//! Org secrets, the org's audit events, and the webhook and handoff secrets shown
//! or rotated.
//! Staff only. No endpoint returns a secret's value.

use crate::store::{
    self,
    secrets::{OrgEvent, Row},
};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thrum_lifecycle::StationKind;
use uuid::Uuid;

use crate::AppState;
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::identity::secrets::new_token;
use crate::vault::{self, By};

/// What staff see of a secret: everything but its value.
#[derive(Debug, Serialize)]
pub struct SecretView {
    name: String,
    /// The project's slug; `None`: every project of the org.
    project: Option<String>,
    stations: Vec<StationKind>,
    sessions: bool,
    /// A connection may name it.
    connections: bool,
    /// A name the board reads itself (`THRUM_…`, `CAIRN_…`), never delivered.
    board_own: bool,
    /// Sealed with the key the board seals with now.
    key_matches: bool,
    /// The board can open it: under its current key or the previous one of a rotation.
    /// `false`: it is held back until set again; `key_matches` false and `opens` true: a
    /// rekey (`POST /orgs/{key}/secrets/rekey`) seals it under the current key.
    opens: bool,
    set_by: Option<String>,
    set_at: DateTime<Utc>,
    created_at: DateTime<Utc>,
}

fn view(row: Row, keys: vault::Keys<'_>) -> AppResult<SecretView> {
    Ok(SecretView {
        board_own: vault::is_board_own(&row.name),
        key_matches: keys.current.is_some_and(|k| k.id() == row.key_id),
        opens: keys.by_id(&row.key_id).is_some(),
        stations: row
            .stations
            .iter()
            .map(|s| db::from_text(s))
            .collect::<AppResult<_>>()?,
        name: row.name,
        project: row.project,
        sessions: row.sessions,
        connections: row.connections,
        set_by: row.set_by,
        set_at: row.set_at,
        created_at: row.created_at,
    })
}

async fn staff(conn: &mut sqlx::PgConnection, user: &db::UserRow, key: &str) -> AppResult<Access> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    Ok(access)
}

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<SecretView>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    vault::require_key(&state)?;
    let rows: Vec<Row> = store::secrets::list_rows(&mut *conn, access.org.id).await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| view(r, vault::Keys::of(&state.config)))
            .collect::<AppResult<_>>()?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct Scope {
    /// A project's slug: the secret of that project, not the org's.
    project: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutSecret {
    /// The new value; left out, the stored one stays and only the scope changes.
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    stations: Vec<StationKind>,
    #[serde(default)]
    sessions: bool,
    /// A connection may name it; left out, an existing secret keeps its mark (an app
    /// that predates connections does not unmark it) and a new one has none.
    #[serde(default)]
    connections: Option<bool>,
}

/// Set a secret, rotate its value, or change who receives it.
pub async fn put(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
    Query(scope): Query<Scope>,
    Json(body): Json<PutSecret>,
) -> AppResult<Json<SecretView>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let sealer = vault::require_key(&state)?;
    let mut stations = body.stations.clone();
    stations.sort_by_key(|s| s.as_str());
    stations.dedup();
    let project = match scope.project.as_deref() {
        Some(slug) => Some(db::project_by_slug(&mut tx, access.org.id, slug).await?),
        None => None,
    };
    let project_id = project.as_ref().map(|p| p.id);
    let found: Option<(Uuid, bool)> =
        store::secrets::find_for_update(&mut *tx, access.org.id, project_id, &name).await?;
    let existing = found.map(|(id, _)| id);
    let connections = body
        .connections
        .unwrap_or_else(|| found.is_some_and(|(_, marked)| marked));
    let problems = vault::problems(
        &name,
        &stations,
        body.sessions,
        connections,
        body.value.as_deref(),
    );
    if !problems.is_empty() {
        return Err(AppError::invalid("the secret is refused", problems));
    }
    let station_texts: Vec<&str> = stations.iter().map(|s| s.as_str()).collect();
    let sealed = body
        .value
        .as_deref()
        .map(|v| sealer.seal(&vault::aad(access.org.id, project_id, &name), v));
    let kind = match (existing, &sealed) {
        (None, None) => {
            return Err(AppError::invalid(
                "the secret is refused",
                vec!["a new secret needs a value".to_owned()],
            ));
        }
        (None, Some((nonce, ciphertext))) => {
            store::secrets::insert_secret(
                &mut *tx,
                Uuid::new_v4(),
                access.org.id,
                project_id,
                &name,
                ciphertext,
                nonce,
                sealer.id(),
                &station_texts,
                body.sessions,
                connections,
                user.id,
            )
            .await?;
            "secret_set"
        }
        (Some(id), Some((nonce, ciphertext))) => {
            store::secrets::update_value(
                &mut *tx,
                id,
                ciphertext,
                nonce,
                sealer.id(),
                &station_texts,
                body.sessions,
                connections,
                user.id,
            )
            .await?;
            "secret_rotated"
        }
        (Some(id), None) => {
            store::secrets::update_grants(&mut *tx, id, &station_texts, body.sessions, connections)
                .await?;
            "secret_scoped"
        }
    };
    vault::org_event(
        &mut tx,
        access.org.id,
        kind,
        By::Staff(user.id),
        json!({ "name": name, "project": scope.project, "stations": stations, "sessions": body.sessions,
                "connections": connections }),
    )
    .await?;
    let row: Row = store::secrets::row_by_name(&mut *tx, access.org.id, project_id, &name).await?;
    tx.commit().await?;
    Ok(Json(view(row, vault::Keys::of(&state.config))?))
}

pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, name)): Path<(String, String)>,
    Query(scope): Query<Scope>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    vault::require_key(&state)?;
    let project_id = match scope.project.as_deref() {
        Some(slug) => Some(db::project_by_slug(&mut tx, access.org.id, slug).await?.id),
        None => None,
    };
    let gone = store::secrets::delete_secret(&mut *tx, access.org.id, project_id, &name)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(AppError::not_found(format!("no secret {name} there")));
    }
    vault::org_event(
        &mut tx,
        access.org.id,
        "secret_deleted",
        By::Staff(user.id),
        json!({ "name": name, "project": scope.project }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    /// Only events of this kind, e.g. `secrets_delivered`.
    kind: Option<String>,
    /// Events before this id, for the next page.
    before: Option<i64>,
}

/// The org's audit trail, newest first, 100 at a time: secrets set, rotated, deleted and
/// delivered, the webhook secret shown or rotated.
pub async fn events(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<EventsQuery>,
) -> AppResult<Json<Vec<OrgEvent>>> {
    let mut conn = state.db.acquire().await?;
    let access = staff(&mut conn, &user, &key).await?;
    Ok(Json(
        store::secrets::org_events(&mut *conn, access.org.id, q.kind, q.before).await?,
    ))
}

/// Re-seal every secret of the org under the board's current key: after a rotation, with
/// the old key as `THRUM_SECRETS_KEY_PREVIOUS`. Rows already under the current
/// key are skipped; one transaction; one org event.
pub async fn rekey(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<vault::Rekeyed>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    vault::require_key(&state)?;
    let done = vault::rekey(
        &mut tx,
        vault::Keys::of(&state.config),
        access.org.id,
        By::Staff(user.id),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(done))
}

/// The org's two HMAC secrets: GitHub signs webhooks with one, a product its handoffs with
/// the other. Both are stored in clear, since the board computes the signatures.
#[derive(Debug, Clone, Copy)]
enum Hmac {
    Webhook,
    Handoff,
}

impl Hmac {
    fn name(self) -> &'static str {
        match self {
            Hmac::Webhook => "webhook",
            Hmac::Handoff => "handoff",
        }
    }

    /// The secret's column and the column that says it was shown; fixed names, no input.
    fn columns(self) -> (&'static str, &'static str) {
        match self {
            Hmac::Webhook => ("webhook_secret", "webhook_secret_shown"),
            Hmac::Handoff => ("handoff_secret", "handoff_secret_shown"),
        }
    }
}

/// The secret, once: an org made by an earlier version whose secret was lost. Once shown (at
/// creation, here, or by a rotation) it is never shown again; rotate it instead.
async fn reveal(
    state: AppState,
    user: db::UserRow,
    key: String,
    which: Hmac,
) -> AppResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let (column, shown) = which.columns();
    let secret: Option<String> =
        store::secrets::reveal_hmac(&mut *tx, access.org.id, shown, column).await?;
    let Some(secret) = secret else {
        return Err(AppError::conflict(format!(
            "the {} secret was shown already; rotate it to get a new one",
            which.name()
        )));
    };
    vault::org_event(
        &mut tx,
        access.org.id,
        &format!("{}_secret_revealed", which.name()),
        By::Staff(user.id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ column: secret })))
}

/// A new secret, shown this once; whatever signs with the old one fails until it has it.
async fn rotate(
    state: AppState,
    user: db::UserRow,
    key: String,
    which: Hmac,
) -> AppResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let access = staff(&mut tx, &user, &key).await?;
    let (column, shown) = which.columns();
    let secret = new_token();
    store::secrets::rotate_hmac(&mut *tx, access.org.id, &secret, shown, column).await?;
    vault::org_event(
        &mut tx,
        access.org.id,
        &format!("{}_secret_rotated", which.name()),
        By::Staff(user.id),
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({ column: secret })))
}

pub async fn reveal_webhook_secret(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Value>> {
    reveal(state, user, key, Hmac::Webhook).await
}

pub async fn rotate_webhook_secret(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Value>> {
    rotate(state, user, key, Hmac::Webhook).await
}

pub async fn reveal_handoff_secret(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Value>> {
    reveal(state, user, key, Hmac::Handoff).await
}

pub async fn rotate_handoff_secret(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Value>> {
    rotate(state, user, key, Hmac::Handoff).await
}
