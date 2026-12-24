//! Epics: an item of kind `epic` groups items of one project under a goal, and each
//! member keeps its own life cycle. An epic runs no stations, so no job is ever queued for it,
//! and it stands in no column: it is open until every member is closed, then done (derived),
//! unless staff closed it as won't do (stored, in `outcome`). Membership is `items.epic_id`,
//! never `parent_id`; the rules are `thrum-lifecycle`'s, every broken one reported at once.
//! Adding and removing a member are events on both timelines. An internal epic is staff's; one
//! with a space is read by that space's reporters and testers, over the members they see, and
//! holds only that space's items and internal ones (`Access::can_see`).

use serde_json::json;
use sqlx::PgConnection;
use thrum_lifecycle::{
    EpicMove, EpicState, Linked, Outcome, Standing, check_membership, plan_epic_move,
};
use thrum_protocol::{EpicContext, EpicMember};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::db::{self, BoardKind, ItemRow, OrgRow, ProjectRow};
use crate::error::{AppError, AppResult};

/// The members of `epic_id` in board order: by column (plan … close), then newest first as
/// the board lists items.
pub async fn members_of(conn: &mut PgConnection, epic_id: Uuid) -> AppResult<Vec<ItemRow>> {
    let sql = format!(
        "SELECT {} FROM items WHERE epic_id = $1 \
         ORDER BY array_position(ARRAY['plan', 'spec', 'build', 'review', 'test', 'ship', 'close'], state), \
                  created_at DESC, number DESC",
        db::ITEM_COLUMNS
    );
    Ok(sqlx::query_as(&sql).bind(epic_id).fetch_all(conn).await?)
}

/// Whether staff closed `epic` as won't do: the one state an epic stores.
pub fn closed_by_hand(epic: &ItemRow) -> bool {
    epic.outcome.as_deref() == Some(Outcome::WontDo.as_str())
}

/// Where `epic` stands, derived from its members.
pub async fn state_of(conn: &mut PgConnection, epic: &ItemRow) -> AppResult<EpicState> {
    let standings = standings(&members_of(conn, epic.id).await?)?;
    Ok(EpicState::of(closed_by_hand(epic), &standings))
}

fn standings(members: &[ItemRow]) -> AppResult<Vec<Standing>> {
    members.iter().map(engine::standing).collect()
}

/// File an epic in `project`: a title and a body (the goal, the scope, what "done" means),
/// for `space_id` (checked by the caller; `None`: internal). It queues nothing.
#[allow(clippy::too_many_arguments)]
pub async fn file(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    space_id: Option<Uuid>,
    reporter_id: Option<Uuid>,
    actor: Actor,
    title: &str,
    body: &str,
) -> AppResult<ItemRow> {
    if title.trim().is_empty() {
        return Err(AppError::invalid("an epic needs a title", Vec::new()));
    }
    let number = engine::next_number(conn, org).await?;
    let id = Uuid::new_v4();
    let key = format!("{}-{number}", org.key);
    sqlx::query(
        "INSERT INTO items (id, org_id, number, key, project_id, space_id, reporter_id, kind, title, body, state) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, NULL)",
    )
    .bind(id)
    .bind(org.id)
    .bind(number)
    .bind(&key)
    .bind(project.id)
    .bind(space_id)
    .bind(reporter_id)
    .bind(BoardKind::Epic.as_str())
    .bind(title.trim())
    .bind(body)
    .execute(&mut *conn)
    .await?;
    engine::event(
        conn,
        id,
        "filed",
        actor,
        json!({ "state": EpicState::Open }),
    )
    .await?;
    db::item_by_id(conn, id, false).await
}

