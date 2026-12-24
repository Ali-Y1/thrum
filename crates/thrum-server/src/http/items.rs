use crate::store::{self};
use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json as Jsonb;
use thrum_lifecycle::{Effort, State as ItemState, StationKind, WaitFor};
use thrum_protocol::{Artifact, Contract, FileRef};
use uuid::Uuid;

pub use crate::board::actions::visible_item;
use crate::board::actions::{
    actor, file_as, follow_up_as, labels_as, move_as, priority_as, say_as,
};
use crate::board::engine::{self, NewItem};
use crate::board::marks::{self, Priority};
use crate::board::views::{self, ItemSummary, ItemView};
use crate::db::{self, Access, BoardKind, ItemRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::identity::auth::Session;
use crate::{
    AppState, board::epics, board::messages, board::parts, board::thinking, triage::duplicates,
};

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    state: Option<ItemState>,
    /// A space's id, or `internal` for the items in no space. Staff only: a
    /// reporter's or tester's list is their own space's whatever this says.
    space_id: Option<String>,
    /// A project's slug.
    project: Option<String>,
    /// An epic's key: its members. `none`: the items in no epic, epics left out.
    /// Staff only.
    epic: Option<String>,
    /// Only the items carrying every one of these labels, comma-separated. Staff only.
    label: Option<String>,
    /// Only the items at one of these priorities, comma-separated.
    /// Staff only.
    priority: Option<String>,
    /// Only the items of one of these kinds, comma-separated.
    kind: Option<String>,
    /// Words every listed item holds in its key, title or body, in any case.
    q: Option<String>,
    /// `priority` (staff's default), `newest` (everyone else's), `oldest`, `updated` or `key`. `priority` is staff only.
    sort: Option<String>,
}

/// How `?sort=` orders the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Priority,
    Newest,
    Oldest,
    Updated,
    Key,
}

impl Sort {
    fn parse(s: &str) -> Option<Sort> {
        match s {
            "priority" => Some(Sort::Priority),
            "newest" => Some(Sort::Newest),
            "oldest" => Some(Sort::Oldest),
            "updated" => Some(Sort::Updated),
            "key" => Some(Sort::Key),
            _ => None,
        }
    }

    fn order_by(self) -> &'static str {
        match self {
            Sort::Priority => "priority_rank(priority), created_at DESC, number DESC",
            Sort::Newest => "created_at DESC, number DESC",
            Sort::Oldest => "created_at, number",
            Sort::Updated => "updated_at DESC, number DESC",
            Sort::Key => "number",
        }
    }
}

