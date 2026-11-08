//! Follow-ups: a problem found once an item shipped is a new bug that points at it,
//! its origin, since a shipped item is never reopened. Whoever sees the origin and may file
//! files one from it, while it is in Ship or once it closed as done
//! (`thrum_lifecycle::check_follow_up`). The follow-up takes the origin's project and space,
//! joins its epic (a done epic reopens), and both conversations and timelines say so; then it
//! goes through intake like any item. Its jobs carry what the origin shipped as
//! (`job/v3` `follows_up`).

use serde_json::json;
use sqlx::PgConnection;
use thrum_lifecycle::{FollowUpOrigin, StationKind, check_follow_up};
use thrum_protocol::{FileRef, FollowsUp, ItemKind, Link};
use uuid::Uuid;

use crate::board::engine::{self, Actor, NewItem};
use crate::board::epics;
use crate::db::{self, ItemRow, OrgRow, from_text};
use crate::error::{AppError, AppResult};

/// File a follow-up of `origin`: a bug in its project and space, filed by `reporter_id`.
/// Every broken rule is a 422 listing them all.
#[allow(clippy::too_many_arguments)]
pub async fn file(
    conn: &mut PgConnection,
    org: &OrgRow,
    origin: &ItemRow,
    reporter_id: Option<Uuid>,
    actor: Actor,
    title: String,
    body: String,
    context: std::collections::BTreeMap<String, String>,
    files: Vec<FileRef>,
) -> AppResult<ItemRow> {
    let parent = match origin.parent_id {
        Some(id) => Some(db::item_by_id(conn, id, false).await?.key),
        None => None,
    };
    let standing = if origin.is_epic() {
        None
    } else {
        Some(engine::standing(origin)?)
    };
    if let Err(errors) = check_follow_up(&FollowUpOrigin {
        key: &origin.key,
        epic: origin.is_epic(),
        part_of: parent.as_deref(),
        standing,
    }) {
        return Err(AppError::invalid(
            format!("{} cannot be followed up", origin.key),
            errors.iter().map(ToString::to_string).collect(),
        ));
    }
    let project = db::project_by_id(conn, origin.project_id).await?;
    engine::file_item(
        conn,
        org,
        &project,
        origin.space_id,
        reporter_id,
        actor,
        NewItem {
            title,
            body,
            kind: ItemKind::Bug,
            context,
            files,
            follows_up: Some(origin.id),
        },
    )
    .await
}

/// `item` was just filed as a follow-up of `origin_id`, before intake starts: it joins the
/// origin's epic unless staff closed that as won't do, the origin's timeline and conversation
/// say a problem was reported with it, and the follow-up's timeline says what it follows up.
/// The line that opens the follow-up's conversation is returned, for the files filed with it.
pub(crate) async fn linked(
    conn: &mut PgConnection,
    item: &ItemRow,
    origin_id: Uuid,
    actor: Actor,
) -> AppResult<String> {
    let origin = db::item_by_id(conn, origin_id, true).await?;
    if let Some(epic_id) = origin.epic_id {
        let epic = db::item_by_id(conn, epic_id, false).await?;
        if !epics::closed_by_hand(&epic) {
            epics::join(conn, item, &epic, None, actor).await?;
        }
    }
    let version = origin.released_version.as_deref();
    let data = json!({
        "origin": origin.key,
        "follow_up": item.key,
        "released_version": version,
    });
    engine::event(conn, origin.id, "follow_up", actor, data.clone()).await?;
    engine::event(conn, item.id, "follow_up", actor, data).await?;
    let after = match version {
        Some(v) => format!("after release {v}"),
        None => "since it shipped".to_owned(),
    };
    crate::board::messages::post(
        conn,
        origin.id,
        actor,
        None,
        &format!(
            "{} reports a problem with this {after}: {}",
            item.key, item.title
        ),
        &[],
    )
    .await?;
    Ok(format!(
        "Follow-up of {}: {}{}",
        origin.key,
        origin.title,
        version
            .map(|v| format!(" (released in {v})"))
            .unwrap_or_default()
    ))
}

/// The item a job on `item` follows up (`job/v3` `follows_up`): its item's for a part. None
/// when the origin is in another space than the follow-up now: the chat talks to the
/// follow-up's reporter, who must not read it.
pub async fn context(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<FollowsUp>> {
    let holder = match item.parent_id {
        Some(parent) => db::item_by_id(conn, parent, false).await?,
        None => item.clone(),
    };
    let Some(origin_id) = holder.follows_up_id else {
        return Ok(None);
    };
    let origin = db::item_by_id(conn, origin_id, false).await?;
    if holder.space_id.is_some() && origin.space_id != holder.space_id {
        return Ok(None);
    }
    // What it shipped as: its pull requests and releases, and its parts'.
    let links: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT ON (l.kind, l.url) l.kind, l.url, l.title FROM item_links l \
         JOIN items i ON i.id = l.item_id \
         WHERE (i.id = $1 OR i.parent_id = $1) AND l.kind IN ('pull_request', 'release') \
         ORDER BY l.kind, l.url",
    )
    .bind(origin.id)
    .fetch_all(&mut *conn)
    .await?;
    let spec_summary: Option<String> = match origin.approved.0.get(&StationKind::Spec) {
        Some(id) => sqlx::query_scalar("SELECT payload ->> 'summary' FROM artifacts WHERE id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
            .flatten(),
        None => None,
    };
    Ok(Some(FollowsUp {
        key: origin
            .key
            .parse()
            .map_err(|e| AppError::internal(format!("stored key: {e}")))?,
        title: origin.title.clone(),
        state: origin.column()?,
        outcome: origin.outcome.as_deref().map(from_text).transpose()?,
        released_version: origin
            .released_version
            .clone()
            .filter(|v| !v.trim().is_empty()),
        links: links
            .into_iter()
            .filter_map(|(kind, url, title)| {
                Some(Link {
                    kind: from_text(&kind).ok()?,
                    url: url.parse().ok()?,
                    title,
                })
            })
            .collect(),
        spec_summary: spec_summary.filter(|s| !s.trim().is_empty()),
    }))
}

/// The follow-ups of `origin_id`, oldest first.
pub async fn of(conn: &mut PgConnection, origin_id: Uuid) -> AppResult<Vec<ItemRow>> {
    let sql = format!(
        "SELECT {} FROM items WHERE follows_up_id = $1 ORDER BY number",
        db::ITEM_COLUMNS
    );
    Ok(sqlx::query_as(&sql).bind(origin_id).fetch_all(conn).await?)
}
