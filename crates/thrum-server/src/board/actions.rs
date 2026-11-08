//! What a person does to an item, whoever carries it out: their handler, or the chat or a
//! routine acting for them.

use std::collections::BTreeMap;

use sqlx::PgConnection;
use thrum_lifecycle::{EpicMove, State as ItemState};
use thrum_protocol::FileRef;
use uuid::Uuid;

use crate::board::engine::{self, Actor, NewItem};
use crate::board::marks::{self, Priority};
use crate::board::{epics, follow_ups};
use crate::db::{self, Access, ItemRow, UserRow};
use crate::error::{AppError, AppResult};

/// The item `key` and the caller's access to its org; not found when they may not see it.
pub async fn visible_item(
    conn: &mut PgConnection,
    user: &UserRow,
    key: &str,
    lock: bool,
) -> AppResult<(Access, ItemRow)> {
    let missing = || AppError::not_found(format!("item {key} not found"));
    let org_key = key.split_once('-').map(|(p, _)| p).ok_or_else(missing)?;
    let access = db::access(conn, user, org_key)
        .await
        .map_err(|_| missing())?;
    let item = db::item_by_key(conn, key, lock)
        .await?
        .ok_or_else(missing)?;
    if !access.can_see(&item) {
        return Err(missing());
    }
    Ok((access, item))
}

pub fn actor(access: &Access) -> Actor {
    Actor::person(access.role.actor(), access.user.id)
}

/// File an item (not an epic) as `access`'s member: staff into the space they name or none
/// (internal), a reporter or tester into their own space. `POST /orgs/{key}/items` and a
/// confirmed chat proposal both file through here.
pub async fn file_as(
    conn: &mut PgConnection,
    access: &Access,
    space_id: Option<Uuid>,
    project: Option<&str>,
    item: NewItem,
) -> AppResult<ItemRow> {
    let space_id = if access.is_staff() {
        match space_id {
            Some(id) => Some(db::space_in_org(conn, access.org.id, id).await?.id),
            None => None,
        }
    } else {
        Some(
            access
                .space_id
                .ok_or_else(|| AppError::internal("a member without a space"))?,
        )
    };
    let project = db::project_for_filing(conn, access.org.id, project).await?;
    engine::file_item(
        conn,
        &access.org,
        &project,
        space_id,
        Some(access.user.id),
        actor(access),
        item,
    )
    .await
}

/// File a follow-up of `origin` as `access`'s member; also a confirmed chat
/// proposal's.
pub async fn follow_up_as(
    conn: &mut PgConnection,
    access: &Access,
    origin: &ItemRow,
    title: String,
    body: String,
    context: BTreeMap<String, String>,
    files: Vec<FileRef>,
) -> AppResult<ItemRow> {
    follow_ups::file(
        conn,
        &access.org,
        origin,
        Some(access.user.id),
        actor(access),
        title,
        body,
        context,
        files,
    )
    .await
}

/// Staff set an item's priority; also a confirmed chat proposal.
pub async fn priority_as(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
    priority: Priority,
    reason: Option<&str>,
) -> AppResult<()> {
    access.require_staff()?;
    marks::set_priority(conn, item, priority, reason, actor(access)).await
}

/// Staff change an item's labels; also a confirmed chat proposal.
pub async fn labels_as(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
    add: &[String],
    remove: &[String],
) -> AppResult<()> {
    access.require_staff()?;
    marks::change_labels(conn, item, add, remove, actor(access)).await
}

/// Move an item (an epic: close or open it) as `access`'s member; also a confirmed chat
/// proposal.
pub async fn move_as(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
    to: &str,
    reason: Option<&str>,
) -> AppResult<()> {
    let to = to.trim();
    if item.is_epic() {
        access.require_staff()?;
        let to = match to {
            "close" => EpicMove::Close,
            "open" => EpicMove::Open,
            other => {
                return Err(AppError::invalid(
                    format!(
                        "{} is an epic: it is closed as won't do (`close`) or reopened \
                         (`open`), never moved to {other:?}",
                        item.key
                    ),
                    Vec::new(),
                ));
            }
        };
        return epics::request_move(conn, item, to, reason, actor(access)).await;
    }
    let to: ItemState =
        serde_json::from_value(serde_json::Value::String(to.to_owned())).map_err(|_| {
            AppError::invalid(
                format!("{to:?} is not a column: plan, spec, build, review, test, ship or close"),
                Vec::new(),
            )
        })?;
    engine::request_move(conn, &access.org, item, to, actor(access), reason).await
}

/// Write in an item's conversation as `access`'s member (a part's is its parent's); also a
/// confirmed chat proposal.
pub async fn say_as(
    conn: &mut PgConnection,
    access: &Access,
    item: ItemRow,
    body: &str,
    files: &[FileRef],
) -> AppResult<thrum_protocol::Message> {
    let item = match item.parent_id {
        Some(parent) => db::item_by_id(conn, parent, true).await?,
        None => item,
    };
    engine::say(conn, &access.org, &item, actor(access), body, files).await
}