/// The words of a comma-separated query value, trimmed, empty ones dropped.
fn words(v: Option<&str>) -> Vec<String> {
    v.unwrap_or_default()
        .split(',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// `%` `_` and `\` taken literally in an `ILIKE` pattern.
fn like_escaped(word: &str) -> String {
    let mut out = String::with_capacity(word.len() + 2);
    out.push('%');
    for c in word.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// The list's filters and order, every refused value reported at once.
struct Finding {
    /// Staff's `space_id`: `None` every space, `Some(None)` internal, `Some(Some(id))` one space.
    space: Option<Option<Uuid>>,
    labels: Vec<String>,
    priorities: Vec<String>,
    kinds: Vec<String>,
    patterns: Vec<String>,
    sort: Sort,
}

fn finding(q: &ListQuery, staff: bool) -> AppResult<Finding> {
    let mut bad = Vec::new();
    let space = match q
        .space_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        _ if !staff => None,
        None => None,
        Some(s) if s.eq_ignore_ascii_case("internal") => Some(None),
        Some(s) => match Uuid::parse_str(s) {
            Ok(id) => Some(Some(id)),
            Err(_) => {
                bad.push(format!("space_id {s:?} is not a space id or internal"));
                None
            }
        },
    };
    let labels = words(q.label.as_deref());
    let priorities = words(q.priority.as_deref());
    for p in &priorities {
        if Priority::parse(p).is_none() {
            bad.push(format!("priority {p:?} is not urgent, high, normal or low"));
        }
    }
    let kinds = words(q.kind.as_deref());
    for k in &kinds {
        if !matches!(k.as_str(), "bug" | "feature" | "task" | "epic") {
            bad.push(format!("kind {k:?} is not bug, feature, task or epic"));
        }
    }
    let sort = match q.sort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None if staff => Sort::Priority,
        None => Sort::Newest,
        Some(s) => Sort::parse(&s.to_lowercase()).unwrap_or_else(|| {
            bad.push(format!(
                "sort {s:?} is not priority, newest, oldest, updated or key"
            ));
            Sort::Newest
        }),
    };
    let patterns: Vec<String> =
        q.q.as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .map(like_escaped)
            .collect();
    if patterns.len() > 10 {
        bad.push("q has more than 10 words".to_owned());
    }
    if !bad.is_empty() {
        return Err(AppError::invalid("the list query was refused", bad));
    }
    // Priority and labels are staff's working marks: nobody else filters or orders by them.
    if !staff && (!labels.is_empty() || !priorities.is_empty() || sort == Sort::Priority) {
        return Err(AppError::forbidden(
            "only staff list items by priority or label",
        ));
    }
    Ok(Finding {
        space,
        labels,
        priorities,
        kinds,
        patterns,
        sort,
    })
}

/// What `?epic=` asks for.
enum EpicFilter {
    Members(Uuid),
    InNone,
}

pub async fn list(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<Vec<ItemSummary>>> {
    let mut conn = state.db.acquire().await?;
    let access = db::access(&mut conn, &user, &key).await?;
    let find = finding(&q, access.is_staff())?;
    // Staff choose a space, internal items or every one; others see their own.
    let (space, internal) = match (access.is_staff(), find.space) {
        (false, _) => (access.space_id, false),
        (true, None) => (None, false),
        (true, Some(None)) => (None, true),
        (true, Some(Some(id))) => (Some(id), false),
    };
    let project = match q.project.as_deref().filter(|s| !s.is_empty()) {
        Some(slug) => Some(
            db::project_by_slug(&mut conn, access.org.id, slug)
                .await?
                .id,
        ),
        None => None,
    };
    let epic = match q.epic.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        None => None,
        Some(_) if !access.is_staff() => {
            return Err(AppError::forbidden("only staff list items by epic"));
        }
        Some(e) if e.eq_ignore_ascii_case("none") => Some(EpicFilter::InNone),
        Some(e) => {
            let row = db::item_by_key(&mut conn, e, false)
                .await?
                .filter(|i| access.can_see(i))
                .ok_or_else(|| AppError::not_found(format!("item {e} not found")))?;
            if !row.is_epic() {
                return Err(AppError::invalid(format!("{e} is not an epic"), Vec::new()));
            }
            Some(EpicFilter::Members(row.id))
        }
    };
    // A reporter's or tester's space is never empty, so internal items (no space) never
    // reach them, internal epics included; their space's epics do. Parts are rows of their item, for staff too. An epic has no
    // column, so a `state` leaves epics out.
    let find = finding(&q, access.is_staff())?;
    // Every word of `q` is in the key, the title or the body.
    let rows: Vec<ItemRow> = store::items::list_items(
        &mut *conn,
        access.org.id,
        space,
        q.state.map(ItemState::as_str),
        project,
        match epic {
            Some(EpicFilter::Members(id)) => Some(id),
            _ => None,
        },
        matches!(epic, Some(EpicFilter::InNone)),
        &find.labels,
        &find.priorities,
        &find.kinds,
        &find.patterns,
        internal,
        find.sort.order_by(),
    )
    .await?;
    let mut out = Vec::new();
    for item in &rows {
        out.push(views::summary(&mut conn, &access, item).await?);
    }
    Ok(Json(out))
}

/// The longest text a search takes, in characters.
pub const SEARCH_MAX_CHARS: usize = 2_000;
/// The most items a search answers, and how many when `limit` is left out.
pub const SEARCH_MAX_LIMIT: i64 = 20;
pub const SEARCH_DEFAULT_LIMIT: i64 = 10;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
    limit: Option<i64>,
}

/// One item a search found: as the item list shows it to the caller, and how near its meaning
/// is (`None`: found by an identifier it names, or by words).
#[derive(Debug, serde::Serialize)]
pub struct Found {
    item: ItemSummary,
    similarity: Option<f64>,
}

