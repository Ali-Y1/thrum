//! Rows, the text form of protocol enums, and who may see what in an org.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{ActorKind, State, StationKind, Workflow};
use thrum_protocol::{Contract, ItemKind, Job};
use uuid::Uuid;

use crate::error::{AppError, AppResult};

/// The wire name of a protocol enum (`"in_review"`), as stored in text columns.
pub fn text_of<T: Serialize>(value: T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        other => panic!("not a unit enum: {other:?}"),
    }
}

/// A protocol enum back from its text column.
pub fn from_text<T: DeserializeOwned>(text: &str) -> AppResult<T> {
    serde_json::from_value(serde_json::Value::String(text.to_owned()))
        .map_err(|e| AppError::internal(format!("stored value {text:?}: {e}")))
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct UserRow {
    pub id: Uuid,
    pub email: String,
    pub name: String,
    pub password_hash: Option<String>,
    pub is_admin: bool,
    /// Set when the caller holds a chat turn's token instead of a session: it acts
    /// as this user in this org only, and reads only ([`crate::identity::auth::Session`]).
    #[sqlx(skip)]
    pub chat_org: Option<Uuid>,
    /// The session this request came in on, `None` for a chat turn.
    #[sqlx(skip)]
    pub session_id: Option<Uuid>,
    /// Whether that session came in on the browser's cookie rather than a bearer token.
    #[sqlx(skip)]
    pub session_in_cookie: bool,
    /// Whether that session is a terminal's device session, narrower than its person.
    #[sqlx(skip)]
    pub on_device: bool,
}

/// Where jobs labelled `github` are started: a workflow_dispatch on one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    /// `owner/name`.
    pub repo: String,
    /// The workflow file, `thrum-station.yml`.
    pub workflow: String,
    #[serde(rename = "ref")]
    pub git_ref: String,
    /// The name of the GitHub token: an org secret, else the board host's variable.
    pub token_env: String,
}

impl Dispatch {
    /// Each field without the spaces around it.
    pub fn trimmed(self) -> Dispatch {
        Dispatch {
            repo: self.repo.trim().to_owned(),
            workflow: self.workflow.trim().to_owned(),
            git_ref: self.git_ref.trim().to_owned(),
            token_env: self.token_env.trim().to_owned(),
        }
    }

