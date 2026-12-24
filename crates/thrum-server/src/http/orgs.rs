use crate::store::{self};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Jsonb;
use thrum_lifecycle::Workflow;
use thrum_protocol::FileRef;
use uuid::Uuid;

use super::auth::UserView;
use crate::board::engine;
use crate::db::{self, Access, Dispatch, Role, RunnerRow, SpaceRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::identity::secrets::{hash_password_off_thread, new_token, token_hash};
use crate::notices::{self, Notice};
use crate::{AppState, board::messages};

#[derive(Debug, Serialize)]
pub struct OrgView {
    key: String,
    name: String,
    role: Role,
    monthly_cap_usd_micros: i64,
    spent_this_month_usd_micros: Option<i64>,
    /// How many days a closed item stays on the board: the org's own window, else
    /// the board's default.
    closed_days: u32,
}

#[derive(Debug, Serialize)]
pub struct OrgDetail {
    #[serde(flatten)]
    org: OrgView,
    workflow: Workflow,
    /// The org's own triage idle time; `None`: the board's default.
    triage_idle_seconds: Option<i32>,
    /// The board's default: the host's `THRUM_CHAT_IDLE_SECONDS`.
    triage_idle_default_seconds: u64,
    /// The org's own window for closed items; `None`: the board's default.
    closed_days_own: Option<i32>,
    /// The board's default: the host's `THRUM_BOARD_CLOSED_DAYS`.
    closed_days_default: u32,
    /// Where jobs labelled `github` start; staff only, `None` for others and when unset.
    dispatch: Option<Dispatch>,
}

async fn view(
    conn: &mut sqlx::PgConnection,
    access: &Access,
    default_closed_days: u32,
) -> AppResult<OrgView> {
    let spent = if access.is_staff() {
        Some(db::month_spend(conn, access.org.id).await?)
    } else {
        None
    };
    Ok(OrgView {
        key: access.org.key.clone(),
        name: access.org.name.clone(),
        role: access.role,
        monthly_cap_usd_micros: access.org.monthly_cap_usd_micros,
        spent_this_month_usd_micros: spent,
        closed_days: access.org.closed_days(default_closed_days),
    })
}

async fn detail(
    conn: &mut sqlx::PgConnection,
    access: &Access,
    config: &crate::config::Config,
) -> AppResult<OrgDetail> {
    Ok(OrgDetail {
        org: view(conn, access, config.board_closed_days).await?,
        workflow: access.org.workflow.0.clone(),
        triage_idle_seconds: access.org.triage_idle_seconds,
        triage_idle_default_seconds: config.chat_idle_seconds,
        closed_days_own: access.org.closed_days,
        closed_days_default: config.board_closed_days,
        dispatch: access
            .is_staff()
            .then(|| access.org.dispatch.as_ref().map(|d| d.0.clone()))
            .flatten(),
    })
}

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
) -> AppResult<Json<Vec<OrgView>>> {
    let mut conn = state.db.acquire().await?;
    // A chat token lists its chat's org only.
    let keys: Vec<String> = if user.is_admin {
        store::orgs::all_keys(&mut *conn, user.chat_org).await?
    } else {
        store::orgs::keys_of(&mut *conn, user.id, user.chat_org).await?
    };
    let mut out = Vec::new();
    for key in keys {
        let access = db::access(&mut conn, &user, &key).await?;
        out.push(view(&mut conn, &access, state.config.board_closed_days).await?);
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct NewOrg {
    key: String,
    name: String,
    #[serde(default)]
    monthly_cap_usd_micros: i64,
    workflow: Option<Workflow>,
}

#[derive(Debug, Serialize)]
pub struct CreatedOrg {
    org: OrgView,
    webhook_secret: String,
    handoff_secret: String,
}

fn workflow_problems(workflow: &Workflow) -> AppResult<()> {
    workflow.validate().map_err(|errors| {
        AppError::invalid(
            "the workflow is refused",
            errors.iter().map(ToString::to_string).collect(),
        )
    })
}

pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    Json(body): Json<NewOrg>,
) -> AppResult<Json<CreatedOrg>> {
    if !user.is_admin {
        return Err(AppError::forbidden("only an admin creates orgs"));
    }
    let key = body.key.trim().to_owned();
    let well_formed = (2..=10).contains(&key.len())
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    if !well_formed {
        return Err(AppError::invalid(
            "an org key is 2 to 10 capitals or digits, starting with a capital",
            Vec::new(),
        ));
    }
    if body.name.trim().is_empty() || body.monthly_cap_usd_micros < 0 {
        return Err(AppError::invalid(
            "an org needs a name and a cap of 0 or more",
            Vec::new(),
        ));
    }
    let workflow = body.workflow.unwrap_or_else(Workflow::standard);
    workflow_problems(&workflow)?;
    let (webhook_secret, handoff_secret) = (new_token(), new_token());
    let mut tx = state.db.begin().await?;
    let org_id = Uuid::new_v4();
    store::orgs::create(
        &mut *tx,
        org_id,
        &key,
        body.name.trim(),
        Jsonb(&workflow),
        body.monthly_cap_usd_micros,
        &webhook_secret,
        &handoff_secret,
    )
    .await?;
    // Every org starts with one project, so items can be filed at once.
    store::orgs::create_main_project(&mut *tx, Uuid::new_v4(), org_id, body.name.trim()).await?;
    let access = db::access(&mut tx, &user, &key).await?;
    let org = view(&mut tx, &access, state.config.board_closed_days).await?;
    tx.commit().await?;
    Ok(Json(CreatedOrg {
        org,
        webhook_secret,
        handoff_secret,
    }))
}

pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<OrgDetail>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    Ok(Json(detail(&mut conn, &access, &state.config).await?))
}