/// `GET /orgs/{key}/search?q=&limit=`: the items the caller may see most like a text, ranked as
/// a station's own search: those naming one of its identifiers first, then by
/// meaning at or above the org's floor, else by words. A chat token reads as its
/// owner, so a chat finds what its owner would.
pub async fn search(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(query): Query<SearchQuery>,
) -> AppResult<Json<Vec<Found>>> {
    let text = query.q.trim().to_owned();
    let mut bad = Vec::new();
    let chars = text.chars().count();
    if chars == 0 {
        bad.push("q is empty".to_owned());
    } else if chars > SEARCH_MAX_CHARS {
        bad.push(format!(
            "q has {chars} characters, more than {SEARCH_MAX_CHARS}"
        ));
    }
    let limit = query.limit.unwrap_or(SEARCH_DEFAULT_LIMIT);
    if !(1..=SEARCH_MAX_LIMIT).contains(&limit) {
        bad.push(format!(
            "limit {limit} is not between 1 and {SEARCH_MAX_LIMIT}"
        ));
    }
    let access = {
        let mut conn = state.db.acquire().await?;
        db::access(&mut conn, &user, &key).await?
    };
    if !bad.is_empty() {
        return Err(AppError::invalid("the search was refused", bad));
    }
    // The text embedded with no connection held; words when embeddings are off or fail.
    let vector = crate::triage::embeddings::query_vector(&state, access.org.id, &text).await;
    let mut conn = state.db.acquire().await?;
    // The question's floor and word matching are the org's (its chat file's `search`).
    let settings = crate::chat::file(&mut conn, access.org.id)
        .await?
        .map(|f| f.search)
        .unwrap_or_default();
    let found = crate::triage::related::search_visible(
        &mut conn,
        &access,
        &text,
        vector.as_ref().map(|(m, v)| (m.as_str(), v.as_slice())),
        settings.min_similarity,
        settings.every_word,
        limit,
    )
    .await?;
    let mut out = Vec::new();
    for (id, similarity) in found {
        let item = db::item_by_id(&mut conn, id, false).await?;
        // The query is scoped already; the rule every read follows checks it once more.
        if access.can_see(&item) {
            out.push(Found {
                item: views::summary(&mut conn, &access, &item).await?,
                similarity,
            });
        }
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize)]
pub struct NewItemBody {
    title: String,
    #[serde(default)]
    body: String,
    /// `epic` for an epic: staff only, a title, a body, a project and optionally a
    /// space.
    kind: BoardKind,
    /// A project's slug; optional when the org has exactly one.
    project: Option<String>,
    /// Staff only; none files an internal item.
    space_id: Option<Uuid>,
    /// `space_id`'s old name: refused, never ignored, so an item an older app
    /// files for a space does not become internal by mistake.
    #[serde(default)]
    client_id: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    context: BTreeMap<String, String>,
    /// Screenshots uploaded to the org first (`POST /orgs/{key}/files`).
    #[serde(default)]
    files: Vec<FileRef>,
    /// Staff only; `normal` when left out.
    #[serde(default)]
    priority: Option<Priority>,
    /// Staff only.
    #[serde(default)]
    labels: Vec<String>,
    /// Staff only: file it driven from the filer's own session, so no runner takes
    /// its first job between filing and their claim. Not for an epic.
    #[serde(default)]
    drive: bool,
}

