//! What the API returns for items (docs/api.md, "Items").

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;
use thrum_lifecycle::{
    EpicMove, EpicState, Progress, State, StationKind, Verdict, WaitFor, WaitsOn,
};
use thrum_protocol::{Contract, StackPlace};
use uuid::Uuid;

use crate::db::{self, Access, ItemRow, SpaceRow, from_text};
use crate::error::AppResult;
use crate::{
    board::decisions, board::engine, board::epics, board::follow_ups, board::parts,
    board::thinking, triage::duplicates,
};

#[derive(Debug, Serialize)]
pub struct ProjectRef {
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonRef {
    pub id: Uuid,
    pub name: String,
}

/// What an item waits for inside its column, when nothing works on it.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Waiting {
    /// The chat asked the reporter and waits for their answer.
    Reporter,
    /// A station that did not pass holds it: run it again, send it back or skip it.
    Held {
        station: StationKind,
        verdict: Verdict,
    },
    /// A link holds its build.
    Blocked,
    /// What staff approve (a plan, a spec) has passed.
    Approval { station: StationKind },
    /// A tester decides on stage.
    Tester,
    /// The check and the review passed in Review: staff merge the pull request.
    /// `ci_failed`: the CI jobs that failed again on its head after the board reran them once.
    /// `board`: in a project with `merge_after_review`, whether the board merges it and when,
    /// or why staff do; staff only.
    Merge {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        ci_failed: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        board: Option<crate::merge::BoardMerge>,
    },
}

impl Waiting {
    /// Who must act; `None` for a link, which waits for another item.
    pub fn on(&self) -> Option<WaitsOn> {
        match self {
            Waiting::Reporter => Some(WaitsOn::Reporter),
            Waiting::Held { .. } | Waiting::Approval { .. } | Waiting::Merge { .. } => {
                Some(WaitsOn::Staff)
            }
            Waiting::Tester => Some(WaitsOn::Tester),
            Waiting::Blocked => None,
        }
    }

    /// Whether it waits for the person behind `access`, who can see `item`. A merge
    /// the board makes itself waits for nobody's hand.
    pub fn needs(&self, access: &Access, item: &ItemRow) -> bool {
        if let Waiting::Merge { board: Some(b), .. } = self {
            if b.merges {
                return false;
            }
        }
        self.on().is_some_and(|on| {
            on.needs(
                access.role.actor(),
                item.reporter_id == Some(access.user.id),
            )
        })
    }
}

/// What an item waits for, as the API says it: the wait, and who must act on it.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct WaitingView {
    #[serde(flatten)]
    pub what: Waiting,
    /// `reporter`, `staff` or `tester`; `null` for `blocked`, which waits for another item.
    pub on: Option<WaitsOn>,
}

impl From<Waiting> for WaitingView {
    fn from(what: Waiting) -> Self {
        WaitingView {
            on: what.on(),
            what,
        }
    }
}

/// Where an item stands: its column, or for an epic its own state, on the wire as
/// one string (`"build"`, `"open"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Standing {
    Column(State),
    Epic(EpicState),
}

impl Standing {
    /// The column; `None` for an epic.
    pub fn column(self) -> Option<State> {
        match self {
            Standing::Column(state) => Some(state),
            Standing::Epic(_) => None,
        }
    }
}

/// The epic a member belongs to, on its card: for staff, and for a reporter or tester
/// who can see the epic.
#[derive(Debug, Clone, Serialize)]
pub struct EpicRef {
    pub key: String,
    pub title: String,
}

/// An item at the other end of a follow-up: the shipped item a follow-up points at,
/// or one of the follow-ups filed from an item.
#[derive(Debug, Clone, Serialize)]
pub struct FollowUpRef {
    pub key: String,
    pub title: String,
    pub state: State,
    pub outcome: Option<String>,
    /// The release that closed it, by tag.
    pub released_version: Option<String>,
}

impl FollowUpRef {
    fn of(item: &ItemRow) -> AppResult<FollowUpRef> {
        Ok(FollowUpRef {
            key: item.key.clone(),
            title: item.title.clone(),
            state: item.column()?,
            outcome: item.outcome.clone(),
            released_version: item.released_version.clone(),
        })
    }
}

