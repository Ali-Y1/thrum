//! Saved views: named filter sets over the one board of an org, shown as tabs
//! above it. A view is the board's address (its filters) under a name: a person's own, or
//! shared with the org's staff. A view preference: no event, no timeline entry, nothing a job,
//! needs-you or insights read.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use sqlx::types::Json as Jsonb;
use uuid::Uuid;

use crate::db::Access;
use crate::error::{AppError, AppResult};

/// The most views a person keeps in one org, and the most an org shares.
pub const VIEWS_MAX: i64 = 40;
/// The longest name, in characters.
pub const NAME_MAX: usize = 60;
/// The longest filter value, in characters.
pub const VALUE_MAX: usize = 500;

/// The filters a view may hold: the board's address parameters (docs/api.md, "Saved views").
/// `space` and `project` take `all` for every one; `space` takes `internal` for the items in
/// no space.
pub const FILTER_KEYS: [&str; 12] = [
    "closed", "epic", "kind", "label", "needs", "priority", "project", "q", "sort", "space",
    "state", "view",
];

/// A view's filters, by key; sorted, so problems are reported in a stable order.
pub type Filter = BTreeMap<String, String>;

#[derive(Debug, Clone, Serialize)]
pub struct SavedView {
    pub id: Uuid,
    pub name: String,
    pub filter: Filter,
    /// Shared with the org's staff (no owner), else the caller's own.
    pub shared: bool,
    pub position: i32,
    pub updated_at: DateTime<Utc>,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: Uuid,
    owner_id: Option<Uuid>,
    name: String,
    filter: Jsonb<Filter>,
    position: i32,
    updated_at: DateTime<Utc>,
}

impl From<Row> for SavedView {
    fn from(r: Row) -> Self {
        SavedView {
            id: r.id,
            name: r.name,
            filter: r.filter.0,
            shared: r.owner_id.is_none(),
            position: r.position,
            updated_at: r.updated_at,
        }
    }
}

const COLUMNS: &str = "id, owner_id, name, filter, position, updated_at";

/// The views `access`'s user reads in its org: their own, and for staff the shared ones; shared
/// first, each group by position.
pub async fn list(
    conn: &mut PgConnection,
    access: &Access,
    user_id: Uuid,
) -> AppResult<Vec<SavedView>> {
    let rows: Vec<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM saved_views WHERE org_id = $1 \
         AND (owner_id = $2 OR (owner_id IS NULL AND $3)) \
         ORDER BY owner_id IS NOT NULL, position, created_at"
    ))
    .bind(access.org.id)
    .bind(user_id)
    .bind(access.is_staff())
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(SavedView::from).collect())
}

/// One view the caller may change, locked: their own, or a shared one when they are staff. Any
/// other is `not_found`, the same words for a view that is someone else's and a missing one.
async fn writable(
    conn: &mut PgConnection,
    access: &Access,
    user_id: Uuid,
    id: Uuid,
) -> AppResult<Row> {
    let row: Option<Row> = sqlx::query_as(&format!(
        "SELECT {COLUMNS} FROM saved_views WHERE id = $1 AND org_id = $2 \
         AND (owner_id = $3 OR (owner_id IS NULL AND $4)) FOR UPDATE"
    ))
    .bind(id)
    .bind(access.org.id)
    .bind(user_id)
    .bind(access.is_staff())
    .fetch_optional(conn)
    .await?;
    row.ok_or_else(|| AppError::not_found("no such view"))
}

/// Every problem with `name`, trimmed.
fn check_name(name: &str, problems: &mut Vec<String>) {
    let n = name.trim().chars().count();
    if n == 0 {
        problems.push("name: a view needs a name".to_owned());
    } else if n > NAME_MAX {
        problems.push(format!("name: at most {NAME_MAX} characters"));
    }
}

