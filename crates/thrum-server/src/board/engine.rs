//! The board's rules in motion: filing, moving, the stations each column runs in order, jobs,
//! artifacts and forge events. Every function takes the connection of an open
//! transaction and leaves it consistent.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use chrono::{Duration, Utc};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{
    ActorKind, MoveError, Outcome, Standing, State, StationKind, StationStep, Verdict, Workflow,
};
use thrum_protocol::{
    Artifact, Contract, Conversation, ItemKey, ItemKind, ItemSnapshot, Job, JobSchema, Link,
    LinkKind, Message, Repository, Scope, StationSpec, section_text,
};
use uuid::Uuid;

use crate::db::{self, ItemRow, JobRow, OrgRow, from_text, text_of};
use crate::error::{AppError, AppResult};
use crate::integrations::forge::PullReads;
use crate::{
    automation::auto_fix, board::decisions, board::epics, board::follow_ups, board::lessons,
    board::messages, board::parts, board::stations, board::thinking, triage::duplicates,
    triage::related, triage::sort,
};

/// Who acts. People carry their user id; agents and the forge do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    pub user_id: Option<Uuid>,
}

impl Actor {
    pub fn person(kind: ActorKind, user_id: Uuid) -> Actor {
        Actor {
            kind,
            user_id: Some(user_id),
        }
    }

    pub fn agent() -> Actor {
        Actor {
            kind: ActorKind::Agent,
            user_id: None,
        }
    }

    pub fn forge() -> Actor {
        Actor {
            kind: ActorKind::Forge,
            user_id: None,
        }
    }
}

/// Where `item` stands: its column, and how it ended once closed.
pub fn standing(item: &ItemRow) -> AppResult<Standing> {
    Ok(Standing {
        state: item.column()?,
        outcome: item.outcome.as_deref().map(from_text).transpose()?,
    })
}

// ---------------------------------------------------------------------------------------
// Timeline

pub async fn event(
    conn: &mut PgConnection,
    item_id: Uuid,
    kind: &str,
    actor: Actor,
    data: Value,
) -> AppResult<()> {
    record(
        conn,
        item_id,
        kind,
        actor.kind.as_str(),
        actor.user_id,
        data,
    )
    .await
}

/// An event the board itself causes: a job queued, a lease lost, a cap reached.
pub async fn system_event(
    conn: &mut PgConnection,
    item_id: Uuid,
    kind: &str,
    data: Value,
) -> AppResult<()> {
    record(conn, item_id, kind, "system", None, data).await
}

async fn record(
    conn: &mut PgConnection,
    item_id: Uuid,
    kind: &str,
    actor_kind: &str,
    user_id: Option<Uuid>,
    data: Value,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO events (item_id, kind, actor_kind, actor_user_id, data) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(item_id)
    .bind(kind)
    .bind(actor_kind)
    .bind(user_id)
    .bind(data)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE items SET updated_at = now() WHERE id = $1")
        .bind(item_id)
        .execute(conn)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Filing

pub struct NewItem {
    pub title: String,
    pub body: String,
    pub kind: ItemKind,
    pub context: BTreeMap<String, String>,
    /// Screenshots filed with the report: they open the conversation, before any station
    /// reads it.
    pub files: Vec<thrum_protocol::FileRef>,
    /// The shipped item it follows up, checked by `follow_ups::file`.
    pub follows_up: Option<Uuid>,
}

/// File an item into Plan; the column's first station (the chat) starts. `space_id` is
/// `None` for an internal item.
pub async fn file_item(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &db::ProjectRow,
    space_id: Option<Uuid>,
    reporter_id: Option<Uuid>,
    actor: Actor,
    new: NewItem,
) -> AppResult<ItemRow> {
    org.workflow.may_file(actor.kind)?;
    if new.title.trim().is_empty() {
        return Err(AppError::invalid("an item needs a title", Vec::new()));
    }
    let number = next_number(conn, org).await?;
    let id = Uuid::new_v4();
    let key = format!("{}-{number}", org.key);
    let column = Workflow::FIRST;
    sqlx::query(
        "INSERT INTO items (id, org_id, number, key, project_id, space_id, reporter_id, kind, title, body, state, context, follows_up_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(id)
    .bind(org.id)
    .bind(number)
    .bind(&key)
    .bind(project.id)
    .bind(space_id)
    .bind(reporter_id)
    .bind(text_of(new.kind))
    .bind(new.title.trim())
    .bind(&new.body)
    .bind(column.as_str())
    .bind(Json(&new.context))
    .bind(new.follows_up)
    .execute(&mut *conn)
    .await?;
    event(conn, id, "filed", actor, json!({ "state": column })).await?;
    // A follow-up's conversation opens with what it follows up, before its first station.
    let opening = match new.follows_up {
        Some(origin) => {
            let item = db::item_by_id(conn, id, false).await?;
            follow_ups::linked(conn, &item, origin, actor).await?
        }
        None => String::new(),
    };
    if !opening.is_empty() || !new.files.is_empty() {
        messages::post(conn, id, actor, None, &opening, &new.files).await?;
    }
    start_column(conn, org, id, None).await?;
    db::item_by_id(conn, id, false).await
}

/// The org's next item number, taken: items and epics share one sequence (`AC-25`).
pub(crate) async fn next_number(conn: &mut PgConnection, org: &OrgRow) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "UPDATE orgs SET next_number = next_number + 1 WHERE id = $1 RETURNING next_number - 1",
    )
    .bind(org.id)
    .fetch_one(conn)
    .await?)
}

// ---------------------------------------------------------------------------------------
// Moves

/// Ask for a move. It commits at once: there are no gates. A person making a move
/// that needs a reason gives it; it is kept on the timeline and becomes the feedback of the
/// first station of the column entered.
pub async fn request_move(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    to: State,
    actor: Actor,
    reason: Option<&str>,
) -> AppResult<()> {
    request_move_read(conn, org, item, to, actor, reason, &PullReads::new())
        .await
        .map(|_| ())
}

/// What a move leaves to do once its transaction commits: the pull requests the board marks
/// ready for review on GitHub, with the item or part that links each.
#[derive(Debug, Default)]
pub struct Moved {
    pub mark_ready: Vec<(Uuid, Vec<String>)>,
}

/// [`request_move`], with what the board read on GitHub of the pull requests the reason names
/// (`reads`, read before the transaction): a person's move into Review from Plan or Spec is
/// work built elsewhere, and they tell it how the pull requests stack and which
/// are drafts.
pub async fn request_move_read(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    to: State,
    actor: Actor,
    reason: Option<&str>,
    reads: &PullReads,
) -> AppResult<Moved> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let from: State = item.column()?;
    if parts::has_parts(conn, item.id).await?
        && !(actor.kind.is_person() && thrum_lifecycle::person_may_move_parent(from, to))
    {
        return Err(AppError::invalid(
            format!(
                "{}'s work is in its parts, and it follows them; a person passes or fails its \
                 test, or closes it",
                item.key
            ),
            Vec::new(),
        ));
    }
    let plan = org.workflow.plan_move(from, to, actor.kind)?;
    if plan.reason && reason.is_none() {
        return Err(MoveError::ReasonRequired { from, to }.into());
    }
    // A person's move into Ship links the pull requests its reason names; work that shipped
    // outside the board, from a column before Test, names at least one.
    let pulls = match reason {
        Some(reason) if to == State::Ship && actor.kind.is_person() => {
            crate::integrations::forge::pulls_named(reason, &repository_names(conn, item).await?)
        }
        _ => Vec::new(),
    };
    if to == State::Ship && from != State::Test && actor.kind.is_person() && pulls.is_empty() {
        return Err(AppError::invalid(
            format!(
                "say which pull requests shipped {}: a link, owner/name#12, or a repository's \
                 name and number (api#12)",
                item.key
            ),
            Vec::new(),
        ));
    }
    for station in &plan.requires {
        // A part has no plan or spec of its own: it carries its parent's.
        let holder = match item.parent_id {
            Some(parent) if !station.runs_on_part() => parent,
            _ => item.id,
        };
        let passed = match latest_artifact(conn, holder, *station).await? {
            Some((id, Verdict::Pass)) => Some(id),
            _ => None,
        };
        let Some(approved) = passed else {
            return Err(MoveError::RequirementNotMet {
                from,
                to,
                station: *station,
            }
            .into());
        };
        // What it asked staff is answered before it is approved.
        let open = decisions::open_on(conn, approved).await?;
        if open > 0 {
            return Err(AppError::conflict(format!(
                "answer the open decisions first: the {station} of {} has {open} open",
                item.key
            )));
        }
    }
    if is_built_elsewhere(from, to, actor) {
        return built_elsewhere(conn, org, item, from, actor, reason.unwrap_or(""), reads).await;
    }
    commit_move(
        conn,
        org,
        item.id,
        from,
        to,
        actor,
        &plan.requires,
        plan.outcome,
        reason,
        &pulls,
        Value::Null,
        true,
    )
    .await?;
    Ok(Moved::default())
}