    /// What is wrong with it, every problem in field order; empty when it can start a workflow.
    pub fn problems(&self) -> Vec<String> {
        let name = |s: &str| {
            !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        let mut problems = Vec::new();
        match self.repo.split_once('/') {
            Some((owner, repo)) if name(owner) && name(repo) => {}
            _ => problems.push(format!("repo {:?} is not owner/name", self.repo)),
        }
        let file = self.workflow.rsplit('/').next().unwrap_or_default();
        if !(name(file) && (file.ends_with(".yml") || file.ends_with(".yaml"))) {
            problems.push(format!(
                "workflow {:?} is not a workflow file name such as thrum-station.yml",
                self.workflow
            ));
        }
        if self.git_ref.is_empty() || self.git_ref.chars().any(char::is_whitespace) {
            problems.push(format!("ref {:?} is not a branch or tag", self.git_ref));
        }
        let env = !self.token_env.is_empty()
            && !self.token_env.starts_with(|c: char| c.is_ascii_digit())
            && self
                .token_env
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !env {
            problems.push(format!(
                "token_env {:?} is not a secret's name such as THRUM_GITHUB_TOKEN",
                self.token_env
            ));
        }
        problems
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OrgRow {
    pub id: Uuid,
    pub key: String,
    pub name: String,
    pub workflow: Json<Workflow>,
    pub monthly_cap_usd_micros: i64,
    pub webhook_secret: String,
    pub handoff_secret: String,
    pub dispatch: Option<Json<Dispatch>>,
    /// How long the triage conversation waits for a person's next message; `None`:
    /// the board host's `THRUM_CHAT_IDLE_SECONDS`.
    pub triage_idle_seconds: Option<i32>,
    /// How many days a closed item stays on the board; `None`: the board host's
    /// `THRUM_BOARD_CLOSED_DAYS`.
    pub closed_days: Option<i32>,
}

pub const ORG_COLUMNS: &str = "id, key, name, workflow, monthly_cap_usd_micros, webhook_secret, handoff_secret, dispatch, triage_idle_seconds, closed_days";

/// What an org's `closed_days` may be (the column's check).
pub const CLOSED_DAYS: std::ops::RangeInclusive<i32> = 1..=365;

/// What an org's `triage_idle_seconds` may be (the column's check).
pub const TRIAGE_IDLE_SECONDS: std::ops::RangeInclusive<i32> = 60..=86_400;

impl OrgRow {
    /// How long its triage conversation waits for a person: its own setting, else `default`
    /// (the host's `THRUM_CHAT_IDLE_SECONDS`).
    pub fn triage_idle_seconds(&self, default: u64) -> u64 {
        idle_or(self.triage_idle_seconds, default)
    }

    /// How many days its closed items stay on the board: its own setting, else `default` (the
    /// host's `THRUM_BOARD_CLOSED_DAYS`).
    pub fn closed_days(&self, default: u32) -> u32 {
        self.closed_days
            .and_then(|d| u32::try_from(d).ok())
            .unwrap_or(default)
    }
}

fn idle_or(own: Option<i32>, default: u64) -> u64 {
    own.and_then(|s| u64::try_from(s).ok()).unwrap_or(default)
}

/// How long org `org_id`'s triage conversation waits for a person: its own setting,
/// else `default` (the host's `THRUM_CHAT_IDLE_SECONDS`).
pub async fn triage_idle_seconds(
    conn: &mut PgConnection,
    org_id: Uuid,
    default: u64,
) -> AppResult<u64> {
    let own: Option<i32> = sqlx::query_scalar("SELECT triage_idle_seconds FROM orgs WHERE id = $1")
        .bind(org_id)
        .fetch_one(conn)
        .await?;
    Ok(idle_or(own, default))
}

/// A product inside an org, with one or more repositories.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ProjectRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub slug: String,
    pub name: String,
    /// A passing verification moves its items from Test to Ship.
    pub ship_on_verify: bool,
    /// A failing review sends its items back to Build by itself.
    pub auto_fix: bool,
    /// How many times, before staff take over.
    pub auto_fix_max_rounds: i32,
    /// Staff approve its plans; off, a passing plan with no open decisions takes the item to
    /// Spec by itself.
    pub approve_plans: bool,
    /// A passing build's draft pull requests are marked ready for review by the board.
    pub ready_after_build: bool,
    /// The build's agent resolves a merge conflict that touches no contract file.
    pub agent_resolves_conflicts: bool,
    /// The board merges the pull requests whose check and review passed on their head and
    /// that touch no contract file.
    pub merge_after_review: bool,
    /// Where each repository's stage says what commit it runs, by repository name.
    pub doctor: sqlx::types::Json<crate::doctor::Settings>,
}

pub const PROJECT_COLUMNS: &str = "id, org_id, slug, name, ship_on_verify, auto_fix, \
     auto_fix_max_rounds, approve_plans, ready_after_build, agent_resolves_conflicts, \
     merge_after_review, doctor";

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct SpaceRow {
    pub id: Uuid,
    #[serde(skip)]
    pub org_id: Uuid,
    pub name: String,
    pub external_id: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ItemRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub number: i64,
    pub key: String,
    /// The product it is about.
    pub project_id: Uuid,
    /// The space it was filed for; `None`: internal, seen by staff only.
    pub space_id: Option<Uuid>,
    pub reporter_id: Option<Uuid>,
    /// [`BoardKind`]: `bug`, `feature`, `task`, or `epic`.
    pub kind: String,
    pub title: String,
    pub body: String,
    /// Its column; `None` for an epic, which stands in none ([`ItemRow::column`]).
    pub state: Option<String>,
    pub contract: Option<Json<Contract>>,
    pub labels: Vec<String>,
    /// `urgent`, `high`, `normal` or `low`; a part runs at its parent's.
    pub priority: String,
    pub context: Json<BTreeMap<String, String>>,
    pub released_version: Option<String>,
    /// How a closed item ended: `done` or `wont_do`. An epic's is `wont_do` once staff closed
    /// it by hand, else `None`: open and done are derived from its members.
    pub outcome: Option<String>,
    /// What staff approved on the way, by station.
    pub approved: Json<BTreeMap<StationKind, Uuid>>,
    /// The item this one is a part of.
    pub parent_id: Option<Uuid>,
    /// A part's share of its parent's work.
    pub part: Option<Json<PartRow>>,
    /// A part's branch; an item's own is derived from its key ([`ItemRow::branch`]).
    pub branch: Option<String>,
    /// The part it stacks on got new commits since its last passing build.
    pub behind: bool,
    /// What each station runs with on it.
    pub thinking: Json<BTreeMap<StationKind, crate::board::thinking::Chosen>>,
    /// The epic it belongs to.
    pub epic_id: Option<Uuid>,
    /// The shipped item it follows up.
    pub follows_up_id: Option<Uuid>,
    /// The item it duplicates, its original.
    pub duplicate_of_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When it reached Close; `None` while it is open, and for an epic.
    pub closed_at: Option<DateTime<Utc>>,
}

impl ItemRow {
    pub fn is_part(&self) -> bool {
        self.parent_id.is_some()
    }

    /// An epic: it groups items under one goal, runs no stations and stands in no column.
    pub fn is_epic(&self) -> bool {
        self.kind == BoardKind::Epic.as_str()
    }

    /// The column it stands in. An epic has none: asking for one refuses whatever needed it,
    /// so no station, move or link of the seven columns ever applies to an epic.
    pub fn column(&self) -> AppResult<State> {
        match &self.state {
            Some(state) => from_text(state),
            None if self.is_epic() => Err(AppError::invalid(
                format!(
                    "{} is an epic: it runs no stations and stands in no column; its members do",
                    self.key
                ),
                Vec::new(),
            )),
            None => Err(AppError::internal(format!("{} has no column", self.key))),
        }
    }

    /// The branch its build commits to: the stored one (a part's, or an item's filed by an
    /// earlier version, `cairn/<key>`), else `thrum/<key>` in lower case.
    pub fn branch(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| branch_of_key(&self.key))
    }
}

/// The branch the board gives an item or part keyed `key`: `thrum/ac-12`, `thrum/ac-12.1`.
pub fn branch_of_key(key: &str) -> String {
    format!("thrum/{}", key.to_lowercase())
}

/// What a part does: its place among its parent's parts, its repository, its tasks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartRow {
    pub number: u32,
    pub repository: String,
    pub tasks: String,
}

