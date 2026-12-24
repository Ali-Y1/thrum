//! An item driven from a person's own session.
//!
//! Staff driving an item answer its stations themselves, in their Claude Code session, as the
//! jobs queue: the workflow runs as for any item (every column, station, approval and artifact),
//! only no runner takes its jobs. The drive is a lease: every claim, heartbeat, answer, approval
//! or move of the driver renews it, and once it lapses ([`lapse_due`]) the runners take the
//! item's jobs from where they stand. A part follows the item it is of.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::AppState;
use crate::board::engine::{self, Actor};
use crate::db::ItemRow;
use crate::error::{AppError, AppResult};

/// How long a drive holds without the driver's work on the item renewing it: as long as a
/// claimed job (`engine::CLAIM_SECONDS`).
pub const DRIVE_SECONDS: i64 = engine::CLAIM_SECONDS;

/// The SQL condition "the job `jobs` row named `job` belongs to a driven item", through the
/// item a part is of: what the runners' lease and the GitHub Actions dispatch leave alone.
pub fn job_driven_sql(job: &str) -> String {
    format!(
        "EXISTS (SELECT 1 FROM items di JOIN item_drives d ON d.item_id = coalesce(di.parent_id, di.id) \
         WHERE di.id = {job}.item_id AND d.until > now())"
    )
}

/// A drive as the item's JSON shows it to staff.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DriveView {
    /// The person whose session drives it.
    pub by: String,
    pub since: DateTime<Utc>,
    /// When it lapses unless their work on the item renews it.
    pub until: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct DriveRow {
    name: String,
    since: DateTime<Utc>,
    until: DateTime<Utc>,
}

/// The item a drive is kept on: the item itself, or the one a part is of.
fn root(item: &ItemRow) -> Uuid {
    item.parent_id.unwrap_or(item.id)
}