/// A person's move into Review from Plan or Spec: the work was built outside the board, in a
/// session of their own, and its pull requests wait for the check and the review.
pub fn is_built_elsewhere(from: State, to: State, actor: Actor) -> bool {
    to == State::Review && matches!(from, State::Plan | State::Spec) && actor.kind.is_person()
}

/// The pull requests `reason` names for a move of `item`, in the order
/// named.
pub async fn pulls_named_for(
    conn: &mut PgConnection,
    item: &ItemRow,
    reason: &str,
) -> AppResult<Vec<String>> {
    Ok(crate::integrations::forge::pulls_named(
        reason,
        &repository_names(conn, item).await?,
    ))
}

/// One pull request a move of work built elsewhere named, in the project repository it is in.
struct NamedPull<'a> {
    url: String,
    /// `repo#12`, as staff read it.
    short: String,
    repository: String,
    facts: Option<&'a crate::integrations::forge::PullFacts>,
}

/// Work built elsewhere enters Review. The reason names its pull requests, each in
/// one of the project's repositories and still open (422 otherwise, every problem listed). One
/// pull request: the item links it and stands in Review, its branch the pull request's. Several:
/// the item is split into one part per pull request, each part taking its pull request and
/// standing in Review, stacked on the part whose branch its pull request targets in the same
/// repository; the item stands in Build and follows them. A pull request
/// GitHub says is a draft holds its check until it is ready for review; in a project with
/// `ready_after_build` the board marks it ready once the move commits.
async fn built_elsewhere(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    from: State,
    actor: Actor,
    reason: &str,
    reads: &PullReads,
) -> AppResult<Moved> {
    let repositories = repository_names(conn, item).await?;
    let urls = crate::integrations::forge::pulls_named(reason, &repositories);
    if urls.is_empty() {
        return Err(AppError::invalid(
            format!(
                "say which pull requests carry {}'s work: a link, owner/name#12, or a \
                 repository's name and number (api#12)",
                item.key
            ),
            Vec::new(),
        ));
    }
    let mut problems = Vec::new();
    let mut named: Vec<NamedPull> = Vec::new();
    for url in urls {
        let Some((full, number)) = crate::integrations::forge::pull_of(&url) else {
            continue;
        };
        let Some((repository, _)) = repositories
            .iter()
            .find(|(_, f)| f.eq_ignore_ascii_case(&full))
        else {
            let names: Vec<&str> = repositories.iter().map(|(n, _)| n.as_str()).collect();
            problems.push(format!(
                "{full}#{number} is in none of the project's repositories ({}): the check and \
                 the review read only those",
                if names.is_empty() {
                    "it has none on GitHub".to_owned()
                } else {
                    names.join(", ")
                }
            ));
            continue;
        };
        let short = format!("{repository}#{number}");
        let facts = reads.get(&url).and_then(|r| r.as_ref().ok());
        match facts.map(|f| f.state.as_str()) {
            Some("merged") => problems.push(format!(
                "{short} is merged already: ship {} naming it instead",
                item.key
            )),
            Some("closed") => problems.push(format!("{short} is closed")),
            _ => {}
        }
        named.push(NamedPull {
            url,
            short,
            repository: repository.clone(),
            facts,
        });
    }
    // Several in one repository stack by their branches: each one's must be known.
    for p in &named {
        let shared = named
            .iter()
            .filter(|o| o.repository == p.repository)
            .count()
            > 1;
        if shared && p.facts.and_then(|f| f.head.as_ref()).is_none() {
            let why = match reads.get(&p.url) {
                Some(Err(e)) => e.clone(),
                Some(Ok(_)) => "its branch is in another repository (a fork)".to_owned(),
                None => "it was not read".to_owned(),
            };
            problems.push(format!(
                "{}: the board could not read its branch on GitHub ({why}), so it cannot tell \
                 what it stacks on in {}",
                p.short, p.repository
            ));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid(
            format!("{}'s pull requests cannot be reviewed", item.key),
            problems,
        ));
    }
    let project = db::project_by_id(conn, item.project_id).await?;
    let held = |p: &NamedPull| p.facts.is_some_and(|f| f.draft);
    // Marked ready once the move commits: a draft, or one GitHub could not be read on.
    let to_mark = |p: &NamedPull| project.ready_after_build && p.facts.is_none_or(|f| f.draft);
    let mut moved = Moved::default();
    if let [only] = named.as_slice() {
        if let Some(head) = only.facts.and_then(|f| f.head.as_deref()) {
            sqlx::query("UPDATE items SET branch = $2 WHERE id = $1")
                .bind(item.id)
                .bind(head)
                .execute(&mut *conn)
                .await?;
        }
        let drafts: Vec<&str> = held(only)
            .then_some(only.url.as_str())
            .into_iter()
            .collect();
        let extra = if drafts.is_empty() {
            Value::Null
        } else {
            json!({ "drafts": drafts })
        };
        commit_move(
            conn,
            org,
            item.id,
            from,
            State::Review,
            actor,
            &[],
            None,
            Some(reason),
            std::slice::from_ref(&only.url),
            extra,
            drafts.is_empty(),
        )
        .await?;
        if to_mark(only) {
            moved.mark_ready.push((item.id, vec![only.url.clone()]));
        }
        return Ok(moved);
    }
    // Several: one part per pull request, in the order named, each repository's stack bottom
    // first.
    let mut order: Vec<usize> = Vec::new();
    let mut lower: BTreeMap<usize, usize> = BTreeMap::new();
    for (i, p) in named.iter().enumerate() {
        let base = p.facts.map(|f| f.base.as_str());
        if let Some(j) = named.iter().position(|o| {
            o.repository == p.repository && o.facts.and_then(|f| f.head.as_deref()) == base
        }) {
            if j != i {
                lower.insert(i, j);
            }
        }
    }
    let depth = |mut i: usize| {
        let mut d = 0;
        while let Some(&j) = lower.get(&i) {
            d += 1;
            i = j;
            if d > named.len() {
                break;
            }
        }
        d
    };
    let mut repositories_named: Vec<&str> = Vec::new();
    for p in &named {
        if !repositories_named.contains(&p.repository.as_str()) {
            repositories_named.push(&p.repository);
        }
    }
    for repository in repositories_named {
        let mut here: Vec<usize> = (0..named.len())
            .filter(|&i| named[i].repository == repository)
            .collect();
        here.sort_by_key(|&i| depth(i));
        order.extend(here);
    }
    let number_of = |i: usize| order.iter().position(|&o| o == i).map(|n| n as u32 + 1);
    let mut plans = Vec::new();
    let mut built = Vec::new();
    for &i in &order {
        let p = &named[i];
        let title = p
            .facts
            .map(|f| f.title.trim())
            .filter(|t| !t.is_empty())
            .map_or_else(|| format!("{} ({})", item.title, p.short), str::to_owned);
        plans.push(thrum_protocol::PartPlan {
            title,
            repository: p.repository.clone(),
            tasks: format!("Built outside the board; its pull request is {}.", p.url),
            after: lower
                .get(&i)
                .and_then(|&j| number_of(j))
                .map(|n| {
                    vec![thrum_protocol::After {
                        part: n,
                        wait: thrum_protocol::PartWait::Stack,
                    }]
                })
                .unwrap_or_default(),
            thinking: None,
        });
        built.push(parts::BuiltElsewhere {
            url: p.url.clone(),
            head: p.facts.and_then(|f| f.head.clone()),
            draft: held(p),
        });
    }
    let filed = parts::split_built_elsewhere(conn, org, item, &plans, &built, actor).await?;
    let urls: Vec<&str> = order.iter().map(|&i| named[i].url.as_str()).collect();
    commit_move(
        conn,
        org,
        item.id,
        from,
        State::Build,
        actor,
        &[],
        None,
        Some(reason),
        &[],
        json!({ "pull_requests": urls }),
        true,
    )
    .await?;
    for (part, &i) in filed.iter().zip(&order) {
        let p = &named[i];
        if !held(p) {
            start_column(conn, org, part.id, Some(reason)).await?;
        }
        if to_mark(p) {
            moved.mark_ready.push((part.id, vec![p.url.clone()]));
        }
    }
    Ok(moved)
}

/// The repositories of `item`'s project as `(name, "owner/name")`, those on GitHub only.
async fn repository_names(
    conn: &mut PgConnection,
    item: &ItemRow,
) -> AppResult<Vec<(String, String)>> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, url, github_full_name FROM repositories WHERE project_id = $1 ORDER BY name",
    )
    .bind(item.project_id)
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(name, url, full)| {
            let full = full.or_else(|| {
                url::Url::parse(&url)
                    .ok()
                    .and_then(|u| crate::integrations::forge::github_name_of(&u))
            })?;
            Some((name, full))
        })
        .collect())
}