pub const ITEM_COLUMNS: &str = "id, org_id, number, key, project_id, space_id, reporter_id, kind, \
     title, body, state, contract, labels, priority, context, released_version, outcome, approved, parent_id, \
     part, branch, behind, thinking, epic_id, follows_up_id, duplicate_of_id, created_at, updated_at, closed_at";

/// What an item is on the board: one of the kinds a job names ([`ItemKind`]), or an
/// epic, which never appears in a job. The job formats do not gain `epic`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardKind {
    Bug,
    Feature,
    Task,
    Epic,
}

impl BoardKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BoardKind::Bug => "bug",
            BoardKind::Feature => "feature",
            BoardKind::Task => "task",
            BoardKind::Epic => "epic",
        }
    }

    /// The kind a job names; `None` for an epic, which runs no stations.
    pub fn job_kind(self) -> Option<ItemKind> {
        match self {
            BoardKind::Bug => Some(ItemKind::Bug),
            BoardKind::Feature => Some(ItemKind::Feature),
            BoardKind::Task => Some(ItemKind::Task),
            BoardKind::Epic => None,
        }
    }
}

impl From<ItemKind> for BoardKind {
    fn from(kind: ItemKind) -> BoardKind {
        match kind {
            ItemKind::Bug => BoardKind::Bug,
            ItemKind::Feature => BoardKind::Feature,
            ItemKind::Task => BoardKind::Task,
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct RunnerRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub name: String,
    pub kind: String,
    pub labels: Vec<String>,
    pub paused: bool,
    pub last_seen_at: Option<DateTime<Utc>>,
    /// Why it cannot work, as it reported; `None` when it can or never said.
    pub health_cause: Option<String>,
    pub health_detail: Option<String>,
    pub health_since: Option<DateTime<Utc>>,
    pub health_checked_at: Option<DateTime<Utc>>,
    pub health_next_check_at: Option<DateTime<Utc>>,
}

pub const RUNNER_COLUMNS: &str = "id, org_id, name, kind, labels, paused, last_seen_at, \
     health_cause, health_detail, health_since, health_checked_at, health_next_check_at";

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct JobRow {
    pub id: Uuid,
    pub org_id: Uuid,
    pub item_id: Uuid,
    pub station: String,
    pub step_index: i32,
    pub status: String,
    pub payload: Json<Job>,
    pub attempts: i32,
}

pub const JOB_COLUMNS: &str = "id, org_id, item_id, station, step_index, status, payload, attempts";

/// A member's role in an org. An admin is staff everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Reporter,
    Tester,
    Staff,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Reporter => "reporter",
            Role::Tester => "tester",
            Role::Staff => "staff",
        }
    }

    pub fn actor(self) -> ActorKind {
        match self {
            Role::Reporter => ActorKind::Reporter,
            Role::Tester => ActorKind::Tester,
            Role::Staff => ActorKind::Staff,
        }
    }
}

