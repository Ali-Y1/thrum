//! The board chat's routes (docs/api.md "Chat"): the org's chat file (staff), a
//! person's own chats, and the three writes of a chat turn's token.

use crate::store::{self};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as Jsonb;
use uuid::Uuid;

use crate::AppState;
use crate::chat::{self, ChatFile, ChatMessage, ChatProposal, ChatView, Today};
use crate::db::{self, Access};
use crate::error::{AppError, AppResult};
use crate::identity::auth::{ChatTurnAuth, Session};
use crate::notices::{self, Notice};

/// The org's chat file as `GET /orgs/{key}/chat` shows it.
#[derive(Debug, Serialize)]
pub struct FileView {
    version: i32,
    file: ChatFile,
    created_at: DateTime<Utc>,
    created_by: Option<String>,
    /// The board holds `THRUM_OPENROUTER_KEY` for the org: Jev picks the turns' tiers.
    key: bool,
}

async fn file_view(state: &AppState, access: &Access) -> AppResult<FileView> {
    let mut conn = state.db.acquire().await?;
    let saved = chat::latest(&mut conn, access.org.id).await?;
    drop(conn);
    let saved = match saved {
        Some(s) if s.body.is_some() => s,
        _ => {
            return Err(AppError::not_found(format!(
                "{} has no chat file",
                access.org.key
            )));
        }
    };
    Ok(FileView {
        version: saved.version,
        file: match saved.body {
            Some(Jsonb(b)) => b,
            None => return Err(AppError::internal("a removed chat file shown")),
        },
        created_at: saved.created_at,
        created_by: saved.created_by,
        key: chat::key(state, access.org.id).await.is_some(),
    })
}

pub async fn get_file(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<FileView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    drop(conn);
    Ok(Json(file_view(&state, &access).await?))
}

/// Replace the org's chat file; `null` removes it (204), and the org has no chat.
pub async fn put_file(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<Option<ChatFile>>,
) -> AppResult<Response> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    chat::save(&mut tx, access.org.id, body.as_ref(), user.id).await?;
    tx.commit().await?;
    if body.is_none() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(Json(file_view(&state, &access).await?).into_response())
}

#[derive(Debug, Serialize)]
pub struct ChatList {
    chats: Vec<ChatView>,
    /// A message may be sent now: neither the daily cap nor the org's monthly cap is reached.
    allowed: bool,
    today: Today,
    /// The caller's limits on one chat.
    limits: ChatLimits,
}

/// What one chat of the caller's may hold; 0 is no limit.
#[derive(Debug, Serialize)]
pub struct ChatLimits {
    max_messages_per_chat: i64,
    max_usd_micros_per_chat: i64,
}

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ChatList>> {
    let mut conn = state.db.acquire().await?;
    let (access, file) = chat::chat_access(&mut conn, &user, &key).await?;
    let chats = chat::list(&mut conn, &access).await?;
    let limits = chat::member_limits(&mut conn, access.org.id, user.id, &file).await?;
    let today = chat::today(
        &mut conn,
        access.org.id,
        user.id,
        &file,
        limits.daily_usd_micros,
    )
    .await?;
    let allowed = chat::capped(&mut conn, &access.org, &today)
        .await?
        .is_none();
    Ok(Json(ChatList {
        chats,
        allowed,
        today,
        limits: ChatLimits {
            max_messages_per_chat: limits.max_messages_per_chat,
            max_usd_micros_per_chat: limits.max_usd_micros_per_chat,
        },
    }))
}

/// A member's chat limits as staff read them (docs/api.md `MemberChatLimits`).
#[derive(Debug, Serialize)]
pub struct MemberLimitsView {
    max_messages_per_chat: Option<i32>,
    max_usd_micros_per_chat: Option<i64>,
    daily_usd_micros: Option<i64>,
    /// What applies: each value above, or the chat file's where it is null.
    effective: chat::MemberLimits,
    updated_by: Option<String>,
    updated_at: Option<DateTime<Utc>>,
}

/// Staff's access to org `key`, its chat file and member `user_id`: 404 when the org has no
/// chat file or `user_id` is not one of its members.
async fn member_of(
    conn: &mut sqlx::PgConnection,
    user: &db::UserRow,
    key: &str,
    user_id: Uuid,
) -> AppResult<(Access, ChatFile)> {
    let access = db::access(conn, user, key).await?;
    access.require_staff()?;
    let file = chat::file(conn, access.org.id)
        .await?
        .ok_or_else(|| AppError::not_found(format!("{key} has no chat")))?;
    let member: bool = store::chat::is_member(&mut *conn, access.org.id, user_id).await?;
    if !member {
        return Err(AppError::not_found(format!("no such member of {key}")));
    }
    Ok((access, file))
}