#[allow(clippy::too_many_arguments)]
async fn commit_move(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    from: State,
    to: State,
    actor: Actor,
    requires: &[StationKind],
    outcome: Option<Outcome>,
    reason: Option<&str>,
    pulls: &[String],
    extra: Value,
    start: bool,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE items SET state = $2, outcome = $3, updated_at = now(), \
         closed_at = CASE WHEN $2 = 'close' THEN coalesce(closed_at, now()) END, \
         behind = behind AND $2 NOT IN ('test', 'ship', 'close') WHERE id = $1",
    )
    .bind(item_id)
    .bind(to.as_str())
    .bind(outcome.map(Outcome::as_str))
    .execute(&mut *conn)
    .await?;
    cancel_column_runs(conn, item_id, from).await?;
    decisions::left_column(conn, org, item_id, from, to).await?;
    // Done with marks the sort set: they were right.
    if outcome == Some(Outcome::Done) {
        crate::triage::examples::confirm(conn, item_id).await?;
    }
    let mut data = json!({ "from": from, "to": to });
    if let Some(reason) = reason {
        data["reason"] = json!(reason);
    }
    if let Some(outcome) = outcome {
        data["outcome"] = json!(outcome);
    }
    for url in pulls {
        link(conn, item_id, LinkKind::PullRequest, url, None).await?;
    }
    if !pulls.is_empty() {
        data["pull_requests"] = json!(pulls);
    }
    if let Value::Object(extra) = extra {
        for (k, v) in extra {
            data[k.as_str()] = v;
        }
    }
    let mut approved = serde_json::Map::new();
    for station in requires {
        if let Some((id, Verdict::Pass)) = latest_artifact(conn, item_id, *station).await? {
            sqlx::query(
                "UPDATE items SET approved = approved || jsonb_build_object($2::text, $3::text) WHERE id = $1",
            )
            .bind(item_id)
            .bind(station.as_str())
            .bind(id.to_string())
            .execute(&mut *conn)
            .await?;
            approved.insert(station.as_str().to_owned(), json!(id));
        }
    }
    if !approved.is_empty() {
        data["approved"] = Value::Object(approved);
    }
    event(conn, item_id, "moved", actor, data).await?;
    // Nothing leaves Close, so `from` held no outcome.
    epics::member_moved(conn, item_id, Standing::open(from)).await?;
    // Its duplicates' reporters hear where it went.
    duplicates::original_moved(conn, item_id, to).await?;
    if requires.contains(&StationKind::Spec) {
        parts::split_from_spec(conn, org, item_id, actor).await?;
    }
    // A draft pull request holds the column's stations until it is ready.
    if start {
        start_column(conn, org, item_id, reason).await?;
    }
    parts::settle(conn, org, item_id).await?;
    if to == State::Ship {
        // What a release already holds closes at once.
        Box::pin(crate::board::releases::entered_ship(conn, org, item_id)).await?;
    }
    Ok(())
}

/// A passing verification ships the item when its project says so: the board's
/// move, Test → Ship, once nothing else runs in Test and the workflow has that move. A
/// verification that does not pass leaves it in Test, where a tester passes or fails it.
async fn ship_on_verify(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, true).await?;
    if item.state.as_deref() != Some(State::Test.as_str()) {
        return Ok(());
    }
    let on: bool = sqlx::query_scalar("SELECT ship_on_verify FROM projects WHERE id = $1")
        .bind(item.project_id)
        .fetch_one(&mut *conn)
        .await?;
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = 'test' \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item_id)
    .fetch_one(&mut *conn)
    .await?;
    let has_move = org
        .workflow
        .moves
        .iter()
        .any(|m| m.from == State::Test && m.to == State::Ship);
    if !on || open || !has_move {
        return Ok(());
    }
    system_move(
        conn,
        org,
        item_id,
        State::Test,
        State::Ship,
        json!({ "ship_on_verify": true }),
        None,
    )
    .await
}

/// A passing plan takes the item to Spec when its project does not ask staff to approve plans: the
/// board's move, Plan → Spec, once nothing else runs in Plan, the plan asked no
/// decision still open and the workflow has that move. It approves nothing: `items.approved`
/// keeps no plan, and the spec reads the latest passing one. A plan with open decisions waits
/// for staff to answer them and approve it, as before; so does an item with parts.
async fn forward_plan(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    column: State,
    plan: Uuid,
) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, true).await?;
    if column != State::Plan || item.column()? != State::Plan {
        return Ok(());
    }
    let approve: bool = sqlx::query_scalar("SELECT approve_plans FROM projects WHERE id = $1")
        .bind(item.project_id)
        .fetch_one(&mut *conn)
        .await?;
    if approve
        || !org
            .workflow
            .moves
            .iter()
            .any(|m| m.from == State::Plan && m.to == State::Spec)
        || decisions::open_on(conn, plan).await? > 0
        || parts::has_parts(conn, item.id).await?
    {
        return Ok(());
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = 'plan' \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item_id)
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Ok(());
    }
    system_move(
        conn,
        org,
        item_id,
        State::Plan,
        State::Spec,
        json!({ "plan": plan, "approve_plans": false }),
        None,
    )
    .await
}

/// The board moves the item itself, `from` → `to`: no person
/// and no forge asked, so the move is recorded with actor `system` and `extra` merged into the
/// `moved` event. The column entered starts with `feedback`.
pub(crate) async fn system_move(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    from: State,
    to: State,
    extra: Value,
    feedback: Option<&str>,
) -> AppResult<()> {
    board_move(conn, org, item_id, from, to, None, None, extra, feedback).await
}

/// A move the board makes on its own rules, `from` → `to`, ending the item with `outcome` when
/// `to` is Close: by itself (`actor` `None`, recorded as `system`) or for a person whose
/// decision it carries out (closing a duplicate). `extra` is merged into the `moved`
/// event; the column entered starts with `feedback`.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn board_move(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    from: State,
    to: State,
    outcome: Option<Outcome>,
    actor: Option<Actor>,
    extra: Value,
    feedback: Option<&str>,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE items SET state = $2, outcome = coalesce($3, outcome), updated_at = now(), \
         closed_at = CASE WHEN $2 = 'close' THEN coalesce(closed_at, now()) END, \
         behind = behind AND $2 NOT IN ('test', 'ship', 'close') WHERE id = $1",
    )
    .bind(item_id)
    .bind(to.as_str())
    .bind(outcome.map(Outcome::as_str))
    .execute(&mut *conn)
    .await?;
    cancel_column_runs(conn, item_id, from).await?;
    decisions::left_column(conn, org, item_id, from, to).await?;
    let mut data = json!({ "from": from, "to": to });
    if let Some(outcome) = outcome {
        data["outcome"] = json!(outcome);
    }
    if let (Some(data), Value::Object(extra)) = (data.as_object_mut(), extra) {
        data.extend(extra);
    }
    match actor {
        Some(actor) => event(conn, item_id, "moved", actor, data).await?,
        None => system_event(conn, item_id, "moved", data).await?,
    }
    epics::member_moved(conn, item_id, Standing::open(from)).await?;
    duplicates::original_moved(conn, item_id, to).await?;
    start_column(conn, org, item_id, feedback).await?;
    parts::settle(conn, org, item_id).await?;
    if to == State::Ship {
        Box::pin(crate::board::releases::entered_ship(conn, org, item_id)).await?;
    }
    Ok(())
}

/// The open runs of the column an item leaves are moot: a column's stations work on the item
/// while it stands there.
pub(crate) async fn cancel_column_runs(
    conn: &mut PgConnection,
    item_id: Uuid,
    from: State,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now() \
         WHERE item_id = $1 AND status IN ('queued', 'leased') AND column_state = $2",
    )
    .bind(item_id)
    .bind(from.as_str())
    .execute(conn)
    .await?;
    Ok(())
}

/// Whether `station` runs on `item` where it stands: build, check and review on parts and
/// plain items, never on a parent with parts; close only for an item that will not be done.
async fn runs_here(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<bool> {
    let split = parts::has_parts(conn, item.id).await?;
    if !parts::station_runs(item, split, station) {
        return Ok(false);
    }
    // Nor for a duplicate: the board wrote why.
    if station == StationKind::Close
        && (standing(item)?.is_done() || item.duplicate_of_id.is_some())
    {
        return Ok(false);
    }
    Ok(true)
}

/// The item entered its column: queue the column's first station that runs on it, with
/// `feedback` (a person's reason for the move). A build that waits for another item is not
/// queued; it starts once nothing holds it.
pub(crate) async fn start_column(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    feedback: Option<&str>,
) -> AppResult<()> {
    queue_from(conn, org, item_id, 0, feedback).await
}

/// Queue the first station from place `from` on in the item's column that runs on it.
async fn queue_from(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    from: usize,
    feedback: Option<&str>,
) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, false).await?;
    let column: State = item.column()?;
    let steps: Vec<StationStep> = org.workflow.stations_in(column).to_vec();
    for (index, step) in steps.iter().enumerate().skip(from) {
        if !runs_here(conn, &item, step.station).await? {
            continue;
        }
        if step.station == StationKind::Build && parts::held_by(conn, item.id).await?.is_some() {
            return Ok(());
        }
        queue_job(conn, org, item.id, column, index, step, feedback).await?;
        return Ok(());
    }
    Ok(())
}

/// The station at `place` in `column` passed: the next one starts, when the item is still
/// there.
async fn continue_column(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    column: State,
    place: usize,
) -> AppResult<()> {
    let item = db::item_by_id(conn, item_id, false).await?;
    if item.column()? != column {
        return Ok(());
    }
    queue_from(conn, org, item_id, place + 1, None).await
}