/// Every problem with `filter`, by key in order: a key the board does not know, an empty or
/// too long value, a space or project the org does not have. Reporters and testers see their
/// own space only, so a `space` is staff's.
async fn check_filter(
    conn: &mut PgConnection,
    access: &Access,
    filter: &Filter,
    problems: &mut Vec<String>,
) -> AppResult<()> {
    for (key, value) in filter {
        if !FILTER_KEYS.contains(&key.as_str()) {
            problems.push(format!("filter.{key}: not a filter of the board"));
            continue;
        }
        if value.trim().is_empty() {
            problems.push(format!("filter.{key}: empty; leave the key out instead"));
            continue;
        }
        if value.chars().count() > VALUE_MAX {
            problems.push(format!("filter.{key}: at most {VALUE_MAX} characters"));
            continue;
        }
        match key.as_str() {
            "space" if !access.is_staff() => {
                problems.push("filter.space: only staff choose a space".to_owned());
            }
            "space" if value != "all" && value != "internal" => {
                let known =
                    match Uuid::parse_str(value) {
                        Ok(id) => sqlx::query_scalar::<_, bool>(
                            "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = $1 AND org_id = $2)",
                        )
                        .bind(id)
                        .bind(access.org.id)
                        .fetch_one(&mut *conn)
                        .await?,
                        Err(_) => false,
                    };
                if !known {
                    problems.push(format!("filter.space: {value} is no space of this org"));
                }
            }
            "project" if value != "all" => {
                let known: bool = sqlx::query_scalar(
                    "SELECT EXISTS (SELECT 1 FROM projects WHERE slug = $1 AND org_id = $2)",
                )
                .bind(value)
                .bind(access.org.id)
                .fetch_one(&mut *conn)
                .await?;
                if !known {
                    problems.push(format!("filter.project: {value} is no project of this org"));
                }
            }
            "view" if value != "board" && value != "list" => {
                problems.push("filter.view: board or list".to_owned());
            }
            _ => {}
        }
    }
    Ok(())
}

/// How many views the strip a new or moved view joins already holds.
async fn count(conn: &mut PgConnection, org_id: Uuid, owner: Option<Uuid>) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM saved_views WHERE org_id = $1 AND owner_id IS NOT DISTINCT FROM $2",
    )
    .bind(org_id)
    .bind(owner)
    .fetch_one(conn)
    .await?)
}

/// A unique-name violation as the 409 the API documents; anything else unchanged.
fn name_taken(e: sqlx::Error, name: &str) -> AppError {
    match &e {
        sqlx::Error::Database(d) if d.code().as_deref() == Some("23505") => {
            AppError::conflict(format!("a view named {:?} is already there", name.trim()))
        }
        _ => e.into(),
    }
}

pub struct NewView {
    pub name: String,
    pub filter: Filter,
    pub shared: bool,
}

