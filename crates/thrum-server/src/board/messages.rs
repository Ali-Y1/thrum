//! An item's conversation: the reporter, staff and the agent, in order. The triage
//! station talks here; everyone else on the item reads and writes it too.

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use thrum_lifecycle::{ActorKind, StationKind, Verdict};
use thrum_protocol::{FileRef, Message};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::db::{ItemRow, from_text, text_of};
use crate::error::{AppError, AppResult};
use crate::notices::{self, Notice};
use crate::{AppState, MAX_MESSAGE_CHARS};

#[derive(sqlx::FromRow)]
struct MessageRow {
    id: i64,
    created_at: DateTime<Utc>,
    author_kind: String,
    author_name: Option<String>,
    body: String,
}

#[derive(sqlx::FromRow)]
struct FileRow {
    message_id: i64,
    name: String,
    media_type: String,
    sha256: String,
    bytes: i64,
}

/// The most files one message carries.
pub const MAX_FILES: usize = 10;

/// What a person may attach: pictures, PDFs and plain text. Nothing a browser would run
/// (HTML, SVG), since files are served from the board's own origin.
pub const ATTACHABLE: [&str; 7] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "application/pdf",
    "text/plain",
    "text/csv",
];

/// Add a message: text, files, or both. People carry their user id and may attach only files
/// they uploaded to the item's org; the agent carries its job and attaches nothing.
pub async fn post(
    conn: &mut PgConnection,
    item_id: Uuid,
    author: Actor,
    job_id: Option<Uuid>,
    body: &str,
    files: &[FileRef],
) -> AppResult<Message> {
    let body = body.trim();
    if body.is_empty() && files.is_empty() {
        return Err(AppError::invalid(
            "a message needs text or a file",
            Vec::new(),
        ));
    }
    if body.chars().count() > MAX_MESSAGE_CHARS {
        return Err(AppError::invalid(
            format!("a message is at most {MAX_MESSAGE_CHARS} characters"),
            Vec::new(),
        ));
    }
    if author.kind == ActorKind::Forge {
        return Err(AppError::internal("the forge does not talk"));
    }
    if files.len() > MAX_FILES {
        return Err(AppError::invalid(
            format!("a message carries at most {MAX_FILES} files"),
            Vec::new(),
        ));
    }
    let mut problems = Vec::new();
    if !files.is_empty() {
        let Some(user_id) = author.user_id else {
            return Err(AppError::internal("only a person attaches files"));
        };
        for f in files {
            let uploaded: Option<i32> = sqlx::query_scalar(
                "SELECT 1 FROM uploads u JOIN items i ON i.org_id = u.org_id \
                 WHERE i.id = $1 AND u.user_id = $2 AND u.sha256 = $3 AND u.bytes = $4 AND u.media_type = $5",
            )
            .bind(item_id)
            .bind(user_id)
            .bind(f.sha256.as_str())
            .bind(i64::try_from(f.bytes).unwrap_or(-1))
            .bind(&f.media_type)
            .fetch_optional(&mut *conn)
            .await?;
            if uploaded.is_none() {
                problems.push(format!("{:?} was not uploaded by you to this org", f.name));
            }
            if !is_plain_name(&f.name) {
                problems.push(format!("{:?} is not a plain file name", f.name));
            }
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the files were refused", problems));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO messages (item_id, author_kind, author_user_id, job_id, body) \
         VALUES ($1, $2, $3, $4, $5) RETURNING id",
    )
    .bind(item_id)
    .bind(text_of(author.kind))
    .bind(author.user_id)
    .bind(job_id)
    .bind(body)
    .fetch_one(&mut *conn)
    .await?;
    for (position, f) in files.iter().enumerate() {
        sqlx::query(
            "INSERT INTO message_files (message_id, position, name, media_type, sha256, bytes) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(i32::try_from(position).unwrap_or(i32::MAX))
        .bind(f.name.trim())
        .bind(&f.media_type)
        .bind(f.sha256.as_str())
        .bind(i64::try_from(f.bytes).unwrap_or(i64::MAX))
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query("UPDATE items SET updated_at = now() WHERE id = $1")
        .bind(item_id)
        .execute(&mut *conn)
        .await?;
    one(conn, item_id, id)
        .await?
        .ok_or_else(|| AppError::internal("a message vanished as it was written"))
}

pub fn is_plain_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.chars().count() <= 200
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

async fn load(
    conn: &mut PgConnection,
    item_id: Uuid,
    after: i64,
    only: Option<i64>,
) -> AppResult<Vec<Message>> {
    let rows: Vec<MessageRow> = sqlx::query_as(
        "SELECT m.id, m.created_at, m.author_kind, u.name AS author_name, m.body \
         FROM messages m LEFT JOIN users u ON u.id = m.author_user_id \
         WHERE m.item_id = $1 AND m.id > $2 AND ($3::bigint IS NULL OR m.id = $3) ORDER BY m.id",
    )
    .bind(item_id)
    .bind(after)
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
    let files: Vec<FileRow> = sqlx::query_as(
        "SELECT message_id, name, media_type, sha256, bytes FROM message_files \
         WHERE message_id = ANY($1) ORDER BY message_id, position",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let mut attached = Vec::new();
        for f in files.iter().filter(|f| f.message_id == r.id) {
            attached.push(FileRef {
                name: f.name.clone(),
                media_type: f.media_type.clone(),
                sha256: thrum_protocol::Sha256::try_from(f.sha256.clone())
                    .map_err(|e| AppError::internal(format!("stored digest: {e}")))?,
                bytes: u64::try_from(f.bytes).unwrap_or(0),
            });
        }
        out.push(Message {
            id: r.id,
            at: r.created_at,
            from: from_text(&r.author_kind)?,
            name: r.author_name,
            body: r.body,
            files: attached,
        });
    }
    Ok(out)
}

/// The item's messages with an id above `after`, in order.
pub async fn after(conn: &mut PgConnection, item_id: Uuid, after: i64) -> AppResult<Vec<Message>> {
    load(conn, item_id, after, None).await
}

/// One message of the item.
pub async fn one(conn: &mut PgConnection, item_id: Uuid, id: i64) -> AppResult<Option<Message>> {
    Ok(load(conn, item_id, 0, Some(id)).await?.pop())
}

/// The `n`th file of message `id` on the item.
pub async fn file_of(
    conn: &mut PgConnection,
    item_id: Uuid,
    id: i64,
    n: usize,
) -> AppResult<FileRef> {
    one(conn, item_id, id)
        .await?
        .and_then(|m| m.files.into_iter().nth(n))
        .ok_or_else(|| AppError::not_found("no such file in the conversation"))
}

/// Record a person's upload to an org; the file itself is in the store.
pub async fn record_upload(
    conn: &mut PgConnection,
    user_id: Uuid,
    org_id: Uuid,
    file: &FileRef,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO uploads (sha256, user_id, org_id, media_type, bytes) VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (sha256, user_id, org_id) DO UPDATE SET media_type = EXCLUDED.media_type",
    )
    .bind(file.sha256.as_str())
    .bind(user_id)
    .bind(org_id)
    .bind(&file.media_type)
    .bind(i64::try_from(file.bytes).unwrap_or(i64::MAX))
    .execute(conn)
    .await?;
    Ok(())
}

/// Messages after `after`, waiting up to `wait` seconds for the item to change when there are
/// none yet. `woke` tells whether something about the item changed meanwhile.
pub async fn wait_after(
    state: &AppState,
    item_id: Uuid,
    after_id: i64,
    wait: Option<u64>,
) -> AppResult<(Vec<Message>, bool)> {
    let until = notices::deadline(wait);
    let mut rx = state.notices.subscribe();
    let mut conn = state.db.acquire().await?;
    let found = after(&mut conn, item_id, after_id).await?;
    if !found.is_empty() || wait.unwrap_or(0) == 0 {
        return Ok((found, false));
    }
    // Do not hold a connection while waiting.
    drop(conn);
    let woke = notices::wait(&mut rx, until, |n| n == Notice::Item(item_id)).await;
    let mut conn = state.db.acquire().await?;
    Ok((after(&mut conn, item_id, after_id).await?, woke))
}

/// What the agent in the conversation is doing, as the app shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistantStatus {
    /// No conversation run is open.
    Idle,
    /// A run is queued and no runner that may take it was seen in the last minute.
    Offline,
    /// A run is queued and a runner is about to take it.
    Starting,
    /// The agent is reading or writing.
    Working,
    /// The agent wrote last and waits for a person.
    Waiting,
    /// The last conversation run broke (its artifact is an error) and none is open: staff
    /// see why and run it again.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct Assistant {
    pub status: AssistantStatus,
    /// The longest the agent waits for an answer before the item waits in Needs info.
    pub idle_seconds: u64,
}

pub async fn assistant(
    conn: &mut PgConnection,
    item: &ItemRow,
    idle_seconds: u64,
) -> AppResult<Assistant> {
    let job: Option<(String, Vec<String>)> = sqlx::query_as(
        "SELECT status, runner_labels FROM jobs \
         WHERE item_id = $1 AND station = $2 AND status IN ('queued', 'leased') \
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(item.id)
    .bind(StationKind::Triage.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    let status = match job {
        None => {
            let last = engine::latest_artifact(conn, item.id, StationKind::Triage).await?;
            if matches!(last, Some((_, Verdict::Error))) {
                AssistantStatus::Failed
            } else {
                AssistantStatus::Idle
            }
        }
        Some((status, labels)) if status == "queued" => {
            let online: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM runners WHERE org_id = $1 AND NOT paused \
                 AND labels @> $2::text[] AND last_seen_at > now() - interval '60 seconds')",
            )
            .bind(item.org_id)
            .bind(&labels)
            .fetch_one(&mut *conn)
            .await?;
            if online {
                AssistantStatus::Starting
            } else {
                AssistantStatus::Offline
            }
        }
        Some(_) => {
            let last: Option<String> = sqlx::query_scalar(
                "SELECT author_kind FROM messages WHERE item_id = $1 ORDER BY id DESC LIMIT 1",
            )
            .bind(item.id)
            .fetch_optional(&mut *conn)
            .await?;
            if last.as_deref() == Some("agent") {
                AssistantStatus::Waiting
            } else {
                AssistantStatus::Working
            }
        }
    };
    Ok(Assistant {
        status,
        idle_seconds,
    })
}