/// The key of `id`, an item that exists.
async fn key_of(conn: &mut PgConnection, id: Uuid) -> AppResult<String> {
    Ok(sqlx::query_scalar("SELECT key FROM items WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await?)
}

/// Staff put `item` in `epic`. Every broken membership rule is a 422 listing them all; an item
/// already in it stays, with nothing recorded. An item in another epic moves only with a
/// `reason`: it leaves that one (`epic_removed` with the reason, on both timelines) and joins
/// this one, in the same transaction. A done epic that gets an open member reopens.
pub async fn join(
    conn: &mut PgConnection,
    item: &ItemRow,
    epic: &ItemRow,
    reason: Option<&str>,
    actor: Actor,
) -> AppResult<()> {
    if item.epic_id == Some(epic.id) {
        return Ok(());
    }
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let moving = item.epic_id.is_some() && reason.is_some();
    let epic = db::item_by_id(conn, epic.id, true).await?;
    let parent = match item.parent_id {
        Some(id) => Some(key_of(conn, id).await?),
        None => None,
    };
    let current = match item.epic_id {
        Some(id) => Some(key_of(conn, id).await?),
        None => None,
    };
    let (item_org, item_project) = (item.org_id.to_string(), item.project_id.to_string());
    let (epic_org, epic_project) = (epic.org_id.to_string(), epic.project_id.to_string());
    let (item_space, epic_space) = (
        item.space_id.map(|s| s.to_string()),
        epic.space_id.map(|s| s.to_string()),
    );
    let target = Linked {
        key: &epic.key,
        epic: epic.is_epic(),
        part_of: None,
        in_epic: None,
        wont_do: epic.is_epic() && closed_by_hand(&epic),
        org: &epic_org,
        project: &epic_project,
        space: epic_space.as_deref(),
    };
    let joining = Linked {
        key: &item.key,
        epic: item.is_epic(),
        part_of: parent.as_deref(),
        in_epic: current.as_deref(),
        wont_do: false,
        org: &item_org,
        project: &item_project,
        space: item_space.as_deref(),
    };
    if let Err(errors) = check_membership(&target, &joining, moving) {
        return Err(AppError::invalid(
            format!("{} cannot join {}", item.key, epic.key),
            errors.iter().map(ToString::to_string).collect(),
        ));
    }
    if let (true, Some(reason)) = (moving, reason) {
        leave(conn, item, reason, actor).await?;
    }
    let before = state_of(conn, &epic).await?;
    sqlx::query("UPDATE items SET epic_id = $2, updated_at = now() WHERE id = $1")
        .bind(item.id)
        .bind(epic.id)
        .execute(&mut *conn)
        .await?;
    let data = json!({ "epic": epic.key, "member": item.key });
    engine::event(conn, item.id, "epic_added", actor, data.clone()).await?;
    engine::event(conn, epic.id, "epic_added", actor, data).await?;
    if EpicState::reopened(before, state_of(conn, &epic).await?) {
        engine::system_event(
            conn,
            epic.id,
            "epic_reopened",
            json!({ "because": "member_added" }),
        )
        .await?;
    }
    Ok(())
}

/// Staff take `item` out of its epic, with the reason; both timelines say so.
pub async fn leave(
    conn: &mut PgConnection,
    item: &ItemRow,
    reason: &str,
    actor: Actor,
) -> AppResult<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::invalid(
            "taking an item out of its epic needs a reason",
            Vec::new(),
        ));
    }
    let Some(epic_id) = item.epic_id else {
        return Err(AppError::invalid(
            format!("{} belongs to no epic", item.key),
            Vec::new(),
        ));
    };
    sqlx::query("UPDATE items SET epic_id = NULL, updated_at = now() WHERE id = $1")
        .bind(item.id)
        .execute(&mut *conn)
        .await?;
    let epic = key_of(conn, epic_id).await?;
    let data = json!({ "epic": epic, "member": item.key, "reason": reason });
    engine::event(conn, item.id, "epic_removed", actor, data.clone()).await?;
    engine::event(conn, epic_id, "epic_removed", actor, data).await
}

/// `item` moved to project `to` (a slug): it leaves its epic, which is another project's
/// now, on both timelines (ruling 1).
pub async fn left_with_project(
    conn: &mut PgConnection,
    item: &ItemRow,
    to: &str,
    actor: Actor,
) -> AppResult<()> {
    if item.epic_id.is_none() {
        return Ok(());
    }
    leave(conn, item, &format!("moved to project {to}"), actor).await
}

/// Staff close `epic` as won't do, with a reason, or reopen one closed as won't do. Every
/// problem is a 422 listing them all.
pub async fn request_move(
    conn: &mut PgConnection,
    epic: &ItemRow,
    to: EpicMove,
    reason: Option<&str>,
    actor: Actor,
) -> AppResult<()> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let state = state_of(conn, epic).await?;
    if let Err(errors) = plan_epic_move(state, to, reason) {
        return Err(AppError::invalid(
            format!("{} cannot {} now", epic.key, to.as_str()),
            errors.iter().map(ToString::to_string).collect(),
        ));
    }
    let outcome = match to {
        EpicMove::Close => Some(Outcome::WontDo.as_str()),
        EpicMove::Open => None,
    };
    sqlx::query("UPDATE items SET outcome = $2, updated_at = now() WHERE id = $1")
        .bind(epic.id)
        .bind(outcome)
        .execute(&mut *conn)
        .await?;
    let (kind, data) = match (to, reason) {
        (EpicMove::Close, reason) => ("epic_closed", json!({ "reason": reason })),
        (EpicMove::Open, Some(reason)) => ("epic_reopened", json!({ "reason": reason })),
        (EpicMove::Open, None) => ("epic_reopened", json!({})),
    };
    engine::event(conn, epic.id, kind, actor, data).await
}