pub async fn create(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<NewItemBody>,
) -> AppResult<Json<ItemView>> {
    if body.client_id.is_some() {
        return Err(AppError::invalid(
            "`client_id` is now `space_id`",
            Vec::new(),
        ));
    }
    let mut tx = state.db.begin().await?;
    let access = db::access(&mut tx, &user, &key).await?;
    if !access.is_staff() && (body.priority.is_some() || !body.labels.is_empty()) {
        return Err(AppError::forbidden("only staff set a priority or labels"));
    }
    if body.drive {
        access.require_staff()?;
    }
    let Some(kind) = body.kind.job_kind() else {
        // An epic: staff's, internal or a space's, with no conversation.
        access.require_staff()?;
        let mut problems = Vec::new();
        if !body.files.is_empty() {
            problems.push("an epic has no conversation: it takes no files".to_owned());
        }
        if !body.context.is_empty() {
            problems.push("an epic takes no context".to_owned());
        }
        if body.drive {
            problems.push("an epic runs no stations: drive its members".to_owned());
        }
        if !problems.is_empty() {
            return Err(AppError::invalid(
                "an epic takes a title, a body, a project and optionally a space_id",
                problems,
            ));
        }
        let space_id = match body.space_id {
            Some(id) => Some(db::space_in_org(&mut tx, access.org.id, id).await?.id),
            None => None,
        };
        let project =
            db::project_for_filing(&mut tx, access.org.id, body.project.as_deref()).await?;
        let epic = epics::file(
            &mut tx,
            &access.org,
            &project,
            space_id,
            Some(user.id),
            actor(&access),
            &body.title,
            &body.body,
        )
        .await?;
        let epic = marked(&mut tx, &access, epic, body.priority, &body.labels).await?;
        let view = views::detail(&mut tx, &access, &epic).await?;
        tx.commit().await?;
        return Ok(Json(view));
    };
    let item = file_as(
        &mut tx,
        &access,
        body.space_id,
        body.project.as_deref(),
        NewItem {
            title: body.title,
            body: body.body,
            kind,
            context: body.context,
            files: body.files,
            follows_up: None,
        },
    )
    .await?;
    let item = marked(&mut tx, &access, item, body.priority, &body.labels).await?;
    // In the filing's transaction: no runner sees its triage before the drive holds it.
    if body.drive {
        crate::drive::start(&mut tx, &item, actor(&access)).await?;
    }
    let view = views::detail(&mut tx, &access, &item).await?;
    tx.commit().await?;
    // Sorted and embedded once stored, never in the way of filing.
    crate::triage::sort::spawn(&state, item.id);
    crate::triage::embeddings::spawn(&state, item.id);
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowUpBody {
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    context: BTreeMap<String, String>,
    /// Screenshots uploaded to the org first (`POST /orgs/{key}/files`).
    #[serde(default)]
    files: Vec<FileRef>,
}

/// Report a problem with a shipped or released item: a new bug that follows it up,
/// in its project and space, filed by anyone who sees it and may file.
pub async fn follow_up(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<FollowUpBody>,
) -> AppResult<Json<ItemView>> {
    let mut tx = state.db.begin().await?;
    let (access, origin) = visible_item(&mut tx, &user, &key, true).await?;
    let item = follow_up_as(
        &mut tx,
        &access,
        &origin,
        body.title,
        body.body,
        body.context,
        body.files,
    )
    .await?;
    let view = views::detail(&mut tx, &access, &item).await?;
    tx.commit().await?;
    crate::triage::sort::spawn(&state, item.id);
    crate::triage::embeddings::spawn(&state, item.id);
    Ok(Json(view))
}

/// A new item with the priority and labels staff filed it with, as their own events.
async fn marked(
    conn: &mut PgConnection,
    access: &Access,
    item: ItemRow,
    priority: Option<Priority>,
    labels: &[String],
) -> AppResult<ItemRow> {
    if priority.is_none() && labels.is_empty() {
        return Ok(item);
    }
    if let Some(p) = priority {
        marks::set_priority(conn, &item, p, None, actor(access)).await?;
    }
    let item = db::item_by_id(conn, item.id, false).await?;
    marks::change_labels(conn, &item, labels, &[], actor(access)).await?;
    db::item_by_id(conn, item.id, false).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriorityBody {
    priority: Priority,
    #[serde(default)]
    reason: Option<String>,
}

/// Staff set how soon an item is worked on; a part runs at its parent's.
pub async fn put_priority(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<PriorityBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        priority_as(conn, access, item, body.priority, body.reason.as_deref()).await
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateBody {
    /// The original's key.
    of: String,
}

/// Staff rule an item a duplicate of another: closed as won't do when the original
/// is open or was closed as won't do, a possible regression when it was closed as done.
pub async fn put_duplicate_of(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<DuplicateBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        duplicates::mark(conn, &access.org, item, &body.of, actor(access)).await
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelsBody {
    #[serde(default)]
    add: Vec<String>,
    #[serde(default)]
    remove: Vec<String>,
}

/// Staff add and remove an item's labels in one change.
pub async fn post_labels(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<LabelsBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        labels_as(conn, access, item, &body.add, &body.remove).await
    })
    .await
}

pub async fn get(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ItemView>> {
    let mut conn = state.db.acquire().await?;
    let (access, item) = visible_item(&mut conn, &user, &key, false).await?;
    Ok(Json(views::detail(&mut conn, &access, &item).await?))
}

/// Run `change` on the locked item, then return its fresh view.
pub(crate) async fn mutate<F>(
    state: &AppState,
    user: &UserRow,
    key: &str,
    change: F,
) -> AppResult<Json<ItemView>>
where
    F: AsyncFnOnce(&mut PgConnection, &Access, &ItemRow) -> AppResult<()>,
{
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, user, key, true).await?;
    change(&mut tx, &access, &item).await?;
    let fresh = db::item_by_id(&mut tx, item.id, false).await?;
    let view = views::detail(&mut tx, &access, &fresh).await?;
    tx.commit().await?;
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
pub struct MoveBody {
    /// A column; for an epic `close` or `open`.
    to: String,
    #[serde(default)]
    reason: Option<String>,
}

pub async fn move_item(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<MoveBody>,
) -> AppResult<Json<ItemView>> {
    let reads = read_built_elsewhere(&state, &user, &key, &body).await?;
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    let moved = move_read(
        &mut tx,
        &access,
        &item,
        &body.to,
        body.reason.as_deref(),
        &reads,
    )
    .await?;
    // The driver moving it (an approval included) is at work on it.
    crate::drive::renew(&mut tx, item.id, user.id).await?;
    let fresh = db::item_by_id(&mut tx, item.id, false).await?;
    let view = views::detail(&mut tx, &access, &fresh).await?;
    tx.commit().await?;
    // GitHub is called after the commit and off the answer; what it says
    // is on the timeline of the item or part that links each pull request.
    let org_id = item.org_id;
    for (item_id, urls) in moved.mark_ready {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) =
                crate::integrations::forge::mark_ready(&state, org_id, item_id, &urls).await
            {
                tracing::warn!(
                    %item_id, error = %e.message,
                    "marking pull requests built elsewhere ready failed"
                );
            }
        });
    }
    Ok(Json(view))
}