/// A signed-in user's standing in one org.
#[derive(Debug, Clone)]
pub struct Access {
    pub user: UserRow,
    pub org: OrgRow,
    pub role: Role,
    /// The space a reporter or tester belongs to; `None` for staff.
    pub space_id: Option<Uuid>,
}

impl Access {
    pub fn is_staff(&self) -> bool {
        self.role == Role::Staff
    }

    pub fn require_staff(&self) -> AppResult<()> {
        if self.is_staff() {
            Ok(())
        } else {
            Err(AppError::forbidden("only staff may do that"))
        }
    }

    /// Staff see every item; reporters and testers their space's, without the parts
    /// staff split them into, and never an internal one. An epic follows
    /// the same rule: one with their space they read, an internal one they never see.
    pub fn can_see(&self, item: &ItemRow) -> bool {
        item.org_id == self.org.id
            && (self.is_staff()
                || (self.space_id.is_some() && self.space_id == item.space_id && !item.is_part()))
    }
}

pub async fn org_by_key(conn: &mut PgConnection, key: &str) -> AppResult<Option<OrgRow>> {
    let sql = format!("SELECT {ORG_COLUMNS} FROM orgs WHERE key = $1");
    Ok(sqlx::query_as(&sql).bind(key).fetch_optional(conn).await?)
}

pub async fn org_by_id(conn: &mut PgConnection, id: Uuid) -> AppResult<OrgRow> {
    let sql = format!("SELECT {ORG_COLUMNS} FROM orgs WHERE id = $1");
    Ok(sqlx::query_as(&sql).bind(id).fetch_one(conn).await?)
}

/// The caller's access to org `key`; not found when they are not a member, so an
/// org's existence is not revealed. A chat token reaches its chat's org only.
pub async fn access(conn: &mut PgConnection, user: &UserRow, key: &str) -> AppResult<Access> {
    let org = org_by_key(conn, key)
        .await?
        .ok_or_else(|| AppError::not_found(format!("org {key} not found")))?;
    if user.chat_org.is_some_and(|only| only != org.id) {
        return Err(AppError::not_found(format!("org {key} not found")));
    }
    if user.is_admin {
        return Ok(Access {
            user: user.clone(),
            org,
            role: Role::Staff,
            space_id: None,
        });
    }
    let row: Option<(String, Option<Uuid>)> =
        sqlx::query_as("SELECT role, space_id FROM memberships WHERE org_id = $1 AND user_id = $2")
            .bind(org.id)
            .bind(user.id)
            .fetch_optional(&mut *conn)
            .await?;
    let (role, space_id) =
        row.ok_or_else(|| AppError::not_found(format!("org {key} not found")))?;
    Ok(Access {
        user: user.clone(),
        org,
        role: from_text(&role)?,
        space_id,
    })
}

pub async fn item_by_key(
    conn: &mut PgConnection,
    key: &str,
    lock: bool,
) -> AppResult<Option<ItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM items WHERE key = $1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    Ok(sqlx::query_as(&sql).bind(key).fetch_optional(conn).await?)
}

pub async fn item_by_id(conn: &mut PgConnection, id: Uuid, lock: bool) -> AppResult<ItemRow> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM items WHERE id = $1{}",
        if lock { " FOR UPDATE" } else { "" }
    );
    Ok(sqlx::query_as(&sql).bind(id).fetch_one(conn).await?)
}

/// Project `slug` of org `org_id`; not found otherwise.
pub async fn project_by_slug(
    conn: &mut PgConnection,
    org_id: Uuid,
    slug: &str,
) -> AppResult<ProjectRow> {
    let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE org_id = $1 AND slug = $2");
    let row: Option<ProjectRow> = sqlx::query_as(&sql)
        .bind(org_id)
        .bind(slug)
        .fetch_optional(conn)
        .await?;
    row.ok_or_else(|| AppError::not_found(format!("no project {slug} in this org")))
}