async fn current(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Option<DriveRow>> {
    Ok(sqlx::query_as(
        "SELECT u.name, d.since, d.until FROM item_drives d \
         JOIN users u ON u.id = d.user_id WHERE d.item_id = $1 AND d.until > now()",
    )
    .bind(item_id)
    .fetch_optional(conn)
    .await?)
}

/// Who drives `item` (or the item it is a part of) now, if anyone.
pub async fn of(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<DriveView>> {
    Ok(current(conn, root(item)).await?.map(|d| DriveView {
        by: d.name,
        since: d.since,
        until: d.until,
    }))
}

/// Staff member `user_id` drives `item` from their session from now on: no runner takes its
/// jobs while it holds. Driving it again renews it. Refused on a part (its item is driven), an
/// epic (it runs no stations), a closed item, and while another person drives it.
pub async fn start(conn: &mut PgConnection, item: &ItemRow, actor: Actor) -> AppResult<DriveView> {
    let user_id = actor
        .user_id
        .ok_or_else(|| AppError::internal("only a person drives an item"))?;
    if item.is_epic() {
        return Err(AppError::invalid(
            format!(
                "{} is an epic: it runs no stations; drive its members",
                item.key
            ),
            Vec::new(),
        ));
    }
    if item.is_part() {
        return Err(AppError::invalid(
            format!(
                "{} is a part: drive the item it is of, and its parts follow it",
                item.key
            ),
            Vec::new(),
        ));
    }
    if item.column()?.is_terminal() {
        return Err(AppError::invalid(
            format!("{} is closed: nothing runs on it", item.key),
            Vec::new(),
        ));
    }
    // A lapsed row is any person's to take; a live one only its driver's.
    let taken: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT d.user_id, u.name FROM item_drives d JOIN users u ON u.id = d.user_id \
         WHERE d.item_id = $1 AND d.until > now() FOR UPDATE OF d",
    )
    .bind(item.id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((holder, name)) = &taken
        && *holder != user_id
    {
        return Err(AppError::conflict(format!(
            "{name}'s session drives {}; they release it, or it lapses",
            item.key
        )));
    }
    let renewing = taken.is_some();
    let row: (DateTime<Utc>, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO item_drives (item_id, user_id, since, until) \
         VALUES ($1, $2, now(), now() + make_interval(secs => $3)) \
         ON CONFLICT (item_id) DO UPDATE SET user_id = $2, \
           since = CASE WHEN item_drives.until > now() THEN item_drives.since ELSE now() END, \
           until = now() + make_interval(secs => $3) \
         RETURNING since, until",
    )
    .bind(item.id)
    .bind(user_id)
    .bind(DRIVE_SECONDS as f64)
    .fetch_one(&mut *conn)
    .await?;
    if !renewing {
        engine::event(
            conn,
            item.id,
            "drive_started",
            actor,
            json!({ "until": row.1 }),
        )
        .await?;
    }
    let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(DriveView {
        by: name,
        since: row.0,
        until: row.1,
    })
}

/// Staff hand `item` back to the runners: they take its queued jobs from now on. Any staff
/// member may, so an item a person left does not wait for the lapse. Refused when nobody
/// drives it.
///
/// The jobs the driver's session holds on the item and its parts go back to the queue with it:
/// the session claims a station when it starts the work, so a person who stops
/// halfway leaves a claim the runners would otherwise wait hours for. The claim's attempt is
/// not counted. A runner's lease, and another person's claim, stay as they are.
pub async fn release(conn: &mut PgConnection, item: &ItemRow, actor: Actor) -> AppResult<()> {
    let root = root(item);
    let gone: Option<(Uuid, String)> = sqlx::query_as(
        "DELETE FROM item_drives d USING users u WHERE d.item_id = $1 AND u.id = d.user_id \
         AND d.until > now() RETURNING d.user_id, u.name",
    )
    .bind(root)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((driver, by)) = gone else {
        return Err(AppError::invalid(
            format!("no session drives {}", item.key),
            Vec::new(),
        ));
    };
    let given_back: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
        "UPDATE jobs SET status = 'queued', claimed_by = NULL, runner_id = NULL, \
           token_hash = NULL, lease_expires_at = NULL, attempts = greatest(attempts - 1, 0) \
         WHERE status = 'leased' AND claimed_by = $2 \
           AND item_id IN (SELECT id FROM items WHERE id = $1 OR parent_id = $1) \
         RETURNING id, item_id, station",
    )
    .bind(root)
    .bind(driver)
    .fetch_all(&mut *conn)
    .await?;
    for (job_id, item_id, station) in &given_back {
        engine::event(
            conn,
            *item_id,
            "job_requeued",
            actor,
            json!({ "job_id": job_id, "station": station, "given_back": true }),
        )
        .await?;
    }
    let stations: Vec<&str> = given_back.iter().map(|(_, _, s)| s.as_str()).collect();
    engine::event(
        conn,
        root,
        "drive_released",
        actor,
        json!({ "by": by, "given_back": stations }),
    )
    .await
}

/// The driver worked on `item_id` (or a part of it): their drive holds another
/// [`DRIVE_SECONDS`] from now. Nothing for anyone else, or for an item nobody drives.
pub async fn renew(conn: &mut PgConnection, item_id: Uuid, user_id: Uuid) -> AppResult<()> {
    sqlx::query(
        "UPDATE item_drives SET until = now() + make_interval(secs => $3) \
         WHERE item_id = coalesce((SELECT parent_id FROM items WHERE id = $1), $1) \
           AND user_id = $2 AND until > now()",
    )
    .bind(item_id)
    .bind(user_id)
    .bind(DRIVE_SECONDS as f64)
    .execute(conn)
    .await?;
    Ok(())
}

/// The board ends the drives that lapsed, each with a `drive_lapsed` entry on its item's
/// timeline: the runners take the item's jobs from the next lease on. A drive on an item that
/// closed meanwhile ends without an entry.
pub async fn lapse_due(state: &AppState) -> anyhow::Result<usize> {
    let mut tx = state.db.begin().await?;
    let lapsed: Vec<(Uuid, String, DateTime<Utc>, Option<String>)> = sqlx::query_as(
        "DELETE FROM item_drives d USING users u, items i \
         WHERE d.until <= now() AND u.id = d.user_id AND i.id = d.item_id \
         RETURNING d.item_id, u.name, d.since, i.state",
    )
    .fetch_all(&mut *tx)
    .await?;
    let count = lapsed.len();
    for (item_id, by, since, state_text) in lapsed {
        if state_text.as_deref() == Some("close") {
            continue;
        }
        engine::system_event(
            &mut tx,
            item_id,
            "drive_lapsed",
            json!({ "by": by, "since": since, "idle_seconds": DRIVE_SECONDS }),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
    }
    tx.commit().await?;
    Ok(count)
}