/// Work built elsewhere moving into Review: the pull requests its reason names, as
/// GitHub has them, read before the move's transaction so GitHub never holds one. Nothing for
/// any other move, or one the caller may not make.
async fn read_built_elsewhere(
    state: &AppState,
    user: &UserRow,
    key: &str,
    body: &MoveBody,
) -> AppResult<crate::integrations::forge::PullReads> {
    let reason = body.reason.as_deref().map(str::trim).unwrap_or("");
    if body.to.trim() != ItemState::Review.as_str() || reason.is_empty() {
        return Ok(Default::default());
    }
    let mut conn = state.db.acquire().await?;
    let (access, item) = visible_item(&mut conn, user, key, false).await?;
    let from = item.column()?;
    if item.is_epic() || !engine::is_built_elsewhere(from, ItemState::Review, actor(&access)) {
        return Ok(Default::default());
    }
    if access
        .org
        .workflow
        .plan_move(from, ItemState::Review, actor(&access).kind)
        .is_err()
    {
        return Ok(Default::default());
    }
    let urls = engine::pulls_named_for(&mut conn, &item, reason).await?;
    drop(conn);
    Ok(crate::integrations::forge::read_pulls(state, item.org_id, &urls).await)
}

/// [`move_as`] for the moves endpoint, with what the board read on GitHub.
async fn move_read(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
    to: &str,
    reason: Option<&str>,
    reads: &crate::integrations::forge::PullReads,
) -> AppResult<engine::Moved> {
    let target: Option<ItemState> =
        serde_json::from_value(serde_json::Value::String(to.trim().to_owned())).ok();
    match target {
        Some(target) if !item.is_epic() => {
            engine::request_move_read(
                conn,
                &access.org,
                item,
                target,
                actor(access),
                reason,
                reads,
            )
            .await
        }
        _ => move_as(conn, access, item, to, reason)
            .await
            .map(|()| engine::Moved::default()),
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpicBody {
    /// The epic's key.
    epic: String,
    /// Moves the item out of the epic it is in, with this reason.
    #[serde(default)]
    reason: Option<String>,
}

/// Staff put an item in an epic, or move it from another with a reason.
pub async fn put_epic(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<EpicBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        let epic = epic_named(conn, &user, access, &body.epic).await?;
        epics::join(conn, item, &epic, body.reason.as_deref(), actor(access)).await
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpaceBody {
    /// The space's id, as everywhere in the API; `null` makes the item internal. Required.
    #[serde(default, deserialize_with = "present")]
    space_id: Option<Option<Uuid>>,
    #[serde(default)]
    reason: Option<String>,
}

/// Staff set or clear an item's space, an epic's included; its parts move with it.
pub async fn put_space(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<SpaceBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        let Some(to) = body.space_id else {
            return Err(AppError::invalid(
                "name the space: `space_id`, or null to make the item internal",
                Vec::new(),
            ));
        };
        engine::set_space(
            conn,
            &access.org,
            item,
            to,
            body.reason.as_deref(),
            actor(access),
        )
        .await
    })
    .await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaveBody {
    reason: String,
}

/// Staff take an item out of its epic, with the reason.
pub async fn delete_epic(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<LeaveBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        epics::leave(conn, item, &body.reason, actor(access)).await
    })
    .await
}

/// The item `key` names as an epic: in the caller's org, or in another org the caller is staff
/// of (the membership rules then refuse it as another org's). One they may not see is "no
/// item", never revealed.
async fn epic_named(
    conn: &mut PgConnection,
    user: &UserRow,
    access: &Access,
    key: &str,
) -> AppResult<ItemRow> {
    let key = key.trim();
    let missing = || AppError::invalid(format!("no item {key} in this org"), Vec::new());
    let item = db::item_by_key(conn, key, false)
        .await?
        .ok_or_else(missing)?;
    if access.can_see(&item) {
        return Ok(item);
    }
    let org_key: String = store::items::org_key(&mut *conn, item.org_id).await?;
    match db::access(conn, user, &org_key).await {
        Ok(theirs) if theirs.is_staff() && theirs.can_see(&item) => Ok(item),
        _ => Err(missing()),
    }
}

#[derive(Debug, Deserialize)]
pub struct SkipBody {
    station: StationKind,
    reason: String,
}