#[derive(Debug, Deserialize)]
pub struct PatchOrg {
    #[serde(default)]
    name: Option<String>,
    /// Absent: unchanged; `null`: the board's default; else 60 to 86 400.
    #[serde(default, deserialize_with = "super::items::present")]
    triage_idle_seconds: Option<Option<i64>>,
    /// Absent: unchanged; `null`: the board's default; else 1 to 365.
    #[serde(default, deserialize_with = "super::items::present")]
    closed_days: Option<Option<i64>>,
}

/// Rename an org; its key, and so every item key, stays. Also sets or clears how
/// long its triage conversation waits for a person, and how many days its closed
/// items stay on the board.
pub async fn rename(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<PatchOrg>,
) -> AppResult<Json<OrgView>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let mut problems = Vec::new();
    let name = body.name.as_deref().map(str::trim);
    if name.is_some_and(str::is_empty) {
        problems.push("an org needs a name".to_owned());
    }
    let idle = match body.triage_idle_seconds {
        Some(Some(s)) => match i32::try_from(s)
            .ok()
            .filter(|s| db::TRIAGE_IDLE_SECONDS.contains(s))
        {
            Some(s) => Some(Some(s)),
            None => {
                problems.push(format!(
                    "triage_idle_seconds {s} is not between {} and {}",
                    db::TRIAGE_IDLE_SECONDS.start(),
                    db::TRIAGE_IDLE_SECONDS.end()
                ));
                None
            }
        },
        Some(None) => Some(None),
        None => None,
    };
    let closed_days = match body.closed_days {
        Some(Some(d)) => match i32::try_from(d)
            .ok()
            .filter(|d| db::CLOSED_DAYS.contains(d))
        {
            Some(d) => Some(Some(d)),
            None => {
                problems.push(format!(
                    "closed_days {d} is not between {} and {}",
                    db::CLOSED_DAYS.start(),
                    db::CLOSED_DAYS.end()
                ));
                None
            }
        },
        Some(None) => Some(None),
        None => None,
    };
    if !problems.is_empty() {
        let message = if problems.len() == 1 {
            problems[0].clone()
        } else {
            "the org was not changed".to_owned()
        };
        return Err(AppError::invalid(message, problems));
    }
    if let Some(name) = name {
        store::orgs::set_name(&mut *tx, access.org.id, name).await?;
    }
    if let Some(idle) = idle {
        store::orgs::set_triage_idle(&mut *tx, access.org.id, idle).await?;
    }
    if let Some(days) = closed_days {
        store::orgs::set_closed_days(&mut *tx, access.org.id, days).await?;
    }
    let access = db::access(&mut tx, &user, &key).await?;
    let org = view(&mut tx, &access, state.config.board_closed_days).await?;
    tx.commit().await?;
    Ok(Json(org))
}