/// The station that holds the item in its column, with how its last run ended: the latest
/// result since the item entered the column (or the column started again on new commits)
/// did not pass, or its run expired, and nothing runs there now. A skip clears it.
pub async fn held(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
) -> AppResult<Option<(StationKind, Verdict)>> {
    let column: State = item.column()?;
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND column_state = $2 \
                        AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .bind(column.as_str())
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Ok(None);
    }
    let last: Option<(String, Value)> = sqlx::query_as(
        "SELECT kind, data FROM events WHERE item_id = $1 \
           AND id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 AND kind IN ('filed', 'moved', 'restarted')) \
           AND kind IN ('artifact', 'job_expired', 'skipped') \
           AND coalesce(data ->> 'station', '') <> 'sort' \
         ORDER BY id DESC LIMIT 1",
    )
    .bind(item.id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((kind, data)) = last else {
        return Ok(None);
    };
    let Some(station) = data["station"].as_str().and_then(|s| from_text(s).ok()) else {
        return Ok(None);
    };
    if org.workflow.step(column, station).is_none() {
        return Ok(None);
    }
    let verdict = match kind.as_str() {
        "job_expired" => Verdict::Error,
        "artifact" => match data["verdict"].as_str().map(from_text::<Verdict>) {
            Some(Ok(v)) if v != Verdict::Pass => v,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some((station, verdict)))
}

/// Whether the item waits for staff to merge its pull request: it stands in Review,
/// and every station of the column that runs on it passed since it entered the column, or since
/// new commits started the column again ([`restart_column`]), or staff skipped it. A parent with parts never does (no station of Review runs on it): its parts wait,
/// each for its own merge. The caller makes sure nothing runs on it and no station holds it.
pub async fn waits_for_merge(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
) -> AppResult<bool> {
    let column: State = item.column()?;
    if column != State::Review {
        return Ok(false);
    }
    let split = parts::has_parts(conn, item.id).await?;
    let stations: Vec<StationKind> = org
        .workflow
        .stations_in(column)
        .iter()
        .map(|s| s.station)
        .filter(|k| parts::station_runs(item, split, *k))
        .collect();
    if stations.is_empty() {
        return Ok(false);
    }
    // The latest result of each station since the item entered the column.
    let latest: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT ON (data ->> 'station') data ->> 'station', kind, data ->> 'verdict' \
         FROM events WHERE item_id = $1 \
           AND id > (SELECT coalesce(max(id), 0) FROM events WHERE item_id = $1 AND kind IN ('filed', 'moved', 'restarted')) \
           AND kind IN ('artifact', 'job_expired', 'skipped') AND data ->> 'station' IS NOT NULL \
         ORDER BY data ->> 'station', id DESC",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let done: BTreeSet<&str> = latest
        .iter()
        .filter(|(_, kind, verdict)| {
            kind == "skipped"
                || (kind == "artifact" && verdict.as_deref() == Some(Verdict::Pass.as_str()))
        })
        .map(|(station, _, _)| station.as_str())
        .collect();
    Ok(stations.iter().all(|k| done.contains(k.as_str())))
}

/// Staff skip a station that held the item, with the reason: the next one starts.
pub async fn skip(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    station: StationKind,
    reason: &str,
    actor: Actor,
) -> AppResult<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::invalid(
            "skipping a station needs a reason",
            Vec::new(),
        ));
    }
    let column: State = item.column()?;
    let (place, _) = station_here(org, column, station)?;
    if !matches!(held(conn, org, item).await?, Some((s, _)) if s == station) {
        return Err(AppError::conflict(format!(
            "the {station} station does not hold {}: only a station whose last run did not \
             pass is skipped",
            item.key
        )));
    }
    event(
        conn,
        item.id,
        "skipped",
        actor,
        json!({ "station": station, "reason": reason }),
    )
    .await?;
    continue_column(conn, org, item.id, column, place).await
}

// ---------------------------------------------------------------------------------------
// Jobs

pub(crate) async fn snapshot(conn: &mut PgConnection, item: &ItemRow) -> AppResult<ItemSnapshot> {
    // Only the item's project's repositories.
    let repos: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT name, url, github_full_name FROM repositories WHERE project_id = $1 ORDER BY name",
    )
    .bind(item.project_id)
    .fetch_all(&mut *conn)
    .await?;
    let links: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT kind, url, title FROM item_links WHERE item_id = $1 ORDER BY kind, url",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let (part_of, parts, blocked_by) = parts::snapshot(conn, item).await?;
    // A part stacked on another builds on its branch and targets it.
    let base = parts::stack_base(conn, item).await?;
    let own_repository = item.part.as_ref().map(|p| p.0.repository.clone());
    Ok(ItemSnapshot {
        key: item
            .key
            .parse()
            .map_err(|e| AppError::internal(format!("stored key: {e}")))?,
        kind: from_text(&item.kind)?,
        title: item.title.clone(),
        state: item.column()?,
        body: item.body.clone(),
        contract: item.contract.as_ref().map(|c| c.0.clone()),
        labels: item.labels.iter().cloned().collect(),
        context: item.context.0.clone(),
        repositories: repos
            .into_iter()
            .filter_map(|(name, url, github)| {
                let base = base
                    .clone()
                    .filter(|_| own_repository.as_deref() == Some(name.as_str()));
                Some(Repository {
                    name,
                    url: url.parse().ok()?,
                    git_ref: None,
                    github,
                    base,
                })
            })
            .collect(),
        branch: Some(item.branch()),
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
        part_of,
        parts,
        blocked_by,
    })
}

/// Queue one station run at `place` in `column`, with `feedback` when staff sent its last
/// output back or a person's move gave a reason. `None` when the org's monthly cap is
/// spent.
#[allow(clippy::too_many_arguments)]
pub async fn queue_job(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    column: State,
    place: usize,
    step: &StationStep,
    feedback: Option<&str>,
) -> AppResult<Option<Uuid>> {
    queue_job_with(
        conn,
        org,
        item_id,
        column,
        place,
        step,
        feedback,
        Queue::default(),
    )
    .await
}

/// What a queued job carries beyond its step: a larger budget, and the run stopped at
/// its budget that it continues.
#[derive(Debug, Clone, Copy, Default)]
pub struct Queue {
    pub budget: Option<thrum_lifecycle::Budget>,
    pub continues: Option<Uuid>,
    /// Leased no sooner: a verify waiting for a deploy.
    pub not_before: Option<chrono::DateTime<Utc>>,
}