#[derive(Debug, Serialize)]
pub struct ItemSummary {
    pub key: String,
    pub title: String,
    /// `bug`, `feature`, `task`, or `epic`.
    pub kind: String,
    /// Its column, or an epic's own state: `open`, `done` or `wont_do`.
    pub state: Standing,
    /// How a closed item ended: `done` or `wont_do`; `null` for an epic, whose `state` says it.
    pub outcome: Option<String>,
    /// What it waits for in its column, when no station works on it, and who must act.
    pub waiting: Option<WaitingView>,
    /// It, or an open part of it, waits for the person reading it, and nothing works on it or
    /// its parts; or one of its parts waits for the reader's merge, whatever its
    /// siblings do (a parent follows its parts). `false` for an epic, whose progress
    /// counts its members that do.
    pub needs_you: bool,
    /// The product it is about.
    pub project: ProjectRef,
    /// `None`: internal, filed by staff without a space.
    pub space: Option<SpaceRow>,
    pub reporter: Option<PersonRef>,
    /// Station runs waiting for a runner (`queued`) or running (`leased`): the board shows
    /// the card working.
    pub jobs: Vec<JobView>,
    /// `urgent`, `high`, `normal` or `low`; a part shows its parent's, the one it
    /// runs at. Staff's working marks: `null` for reporters and testers.
    pub priority: Option<String>,
    /// What staff tagged it with, sorted; empty for reporters and testers.
    pub labels: Vec<String>,
    /// The item this one is a part of.
    pub part_of: Option<PartOfView>,
    /// Its parts, when it is split: the work is theirs, and it follows them.
    pub parts: Vec<PartView>,
    /// What its build waits for.
    pub blocked_by: Vec<WaitView>,
    /// Some link still holds its build.
    pub blocked: bool,
    /// The branch its build commits to: `thrum/ac-12`, `thrum/ac-12.1` (`cairn/…` for
    /// one filed by an earlier version).
    pub branch: String,
    /// Its decisions staff have not answered yet: 0 for reporters and testers.
    pub decisions_open: i64,
    /// The person whose own session drives it: no runner takes its jobs, nor its
    /// parts', until they release it or it lapses. A part shows its item's. Staff only: `null`
    /// for reporters and testers, for an epic, and while nobody drives it.
    pub driven: Option<crate::drive::DriveView>,
    /// The epic it belongs to; `null` for a reporter or tester who cannot see the
    /// epic (an internal one).
    pub epic: Option<EpicRef>,
    /// An epic's progress, derived on every read from the members the reader sees;
    /// `null` for other items.
    pub progress: Option<Progress>,
    /// An epic's: the reader's choice whether its members stand in the board's columns (`true`
    /// until they choose) or stay grouped on its card; `null` for other items.
    pub in_columns: Option<bool>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When it reached Close: the apps hide items closed longer ago than the org's
    /// `closed_days`. `null` while it is open, and for an epic.
    pub closed_at: Option<DateTime<Utc>>,
}

/// One member of an epic, as a row of the epic's detail, in board order.
#[derive(Debug, Serialize)]
pub struct MemberView {
    pub key: String,
    pub title: String,
    pub kind: String,
    pub state: State,
    pub outcome: Option<String>,
    /// What it waits for in its column, as its own card says (`ItemSummary.waiting`).
    pub waiting: Option<WaitingView>,
    /// It, or one of its parts, waits for the person reading the epic, and no station works on
    /// it; or one of its parts waits for their merge, whatever its siblings do: what the epic's
    /// progress counts as `needs_you`.
    pub needs_you: bool,
    /// Every link that holds its build, with how it waits: the edges the apps draw between
    /// members are those whose `key` is another member.
    pub waits: Vec<MemberWaitView>,
    /// Some link still holds its build.
    pub blocked: bool,
    /// A station is queued or running on it, or on one of its parts.
    pub working: bool,
    /// The stations queued or running on it.
    pub jobs: Vec<JobView>,
    /// How many parts it is split into.
    pub parts: usize,
}

#[derive(Debug, Serialize)]
pub struct MemberWaitView {
    pub key: String,
    pub until: WaitFor,
    pub reached: bool,
}

#[derive(Debug, Serialize)]
pub struct PartOfView {
    pub key: String,
    pub title: String,
    pub number: u32,
    pub repository: String,
    pub tasks: String,
    /// Its place in its repository's stack: `[api 1/2]`.
    pub stack: Option<StackPlace>,
    /// The part it stacks on got new commits since its last passing build.
    pub behind: bool,
    /// The branch it builds on, while the part it stacks on is not merged.
    pub base: Option<String>,
}

/// One part as a row of its item's card.
#[derive(Debug, Serialize)]
pub struct PartView {
    pub key: String,
    pub title: String,
    pub number: u32,
    pub repository: String,
    pub state: State,
    pub outcome: Option<String>,
    /// The keys of its siblings it waits for: the edges of the parts' graph.
    pub after: Vec<String>,
    /// The same edges with how each waits: `stack` or `merged`.
    pub waits: Vec<PartWaitView>,
    /// Some link still holds its build.
    pub blocked: bool,
    /// A station is queued or running on it.
    pub working: bool,
    /// The stations queued or running on it.
    pub jobs: Vec<JobView>,
    /// What it waits for in its column, as its own card says (`ItemSummary.waiting`): `merge`
    /// once its check and review passed.
    pub waiting: Option<WaitingView>,
    /// It waits for the person reading it, and nothing works on it.
    pub needs_you: bool,
    /// Its place in its repository's stack: `[api 1/2]`.
    pub stack: Option<StackPlace>,
    pub branch: String,
    /// The branch it builds on, while the part it stacks on is not merged.
    pub base: Option<String>,
    /// The part it stacks on got new commits since its last passing build.
    pub behind: bool,
    /// Its pull request, once its build opened one.
    pub pull_request: Option<LinkView>,
}