/// `member_id` changed state from `before`: a done epic it belongs to reopens by itself when
/// it no longer is (`epic_reopened` with `because: member_reopened`). Called wherever an
/// item's column changes.
pub async fn member_moved(
    conn: &mut PgConnection,
    member_id: Uuid,
    before: Standing,
) -> AppResult<()> {
    let member = db::item_by_id(conn, member_id, false).await?;
    let Some(epic_id) = member.epic_id else {
        return Ok(());
    };
    let epic = db::item_by_id(conn, epic_id, true).await?;
    let members = members_of(conn, epic_id).await?;
    let now = standings(&members)?;
    let was: Vec<Standing> = members
        .iter()
        .zip(&now)
        .map(|(m, at)| if m.id == member_id { before } else { *at })
        .collect();
    let wont_do = closed_by_hand(&epic);
    if EpicState::reopened(EpicState::of(wont_do, &was), EpicState::of(wont_do, &now)) {
        engine::system_event(
            conn,
            epic_id,
            "epic_reopened",
            json!({ "because": "member_reopened" }),
        )
        .await?;
    }
    Ok(())
}

/// The epic a job on `item` carries (`job/v3` `epic`): its item's for a part, with
/// the epic's other members in board order. An item in a space sees only that space's members: the chat talks to its reporter, who must not learn of the others.
pub async fn context(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<EpicContext>> {
    let holder = match item.parent_id {
        Some(parent) => db::item_by_id(conn, parent, false).await?,
        None => item.clone(),
    };
    let Some(epic_id) = holder.epic_id else {
        return Ok(None);
    };
    let epic = db::item_by_id(conn, epic_id, false).await?;
    let mut members = Vec::new();
    for m in members_of(conn, epic_id).await? {
        if m.id == holder.id || (holder.space_id.is_some() && m.space_id != holder.space_id) {
            continue;
        }
        members.push(EpicMember {
            key: parse_key(&m.key)?,
            title: m.title.clone(),
            state: m.column()?,
        });
    }
    Ok(Some(EpicContext {
        key: parse_key(&epic.key)?,
        title: epic.title,
        goal: epic.body,
        members,
    }))
}

fn parse_key(key: &str) -> AppResult<thrum_protocol::ItemKey> {
    key.parse()
        .map_err(|e| AppError::internal(format!("stored key: {e}")))
}

/// What a member of an epic counts for its progress: whether a station holds it or one of its
/// open parts, and whether one works on either.
pub async fn facts(
    conn: &mut PgConnection,
    org: &OrgRow,
    member: &ItemRow,
) -> AppResult<thrum_lifecycle::MemberFacts> {
    let standing = engine::standing(member)?;
    let mut ids = vec![member.id];
    let mut held = false;
    if !standing.state.is_terminal() {
        held = engine::held(conn, org, member).await?.is_some();
        for part in crate::board::parts::parts_of(conn, member.id).await? {
            if part.column()?.is_terminal() {
                continue;
            }
            ids.push(part.id);
            held = held || engine::held(conn, org, &part).await?.is_some();
        }
    }
    let working: bool = !standing.state.is_terminal()
        && sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = ANY($1) AND status IN ('queued', 'leased'))",
        )
        .bind(&ids)
        .fetch_one(&mut *conn)
        .await?;
    Ok(thrum_lifecycle::MemberFacts {
        standing,
        held,
        working,
        // Per reader: views.rs sets it.
        needs_you: false,
    })
}

/// Whether `user_id` flattened the board: every epic's members as cards in their
/// columns and no epics lane. `false` until they choose.
pub async fn board_flat(conn: &mut PgConnection, user_id: Uuid) -> AppResult<bool> {
    let chosen: Option<bool> =
        sqlx::query_scalar("SELECT flat FROM board_views WHERE user_id = $1")
            .bind(user_id)
            .fetch_optional(conn)
            .await?;
    Ok(chosen.unwrap_or(false))
}

/// Set whether `user_id` flattens the board; answers what is stored. A view
/// preference: no event, no timeline entry.
pub async fn choose_board_flat(
    conn: &mut PgConnection,
    user_id: Uuid,
    flat: bool,
) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "INSERT INTO board_views (user_id, flat) VALUES ($1, $2) \
         ON CONFLICT (user_id) DO UPDATE SET flat = EXCLUDED.flat, updated_at = now() \
         RETURNING flat",
    )
    .bind(user_id)
    .bind(flat)
    .fetch_one(conn)
    .await?)
}