pub async fn put_workflow(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(workflow): Json<Workflow>,
) -> AppResult<Json<OrgDetail>> {
    let mut tx = state.db.begin().await?;
    let mut access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    workflow_problems(&workflow)?;
    store::orgs::set_workflow(&mut *tx, access.org.id, Jsonb(&workflow)).await?;
    access.org.workflow = Jsonb(workflow);
    let out = detail(&mut tx, &access, &state.config).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct UploadQuery {
    name: String,
    media_type: String,
}

/// A member uploads a file (a screenshot) to the org; a message or a new item then
/// names it.
pub async fn upload(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<UploadQuery>,
    bytes: axum::body::Bytes,
) -> AppResult<Json<FileRef>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    let media_type = q.media_type.trim().to_ascii_lowercase();
    let mut problems = Vec::new();
    if !messages::is_plain_name(&q.name) {
        problems.push("the file needs a plain name".to_owned());
    }
    if !messages::ATTACHABLE.contains(&media_type.as_str()) {
        problems.push(format!(
            "{media_type:?} cannot be attached; pictures, PDFs and plain text can"
        ));
    }
    if bytes.is_empty() {
        problems.push("the file is empty".to_owned());
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the file was refused", problems));
    }
    let sha256 = state.files.put(&bytes).await.map_err(AppError::internal)?;
    let file = FileRef {
        name: q.name.trim().to_owned(),
        media_type,
        sha256,
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
    };
    messages::record_upload(&mut conn, user.id, access.org.id, &file).await?;
    Ok(Json(file))
}

#[derive(Debug, Deserialize)]
pub struct ChangesQuery {
    /// The version the board last saw; absent on its first call.
    seen: Option<u64>,
    #[serde(default)]
    wait: Option<u64>,
}

/// The org's change count: at once when the board saw an older one, otherwise when the
/// next change arrives or `wait` (at most 30 s) runs out. A board reloads its items whenever
/// the count moves.
pub async fn changes(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<ChangesQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let org = {
        let mut conn = state.db.acquire().await?;
        db::access(&mut conn, &user, &key).await?.org.id
    };
    let mut rx = state.notices.subscribe();
    let now = state.notices.version(org);
    if q.seen != Some(now) {
        return Ok(Json(serde_json::json!({ "version": now })));
    }
    let until = notices::deadline(q.wait);
    notices::wait(&mut rx, until, |n| n == Notice::Org(org)).await;
    Ok(Json(
        serde_json::json!({ "version": state.notices.version(org) }),
    ))
}

/// The standard life cycle an org starts from, to reset one to it.
pub async fn standard_workflow(Session(_): Session) -> Json<Workflow> {
    Json(Workflow::standard())
}

pub async fn put_dispatch(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(dispatch): Json<Option<Dispatch>>,
) -> AppResult<Json<Option<Dispatch>>> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let dispatch = dispatch.map(Dispatch::trimmed);
    if let Some(problems) = dispatch.as_ref().map(Dispatch::problems)
        && !problems.is_empty()
    {
        return Err(AppError::invalid("the dispatch is refused", problems));
    }
    store::orgs::set_dispatch(&mut *tx, access.org.id, dispatch.as_ref().map(Jsonb)).await?;
    tx.commit().await?;
    Ok(Json(dispatch))
}

pub async fn spaces(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<SpaceRow>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    Ok(Json(store::orgs::spaces(&mut *conn, access.org.id).await?))
}

#[derive(Debug, Deserialize)]
pub struct NewSpace {
    name: String,
    external_id: Option<String>,
}

pub async fn add_space(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<NewSpace>,
) -> AppResult<Json<SpaceRow>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    if body.name.trim().is_empty() {
        return Err(AppError::invalid("a space needs a name", Vec::new()));
    }
    Ok(Json(
        store::orgs::create_space(
            &mut *conn,
            Uuid::new_v4(),
            access.org.id,
            body.name.trim(),
            body.external_id,
        )
        .await?,
    ))
}

/// Remove a space: refused while a member belongs to it; its items become
/// internal, seen by staff only.
pub async fn delete_space(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let found: Option<Uuid> = store::orgs::lock_space(&mut *tx, id, access.org.id).await?;
    if found.is_none() {
        return Err(AppError::not_found("no such space"));
    }
    let members: i64 = store::orgs::space_members(&mut *tx, id).await?;
    if members > 0 {
        return Err(AppError::conflict(format!(
            "{members} member(s) belong to this space; move or remove them first"
        )));
    }
    store::orgs::clear_space(&mut *tx, id).await?;
    crate::saved_views::forget(&mut tx, access.org.id, "space", &id.to_string()).await?;
    store::orgs::delete_space(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize)]