impl PartView {
    /// Its check and review passed: it waits for the merge.
    fn waits_for_merge(&self) -> bool {
        self.waiting
            .as_ref()
            .is_some_and(|w| matches!(w.what, Waiting::Merge { .. }))
    }
}

#[derive(Debug, Serialize)]
pub struct PartWaitView {
    pub key: String,
    pub until: WaitFor,
    pub reached: bool,
}

#[derive(Debug, Serialize)]
pub struct WaitView {
    pub key: String,
    pub title: String,
    pub state: State,
    pub until: WaitFor,
    pub reached: bool,
    /// Who made the link: a person, or the agent of the station that declared it.
    /// Staff's to read; absent for a link the board made when a spec's parts were filed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_by: Option<SetByView>,
    /// Why, in the words of the station that declared it; staff's to read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// On a part: the item whose link this is, which holds the part's build with its own. Dropped
    /// on that item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// Who made a "blocked by" link.
#[derive(Debug, Serialize)]
pub struct SetByView {
    /// `staff` or `agent`.
    pub kind: String,
    /// The person, for `staff`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The station whose passing artifact declared it, for `agent`: `plan` or `spec`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub station: Option<String>,
}

impl WaitView {
    /// `w` as `access` reads it; `via` the item it is inherited from.
    fn of(access: &Access, w: parts::WaitRow, via: Option<&str>) -> AppResult<WaitView> {
        let staff = access.is_staff();
        Ok(WaitView {
            reached: w.reached()?,
            state: w.state()?,
            until: w.until()?,
            set_by: w.set_by.filter(|_| staff).map(|kind| SetByView {
                kind,
                name: w.set_by_name,
                station: w.station,
            }),
            reason: w.reason.filter(|_| staff),
            via: via.map(str::to_owned),
            key: w.key,
            title: w.title,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct LinkView {
    pub kind: String,
    pub url: String,
    pub title: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct MoveView {
    /// A column; for an epic `close` (as won't do) or `open`.
    pub to: String,
    /// Stations whose latest artifact must have passed (approving a plan or a spec).
    pub requires: Vec<StationKind>,
    /// Every requirement is met.
    pub ready: bool,
    /// The caller must say why.
    pub reason: bool,
}

/// The latest artifact of one station on the item.
#[derive(Debug, Serialize)]
pub struct StationView {
    pub station: StationKind,
    pub artifact_id: Uuid,
    pub verdict: Verdict,
    pub summary: String,
    pub at: DateTime<Utc>,
    /// Staff approved this very artifact on the way.
    pub approved: bool,
}

/// A station run waiting for or held by a runner.
#[derive(Debug, Serialize)]
pub struct JobView {
    pub station: StationKind,
    pub status: String,
    pub created_at: DateTime<Utc>,
    /// Who holds it: the runner's name, or the person whose Claude Code session took it.
    pub by: Option<String>,
    /// A person's session holds it, not a runner.
    pub claimed: bool,
}

#[derive(Debug, Serialize)]
pub struct ActorView {
    pub kind: String,
    pub name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Entry {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub actor: ActorView,
    pub data: Value,
}

#[derive(Debug, sqlx::FromRow)]
struct EventRow {
    id: i64,
    created_at: DateTime<Utc>,
    kind: String,
    actor_kind: String,
    actor_name: Option<String>,
    data: Value,
}

#[derive(Debug, sqlx::FromRow)]
struct JobRow {
    station: String,
    status: String,
    created_at: DateTime<Utc>,
    by: Option<String>,
    claimed: bool,
}

#[derive(Debug, sqlx::FromRow)]
struct LatestRow {
    id: Uuid,
    station: String,
    verdict: String,
    summary: Option<String>,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct ItemView {
    #[serde(flatten)]
    pub summary: ItemSummary,
    pub body: String,
    pub contract: Option<Contract>,
    pub context: BTreeMap<String, String>,
    pub links: Vec<LinkView>,
    pub moves: Vec<MoveView>,
    /// The latest artifact of each station that ran, in life-cycle order.
    pub stations: Vec<StationView>,
    /// What staff approved on the way, by station.
    pub approved: BTreeMap<StationKind, Uuid>,
    /// Stations the caller may run again here (*send back*): staff only.
    pub reruns: Vec<StationKind>,
    /// The column's stations in order, for the card's progress.
    pub column_stations: Vec<StationKind>,
    /// What each station that runs on it runs with, and who chose it: staff only.
    pub thinking: Vec<thinking::ThinkingView>,
    /// What its stations asked staff to choose, open first, then the others newest
    /// first: staff only.
    pub decisions: Vec<decisions::DecisionView>,
    /// What happened to it; a reporter's or tester's has no decisions, no change of space, and
    /// only the epic entries about an epic and members they see.
    pub timeline: Vec<Entry>,
    /// An epic's members in board order; empty for other items.
    pub members: Vec<MemberView>,
    /// The shipped item this one follows up; `null` when it follows none up, or the
    /// reader cannot see it.
    pub follows_up: Option<FollowUpRef>,
    /// The follow-ups filed from it that the reader sees, oldest first.
    pub follow_ups: Vec<FollowUpRef>,
    /// The reader may report a problem with it (`POST /items/{key}/follow-ups`): an item, not a
    /// part or an epic, in Ship or closed as done, and the workflow lets them file.
    pub can_follow_up: bool,
    /// The item it was closed as a duplicate of, its `key` and `title` `null` when
    /// the reader cannot see it; `null` when it duplicates nothing.
    pub duplicate_of: Option<duplicates::DuplicateOfRef>,
    /// Its duplicates the reader sees, oldest first: who also reported it.
    pub duplicates: Vec<duplicates::AlsoReported>,
}

pub async fn summary(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
) -> AppResult<ItemSummary> {
    if item.is_epic() {
        return Ok(epic_summary(conn, access, item).await?.0);
    }
    let reporter = match item.reporter_id {
        Some(id) => {
            let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
            Some(PersonRef { id, name })
        }
        None => None,
    };
    let jobs = jobs_of(conn, item.id).await?;
    let mut priority = item.priority.clone();
    let part_of = match (&item.parent_id, &item.part) {
        (Some(parent_id), Some(part)) => {
            let parent = db::item_by_id(conn, *parent_id, false).await?;
            priority = parent.priority.clone();
            let siblings = parts::parts_of(conn, *parent_id).await?;
            Some(PartOfView {
                key: parent.key,
                title: parent.title,
                number: part.0.number,
                repository: part.0.repository.clone(),
                tasks: part.0.tasks.clone(),
                stack: parts::stack_places(&siblings).get(&item.id).copied(),
                behind: item.behind,
                base: parts::stack_base(conn, item).await?,
            })
        }
        _ => None,
    };
    let mut parts_view = Vec::new();
    if access.is_staff() {
        let all = parts::parts_of(conn, item.id).await?;
        let places = parts::stack_places(&all);
        for p in all {
            let jobs = jobs_of(conn, p.id).await?;
            let (number, repository) = p
                .part
                .as_ref()
                .map(|r| (r.0.number, r.0.repository.clone()))
                .unwrap_or_default();
            let mut after = Vec::new();
            let mut waits = Vec::new();
            for w in parts::waits(conn, p.id).await? {
                if w.blocker_parent == Some(item.id) {
                    waits.push(PartWaitView {
                        until: w.until()?,
                        reached: w.reached()?,
                        key: w.key.clone(),
                    });
                    after.push(w.key);
                }
            }
            let pull_request: Option<(String, String, Option<String>)> = sqlx::query_as(
                "SELECT kind, url, title FROM item_links WHERE item_id = $1 AND kind = 'pull_request' \
                 ORDER BY url LIMIT 1",
            )
            .bind(p.id)
            .fetch_optional(&mut *conn)
            .await?;
            let state = p.column()?;
            let blocked = parts::held_by(conn, p.id).await?.is_some();
            let part_waiting = if jobs.is_empty() {
                waiting(conn, access, &p, blocked).await?
            } else {
                None
            };
            parts_view.push(PartView {
                needs_you: part_waiting.as_ref().is_some_and(|w| w.needs(access, &p)),
                waiting: part_waiting.map(WaitingView::from),
                blocked,
                base: parts::stack_base(conn, &p).await?,
                stack: places.get(&p.id).copied(),
                branch: p.branch(),
                behind: p.behind,
                working: !jobs.is_empty(),
                jobs,
                key: p.key,
                title: p.title,
                number,
                repository,
                state,
                outcome: p.outcome,
                after,
                waits,
                pull_request: pull_request.map(|(kind, url, title)| LinkView { kind, url, title }),
            });
        }
    }
    let mut blocked_by = Vec::new();
    for w in parts::waits(conn, item.id).await? {
        blocked_by.push(WaitView::of(access, w, None)?);
    }
    // A part's build waits for what its item waits for too.
    if let Some((parent, inherited)) = parts::inherited_waits(conn, item.id).await? {
        for w in inherited {
            blocked_by.push(WaitView::of(access, w, Some(&parent))?);
        }
    }
    let blocked = blocked_by.iter().any(|w| !w.reached);
    let waiting = if jobs.is_empty() {
        waiting(conn, access, item, blocked).await?
    } else {
        None
    };
    // A parent follows its parts, as an epic's member row says: it needs the reader
    // when it or one of its open parts does and nothing works on it or them, or when a part
    // waits for the reader's merge, which no sibling's work holds up.
    let merge = parts_view
        .iter()
        .any(|p| p.needs_you && p.waits_for_merge());
    let needs_you = merge
        || (jobs.is_empty()
            && !parts_view.iter().any(|p| p.working)
            && (waiting.as_ref().is_some_and(|w| w.needs(access, item))
                || parts_view.iter().any(|p| p.needs_you)));
    Ok(ItemSummary {
        key: item.key.clone(),
        title: item.title.clone(),
        kind: item.kind.clone(),
        state: Standing::Column(item.column()?),
        outcome: item.outcome.clone(),
        needs_you,
        waiting: waiting.map(WaitingView::from),
        project: project_ref(conn, item).await?,
        space: match item.space_id {
            Some(id) => Some(db::space(conn, id).await?),
            None => None,
        },
        reporter,
        jobs,
        priority: access.is_staff().then_some(priority),
        labels: staff_only(access, &item.labels),
        part_of,
        parts: parts_view,
        blocked_by,
        blocked,
        branch: item.branch(),
        decisions_open: if access.is_staff() {
            decisions::open_count(conn, item).await?
        } else {
            0
        },
        driven: if access.is_staff() {
            crate::drive::of(conn, item).await?
        } else {
            None
        },
        epic: match item.epic_id {
            Some(id) => {
                let epic = db::item_by_id(conn, id, false).await?;
                access.can_see(&epic).then_some(EpicRef {
                    key: epic.key,
                    title: epic.title,
                })
            }
            None => None,
        },
        progress: None,
        in_columns: None,
        created_at: item.created_at,
        updated_at: item.updated_at,
        closed_at: item.closed_at.or_else(|| {
            (item.state.as_deref() == Some(State::Close.as_str())).then_some(item.updated_at)
        }),
    })
}

async fn project_ref(conn: &mut PgConnection, item: &ItemRow) -> AppResult<ProjectRef> {
    let p = db::project_by_id(conn, item.project_id).await?;
    Ok(ProjectRef {
        slug: p.slug,
        name: p.name,
    })
}

async fn reporter_of(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<PersonRef>> {
    let Some(id) = item.reporter_id else {
        return Ok(None);
    };
    let name: String = sqlx::query_scalar("SELECT name FROM users WHERE id = $1")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(Some(PersonRef { id, name }))
}

/// An epic's card: its own state and its progress, derived from its members; it
/// runs nothing, waits for nothing and has no parts. With it, its members as rows. A reporter
/// or tester gets only the members they see, and the state and progress of those alone: an
/// internal member is not even counted.
async fn epic_summary(
    conn: &mut PgConnection,
    access: &Access,
    epic: &ItemRow,
) -> AppResult<(ItemSummary, Vec<MemberView>)> {
    let members: Vec<ItemRow> = epics::members_of(conn, epic.id)
        .await?
        .into_iter()
        .filter(|m| access.can_see(m))
        .collect();
    let mut facts = Vec::new();
    let mut rows = Vec::new();
    for m in &members {
        let mut f = epics::facts(conn, &access.org, m).await?;
        let mut waits = Vec::new();
        for w in parts::waits(conn, m.id).await? {
            waits.push(MemberWaitView {
                until: w.until()?,
                reached: w.reached()?,
                key: w.key,
            });
        }
        let blocked = waits.iter().any(|w| !w.reached);
        let jobs = jobs_of(conn, m.id).await?;
        let waiting = if jobs.is_empty() {
            waiting(conn, access, m, blocked).await?
        } else {
            None
        };
        let parts = parts_need(conn, access, m).await?;
        f.needs_you = parts.merge
            || (!f.working && (waiting.as_ref().is_some_and(|w| w.needs(access, m)) || parts.any));
        rows.push(MemberView {
            key: m.key.clone(),
            title: m.title.clone(),
            kind: m.kind.clone(),
            state: f.standing.state,
            outcome: m.outcome.clone(),
            needs_you: f.needs_you,
            waiting: waiting.map(WaitingView::from),
            blocked,
            waits,
            working: f.working,
            jobs,
            parts: parts::parts_of(conn, m.id).await?.len(),
        });
        facts.push(f);
    }
    let standings: Vec<thrum_lifecycle::Standing> = facts.iter().map(|f| f.standing).collect();
    let state = EpicState::of(epics::closed_by_hand(epic), &standings);
    let summary = ItemSummary {
        key: epic.key.clone(),
        title: epic.title.clone(),
        kind: epic.kind.clone(),
        state: Standing::Epic(state),
        outcome: None,
        waiting: None,
        needs_you: false,
        project: project_ref(conn, epic).await?,
        space: match epic.space_id {
            Some(id) => Some(db::space(conn, id).await?),
            None => None,
        },
        reporter: reporter_of(conn, epic).await?,
        jobs: Vec::new(),
        priority: access.is_staff().then(|| epic.priority.clone()),
        labels: staff_only(access, &epic.labels),
        part_of: None,
        parts: Vec::new(),
        blocked_by: Vec::new(),
        blocked: false,
        branch: epic.branch(),
        decisions_open: 0,
        driven: None,
        epic: None,
        progress: Some(Progress::of(&facts)),
        in_columns: Some(epics::in_columns(conn, access.user.id, epic.id).await?),
        created_at: epic.created_at,
        updated_at: epic.updated_at,
        closed_at: None,
    };
    Ok((summary, rows))
}
/// The station runs queued or running on `item_id`.
async fn jobs_of(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Vec<JobView>> {
    let jobs: Vec<JobRow> = sqlx::query_as(
        "SELECT j.station, j.status, j.created_at, coalesce(u.name, r.name) AS by, \
                j.claimed_by IS NOT NULL AS claimed \
         FROM jobs j LEFT JOIN users u ON u.id = j.claimed_by LEFT JOIN runners r ON r.id = j.runner_id \
         WHERE j.item_id = $1 AND j.status IN ('queued', 'leased') ORDER BY j.created_at",
    )
    .bind(item_id)
    .fetch_all(&mut *conn)
    .await?;
    jobs.into_iter()
        .map(|j| {
            Ok(JobView {
                station: from_text(&j.station)?,
                status: j.status,
                created_at: j.created_at,
                by: j.by,
                claimed: j.claimed,
            })
        })
        .collect()
}

/// What the open parts of an item wait for, for the reader.
#[derive(Debug, Default)]
struct PartsNeed {
    /// One waits for the reader.
    any: bool,
    /// One waits for the reader's merge.
    merge: bool,
}

/// Whether an open part of `item` waits for the reader, and for their merge: staff only, as parts
/// are theirs alone.
async fn parts_need(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
) -> AppResult<PartsNeed> {
    let mut need = PartsNeed::default();
    if !access.is_staff() {
        return Ok(need);
    }
    for part in parts::parts_of(conn, item.id).await? {
        if part.column()?.is_terminal() || !jobs_of(conn, part.id).await?.is_empty() {
            continue;
        }
        let blocked = parts::held_by(conn, part.id).await?.is_some();
        let Some(w) = waiting(conn, access, &part, blocked).await? else {
            continue;
        };
        if w.needs(access, &part) {
            need.any = true;
            need.merge |= matches!(w, Waiting::Merge { .. });
        }
    }
    Ok(need)
}

/// What `item` waits for inside its column, when no station works on it.
async fn waiting(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
    blocked: bool,
) -> AppResult<Option<Waiting>> {
    let state: State = item.column()?;
    if state.is_terminal() {
        return Ok(None);
    }
    let workflow = &access.org.workflow;
    if blocked && state == State::Build {
        return Ok(Some(Waiting::Blocked));
    }
    if engine::waits_for_reporter(conn, &access.org, item).await? {
        return Ok(Some(Waiting::Reporter));
    }
    if let Some((station, verdict)) = engine::held(conn, &access.org, item).await? {
        return Ok(Some(Waiting::Held { station, verdict }));
    }
    for m in workflow.moves_from(state) {
        for station in &m.requires {
            if matches!(
                engine::latest_artifact(conn, item.id, *station).await?,
                Some((_, Verdict::Pass))
            ) {
                return Ok(Some(Waiting::Approval { station: *station }));
            }
        }
    }
    if engine::waits_for_merge(conn, &access.org, item).await? {
        // Staff's: a pull request's CI is theirs, and so is the board's merge.
        let (ci_failed, board) = if access.is_staff() {
            let project = db::project_by_id(conn, item.project_id).await?;
            let board = if project.merge_after_review {
                Some(crate::merge::waiting_plan(conn, item).await?.view())
            } else {
                None
            };
            (crate::ci::failed_on_head(conn, item.id).await?, board)
        } else {
            (Vec::new(), None)
        };
        return Ok(Some(Waiting::Merge { ci_failed, board }));
    }
    if state == State::Test {
        return Ok(Some(Waiting::Tester));
    }
    Ok(None)
}

/// Timeline kinds only staff see: decisions are staff's alone, a change of space
/// names the other space, and a suspected duplicate waits for their ruling. Epic, follow-up and duplicate events are shown by [`shows_linked_event`].
pub const STAFF_ONLY_EVENTS: [&str; 19] = [
    // A wait a plan or spec declared that the board could not apply.
    "wait_refused",
    "decision_asked",
    "decision_answered",
    "space",
    "priority",
    "labels",
    "duplicate_suspected",
    // What the board did about a runner's trouble or a budget.
    "requeued",
    "requeue_stopped",
    "budget_raised",
    // What the board did about a pull request's CI.
    "ci_rerun",
    // A merge the board could not make.
    "merge_refused",
    // A check or review older than the record, or a check that ran before CI finished, that
    // the board runs again.
    "review_rerun",
    "check_rerun",
    // Decisions a move, a close or a new run made moot.
    "decisions_dropped",
    "ci_rerun_failed",
    "ci_failed",
    // Verify waiting for a deploy, and the wait given up.
    "deploy_waiting",
    "deploy_wait_stopped",
];

/// A link a station declared or dropped: its entry carries the agent's reason, a
/// sentence about another item, so it is staff's alone. Staff's own links stay as they were.
fn is_station_wait(kind: &str, data: &Value) -> bool {
    matches!(kind, "blocked" | "unblocked") && data.get("station").is_some()
}

/// What the board's sort ran or set: staff only, like the marks it sets.
fn is_sort_event(data: &Value) -> bool {
    data.get("station").and_then(Value::as_str) == Some("sort")
        || data.get("by").and_then(Value::as_str) == Some("sort")
}

/// Labels are staff's working marks: reporters and testers read none.
fn staff_only(access: &Access, labels: &[String]) -> Vec<String> {
    if access.is_staff() {
        labels.to_vec()
    } else {
        Vec::new()
    }
}

/// Whether a reporter or tester sees an `epic_*` entry: adding and removing
/// a member when they see both the epic and the member; closing and reopening by hand on an
/// epic they read; never a reopening by itself, which a member they do not see may have caused.
/// A `follow_up` entry when they see both the origin and the follow-up, a
/// `duplicate` entry when they see both the duplicate and its original. `seen`
/// remembers what was looked up.
async fn shows_linked_event(
    conn: &mut PgConnection,
    access: &Access,
    kind: &str,
    data: &Value,
    seen: &mut BTreeMap<String, bool>,
) -> AppResult<bool> {
    let ends = match kind {
        "epic_added" | "epic_removed" => ["epic", "member"],
        "follow_up" => ["origin", "follow_up"],
        "duplicate" => ["item", "original"],
        // On the epic's own timeline, which the reader sees.
        "epic_reopened" => return Ok(data.get("because").is_none()),
        _ => return Ok(true),
    };
    for end in ends {
        let Some(key) = data[end].as_str() else {
            return Ok(false);
        };
        let visible = match seen.get(key) {
            Some(v) => *v,
            None => {
                let v = db::item_by_key(conn, key, false)
                    .await?
                    .is_some_and(|i| access.can_see(&i));
                seen.insert(key.to_owned(), v);
                v
            }
        };
        if !visible {
            return Ok(false);
        }
    }
    Ok(true)
}

async fn timeline(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
) -> AppResult<Vec<Entry>> {
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT e.id, e.created_at, e.kind, e.actor_kind, u.name AS actor_name, e.data \
         FROM events e LEFT JOIN users u ON u.id = e.actor_user_id \
         WHERE e.item_id = $1 ORDER BY e.id",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let mut seen = BTreeMap::new();
    let mut out = Vec::new();
    for e in rows {
        if !access.is_staff()
            && (STAFF_ONLY_EVENTS.contains(&e.kind.as_str())
                || is_sort_event(&e.data)
                || is_station_wait(&e.kind, &e.data)
                || !shows_linked_event(conn, access, &e.kind, &e.data, &mut seen).await?)
        {
            continue;
        }
        out.push(Entry {
            id: e.id,
            at: e.created_at,
            kind: e.kind,
            actor: ActorView {
                kind: e.actor_kind,
                name: e.actor_name,
            },
            data: e.data,
        });
    }
    Ok(out)
}

/// An epic's detail: its card, its goal, its members, its timeline, and the moves
/// staff may make: close an open epic as won't do, reopen one closed so.
async fn epic_detail(
    conn: &mut PgConnection,
    access: &Access,
    epic: &ItemRow,
) -> AppResult<ItemView> {
    let (summary, members) = epic_summary(conn, access, epic).await?;
    let moves = match summary.state {
        Standing::Epic(state) if access.is_staff() => {
            let m = EpicMove::from_state(state);
            vec![MoveView {
                to: m.as_str().to_owned(),
                requires: Vec::new(),
                ready: true,
                reason: m.needs_reason(),
            }]
        }
        _ => Vec::new(),
    };
    Ok(ItemView {
        summary,
        body: epic.body.clone(),
        contract: None,
        context: epic.context.0.clone(),
        links: Vec::new(),
        moves,
        stations: Vec::new(),
        approved: BTreeMap::new(),
        reruns: Vec::new(),
        column_stations: Vec::new(),
        thinking: Vec::new(),
        decisions: Vec::new(),
        timeline: timeline(conn, access, epic).await?,
        members,
        follows_up: None,
        follow_ups: Vec::new(),
        can_follow_up: false,
        duplicate_of: None,
        duplicates: Vec::new(),
    })
}

pub async fn detail(
    conn: &mut PgConnection,
    access: &Access,
    item: &ItemRow,
) -> AppResult<ItemView> {
    if item.is_epic() {
        return epic_detail(conn, access, item).await;
    }
    let summary = summary(conn, access, item).await?;
    let column = item.column()?;
    let links: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT kind, url, title FROM item_links WHERE item_id = $1 ORDER BY kind, url",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let latest: Vec<LatestRow> = sqlx::query_as(
        "SELECT DISTINCT ON (station) id, station, verdict, payload ->> 'summary' AS summary, created_at \
         FROM artifacts WHERE item_id = $1 ORDER BY station, created_at DESC, id DESC",
    )
    .bind(item.id)
    .fetch_all(&mut *conn)
    .await?;
    let approved = item.approved.0.clone();
    let mut stations = Vec::new();
    for row in latest {
        let station: StationKind = from_text(&row.station)?;
        if station == StationKind::Sort && !access.is_staff() {
            continue;
        }
        let id = row.id;
        stations.push(StationView {
            station,
            artifact_id: id,
            verdict: from_text(&row.verdict)?,
            summary: row.summary.unwrap_or_default(),
            at: row.created_at,
            approved: approved.get(&station) == Some(&id),
        });
    }
    stations.sort_by_key(|s| StationKind::ALL.iter().position(|k| *k == s.station));
    let passed = |kind: StationKind| {
        stations
            .iter()
            .any(|s| s.station == kind && s.verdict == Verdict::Pass)
    };
    let split = !summary.parts.is_empty() || parts::has_parts(conn, item.id).await?;
    let actor = access.role.actor();
    let moves = access
        .org
        .workflow
        .moves_from(column)
        .filter(|m| m.moved_by.contains(&actor))
        .filter(|m| !split || thrum_lifecycle::person_may_move_parent(m.from, m.to))
        .map(|m| MoveView {
            to: m.to.as_str().to_owned(),
            requires: m.requires.iter().copied().collect(),
            ready: m.requires.iter().all(|k| passed(*k)),
            reason: m.reason,
        })
        .collect();
    let column_stations: Vec<StationKind> = access
        .org
        .workflow
        .stations_in(column)
        .iter()
        .map(|s| s.station)
        .filter(|k| parts::station_runs(item, split, *k))
        .collect();
    let reruns: Vec<StationKind> = if access.is_staff() {
        column_stations
            .iter()
            .copied()
            .filter(|k| !(*k == StationKind::Build && summary.blocked))
            .collect()
    } else {
        Vec::new()
    };
    Ok(ItemView {
        summary,
        body: item.body.clone(),
        contract: item.contract.as_ref().map(|c| c.0.clone()),
        context: item.context.0.clone(),
        links: links
            .into_iter()
            .map(|(kind, url, title)| LinkView { kind, url, title })
            .collect(),
        moves,
        stations,
        column_stations,
        approved,
        reruns,
        thinking: if access.is_staff() {
            thinking::views(&access.org.workflow, item, split)
        } else {
            Vec::new()
        },
        decisions: if access.is_staff() {
            decisions::of_item(conn, item).await?
        } else {
            Vec::new()
        },
        timeline: timeline(conn, access, item).await?,
        members: Vec::new(),
        follows_up: match item.follows_up_id {
            Some(id) => {
                let origin = db::item_by_id(conn, id, false).await?;
                if access.can_see(&origin) {
                    Some(FollowUpRef::of(&origin)?)
                } else {
                    None
                }
            }
            None => None,
        },
        follow_ups: follow_ups::of(conn, item.id)
            .await?
            .iter()
            .filter(|f| access.can_see(f))
            .map(FollowUpRef::of)
            .collect::<AppResult<_>>()?,
        can_follow_up: !item.is_part()
            && thrum_lifecycle::may_follow_up(engine::standing(item)?)
            && access.org.workflow.may_file(actor).is_ok(),
        duplicate_of: duplicates::of_view(conn, access, item).await?,
        duplicates: duplicates::also_reported(conn, access, item).await?,
    })
}