async fn limits_view(
    conn: &mut sqlx::PgConnection,
    org_id: Uuid,
    user_id: Uuid,
    file: &ChatFile,
) -> AppResult<MemberLimitsView> {
    let own = chat::own_limits(conn, org_id, user_id).await?;
    Ok(MemberLimitsView {
        effective: own.over(file),
        max_messages_per_chat: own.max_messages_per_chat,
        max_usd_micros_per_chat: own.max_usd_micros_per_chat,
        daily_usd_micros: own.daily_usd_micros,
        updated_by: own.updated_by,
        updated_at: own.updated_at,
    })
}

pub async fn get_member_limits(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, user_id)): Path<(String, Uuid)>,
) -> AppResult<Json<MemberLimitsView>> {
    let mut conn = state.db.acquire().await?;
    let (access, file) = member_of(&mut conn, &user, &key, user_id).await?;
    Ok(Json(
        limits_view(&mut conn, access.org.id, user_id, &file).await?,
    ))
}

/// Staff set a member's chat limits; a null field is the chat file's default, 0 no limit.
pub async fn put_member_limits(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, user_id)): Path<(String, Uuid)>,
    Json(body): Json<chat::SetLimits>,
) -> AppResult<Json<MemberLimitsView>> {
    let mut tx = state.db.begin().await?;
    let (access, file) = member_of(&mut tx, &user, &key, user_id).await?;
    chat::set_limits(&mut tx, access.org.id, user_id, &body, user.id).await?;
    let view = limits_view(&mut tx, access.org.id, user_id, &file).await?;
    tx.commit().await?;
    Ok(Json(view))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewChat {
    #[serde(default)]
    title: Option<String>,
}

pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    body: Option<Json<NewChat>>,
) -> AppResult<Json<ChatView>> {
    let body = body.map(|Json(b)| b).unwrap_or_default();
    let mut tx = state.db.begin().await?;
    let (access, _) = chat::chat_access(&mut tx, &user, &key).await?;
    let row = chat::create(&mut tx, &access, body.title.as_deref()).await?;
    let view = chat::view(&mut tx, &access, &row).await?;
    tx.commit().await?;
    Ok(Json(view))
}

pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ChatView>> {
    let mut conn = state.db.acquire().await?;
    let (access, row, _) = chat::owned(&mut conn, &user, id, false).await?;
    Ok(Json(chat::view(&mut conn, &access, &row).await?))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    title: String,
}

pub async fn rename(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    Json(body): Json<Rename>,
) -> AppResult<Json<ChatView>> {
    let mut tx = state.db.begin().await?;
    let (access, row, _) = chat::owned(&mut tx, &user, id, true).await?;
    let row = chat::rename(&mut tx, &row, &body.title).await?;
    let view = chat::view(&mut tx, &access, &row).await?;
    tx.commit().await?;
    Ok(Json(view))
}

pub async fn delete(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let (_, row, _) = chat::owned(&mut tx, &user, id, true).await?;
    chat::delete(&mut tx, &row).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    #[serde(default)]
    after: i64,
    #[serde(default)]
    wait: Option<u64>,
}