/// [`queue_job`], with what `extra` adds.
#[allow(clippy::too_many_arguments)]
pub async fn queue_job_with(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    column: State,
    place: usize,
    step: &StationStep,
    feedback: Option<&str>,
    extra: Queue,
) -> AppResult<Option<Uuid>> {
    if org.monthly_cap_usd_micros > 0 {
        let spent = db::month_spend(conn, org.id).await?;
        if spent >= org.monthly_cap_usd_micros {
            system_event(
                conn,
                item_id,
                "cap_reached",
                json!({
                    "station": step.station, "spent_usd_micros": spent,
                    "cap_usd_micros": org.monthly_cap_usd_micros,
                }),
            )
            .await?;
            return Ok(None);
        }
    }
    let item = db::item_by_id(conn, item_id, false).await?;
    if item.is_epic() {
        return Err(AppError::internal(format!(
            "no station runs on an epic: {} queued nothing",
            item.key
        )));
    }
    // A new run of the station makes its open decisions moot.
    decisions::drop_open(conn, item_id, step.station).await?;
    // A part reads its parent's artifacts too: the plan and the spec it was split from.
    let readable: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM artifacts WHERE (item_id = $1 OR item_id = $2) AND station <> 'sort' \
         ORDER BY created_at, id",
    )
    .bind(item_id)
    .bind(item.parent_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut scopes = BTreeSet::from([Scope::ReadItem, Scope::WriteArtifact, Scope::WriteMessage]);
    if !readable.is_empty() {
        scopes.insert(Scope::ReadArtifacts);
    }
    let feedback = feedback.map(str::trim).filter(|f| !f.is_empty());
    // The station as this org defines it, with the lessons it learnt here.
    let definition = stations::definition(conn, org.id, step.station).await?;
    let learnt = lessons::active(conn, org.id, step.station).await?;
    let lesson_ids: Vec<Uuid> = learnt.iter().map(|(id, _)| *id).collect();
    let lesson_texts: Vec<String> = learnt.into_iter().map(|(_, text)| text).collect();
    // Precedent and duplicates for the stations that decide what an item is and how it is done:
    // by words here, found again by words and meaning when the job is leased.
    let related = if finds_related(step.station) {
        related::find(conn, &item, None, false).await?
    } else {
        Vec::new()
    };
    // The model and effort: staff's, else what an earlier artifact asked under the step's
    // ceiling, else the step's own.
    // A part reads its parent's sort.
    let kept = thinking::chosen_for(conn, &item, step.station).await?;
    let chosen = thinking::resolve(kept.as_ref(), step);
    // The item's sort runs before a reasoning station is leased: the job waits
    // for it, at most the sort file's timeout and a margin, and is let go with what
    // it chose.
    let hold = sort::holds(conn, org, &item, step.station).await?;
    let now = Utc::now();
    let snapshot = snapshot(conn, &item).await?;
    // Work built outside the board has no approved spec: sent back with what to fix,
    // its build runs from that on the pull request's branch. A build without a spec
    // that is not such a fix is left for the runner to refuse.
    let fix_without_spec = step.station == StationKind::Build
        && !item.approved.0.contains_key(&StationKind::Spec)
        && feedback.is_some()
        && snapshot
            .links
            .iter()
            .any(|l| l.kind == LinkKind::PullRequest);
    // Where a review stands in its project's fix loop, and what the last round's
    // review found and read.
    let auto_fix = auto_fix::of_job(conn, &item, step.station).await?;
    let last_review = auto_fix::last_review(conn, &item, auto_fix).await?;
    let job = Job {
        schema: JobSchema::V3,
        id: Uuid::new_v4(),
        item: snapshot,
        column,
        step: u32::try_from(place).unwrap_or(u32::MAX),
        station: StationSpec {
            kind: step.station,
            name: step.station.as_str().to_owned(),
            version: definition.version,
            instructions: stations::instructions(
                step.station,
                &definition.body,
                &lesson_texts,
                feedback.is_some(),
            ),
            model: chosen.thinking.model,
            effort: chosen.thinking.effort,
            chosen_by: Some(chosen.chosen_by),
            capped: chosen.capped,
        },
        readable_artifacts: readable,
        approved: item.approved.0.clone(),
        feedback: feedback.map(str::to_owned),
        related,
        // What staff keep for every station of the org and the item's project.
        context: crate::board::context::for_job(conn, org.id, item.project_id).await?,
        // Added when a runner leases the job, with the map as it is then.
        feature_map: None,
        features: None,
        doctor: None,
        decisions: decisions::made(conn, &item).await?,
        // The goal its plan and spec serve, and the other members.
        epic: epics::context(conn, &item).await?,
        // What the item it follows up shipped as.
        follows_up: follow_ups::context(conn, &item).await?,
        auto_fix,
        last_review,
        // Whether its project lets the build's agent resolve a merge conflict outside the
        // contract files; a build's only.
        agent_resolves_conflicts: step.station == StationKind::Build
            && db::project_by_id(conn, item.project_id)
                .await?
                .agent_resolves_conflicts,
        fix_without_spec,
        // The run stopped at its budget that this one carries on from.
        continues: extra.continues,
        // Added when a runner leases the job, with the conversation as it is then.
        conversation: None,
        scopes,
        budget: extra.budget.unwrap_or(step.budget),
        runner_labels: step.runner_labels.clone(),
        // Rewritten when a runner leases the job.
        issued_at: now,
        deadline: now + Duration::days(1),
    };
    if let Err(errors) = job.validate() {
        let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
        return Err(AppError::internal(format!(
            "built a malformed job: {errors:?}"
        )));
    }
    // clock_timestamp: jobs queued in one transaction (a split's parts) are leased in the
    // order they were queued.
    sqlx::query(
        "INSERT INTO jobs (id, org_id, item_id, station, step_index, column_state, runner_labels, payload, lesson_ids, created_at, sort_hold_until, not_before) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, clock_timestamp(), \
                 clock_timestamp() + make_interval(secs => $10), $11)",
    )
    .bind(job.id)
    .bind(org.id)
    .bind(item_id)
    .bind(step.station.as_str())
    .bind(i32::try_from(place).unwrap_or(i32::MAX))
    .bind(column.as_str())
    .bind(step.runner_labels.iter().cloned().collect::<Vec<_>>())
    .bind(Json(&job))
    .bind(&lesson_ids)
    // NULL when the job does not wait for a sort.
    .bind(hold.map(|seconds| seconds as f64))
    .bind(extra.not_before)
    .execute(&mut *conn)
    .await?;
    system_event(
        conn,
        item_id,
        "job_queued",
        json!({ "job_id": job.id, "station": step.station }),
    )
    .await?;
    Ok(Some(job.id))
}

/// Whether jobs of `station` carry related items.
fn finds_related(station: StationKind) -> bool {
    matches!(
        station,
        StationKind::Triage | StationKind::Plan | StationKind::Spec
    )
}

/// Hand the oldest queued job the runner's labels cover to the runner, with a fresh token.
/// `default_idle_seconds` is the host's triage idle time, for an org that sets none.
/// `min_similarity` is the floor of related items found by meaning. `reads` is
/// what the runner reads beyond the first `job/v3`: the flows and the features.
pub async fn lease(
    conn: &mut PgConnection,
    runner: &db::RunnerRow,
    only: Option<Uuid>,
    lease_seconds: i64,
    default_idle_seconds: u64,
    min_similarity: f64,
    reads: Reads,
) -> AppResult<Option<(Job, String)>> {
    // As the runner stands now: a long-poll that began before it reported may still be waiting.
    let (paused, unhealthy): (bool, bool) = sqlx::query_as(
        "UPDATE runners SET last_seen_at = now() WHERE id = $1 \
         RETURNING paused, health_cause IS NOT NULL",
    )
    .bind(runner.id)
    .fetch_one(&mut *conn)
    .await?;
    // A runner that cannot work takes nothing until it says it can; a job asked by
    // id (a GitHub Actions run) still goes.
    if paused || (unhealthy && only.is_none()) {
        return Ok(None);
    }
    // A driven item's jobs are its driver's to claim; a job asked by id was
    // dispatched before the drive began, and goes.
    let sql = format!(
        "SELECT id, item_id, payload FROM jobs \
         WHERE org_id = $1 AND status = 'queued' AND runner_labels <@ $2::text[] \
           AND (sort_hold_until IS NULL OR sort_hold_until < now()) \
           AND (not_before IS NULL OR not_before <= now() OR $3::uuid IS NOT NULL) \
           AND ($3::uuid IS NULL OR id = $3) \
           AND NOT EXISTS (SELECT 1 FROM items i WHERE i.id = jobs.item_id AND i.kind = 'epic') \
           AND ($3::uuid IS NOT NULL OR NOT {driven}) \
         ORDER BY (SELECT priority_rank(coalesce(p.priority, i.priority)) FROM items i \
                   LEFT JOIN items p ON p.id = i.parent_id WHERE i.id = jobs.item_id), \
                  created_at, id \
         LIMIT 1 FOR UPDATE SKIP LOCKED",
        driven = crate::drive::job_driven_sql("jobs"),
    );
    let row: Option<(Uuid, Uuid, Json<Job>)> = sqlx::query_as(&sql)
        .bind(runner.org_id)
        .bind(&runner.labels)
        .bind(only)
        .fetch_optional(&mut *conn)
        .await?;
    let Some((id, item_id, Json(job))) = row else {
        return Ok(None);
    };
    let (job, token) = issue(
        conn,
        id,
        item_id,
        job,
        Holder::Runner(runner.id),
        lease_seconds,
        default_idle_seconds,
        min_similarity,
        reads,
    )
    .await?;
    Ok(Some((job, token)))
}

/// What a job's holder says it reads, beyond `job/v3` as it first shipped.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reads {
    /// The feature map's screens inside screens, their actions and flows.
    pub flows: bool,
    /// The project's features.
    pub features: bool,
}

/// Who holds a leased job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    Runner(Uuid),
    /// A person's own Claude Code session (the thrum plugin).
    Person(Uuid),
}

/// How long a person's session holds a job it took without a heartbeat: the work runs with
/// them, at their pace.
pub const CLAIM_SECONDS: i64 = 4 * 3600;