pub struct MemberView {
    user: UserView,
    role: Role,
    space: Option<SpaceRow>,
}

pub async fn members(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<MemberView>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let rows: Vec<(Uuid, String, Option<Uuid>)> =
        store::orgs::members(&mut *conn, access.org.id).await?;
    let mut out = Vec::new();
    for (user_id, role, space) in rows {
        out.push(member_view(&mut conn, user_id, &role, space).await?);
    }
    Ok(Json(out))
}

async fn member_view(
    conn: &mut sqlx::PgConnection,
    user_id: Uuid,
    role: &str,
    space: Option<Uuid>,
) -> AppResult<MemberView> {
    let user: UserRow = store::orgs::user_row(&mut *conn, user_id).await?;
    let space = match space {
        Some(id) => Some(db::space(conn, id).await?),
        None => None,
    };
    Ok(MemberView {
        user: (&user).into(),
        role: db::from_text(role)?,
        space,
    })
}

#[derive(Debug, Deserialize)]
pub struct NewMember {
    email: String,
    name: Option<String>,
    password: Option<String>,
    role: Role,
    space_id: Option<Uuid>,
    /// `space_id`'s old name: refused with a message that names the new one.
    #[serde(default)]
    client_id: Option<serde::de::IgnoredAny>,
}

pub async fn add_member(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<NewMember>,
) -> AppResult<Json<MemberView>> {
    if body.client_id.is_some() {
        return Err(AppError::invalid(
            "`client_id` is now `space_id`",
            Vec::new(),
        ));
    }
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let space_id = match (body.role, body.space_id) {
        (Role::Staff, None) => None,
        (Role::Staff, Some(_)) => {
            return Err(AppError::invalid("staff belong to no space", Vec::new()));
        }
        (_, None) => {
            return Err(AppError::invalid(
                "a reporter or tester needs a space",
                Vec::new(),
            ));
        }
        (_, Some(id)) => {
            let space = db::space(&mut tx, id).await.ok();
            if space.is_none_or(|o| o.org_id != access.org.id) {
                return Err(AppError::invalid("no such space in this org", Vec::new()));
            }
            Some(id)
        }
    };
    let email = body.email.trim().to_lowercase();
    let existing: Option<(Uuid, bool, bool)> = store::orgs::user_by_email(&mut *tx, &email).await?;
    let user_id = match existing {
        Some((id, has_password, _)) => {
            // Someone who only ever came through a product has proved nothing to this board.
            if body.role == Role::Staff && !has_password {
                return Err(AppError::conflict(
                    "this person has no password; set one with `thrum reset-password` first",
                ));
            }
            id
        }
        None => {
            let (Some(name), Some(password)) = (body.name.as_deref(), body.password.as_deref())
            else {
                return Err(AppError::invalid(
                    "a new user needs a name and a password",
                    Vec::new(),
                ));
            };
            if name.trim().is_empty() || !email.contains('@') {
                return Err(AppError::invalid(
                    "a new user needs an email and a name",
                    Vec::new(),
                ));
            }
            crate::identity::passwords::check(&state, password, &email, name.trim()).await?;
            create_user(&mut tx, &email, name.trim(), Some(password), false).await?
        }
    };
    let before: Option<String> = store::orgs::role_of(&mut *tx, access.org.id, user_id).await?;
    let staff_elsewhere: bool = store::orgs::is_staff_anywhere(&mut *tx, user_id).await?;
    store::orgs::put_member(
        &mut *tx,
        access.org.id,
        user_id,
        db::text_of(body.role),
        space_id,
    )
    .await?;
    let was_staff = before.as_deref() == Some("staff");
    let was_less = existing.is_some_and(|(_, _, is_admin)| !is_admin) && !staff_elsewhere;
    if was_less && body.role == Role::Staff {
        // A session opened as something less must not wake up as staff.
        crate::identity::auth::end_sessions(&mut tx, user_id, None).await?;
    }
    if was_staff && body.role != Role::Staff {
        crate::identity::auth::release_claims(&mut tx, &state.config, user_id, Some(access.org.id))
            .await?;
    }
    let out = member_view(&mut tx, user_id, &db::text_of(body.role), space_id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

/// `DELETE /orgs/{key}/members/{user_id}`: they lose the org and any job they hold in it, and
/// every session ends, so nothing they opened goes on. What they wrote stays.
pub async fn remove_member(
    State(state): State<AppState>,
    Session(user): Session,
    client: crate::identity::auth::Client,
    Path((key, user_id)): Path<(String, Uuid)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let staff: Vec<Uuid> = store::orgs::lock_staff(&mut *tx, access.org.id).await?;
    if staff == [user_id] {
        return Err(AppError::conflict("an org needs at least one staff member"));
    }
    let removed = store::orgs::remove_member(&mut *tx, access.org.id, user_id).await?;
    if removed.rows_affected() == 0 {
        return Err(AppError::not_found("no such member"));
    }
    crate::identity::auth::release_claims(&mut tx, &state.config, user_id, Some(access.org.id))
        .await?;
    crate::identity::auth::end_sessions(&mut tx, user_id, None).await?;
    crate::identity::auth::record(&mut tx, user_id, "membership_ended", &client).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A new user; `password` is `None` for someone who arrives through a product handoff.
pub async fn create_user(
    conn: &mut sqlx::PgConnection,
    email: &str,
    name: &str,
    password: Option<&str>,
    is_admin: bool,
) -> AppResult<Uuid> {
    let hash = match password {
        Some(password) => Some(hash_password_off_thread(password).await?),
        None => None,
    };
    let id = Uuid::new_v4();
    store::orgs::create_user(conn, id, email.trim().to_lowercase(), name, hash, is_admin).await?;
    Ok(id)
}

#[derive(Debug, Serialize)]
pub struct RunnerView {
    id: Uuid,
    name: String,
    kind: String,
    labels: Vec<String>,
    paused: bool,
    last_seen_at: Option<DateTime<Utc>>,
    /// Seen in the last minute: long-polling, or heartbeating a job.
    online: bool,
    /// Why it cannot work, as it reported; `null` when it can.
    health: Option<crate::healing::HealthView>,
}

impl From<RunnerRow> for RunnerView {
    fn from(r: RunnerRow) -> RunnerView {
        RunnerView {
            online: crate::healing::online(&r, Utc::now()),
            health: crate::healing::health_of(&r),
            id: r.id,
            name: r.name,
            kind: r.kind,
            labels: r.labels,
            paused: r.paused,
            last_seen_at: r.last_seen_at,
        }
    }
}

/// What the board needs from staff that belongs to no item: the runners that cannot
/// work, and the queued jobs no runner may take now.
#[derive(Debug, Serialize)]
pub struct Attention {
    runners: Vec<RunnerView>,
    waiting: Vec<crate::healing::Stranded>,
}

pub async fn attention(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Attention>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let runners = crate::healing::runners_of(&mut conn, access.org.id).await?;
    let waiting = crate::healing::stranded(&mut conn, access.org.id, &runners).await?;
    Ok(Json(Attention {
        runners: runners
            .into_iter()
            .filter(|r| r.health_cause.is_some())
            .map(Into::into)
            .collect(),
        waiting,
    }))
}

pub async fn runners(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<RunnerView>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let rows: Vec<RunnerRow> = store::orgs::runners(&mut *conn, access.org.id).await?;
    Ok(Json(rows.into_iter().map(Into::into).collect()))
}

#[derive(Debug, Deserialize)]
pub struct NewRunner {
    name: String,
    kind: String,
    #[serde(default)]
    labels: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct CreatedRunner {
    runner: RunnerView,
    token: String,
}

pub async fn add_runner(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<NewRunner>,
) -> AppResult<Json<CreatedRunner>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    if body.name.trim().is_empty() || !matches!(body.kind.as_str(), "device" | "github") {
        return Err(AppError::invalid(
            "a runner needs a name and the kind device or github",
            Vec::new(),
        ));
    }
    let mut labels: Vec<String> = body.labels.iter().map(|l| l.trim().to_owned()).collect();
    if body.kind == "github" && !labels.iter().any(|l| l == "github") {
        labels.push("github".to_owned());
    }
    labels.sort();
    labels.dedup();
    let token = new_token();
    let runner: RunnerRow = store::orgs::create_runner(
        &mut *conn,
        Uuid::new_v4(),
        access.org.id,
        body.name.trim(),
        &body.kind,
        &labels,
        token_hash(&token),
    )
    .await?;
    Ok(Json(CreatedRunner {
        runner: runner.into(),
        token,
    }))
}

#[derive(Debug, Deserialize)]
pub struct PatchRunner {
    #[serde(default)]
    paused: Option<bool>,
    /// Replaces the runner's labels (`push` lets it take the build).
    #[serde(default)]
    labels: Option<Vec<String>>,
}

pub async fn patch_runner(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
    Json(body): Json<PatchRunner>,
) -> AppResult<Json<RunnerView>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let labels = match body.labels {
        Some(labels) => {
            let mut labels: Vec<String> = labels.iter().map(|l| l.trim().to_owned()).collect();
            let bad: Vec<String> = labels
                .iter()
                .filter(|l| !is_label(l))
                .map(|l| format!("label {l:?} is not lowercase kebab-case"))
                .collect();
            if !bad.is_empty() {
                return Err(AppError::invalid("the labels were refused", bad));
            }
            labels.sort();
            labels.dedup();
            Some(labels)
        }
        None => None,
    };
    let runner: Option<RunnerRow> =
        store::orgs::update_runner(&mut *conn, id, access.org.id, body.paused, labels).await?;
    runner
        .map(|r| Json(r.into()))
        .ok_or_else(|| AppError::not_found("no such runner"))
}

/// Give a runner a new token. The old one stops working at once; jobs the runner
/// holds keep their own job tokens and may finish.
pub async fn rotate_runner_token(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
) -> AppResult<Json<CreatedRunner>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let token = new_token();
    let runner: Option<RunnerRow> =
        store::orgs::rotate_runner_token(&mut *conn, id, access.org.id, token_hash(&token)).await?;
    let runner = runner.ok_or_else(|| AppError::not_found("no such runner"))?;
    Ok(Json(CreatedRunner {
        runner: runner.into(),
        token,
    }))
}

/// Remove a runner. Its token stops working, and every job it holds is a lost
/// lease: queued again, or expired after its last attempt, with its job token dead.
pub async fn delete_runner(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id)): Path<(String, Uuid)>,
) -> AppResult<StatusCode> {
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    access.require_staff()?;
    let found: Option<Uuid> = store::orgs::lock_runner(&mut *tx, id, access.org.id).await?;
    if found.is_none() {
        return Err(AppError::not_found("no such runner"));
    }
    let held: Vec<db::JobRow> = store::orgs::jobs_held_by(&mut *tx, id).await?;
    for job in &held {
        engine::lease_lost(&mut tx, job, state.config.max_attempts).await?;
    }
    store::orgs::delete_runner(&mut *tx, id).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A runner label: lowercase letters, digits and inner dashes (`stage-access`).
fn is_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && !label.contains("--")
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, Deserialize)]
pub struct InsightsQuery {
    #[serde(default)]
    days: Option<i64>,
    space_id: Option<Uuid>,
    /// A project's slug.
    project: Option<String>,
}