/// The chat's messages after `after`; with `wait`, the answer waits (at most 30 s) until the
/// chat changes, and `changed` says it did.
pub async fn messages(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    Query(q): Query<MessagesQuery>,
) -> AppResult<Json<Value>> {
    let until = notices::deadline(q.wait);
    let mut rx = state.notices.subscribe();
    let mut conn = state.db.acquire().await?;
    let (access, _, _) = chat::owned(&mut conn, &user, id, false).await?;
    let mut found = chat::after(&mut conn, &access, id, q.after).await?;
    let mut changed = false;
    if found.is_empty() && q.wait.unwrap_or(0) > 0 {
        // Do not hold a connection while waiting.
        drop(conn);
        changed = notices::wait(&mut rx, until, |n| n == Notice::Chat(id)).await;
        conn = state.db.acquire().await?;
        found = chat::after(&mut conn, &access, id, q.after).await?;
    }
    let (_, row, _) = chat::owned(&mut conn, &user, id, false).await?;
    let assistant = chat::assistant(&mut conn, id, access.is_staff()).await?;
    Ok(Json(json!({
        "messages": found,
        "assistant": assistant,
        "changed": changed,
        "updated_at": row.updated_at,
    })))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewMessage {
    body: String,
}

/// A person writes: the message, and a turn queued; Jev picks its tier in the background.
pub async fn post_message(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
    Json(body): Json<NewMessage>,
) -> AppResult<Json<ChatMessage>> {
    let org_id: Uuid = {
        let mut conn = state.db.acquire().await?;
        chat::owned(&mut conn, &user, id, false).await?.0.org.id
    };
    let key = chat::key(&state, org_id).await;
    let mut tx = state.db.begin().await?;
    let (access, row, file) = chat::owned(&mut tx, &user, id, true).await?;
    let queued = chat::post(&mut tx, &access, &row, &file, &body.body, key).await?;
    tx.commit().await?;
    let queued = queued?;
    if let Some(ask) = queued.jev {
        let state = state.clone();
        tokio::spawn(async move { chat::choose(&state, ask).await });
    }
    Ok(Json(queued.message.for_owner(&access)))
}

/// The owner confirms a proposal with their own session; a chat token never reaches here
/// (`Session` refuses it on any write).
pub async fn confirm(
    State(state): State<AppState>,
    Session(user): Session,
    Path((id, pid)): Path<(Uuid, Uuid)>,
) -> AppResult<Json<ChatProposal>> {
    if user.chat_org.is_some() {
        return Err(AppError::forbidden(
            crate::identity::auth::CHAT_MAY_ONLY_PROPOSE,
        ));
    }
    let mut tx = state.db.begin().await?;
    let (access, row, file) = chat::owned(&mut tx, &user, id, true).await?;
    let decided = chat::confirm(&mut tx, &access, &row, &file, pid).await?;
    tx.commit().await?;
    let (proposal, filed) = decided?;
    if let Some(item_id) = filed {
        // Sorted once stored, as a filing by hand.
        crate::triage::sort::spawn(&state, item_id);
    }
    Ok(Json(proposal))
}

pub async fn reject(
    State(state): State<AppState>,
    Session(user): Session,
    Path((id, pid)): Path<(Uuid, Uuid)>,
) -> AppResult<Json<ChatProposal>> {
    if user.chat_org.is_some() {
        return Err(AppError::forbidden(
            crate::identity::auth::CHAT_MAY_ONLY_PROPOSE,
        ));
    }
    let mut tx = state.db.begin().await?;
    let (_, row, _) = chat::owned(&mut tx, &user, id, true).await?;
    let decided = chat::reject(&mut tx, &row, pid).await?;
    tx.commit().await?;
    Ok(Json(decided?))
}

// ---------------------------------------------------------------------------------------
// The chat token's writes

pub async fn heartbeat(
    State(state): State<AppState>,
    ChatTurnAuth(turn): ChatTurnAuth,
    headers: axum::http::HeaderMap,
) -> AppResult<Json<Value>> {
    let mut tx = state.db.begin().await?;
    let token = crate::http::extract::bearer(&headers).unwrap_or_default();
    let turn = chat::leased_turn(&mut tx, turn.id, token, true).await?;
    chat::heartbeat(&mut tx, &turn, state.config.lease_seconds).await?;
    tx.commit().await?;
    Ok(Json(json!({ "lease_seconds": state.config.lease_seconds })))
}

/// The agent proposes a write; the body is read here, so a malformed one is a 422 that says
/// why.
pub async fn propose(
    State(state): State<AppState>,
    ChatTurnAuth(turn): ChatTurnAuth,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> AppResult<Json<ChatProposal>> {
    let action: Value = serde_json::from_slice(&body)
        .map_err(|e| AppError::invalid("the action is not JSON", vec![e.to_string()]))?;
    let mut tx = state.db.begin().await?;
    let token = crate::http::extract::bearer(&headers).unwrap_or_default();
    let turn = chat::leased_turn(&mut tx, turn.id, token, true).await?;
    let proposal = chat::propose(&mut tx, &turn, action).await?;
    tx.commit().await?;
    Ok(Json(proposal))
}

pub async fn reply(
    State(state): State<AppState>,
    ChatTurnAuth(turn): ChatTurnAuth,
    headers: axum::http::HeaderMap,
    Json(body): Json<chat::Reply>,
) -> AppResult<Json<ChatMessage>> {
    let mut tx = state.db.begin().await?;
    let token = crate::http::extract::bearer(&headers).unwrap_or_default();
    let turn = chat::leased_turn(&mut tx, turn.id, token, true).await?;
    let message = chat::reply(&mut tx, &turn, &body).await?;
    tx.commit().await?;
    Ok(Json(message))
}