/// Lease job `id` to `holder` with a fresh token: the conversation and the related items as
/// they stand, the clock.
#[allow(clippy::too_many_arguments)]
async fn issue(
    conn: &mut PgConnection,
    id: Uuid,
    item_id: Uuid,
    mut job: Job,
    holder: Holder,
    lease_seconds: i64,
    default_idle_seconds: u64,
    min_similarity: f64,
    reads: Reads,
) -> AppResult<(Job, String)> {
    // The conversation as it stands now: the reporter may have written while the job waited.
    // Triage talks in it; every other station reads it. A part shares its parent's. It waits
    // for a person as long as the item's org says.
    let item = db::item_by_id(conn, item_id, false).await?;
    let idle_seconds = db::triage_idle_seconds(conn, item.org_id, default_idle_seconds).await?;
    job.conversation = Some(Conversation {
        idle_seconds,
        messages: messages::after(conn, parts::conversation_of(&item), 0).await?,
    });
    job.scopes.insert(Scope::ReadMessages);
    // Found again now, by words and meaning: the item was embedded after it was filed, and
    // items like it may have been filed or embedded while the job waited.
    if finds_related(job.station.kind) {
        // A plan or spec also matches through earlier plans' and specs' sections.
        let sections = matches!(job.station.kind, StationKind::Plan | StationKind::Spec);
        job.related = related::find(conn, &item, Some(min_similarity), sections).await?;
    }
    // The project's feature map as it is now: a survey or another verify may have changed it
    // while the job waited. Its screens inside screens, their actions and the flows
    // only for a holder that reads them.
    job.feature_map =
        crate::feature_map::for_job(conn, &item, job.station.kind, reads.flows).await?;
    // The project's features as the board last read them, for a holder that reads them.
    job.features = if reads.features {
        crate::features::for_job(conn, &item, job.station.kind).await?
    } else {
        None
    };
    // What verify's doctor checks first: the item's merges as the board knows them now.
    job.doctor = crate::doctor::for_job(conn, &item, job.station.kind).await?;
    let now = Utc::now();
    let budget_seconds = i64::try_from(job.budget.seconds).unwrap_or(i64::MAX / 4);
    job.issued_at = now;
    job.deadline = now
        + Duration::seconds(
            budget_seconds
                .max(lease_seconds)
                .saturating_add(lease_seconds),
        );
    if let Err(errors) = job.validate() {
        let errors: Vec<String> = errors.iter().map(ToString::to_string).collect();
        return Err(AppError::internal(format!(
            "leased a malformed job: {errors:?}"
        )));
    }
    let (runner_id, claimed_by) = match holder {
        Holder::Runner(r) => (Some(r), None),
        Holder::Person(u) => (None, Some(u)),
    };
    let token = crate::identity::secrets::new_token();
    sqlx::query(
        "UPDATE jobs SET status = 'leased', runner_id = $2, claimed_by = $3, token_hash = $4, \
         lease_expires_at = now() + make_interval(secs => $5), attempts = attempts + 1, payload = $6 \
         WHERE id = $1",
    )
    .bind(id)
    .bind(runner_id)
    .bind(claimed_by)
    .bind(crate::identity::secrets::token_hash(&token))
    .bind(lease_seconds as f64)
    .bind(Json(&job))
    .execute(&mut *conn)
    .await?;
    Ok((job, token))
}

/// Where `station` runs in `column`: its place and its step. Staff run a station only in the
/// column it belongs to.
pub(crate) fn station_here(
    org: &OrgRow,
    column: State,
    station: StationKind,
) -> AppResult<(usize, StationStep)> {
    org.workflow
        .step(column, station)
        .map(|(place, step)| (place, step.clone()))
        .ok_or_else(|| {
            AppError::invalid(
                format!("the {station} station does not run in {column}"),
                Vec::new(),
            )
        })
}

/// A person takes `station`'s job on the item into their own Claude Code session (the thrum
/// plugin): the open job when one waits, else a new one queued in the item's column. A job
/// a runner already works on stays with it. `reads`: what the session reads beyond the first
/// `job/v3` (the flows and the features).
#[allow(clippy::too_many_arguments)]
pub async fn claim(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    station: StationKind,
    actor: Actor,
    default_idle_seconds: u64,
    min_similarity: f64,
    reads: Reads,
) -> AppResult<(Job, String)> {
    let user_id = actor
        .user_id
        .ok_or_else(|| AppError::internal("only a person claims a job"))?;
    parts::refuse_station(conn, item, station).await?;
    let open: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, status FROM jobs WHERE item_id = $1 AND station = $2 \
         AND status IN ('queued', 'leased') ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(item.id)
    .bind(station.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    let id = match open {
        Some((id, status)) if status == "queued" => id,
        Some(_) => {
            return Err(AppError::conflict(format!(
                "the {station} station is already running on {}; wait for it, or send it back",
                item.key
            )));
        }
        None => {
            let column: State = item.column()?;
            let (place, step) = station_here(org, column, station)?;
            queue_job(conn, org, item.id, column, place, &step, None)
                .await?
                .ok_or_else(|| {
                    AppError::conflict("the org's monthly cap is spent; no station runs")
                })?
        }
    };
    let Json(job): Json<Job> = sqlx::query_scalar("SELECT payload FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    let (job, token) = issue(
        conn,
        id,
        item.id,
        job,
        Holder::Person(user_id),
        CLAIM_SECONDS,
        default_idle_seconds,
        min_similarity,
        reads,
    )
    .await?;
    event(
        conn,
        item.id,
        "claimed",
        actor,
        json!({ "station": station, "job_id": id }),
    )
    .await?;
    crate::drive::renew(conn, item.id, user_id).await?;
    Ok((job, token))
}

// ---------------------------------------------------------------------------------------
// Artifacts

/// Record a runner's artifact for its leased job and apply what it decides: a pass starts
/// the column's next station. Returns the overrun flags; refuses an artifact that is
/// malformed or answers another job.
pub async fn accept_artifact(
    conn: &mut PgConnection,
    job_row: &JobRow,
    artifact: &Artifact,
) -> AppResult<Vec<String>> {
    let job = &job_row.payload.0;
    let mut problems: Vec<String> = Vec::new();
    if let Err(errors) = artifact.validate() {
        problems.extend(errors.iter().map(ToString::to_string));
    }
    // The person whose session holds the job, if one does: only they answer the
    // decisions they ask, and their answer renews their drive of the item.
    let session: Option<Uuid> = sqlx::query_scalar("SELECT claimed_by FROM jobs WHERE id = $1")
        .bind(job_row.id)
        .fetch_one(&mut *conn)
        .await?;
    if session.is_none() && artifact.decisions.iter().any(|d| !d.is_open()) {
        problems.push(
            "only a person's session answers a decision it asks; this job is a runner's".to_owned(),
        );
    }
    // Whatever runner it names, a session's own review is not verified; one the
    // runner's code ran in a fresh session is.
    if session.is_some()
        && artifact.runner.kind != thrum_protocol::RunnerKind::Session
        && artifact.findings.iter().any(|f| f.verification.is_some())
    {
        problems.push(
            "only the runner's verifier sets a finding's verification; this job is a person's \
             session's"
                .to_owned(),
        );
    }
    let mut flags = Vec::new();
    if let Err(errors) = artifact.answers(job) {
        for e in errors {
            if e.is_mismatch() {
                problems.push(e.to_string());
            } else {
                flags.push(e.to_string());
            }
        }
    }
    for file in &artifact.files {
        let uploaded: Option<i32> = sqlx::query_scalar(
            "SELECT 1 FROM job_files WHERE job_id = $1 AND name = $2 AND sha256 = $3 AND bytes = $4 AND media_type = $5",
        )
        .bind(job_row.id)
        .bind(&file.name)
        .bind(file.sha256.as_str())
        .bind(i64::try_from(file.bytes).unwrap_or(-1))
        .bind(&file.media_type)
        .fetch_optional(&mut *conn)
        .await?;
        if uploaded.is_none() {
            problems.push(format!(
                "file {:?} was not uploaded for this job",
                file.name
            ));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the artifact was refused", problems));
    }

    let cost = i64::try_from(artifact.cost.usd_micros).unwrap_or(i64::MAX);
    let tokens = i64::try_from(
        artifact
            .cost
            .tokens_in
            .saturating_add(artifact.cost.tokens_out),
    )
    .unwrap_or(i64::MAX);
    sqlx::query(
        "INSERT INTO artifacts (id, job_id, item_id, org_id, station, verdict, payload, cost_usd_micros, tokens, flags) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(artifact.id)
    .bind(job_row.id)
    .bind(job_row.item_id)
    .bind(job_row.org_id)
    .bind(artifact.station.kind.as_str())
    .bind(artifact.verdict.as_str())
    .bind(Json(artifact))
    .bind(cost)
    .bind(tokens)
    .bind(&flags)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE jobs SET status = 'done', token_hash = NULL, finished_at = now() WHERE id = $1",
    )
    .bind(job_row.id)
    .execute(&mut *conn)
    .await?;
    event(
        conn,
        job_row.item_id,
        "artifact",
        Actor::agent(),
        json!({
            "artifact_id": artifact.id, "station": artifact.station.kind,
            "verdict": artifact.verdict, "summary": artifact.summary,
            "cost_usd_micros": artifact.cost.usd_micros, "flags": flags,
        }),
    )
    .await?;
    // What it asks staff to choose: blocking on needs_human, open on a pass; and
    // what the person answered in their session.
    decisions::record(conn, job_row.item_id, artifact, session).await?;
    if let Some(user_id) = session {
        crate::drive::renew(conn, job_row.item_id, user_id).await?;
    }

    let org = db::org_by_id(conn, job_row.org_id).await?;
    let item = db::item_by_id(conn, job_row.item_id, true).await?;
    match artifact.station.kind {
        StationKind::Triage => {
            apply_triage(conn, &item, artifact).await?;
            link_existing_work(conn, &item, artifact).await?;
            // A duplicate it names, and the ones the board finds outside its space.
            duplicates::after_triage(conn, &org, &item, artifact).await?;
        }
        StationKind::Plan => {
            link_existing_work(conn, &item, artifact).await?;
            related::cited(conn, &item, job, artifact).await?;
        }
        StationKind::Spec => related::cited(conn, &item, job, artifact).await?,
        StationKind::Build => apply_build(conn, &org, &item, artifact).await?,
        StationKind::Review => {
            auto_fix::link_reviews(conn, item.id, artifact).await?;
            if artifact.verdict != Verdict::Error {
                crate::review_findings::record(conn, artifact.id).await?;
            }
        }
        _ => {}
    }
    // What a passing plan or spec says the build waits for becomes links before anything of
    // the item moves, so no build is queued past them.
    parts::declare_waits(conn, &org, &item, artifact).await?;
    // Before the next station is queued, so it runs with what this one asked of it.
    thinking::record_next(conn, &org.workflow, &item, artifact).await?;
    propose_lesson(conn, &org, &item, job, artifact).await?;
    if artifact.verdict == Verdict::Pass {
        continue_column(
            conn,
            &org,
            item.id,
            job.column,
            usize::try_from(job.step).unwrap_or(usize::MAX),
        )
        .await?;
        match artifact.station.kind {
            StationKind::Plan => forward_plan(conn, &org, item.id, job.column, artifact.id).await?,
            StationKind::Verify => ship_on_verify(conn, &org, item.id).await?,
            // Fixed on the loop's way back: Review again, though the pull request is already
            // ready.
            StationKind::Build => auto_fix::after_build(conn, &org, item.id).await?,
            _ => {}
        }
    }
    if artifact.station.kind == StationKind::Review && job.column == State::Review {
        auto_fix::after_review(conn, &org, item.id, artifact).await?;
    }
    // The runner's trouble or a budget ended it: it runs again.
    if artifact.verdict == Verdict::Error {
        crate::healing::after_error(conn, &org, &item, job_row, artifact).await?;
    }
    Ok(flags)
}

/// A run that carried feedback may teach its station a rule: its `## Lesson` is
/// kept as a proposed lesson, for staff to accept or reject.
async fn propose_lesson(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    job: &Job,
    artifact: &Artifact,
) -> AppResult<()> {
    let kind = artifact.station.kind;
    if job.feedback.is_none() || !stations::asks_for_lessons(kind) {
        return Ok(());
    }
    let Some(text) = section_text(&artifact.body, "Lesson").filter(|t| !t.trim().is_empty()) else {
        return Ok(());
    };
    let id = lessons::propose(
        conn,
        org.id,
        kind,
        &text,
        item.id,
        artifact.id,
        job.feedback.as_deref(),
    )
    .await?;
    system_event(
        conn,
        item.id,
        "lesson_proposed",
        json!({ "lesson_id": id, "station": kind, "text": text.trim() }),
    )
    .await
}

/// The conversation's outcome: a pass writes the contract, and the plan starts in
/// the same column. Questions left open mean the reporter went quiet: the item waits in Plan
/// for them, and their next message starts the chat again.
async fn apply_triage(
    conn: &mut PgConnection,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.verdict == Verdict::Pass {
        let part = |title| section_text(&artifact.body, title).unwrap_or_default();
        let contract = Contract {
            directive: part("Directive"),
            context: part("Context"),
            verification: part("Verification"),
        };
        sqlx::query("UPDATE items SET contract = $2 WHERE id = $1")
            .bind(item.id)
            .bind(Json(contract))
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// The pull requests a triage or a plan found already doing the item's work are
/// linked to it, whatever its verdict but a crash: staff see them, and the review reads them.
async fn link_existing_work(
    conn: &mut PgConnection,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.verdict == Verdict::Error {
        return Ok(());
    }
    for l in &artifact.links {
        if l.kind == LinkKind::PullRequest {
            link(conn, item.id, l.kind, l.url.as_str(), l.title.as_deref()).await?;
        }
    }
    Ok(())
}

/// A passing build links the pull requests it opened. The item stays in Build until a
/// pull request is ready for review; the parts stacked on it may start.
async fn apply_build(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.verdict != Verdict::Pass {
        return Ok(());
    }
    for l in &artifact.links {
        if l.kind == LinkKind::PullRequest {
            link(conn, item.id, l.kind, l.url.as_str(), l.title.as_deref()).await?;
        }
    }
    parts::built(conn, org, item.id).await
}

/// The id and verdict of the item's latest artifact from `station`.
pub async fn latest_artifact(
    conn: &mut PgConnection,
    item_id: Uuid,
    station: StationKind,
) -> AppResult<Option<(Uuid, Verdict)>> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, verdict FROM artifacts WHERE item_id = $1 AND station = $2 \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(item_id)
    .bind(station.as_str())
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|(id, verdict)| Ok((id, from_text(&verdict)?)))
        .transpose()
}

/// *Send back*: staff run `station` again on the item where it stands, with their comment as
/// the job's feedback. The station must run in the item's column. A run of it still queued
/// or running is cancelled first, and so are the runs of the column's stations before it:
/// running the plan by hand makes the chat moot.
pub async fn rerun(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    station: StationKind,
    feedback: Option<&str>,
    actor: Actor,
) -> AppResult<()> {
    parts::refuse_station(conn, item, station).await?;
    let column: State = item.column()?;
    let (place, step) = station_here(org, column, station)?;
    let feedback = feedback.map(str::trim).filter(|f| !f.is_empty());
    sqlx::query(
        "UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now() \
         WHERE item_id = $1 AND status IN ('queued', 'leased') \
           AND (station = $2 OR (column_state = $3 AND step_index < $4))",
    )
    .bind(item.id)
    .bind(station.as_str())
    .bind(column.as_str())
    .bind(i32::try_from(place).unwrap_or(i32::MAX))
    .execute(&mut *conn)
    .await?;
    event(
        conn,
        item.id,
        "sent_back",
        actor,
        json!({ "station": station, "feedback": feedback }),
    )
    .await?;
    queue_job(conn, org, item.id, column, place, &step, feedback).await?;
    Ok(())
}

/// Whether the chat waits for the reporter: the item is in its column, the chat's last run
/// asked questions, and no run of it is open.
pub async fn waits_for_reporter(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
) -> AppResult<bool> {
    let column: State = item.column()?;
    if org.workflow.step(column, StationKind::Triage).is_none() {
        return Ok(false);
    }
    let open: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND station = 'triage' AND status IN ('queued', 'leased'))",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    if open {
        return Ok(false);
    }
    let last: Option<(String, String)> = sqlx::query_as(
        "SELECT verdict, payload ->> 'body' FROM artifacts WHERE item_id = $1 AND station = 'triage' \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(item.id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(last.is_some_and(|(verdict, body)| {
        verdict == Verdict::NeedsHuman.as_str() && section_text(&body, "Questions").is_some()
    }))
}

