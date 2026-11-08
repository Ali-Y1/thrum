//! Lessons: rules a station follows in an org, learnt from people's feedback.
//! A run that carried feedback may propose one; staff accept, edit, reject or retire it, and
//! only an accepted one reaches the station, on every run after.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use thrum_lifecycle::StationKind;
use uuid::Uuid;

use crate::db::{from_text, text_of};
use crate::error::{AppError, AppResult};

/// The most lessons a station follows at once in an org.
pub const MAX_ACTIVE: i64 = 30;
/// The longest a lesson may be.
pub const MAX_CHARS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// A run proposed it; staff have not decided.
    Proposed,
    /// Staff accepted it: the station follows it.
    Active,
    Rejected,
    /// It was active, and staff retired it.
    Retired,
}

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Lesson {
    pub id: Uuid,
    pub station: String,
    pub text: String,
    pub status: String,
    /// The item whose feedback taught it.
    pub item_key: Option<String>,
    pub artifact_id: Option<Uuid>,
    pub feedback: Option<String>,
    pub created_at: DateTime<Utc>,
    /// Who wrote it by hand; absent when a run proposed it.
    pub created_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub decided_by: Option<String>,
}

const COLUMNS: &str = "l.id, l.station, l.text, l.status, i.key AS item_key, l.artifact_id, \
     l.feedback, l.created_at, c.name AS created_by, l.decided_at, d.name AS decided_by";
const FROM: &str = "FROM station_lessons l LEFT JOIN items i ON i.id = l.item_id \
     LEFT JOIN users c ON c.id = l.created_by LEFT JOIN users d ON d.id = l.decided_by";

fn checked(text: &str) -> AppResult<&str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::invalid("a lesson needs its text", Vec::new()));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(AppError::invalid(
            format!("a lesson is at most {MAX_CHARS} characters"),
            Vec::new(),
        ));
    }
    Ok(text)
}

/// The lessons `kind` follows in the org, oldest first: their ids and texts.
pub async fn active(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
) -> AppResult<Vec<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT id, text FROM station_lessons WHERE org_id = $1 AND station = $2 \
         AND status = 'active' ORDER BY coalesce(decided_at, created_at), id",
    )
    .bind(org_id)
    .bind(kind.as_str())
    .fetch_all(conn)
    .await?)
}

/// A run that carried feedback proposes a lesson for its station.
pub async fn propose(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
    text: &str,
    item_id: Uuid,
    artifact_id: Uuid,
    feedback: Option<&str>,
) -> AppResult<Uuid> {
    let text: String = text.trim().chars().take(MAX_CHARS).collect();
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO station_lessons (id, org_id, station, text, status, item_id, artifact_id, feedback) \
         VALUES ($1, $2, $3, $4, 'proposed', $5, $6, $7)",
    )
    .bind(id)
    .bind(org_id)
    .bind(kind.as_str())
    .bind(text)
    .bind(item_id)
    .bind(artifact_id)
    .bind(feedback)
    .execute(conn)
    .await?;
    Ok(id)
}

async fn active_count(conn: &mut PgConnection, org_id: Uuid, station: &str) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM station_lessons WHERE org_id = $1 AND station = $2 AND status = 'active'",
    )
    .bind(org_id)
    .bind(station)
    .fetch_one(conn)
    .await?)
}

fn full() -> AppError {
    AppError::conflict(format!(
        "the station already follows {MAX_ACTIVE} lessons; retire one first"
    ))
}

/// Staff write a lesson themselves: it is active at once.
pub async fn write(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: StationKind,
    text: &str,
    by: Uuid,
) -> AppResult<Lesson> {
    let text = checked(text)?;
    if active_count(conn, org_id, kind.as_str()).await? >= MAX_ACTIVE {
        return Err(full());
    }
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO station_lessons (id, org_id, station, text, status, created_by, decided_by, decided_at) \
         VALUES ($1, $2, $3, $4, 'active', $5, $5, now())",
    )
    .bind(id)
    .bind(org_id)
    .bind(kind.as_str())
    .bind(text)
    .bind(by)
    .execute(&mut *conn)
    .await?;
    one(conn, org_id, id).await
}

pub async fn one(conn: &mut PgConnection, org_id: Uuid, id: Uuid) -> AppResult<Lesson> {
    let sql = format!("SELECT {COLUMNS} {FROM} WHERE l.id = $1 AND l.org_id = $2");
    sqlx::query_as(&sql)
        .bind(id)
        .bind(org_id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| AppError::not_found("no such lesson"))
}

/// The org's lessons, newest first, of one station or status when asked.
pub async fn list(
    conn: &mut PgConnection,
    org_id: Uuid,
    station: Option<StationKind>,
    status: Option<Status>,
) -> AppResult<Vec<Lesson>> {
    let sql = format!(
        "SELECT {COLUMNS} {FROM} WHERE l.org_id = $1 AND ($2::text IS NULL OR l.station = $2) \
         AND ($3::text IS NULL OR l.status = $3) ORDER BY l.created_at DESC, l.id"
    );
    Ok(sqlx::query_as(&sql)
        .bind(org_id)
        .bind(station.map(StationKind::as_str))
        .bind(status.map(text_of))
        .fetch_all(conn)
        .await?)
}

/// Staff decide on a lesson: accept a proposed one (with their edit of its text), reject it,
/// or retire an active one.
pub async fn decide(
    conn: &mut PgConnection,
    org_id: Uuid,
    id: Uuid,
    to: Status,
    text: Option<&str>,
    by: Uuid,
) -> AppResult<Lesson> {
    let lesson = one(conn, org_id, id).await?;
    let from: Status = from_text(&lesson.status)?;
    let allowed = matches!(
        (from, to),
        (Status::Proposed, Status::Active)
            | (Status::Proposed, Status::Rejected)
            | (Status::Active, Status::Retired)
            | (Status::Retired, Status::Active)
            | (Status::Rejected, Status::Active)
    );
    if !allowed {
        return Err(AppError::invalid(
            format!(
                "a lesson that is {} cannot become {}",
                lesson.status,
                text_of(to)
            ),
            Vec::new(),
        ));
    }
    let text = text.map(checked).transpose()?;
    if to == Status::Active && active_count(conn, org_id, &lesson.station).await? >= MAX_ACTIVE {
        return Err(full());
    }
    sqlx::query(
        "UPDATE station_lessons SET status = $3, text = coalesce($4, text), decided_by = $5, \
         decided_at = now() WHERE id = $1 AND org_id = $2",
    )
    .bind(id)
    .bind(org_id)
    .bind(text_of(to))
    .bind(text)
    .bind(by)
    .execute(&mut *conn)
    .await?;
    one(conn, org_id, id).await
}