/// Save a view at the end of its strip. Shared views are staff's.
pub async fn create(
    conn: &mut PgConnection,
    access: &Access,
    user_id: Uuid,
    new: NewView,
) -> AppResult<SavedView> {
    if new.shared {
        access.require_staff()?;
    }
    let mut problems = Vec::new();
    check_name(&new.name, &mut problems);
    check_filter(conn, access, &new.filter, &mut problems).await?;
    if !problems.is_empty() {
        return Err(AppError::invalid("the view was refused", problems));
    }
    let owner = (!new.shared).then_some(user_id);
    if count(conn, access.org.id, owner).await? >= VIEWS_MAX {
        return Err(AppError::conflict(format!(
            "at most {VIEWS_MAX} views; remove one first"
        )));
    }
    let row: Row = sqlx::query_as(&format!(
        "INSERT INTO saved_views (id, org_id, owner_id, name, filter, position, created_by) \
         VALUES ($1, $2, $3, $4, $5, \
           (SELECT coalesce(max(position), -1) + 1 FROM saved_views \
            WHERE org_id = $2 AND owner_id IS NOT DISTINCT FROM $3), $6) \
         RETURNING {COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(access.org.id)
    .bind(owner)
    .bind(new.name.trim())
    .bind(Jsonb(&new.filter))
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| name_taken(e, &new.name))?;
    Ok(row.into())
}

#[derive(Default)]
pub struct ViewPatch {
    pub name: Option<String>,
    pub filter: Option<Filter>,
    pub shared: Option<bool>,
    pub position: Option<i32>,
}

/// Change a view the caller may change: rename it, replace its filters, share it or take it
/// back (staff; taken back, it becomes the caller's own), or move it in its strip.
pub async fn update(
    conn: &mut PgConnection,
    access: &Access,
    user_id: Uuid,
    id: Uuid,
    patch: ViewPatch,
) -> AppResult<SavedView> {
    let row = writable(conn, access, user_id, id).await?;
    // Only staff share; a view a reporter can change is never shared, so `false` changes nothing.
    if patch.shared == Some(true) {
        access.require_staff()?;
    }
    let mut problems = Vec::new();
    if let Some(name) = &patch.name {
        check_name(name, &mut problems);
    }
    if let Some(filter) = &patch.filter {
        check_filter(conn, access, filter, &mut problems).await?;
    }
    if patch.position.is_some_and(|p| p < 0) {
        problems.push("position: 0 or more".to_owned());
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the view was refused", problems));
    }
    let was_shared = row.owner_id.is_none();
    let shared = patch.shared.unwrap_or(was_shared);
    let owner = (!shared).then_some(user_id);
    let moved = shared != was_shared;
    if moved && count(conn, access.org.id, owner).await? >= VIEWS_MAX {
        return Err(AppError::conflict(format!(
            "at most {VIEWS_MAX} views; remove one first"
        )));
    }
    let name = patch
        .name
        .as_deref()
        .map(str::trim)
        .unwrap_or(&row.name)
        .to_owned();
    // A view that changes strip goes to its end unless a position is given.
    let position = match (patch.position, moved) {
        (Some(p), _) => p,
        (None, false) => row.position,
        (None, true) => {
            sqlx::query_scalar(
                "SELECT coalesce(max(position), -1) + 1 FROM saved_views \
             WHERE org_id = $1 AND owner_id IS NOT DISTINCT FROM $2",
            )
            .bind(access.org.id)
            .bind(owner)
            .fetch_one(&mut *conn)
            .await?
        }
    };
    let filter = patch.filter.unwrap_or(row.filter.0);
    let row: Row = sqlx::query_as(&format!(
        "UPDATE saved_views SET name = $2, filter = $3, owner_id = $4, position = $5, \
         updated_at = now() WHERE id = $1 RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(&name)
    .bind(Jsonb(&filter))
    .bind(owner)
    .bind(position)
    .fetch_one(&mut *conn)
    .await
    .map_err(|e| name_taken(e, &name))?;
    Ok(row.into())
}

/// Remove a view the caller may change.
pub async fn delete(
    conn: &mut PgConnection,
    access: &Access,
    user_id: Uuid,
    id: Uuid,
) -> AppResult<()> {
    writable(conn, access, user_id, id).await?;
    sqlx::query("DELETE FROM saved_views WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// A project's slug changed: the views that named it follow.
pub async fn project_renamed(
    conn: &mut PgConnection,
    org_id: Uuid,
    from: &str,
    to: &str,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE saved_views SET filter = jsonb_set(filter, '{project}', to_jsonb($3::text)) \
         WHERE org_id = $1 AND filter->>'project' = $2",
    )
    .bind(org_id)
    .bind(from)
    .bind(to)
    .execute(conn)
    .await?;
    Ok(())
}

/// A space or a project left the org: the views that named it show every one instead.
pub async fn forget(
    conn: &mut PgConnection,
    org_id: Uuid,
    key: &str,
    value: &str,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE saved_views SET filter = jsonb_set(filter, ARRAY[$2], '\"all\"') \
         WHERE org_id = $1 AND filter->>$2 = $3",
    )
    .bind(org_id)
    .bind(key)
    .bind(value)
    .execute(conn)
    .await?;
    Ok(())
}