/// A person writes in the item's conversation. A reporter or tester answering while the chat
/// waits for them starts it again, and so does staff on an item they filed themselves: they
/// are its reporter. Other staff writing leave a note.
pub async fn say(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    actor: Actor,
    body: &str,
    files: &[thrum_protocol::FileRef],
) -> AppResult<Message> {
    if item.is_epic() {
        return Err(AppError::invalid(
            format!(
                "{} is an epic: it has no conversation; write in its members'",
                item.key
            ),
            Vec::new(),
        ));
    }
    let message = messages::post(conn, item.id, actor, None, body, files).await?;
    let answers = actor.kind != ActorKind::Staff
        || (actor.user_id.is_some() && actor.user_id == item.reporter_id);
    if answers && waits_for_reporter(conn, org, item).await? {
        let column: State = item.column()?;
        let (place, step) = station_here(org, column, StationKind::Triage)?;
        queue_job(conn, org, item.id, column, place, &step, None).await?;
    }
    Ok(message)
}

/// A lost lease: queue the job again, or give up after the last attempt.
pub async fn lease_lost(conn: &mut PgConnection, job: &JobRow, max_attempts: i32) -> AppResult<()> {
    if job.attempts < max_attempts {
        sqlx::query(
            "UPDATE jobs SET status = 'queued', runner_id = NULL, claimed_by = NULL, token_hash = NULL, lease_expires_at = NULL WHERE id = $1",
        )
        .bind(job.id)
        .execute(&mut *conn)
        .await?;
        return system_event(
            conn,
            job.item_id,
            "job_requeued",
            json!({ "job_id": job.id, "station": job.station }),
        )
        .await;
    }
    sqlx::query(
        "UPDATE jobs SET status = 'expired', token_hash = NULL, finished_at = now() WHERE id = $1",
    )
    .bind(job.id)
    .execute(&mut *conn)
    .await?;
    system_event(
        conn,
        job.item_id,
        "job_expired",
        json!({ "job_id": job.id, "station": job.station }),
    )
    .await
}

// ---------------------------------------------------------------------------------------
// Forge

/// What a forge event asks of one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForgeAsk {
    /// Move the item on to this column, through as many forge moves as it takes.
    Reach(State),
    /// The pull request went back to draft or was closed unmerged.
    BackToWork,
    /// New commits on an open pull request: in Review the column's stations start again; elsewhere
    /// a check that held runs again.
    Rerun,
}

/// The shortest chain of moves the forge may make from `from` to `to`.
fn forge_path(workflow: &Workflow, from: State, to: State) -> Option<Vec<State>> {
    let mut previous: BTreeMap<State, State> = BTreeMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(state) = queue.pop_front() {
        if state == to {
            let mut path = vec![to];
            let mut at = to;
            while let Some(&p) = previous.get(&at) {
                if p == from {
                    break;
                }
                path.push(p);
                at = p;
            }
            path.reverse();
            return Some(path);
        }
        for m in workflow.moves_from(state) {
            if m.moved_by.contains(&ActorKind::Forge)
                && m.to != from
                && !previous.contains_key(&m.to)
            {
                previous.insert(m.to, state);
                queue.push_back(m.to);
            }
        }
    }
    None
}