/// Staff skip a station that held the item, with the reason: the column's next one starts.
pub async fn skip(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<SkipBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        engine::skip(
            conn,
            &access.org,
            item,
            body.station,
            &body.reason,
            actor(access),
        )
        .await
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct MessageBody {
    #[serde(default)]
    body: String,
    #[serde(default)]
    files: Vec<FileRef>,
}

pub async fn post_message(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<MessageBody>,
) -> AppResult<Json<thrum_protocol::Message>> {
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    let message = say_as(&mut tx, &access, item, &body.body, &body.files).await?;
    tx.commit().await?;
    Ok(Json(message))
}

#[derive(Debug, Deserialize)]
pub struct MessagesQuery {
    #[serde(default)]
    after: i64,
    #[serde(default)]
    wait: Option<u64>,
}

/// The items like this one, as a station of this item gets them: its own space
/// only, by the org's tuned setting, each with its similarity. Staff only: people
/// no longer see related items, it is how staff check what a station was given.
pub async fn related(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<Vec<crate::triage::related::Similar>>> {
    let mut conn = state.db.acquire().await?;
    let (access, item) = visible_item(&mut conn, &user, &key, false).await?;
    access.require_staff()?;
    let floor = crate::triage::embeddings::min_similarity(&state.config);
    Ok(Json(
        crate::triage::related::similar(&mut conn, &item, floor).await?,
    ))
}

/// The conversation after message `after`. With `wait`, the answer waits (at most 30 s) until
/// something about the item changes; `changed` then says the item itself should be read again.
pub async fn messages(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Query(q): Query<MessagesQuery>,
) -> AppResult<Json<serde_json::Value>> {
    let item_id = {
        let mut conn = state.db.acquire().await?;
        parts::conversation_of(&visible_item(&mut conn, &user, &key, false).await?.1)
    };
    let (found, changed) = messages::wait_after(&state, item_id, q.after, q.wait).await?;
    let mut conn = state.db.acquire().await?;
    let item = db::item_by_id(&mut conn, item_id, false).await?;
    let idle =
        db::triage_idle_seconds(&mut conn, item.org_id, state.config.chat_idle_seconds).await?;
    let assistant = messages::assistant(&mut conn, &item, idle).await?;
    Ok(Json(json!({
        "messages": found,
        "assistant": assistant,
        "changed": changed,
        "updated_at": item.updated_at,
    })))
}

#[derive(Debug, Deserialize)]
pub struct ClaimBody {
    station: StationKind,
    /// The session reads the feature map's screens inside screens, their actions and its
    /// flows; without it the job's map is flat, as the first version carried it.
    #[serde(default)]
    flows: bool,
    /// The session reads the job's features and reports what verify proved.
    #[serde(default)]
    features: bool,
    /// The station may run in a fresh session on the person's machine: the
    /// connections granted to it come with the claim.
    #[serde(default)]
    connections: bool,
}

/// Staff take a station's job into their own Claude Code session (the thrum plugin): the
/// job and its token, as a runner gets them, held for hours instead of minutes.
pub async fn claim(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<ClaimBody>,
) -> AppResult<Json<serde_json::Value>> {
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    access.require_staff()?;
    let (job, token) = engine::claim(
        &mut tx,
        &access.org,
        &item,
        body.station,
        actor(&access),
        state.config.chat_idle_seconds,
        crate::triage::embeddings::min_similarity(&state.config),
        engine::Reads {
            flows: body.flows,
            features: body.features,
        },
    )
    .await?;
    // Only the secrets staff let sessions have.
    let env = crate::vault::deliver(
        &mut tx,
        crate::vault::Keys::of(&state.config),
        job.id,
        engine::Holder::Person(user.id),
    )
    .await?;
    let connections = if body.connections {
        crate::automation::connections::deliver(
            &mut tx,
            crate::vault::Keys::of(&state.config),
            access.org.id,
            Some(item.project_id),
            crate::automation::connections::Target::Station(body.station),
            crate::automation::connections::Receiver::Session(user.id),
            true,
        )
        .await?
    } else {
        crate::automation::connections::Delivery::default()
    };
    tx.commit().await?;
    Ok(Json(json!({
        "job": job,
        "job_token": token,
        "lease_seconds": engine::CLAIM_SECONDS,
        "env": env,
        "connections": connections,
        "connections_withheld": connections.withheld,
    })))
}

/// `POST /items/{key}/drive`: staff drive the item from their own session. No
/// runner takes its jobs, nor its parts', while it holds; driving it again renews it.
pub async fn drive(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ItemView>> {
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    access.require_staff()?;
    crate::drive::start(&mut tx, &item, actor(&access)).await?;
    let view = views::detail(&mut tx, &access, &item).await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// `DELETE /items/{key}/drive`: staff hand a driven item back to the runners.
pub async fn release_drive(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
) -> AppResult<Json<ItemView>> {
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    access.require_staff()?;
    crate::drive::release(&mut tx, &item, actor(&access)).await?;
    let view = views::detail(&mut tx, &access, &item).await?;
    tx.commit().await?;
    Ok(Json(view))
}

#[derive(Debug, Deserialize)]
pub struct RerunBody {
    station: StationKind,
    #[serde(default)]
    feedback: Option<String>,
}

/// *Send back*: staff run a station again where the item stands, with their comment.
pub async fn rerun(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<RerunBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        engine::rerun(
            conn,
            &access.org,
            item,
            body.station,
            body.feedback.as_deref(),
            actor(access),
        )
        .await
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct SplitBody {
    parts: Vec<parts::NewPart>,
}

/// Staff split an item into parts by hand, or add parts to one already split.
pub async fn split(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<SplitBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        parts::split_by_hand(conn, &access.org, item, &body.parts, actor(access)).await?;
        Ok(())
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct BlockBody {
    blocker: String,
    until: WaitFor,
}

/// Staff make an item wait for another: its build starts once the blocker gets to `until`,
/// or, for a `stack` between parts, once the blocker's build passed. A link that
/// is there already takes the new kind.
pub async fn block(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<BlockBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        let blocker = other_item(conn, access, &body.blocker).await?;
        parts::block(
            conn,
            &access.org,
            item,
            &blocker,
            body.until,
            actor(access),
            None,
        )
        .await
    })
    .await
}

#[derive(Debug, Deserialize)]
pub struct UnblockBody {
    blocker: String,
    reason: String,
}

/// Staff drop a link with the reason it no longer holds; the build may start.
pub async fn unblock(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<UnblockBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        let blocker = other_item(conn, access, &body.blocker).await?;
        parts::unblock(
            conn,
            &access.org,
            item,
            &blocker,
            &body.reason,
            actor(access),
        )
        .await
    })
    .await
}

/// Another item of the same org, named in a request body.
async fn other_item(conn: &mut PgConnection, access: &Access, key: &str) -> AppResult<ItemRow> {
    let key = key.trim();
    db::item_by_key(conn, key, false)
        .await?
        .filter(|i| access.can_see(i))
        .ok_or_else(|| AppError::invalid(format!("no item {key} in this org"), Vec::new()))
}

/// A field that is absent (`None`), `null` (`Some(None)`) or a value.
pub(crate) fn present<'de, T, D>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThinkingBody {
    station: StationKind,
    /// Absent: left as it is; `null`: cleared.
    #[serde(default, deserialize_with = "present")]
    model: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    effort: Option<Option<Effort>>,
}

/// Staff choose the model and effort a station runs with on the item, uncapped.
pub async fn put_thinking(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<ThinkingBody>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        thinking::set_by_staff(
            conn,
            &access.org,
            item,
            body.station,
            body.model,
            body.effort,
            actor(access),
        )
        .await
    })
    .await
}