/// How the org's board is doing (staff): what is open and waits, the weekly flow, how long
/// items take, and what each station passes and costs.
pub async fn insights(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<InsightsQuery>,
) -> AppResult<Json<crate::insights::Insights>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    access.require_staff()?;
    let days = q.days.unwrap_or(30).clamp(1, 365);
    let project = match q.project.as_deref().filter(|s| !s.is_empty()) {
        Some(slug) => Some(
            db::project_by_slug(&mut conn, access.org.id, slug)
                .await?
                .id,
        ),
        None => None,
    };
    Ok(Json(
        crate::insights::compute(&mut conn, &access, days, q.space_id, project).await?,
    ))
}

/// Read the org's repositories from GitHub now (staff), instead of within ten minutes.
pub async fn sync_history(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<serde_json::Value>> {
    let access = {
        let mut conn = state.db.acquire().await?;
        db::access(&mut conn, &user, &key).await?
    };
    access.require_staff()?;
    let synced = crate::integrations::history::sync_org(&state, access.org.id)
        .await
        .map_err(|e| AppError::internal(format!("reading GitHub: {e}")))?;
    if synced.read == 0 && synced.failed.is_empty() && !synced.without_credentials.is_empty() {
        return Err(AppError::conflict(format!(
            "the board cannot read GitHub for this org: connect GitHub in the org's settings \
             (the GitHub App), or set {} as an org secret or on its host",
            crate::integrations::history::TOKEN_ENV
        )));
    }
    let failed: Vec<_> = synced
        .failed
        .iter()
        .map(|(repository, error)| serde_json::json!({ "repository": repository, "error": error }))
        .collect();
    Ok(Json(serde_json::json!({
        "repositories": synced.read,
        "failed": failed,
        "without_credentials": synced.without_credentials,
    })))
}