/// The most epics one `PUT /me/epic-board` sets.
pub const BOARD_CHOICES_MAX: usize = 200;

/// `user_id`'s choice for `epic_id` on the board: its members stand in the columns
/// (`true`, also when they never chose) or stay grouped on its card (`false`).
pub async fn in_columns(conn: &mut PgConnection, user_id: Uuid, epic_id: Uuid) -> AppResult<bool> {
    let chosen: Option<bool> = sqlx::query_scalar(
        "SELECT in_columns FROM epic_board_views WHERE user_id = $1 AND epic_id = $2",
    )
    .bind(user_id)
    .bind(epic_id)
    .fetch_optional(conn)
    .await?;
    Ok(chosen.unwrap_or(true))
}

/// Set `user`'s board choice for each epic named, keys in the order sent, each once:
/// 1 to [`BOARD_CHOICES_MAX`] of them, every one an epic `user` reads (`Access::can_see`, in an
/// org they belong to), or nothing is stored and the 422 lists every bad key in that order, in
/// the same words for a missing item, a hidden one and one that is no epic. A view preference:
/// no event, no timeline entry. Answers the stored value per key, in the order sent.
pub async fn choose_board_views(
    conn: &mut PgConnection,
    user: &db::UserRow,
    choices: &[(String, bool)],
) -> AppResult<Vec<(String, bool)>> {
    if choices.is_empty() || choices.len() > BOARD_CHOICES_MAX {
        return Err(AppError::invalid(
            format!("name 1 to {BOARD_CHOICES_MAX} epics, not {}", choices.len()),
            Vec::new(),
        ));
    }
    let mut orgs: std::collections::HashMap<String, Option<db::Access>> =
        std::collections::HashMap::new();
    let mut epic_ids = Vec::new();
    let mut bad = Vec::new();
    for (key, _) in choices {
        match readable_epic(conn, user, key, &mut orgs).await? {
            Some(id) => epic_ids.push(id),
            None => bad.push(format!("{key}: no epic you can read")),
        }
    }
    if !bad.is_empty() {
        return Err(AppError::invalid(
            "some keys name no epic you can read",
            bad,
        ));
    }
    let values: Vec<bool> = choices.iter().map(|(_, v)| *v).collect();
    let stored: Vec<(Uuid, bool)> = sqlx::query_as(
        "INSERT INTO epic_board_views (user_id, epic_id, in_columns) \
         SELECT $1, epic_id, in_columns FROM unnest($2::uuid[], $3::bool[]) AS c (epic_id, in_columns) \
         ON CONFLICT (user_id, epic_id) DO UPDATE SET in_columns = EXCLUDED.in_columns, updated_at = now() \
         RETURNING epic_id, in_columns",
    )
    .bind(user.id)
    .bind(&epic_ids)
    .bind(&values)
    .fetch_all(&mut *conn)
    .await?;
    let stored: std::collections::HashMap<Uuid, bool> = stored.into_iter().collect();
    choices
        .iter()
        .zip(&epic_ids)
        .map(|((key, _), id)| {
            stored
                .get(id)
                .map(|v| (key.clone(), *v))
                .ok_or_else(|| AppError::internal(format!("no board choice stored for {key}")))
        })
        .collect()
}

/// The id of epic `key` when `user` reads it; `None` for a missing item, a hidden one, one in
/// an org they do not belong to, and one that is no epic. `orgs` keeps each org's access.
async fn readable_epic(
    conn: &mut PgConnection,
    user: &db::UserRow,
    key: &str,
    orgs: &mut std::collections::HashMap<String, Option<db::Access>>,
) -> AppResult<Option<Uuid>> {
    let Some((org_key, _)) = key.split_once('-') else {
        return Ok(None);
    };
    if !orgs.contains_key(org_key) {
        let access = match db::access(conn, user, org_key).await {
            Ok(access) => Some(access),
            Err(e) if e.code == "not_found" => None,
            Err(e) => return Err(e),
        };
        orgs.insert(org_key.to_owned(), access);
    }
    let Some(access) = orgs.get(org_key).and_then(Option::as_ref) else {
        return Ok(None);
    };
    let Some(item) = db::item_by_key(conn, key, false).await? else {
        return Ok(None);
    };
    Ok((item.is_epic() && access.can_see(&item)).then_some(item.id))
}