pub async fn put_contract(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(contract): Json<Contract>,
) -> AppResult<Json<ItemView>> {
    mutate(&state, &user, &key, async |conn, access, item| {
        access.require_staff()?;
        if item.is_epic() {
            return Err(AppError::invalid(
                format!(
                    "{} is an epic: its body is its goal; contracts are its members'",
                    item.key
                ),
                Vec::new(),
            ));
        }
        store::items::set_contract(&mut *conn, item.id, Jsonb(&contract)).await?;
        engine::event(conn, item.id, "contract", actor(access), json!({})).await
    })
    .await
}

/// The artifact `id` when the caller may see its item. A reporter or tester reads it without
/// its decisions: those are staff's.
async fn visible_artifact(
    conn: &mut PgConnection,
    user: &UserRow,
    id: Uuid,
) -> AppResult<Artifact> {
    let missing = || AppError::not_found("artifact not found");
    let row: Option<(String, Jsonb<Artifact>)> =
        store::items::artifact_with_item(&mut *conn, id).await?;
    let (key, Jsonb(mut artifact)) = row.ok_or_else(missing)?;
    let (access, _) = visible_item(conn, user, &key, false)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        // A sort is staff's, like the marks it sets.
        if artifact.station.kind == thrum_lifecycle::StationKind::Sort {
            return Err(missing());
        }
        artifact.decisions.clear();
    }
    Ok(artifact)
}