pub async fn project_by_id(conn: &mut PgConnection, id: Uuid) -> AppResult<ProjectRow> {
    let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE id = $1");
    Ok(sqlx::query_as(&sql).bind(id).fetch_one(conn).await?)
}

/// The project an item is filed into: the one named, or the org's only one.
pub async fn project_for_filing(
    conn: &mut PgConnection,
    org_id: Uuid,
    slug: Option<&str>,
) -> AppResult<ProjectRow> {
    if let Some(slug) = slug.map(str::trim).filter(|s| !s.is_empty()) {
        return project_by_slug(conn, org_id, slug).await;
    }
    let sql = format!("SELECT {PROJECT_COLUMNS} FROM projects WHERE org_id = $1 LIMIT 2");
    let mut rows: Vec<ProjectRow> = sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await?;
    match rows.len() {
        1 => Ok(rows.remove(0)),
        0 => Err(AppError::invalid("this org has no project yet", Vec::new())),
        _ => Err(AppError::invalid(
            "name the project: this org has more than one",
            Vec::new(),
        )),
    }
}

/// Space `id` of org `org_id`, named in a request body: 422 when it is no space of that org.
pub async fn space_in_org(conn: &mut PgConnection, org_id: Uuid, id: Uuid) -> AppResult<SpaceRow> {
    let found: Option<SpaceRow> = sqlx::query_as(
        "SELECT id, org_id, name, external_id FROM spaces WHERE id = $1 AND org_id = $2",
    )
    .bind(id)
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    found.ok_or_else(|| AppError::invalid("no such space in this org", Vec::new()))
}

pub async fn space(conn: &mut PgConnection, id: Uuid) -> AppResult<SpaceRow> {
    Ok(
        sqlx::query_as("SELECT id, org_id, name, external_id FROM spaces WHERE id = $1")
            .bind(id)
            .fetch_one(conn)
            .await?,
    )
}

/// What the org spent since the start of the current month (UTC): its artifacts, its chat
/// turns with their Jev calls, and its routine runs.
pub async fn month_spend(conn: &mut PgConnection, org_id: Uuid) -> AppResult<i64> {
    let spent: Option<i64> = sqlx::query_scalar(
        "WITH since AS (SELECT date_trunc('month', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC' AS at) \
         SELECT (coalesce((SELECT sum(cost_usd_micros) FROM artifacts, since \
                           WHERE org_id = $1 AND created_at >= since.at), 0) \
               + coalesce((SELECT sum(cost_usd_micros + jev_cost_usd_micros) FROM chat_turns, since \
                           WHERE org_id = $1 AND created_at >= since.at), 0) \
               + coalesce((SELECT sum(cost_usd_micros) FROM routine_runs, since \
                           WHERE org_id = $1 AND created_at >= since.at), 0) \
               + coalesce((SELECT sum(cost_usd_micros) FROM feature_surveys, since \
                           WHERE org_id = $1 AND created_at >= since.at), 0))::bigint",
    )
    .bind(org_id)
    .fetch_one(conn)
    .await?;
    Ok(spent.unwrap_or(0))
}

#[cfg(test)]
mod dispatch_tests {
    use super::Dispatch;

    #[test]
    fn a_dispatch_reports_every_problem_at_once() {
        let good = Dispatch {
            repo: " example/app ".to_owned(),
            workflow: "thrum-station.yml".to_owned(),
            git_ref: "main".to_owned(),
            token_env: "THRUM_GITHUB_TOKEN".to_owned(),
        }
        .trimmed();
        assert_eq!(good.repo, "example/app");
        assert!(good.problems().is_empty());
        let bad = Dispatch {
            repo: "app".to_owned(),
            workflow: "station.sh".to_owned(),
            git_ref: "my branch".to_owned(),
            token_env: "1token".to_owned(),
        };
        assert_eq!(
            bad.problems(),
            [
                "repo \"app\" is not owner/name",
                "workflow \"station.sh\" is not a workflow file name such as thrum-station.yml",
                "ref \"my branch\" is not a branch or tag",
                "token_env \"1token\" is not a secret's name such as THRUM_GITHUB_TOKEN",
            ]
        );
    }
}