/// Apply a forge event to one item. Returns why it was ignored, if it was.
pub async fn forge_apply(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    ask: ForgeAsk,
) -> AppResult<Option<String>> {
    if item.is_epic() {
        return Ok(Some("an epic runs no stations; its members do".to_owned()));
    }
    if parts::has_parts(conn, item.id).await? {
        return Ok(Some("its parts carry the work; it follows them".to_owned()));
    }
    let state: State = item.column()?;
    match ask {
        ForgeAsk::BackToWork => {
            if state == State::Review
                && org
                    .workflow
                    .plan_move(State::Review, State::Build, ActorKind::Forge)
                    .is_ok()
            {
                request_move(conn, org, item, State::Build, Actor::forge(), None).await?;
                return Ok(None);
            }
            Ok(Some(format!("nothing to undo from {state}")))
        }
        ForgeAsk::Rerun if state == State::Review => {
            restart_column(conn, org, item, state, "new_commits").await?;
            Ok(None)
        }
        ForgeAsk::Rerun => {
            let Some((place, step)) = org.workflow.step(state, StationKind::Check) else {
                return Ok(Some(format!("no check runs in {state}")));
            };
            let step = step.clone();
            if !matches!(held(conn, org, item).await?, Some((StationKind::Check, _))) {
                return Ok(Some("no check holds it".to_owned()));
            }
            queue_job(conn, org, item.id, state, place, &step, None).await?;
            Ok(None)
        }
        ForgeAsk::Reach(target) => {
            if state == target {
                // A draft that held the check is ready now.
                if target == State::Review && held_by_draft(conn, item.id).await? {
                    start_column(conn, org, item.id, None).await?;
                    return Ok(None);
                }
                return Ok(Some(format!("already {target}")));
            }
            let Some(path) = forge_path(&org.workflow, state, target) else {
                return Ok(Some(format!(
                    "no forge move leads from {state} to {target}"
                )));
            };
            for to in path {
                let current = db::item_by_id(conn, item.id, true).await?;
                request_move(conn, org, &current, to, Actor::forge(), None).await?;
            }
            Ok(None)
        }
    }
}

/// Whether `item_id` entered its column with a draft pull request that holds its stations
/// (work built elsewhere, `drafts` on the move or the part's filing) and none has
/// been queued since.
async fn held_by_draft(conn: &mut PgConnection, item_id: Uuid) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(( \
             SELECT e.data ? 'drafts' AND NOT EXISTS ( \
                 SELECT 1 FROM events q WHERE q.item_id = $1 AND q.id > e.id \
                   AND q.kind = 'job_queued' AND coalesce(q.data ->> 'station', '') <> 'sort') \
             FROM events e WHERE e.item_id = $1 AND e.kind IN ('filed', 'moved', 'restarted') \
             ORDER BY e.id DESC LIMIT 1), false)",
    )
    .bind(item_id)
    .fetch_one(conn)
    .await?)
}

/// New commits reached the pull request of an item standing in `column` (Review):
/// what its stations found, and a merge wait built on it, were about an older head. The
/// column's open runs are cancelled, as a move into it would, and its stations start again
/// from the first. The timeline says `restarted`, which also ends what held the item or let it
/// wait for the merge ([`held`], [`waits_for_merge`]). `because` is `new_commits`, or
/// `new_base` when the part below a stacked one was merged and its pull request now targets
/// the default branch.
pub async fn restart_column(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    column: State,
    because: &str,
) -> AppResult<()> {
    let mut cancelled: Vec<String> = sqlx::query_scalar(
        "UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now() \
         WHERE item_id = $1 AND status IN ('queued', 'leased') AND column_state = $2 \
         RETURNING station",
    )
    .bind(item.id)
    .bind(column.as_str())
    .fetch_all(&mut *conn)
    .await?;
    cancelled.sort();
    cancelled.dedup();
    event(
        conn,
        item.id,
        "restarted",
        Actor::forge(),
        json!({ "column": column, "because": because, "cancelled": cancelled }),
    )
    .await?;
    start_column(conn, org, item.id, None).await
}

pub async fn link(
    conn: &mut PgConnection,
    item_id: Uuid,
    kind: LinkKind,
    url: &str,
    title: Option<&str>,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO item_links (item_id, kind, url, title) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (item_id, kind, url) DO UPDATE SET title = EXCLUDED.title",
    )
    .bind(item_id)
    .bind(text_of(kind))
    .bind(url)
    .bind(title)
    .execute(conn)
    .await?;
    Ok(())
}

/// The keys of `org` in `texts`, each once, in order.
pub fn keys_in(org_key: &str, texts: &[&str]) -> Vec<ItemKey> {
    let mut seen = BTreeSet::new();
    texts
        .iter()
        .flat_map(|t| ItemKey::scan(t))
        .filter(|k| k.org() == org_key)
        .filter(|k| seen.insert(k.clone()))
        .collect()
}

// ---------------------------------------------------------------------------------------
// Spaces

/// Staff set `item`'s space to `to` (`None`: internal), with an optional reason. The
/// space must be the org's (else 422). Every broken rule is a 422 listing them all
/// (`thrum_lifecycle::check_space`): a part is in its item's space; a member of an epic with
/// another space moves only to that space or to internal; an epic moves only to a space all its
/// members are in, or internal. Its parts move with it. The same space again records nothing;
/// otherwise the item's timeline says `space { from, to, reason? }`, with the names.
pub async fn set_space(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    to: Option<Uuid>,
    reason: Option<&str>,
    actor: Actor,
) -> AppResult<()> {
    let target = match to {
        Some(id) => Some(db::space_in_org(conn, org.id, id).await?),
        None => None,
    };
    if item.space_id == to {
        return Ok(());
    }
    let parent = match item.parent_id {
        Some(id) => Some(db::item_by_id(conn, id, false).await?.key),
        None => None,
    };
    let epic = match item.epic_id {
        Some(id) => Some(db::item_by_id(conn, id, false).await?),
        None => None,
    };
    let members = if item.is_epic() {
        epics::members_of(conn, item.id).await?
    } else {
        Vec::new()
    };
    let text = |s: Option<Uuid>| s.map(|s| s.to_string());
    let (to_text, epic_space) = (text(to), epic.as_ref().and_then(|e| text(e.space_id)));
    let member_spaces: Vec<Option<String>> = members.iter().map(|m| text(m.space_id)).collect();
    let spaced: Vec<thrum_lifecycle::Spaced> = members
        .iter()
        .zip(&member_spaces)
        .map(|(m, s)| thrum_lifecycle::Spaced {
            key: &m.key,
            space: s.as_deref(),
        })
        .collect();
    let item_space = text(item.space_id);
    let epic_side = epic.as_ref().map(|e| thrum_lifecycle::Spaced {
        key: &e.key,
        space: epic_space.as_deref(),
    });
    if let Err(errors) = thrum_lifecycle::check_space(
        &thrum_lifecycle::Spaced {
            key: &item.key,
            space: item_space.as_deref(),
        },
        parent.as_deref(),
        to_text.as_deref(),
        epic_side.as_ref(),
        &spaced,
    ) {
        return Err(AppError::invalid(
            format!(
                "{} cannot move to {}",
                item.key,
                target
                    .as_ref()
                    .map_or("internal".to_owned(), |s| format!("space {}", s.name))
            ),
            errors.iter().map(ToString::to_string).collect(),
        ));
    }
    let from = match item.space_id {
        Some(id) => Some(db::space(conn, id).await?.name),
        None => None,
    };
    // Its parts are in its space: they move with it, as with a project.
    sqlx::query(
        "UPDATE items SET space_id = $2, updated_at = now() WHERE id = $1 OR parent_id = $1",
    )
    .bind(item.id)
    .bind(to)
    .execute(&mut *conn)
    .await?;
    let mut data = json!({ "from": from, "to": target.map(|s| s.name) });
    if let Some(reason) = reason.map(str::trim).filter(|r| !r.is_empty()) {
        data["reason"] = json!(reason);
    }
    event(conn, item.id, "space", actor, data).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forge_paths_in_the_standard_workflow() {
        let w = Workflow::standard();
        assert_eq!(
            forge_path(&w, State::Build, State::Test),
            Some(vec![State::Review, State::Test])
        );
        assert_eq!(
            forge_path(&w, State::Ship, State::Close),
            Some(vec![State::Close])
        );
        // Approving and testing are for people: the forge never gets there.
        assert_eq!(forge_path(&w, State::Spec, State::Build), None);
        assert_eq!(forge_path(&w, State::Test, State::Close), None);
    }

    #[test]
    fn keys_in_keeps_the_orgs_own_once() {
        let keys = keys_in("AC", &["fix/AC-3-x", "AC-3 and OPS-2 and AC-4"]);
        let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();
        assert_eq!(keys, ["AC-3", "AC-4"]);
    }
}