pub async fn artifact(
    State(state): State<AppState>,
    Session(user): Session,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Artifact>> {
    let mut conn = state.db.acquire().await?;
    Ok(Json(visible_artifact(&mut conn, &user, id).await?))
}

/// A file of the conversation: inline when it is a picture, a download otherwise.
pub async fn message_file(
    State(state): State<AppState>,
    Session(user): Session,
    Path((key, id, n)): Path<(String, i64, usize)>,
) -> AppResult<Response> {
    let mut conn = state.db.acquire().await?;
    let (_, item) = visible_item(&mut conn, &user, &key, false).await?;
    let file = messages::file_of(&mut conn, parts::conversation_of(&item), id, n).await?;
    serve(&state, &file).await
}

/// A stored file with headers that keep the browser from running it.
pub async fn serve(state: &AppState, file: &FileRef) -> AppResult<Response> {
    let bytes = state
        .files
        .get(&file.sha256)
        .await
        .map_err(AppError::internal)?;
    let picture = matches!(
        file.media_type.as_str(),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    );
    let disposition = if picture { "inline" } else { "attachment" };
    Ok((
        [
            (header::CONTENT_TYPE, file.media_type.clone()),
            (
                header::CONTENT_DISPOSITION,
                format!(
                    "{disposition}; filename=\"{}\"",
                    file.name.replace(['"', '\\'], "")
                ),
            ),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
            (header::CONTENT_SECURITY_POLICY, "sandbox".to_owned()),
        ],
        bytes,
    )
        .into_response())
}

pub async fn artifact_file(
    State(state): State<AppState>,
    Session(user): Session,
    Path((id, name)): Path<(Uuid, String)>,
) -> AppResult<Response> {
    let mut conn = state.db.acquire().await?;
    let artifact = visible_artifact(&mut conn, &user, id).await?;
    let file = artifact
        .files
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(|| AppError::not_found("no such file on the artifact"))?;
    serve(&state, file).await
}

#[derive(Debug, Deserialize)]
pub struct PatchItem {
    /// The project to move the item (with its parts) to, by slug.
    project: String,
}

/// Move an item, with its parts, to another project of its org.
pub async fn patch(
    State(state): State<AppState>,
    Session(user): Session,
    Path(key): Path<String>,
    Json(body): Json<PatchItem>,
) -> AppResult<Json<ItemView>> {
    let mut tx = state.db.begin().await?;
    let (access, item) = visible_item(&mut tx, &user, &key, true).await?;
    access.require_staff()?;
    if item.is_part() {
        return Err(AppError::invalid(
            format!("{} is a part: it moves with its parent", item.key),
            Vec::new(),
        ));
    }
    let target = db::project_by_slug(&mut tx, access.org.id, body.project.trim()).await?;
    if target.id == item.project_id {
        let view = views::detail(&mut tx, &access, &item).await?;
        tx.commit().await?;
        return Ok(Json(view));
    }
    // An epic's members are its project's (ruling 1).
    if item.is_epic() && !epics::members_of(&mut tx, item.id).await?.is_empty() {
        return Err(AppError::conflict(format!(
            "{} has members: an epic moves to another project only when it has none",
            item.key
        )));
    }
    let parts = parts::parts_of(&mut tx, item.id).await?;
    let ids: Vec<Uuid> = std::iter::once(item.id)
        .chain(parts.iter().map(|p| p.id))
        .collect();
    let open: i64 = store::items::open_jobs(&mut *tx, &ids).await?;
    if open > 0 {
        return Err(AppError::conflict(
            "a station is queued or running on it or a part: let it finish, or wait",
        ));
    }
    let repositories: Vec<String> = store::items::repository_names(&mut *tx, target.id).await?;
    let stranded: Vec<String> = parts
        .iter()
        .filter_map(|p| p.part.as_ref().map(|r| (p, r.0.repository.clone())))
        .filter(|(_, repo)| !repositories.contains(repo))
        .map(|(p, repo)| {
            format!(
                "part {}: {repo:?} is not one of {}'s repositories",
                p.key, target.slug
            )
        })
        .collect();
    if !stranded.is_empty() {
        return Err(AppError::invalid("the item cannot move", stranded));
    }
    let from = db::project_by_id(&mut tx, item.project_id).await?;
    store::items::move_to_project(&mut *tx, &ids, target.id).await?;
    engine::event(
        &mut tx,
        item.id,
        "project",
        actor(&access),
        json!({ "from": from.slug, "to": target.slug }),
    )
    .await?;
    // A member moved away leaves its epic, on both timelines.
    epics::left_with_project(&mut tx, &item, &target.slug, actor(&access)).await?;
    let item = db::item_by_id(&mut tx, item.id, false).await?;
    let view = views::detail(&mut tx, &access, &item).await?;
    tx.commit().await?;
    Ok(Json(view))
}
