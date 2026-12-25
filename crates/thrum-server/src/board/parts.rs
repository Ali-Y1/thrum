//! Items split into parts, and items that wait for each other.
//!
//! A part is a row of its item, keyed by the item's key and its number (`AC-11.1`), with its
//! own state and one pull request, filed in Build when staff approve a spec that splits its
//! item, or when they split it by hand. A "blocked by" link holds an item's build until its
//! blocker gets to where the link says; a `stack` link between two parts in one repository
//! holds it until the lower part's build passed, and the upper part builds on its branch. A
//! parent with parts follows them: the board moves it, and moves its parts with it once it
//! ships or will not be done.

use std::collections::{BTreeMap, VecDeque};

use serde::Deserialize;
use serde_json::json;
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{
    Outcome, Standing, State, StationKind, Verdict, WaitFor, parent_follows, part_follows,
};
use thrum_protocol::{
    After, Artifact, ItemKey, Link, LinkKind, PartOf, PartPlan, PartSummary, PartWait, StackPlace,
    Wait, check_parts,
};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::db::{self, ItemRow, OrgRow, PartRow, branch_of_key, from_text, text_of};
use crate::error::{AppError, AppResult};

/// The parts of `parent_id`, by number.
pub async fn parts_of(conn: &mut PgConnection, parent_id: Uuid) -> AppResult<Vec<ItemRow>> {
    let sql = format!(
        "SELECT {} FROM items WHERE parent_id = $1 ORDER BY (part ->> 'number')::int",
        db::ITEM_COLUMNS
    );
    Ok(sqlx::query_as(&sql).bind(parent_id).fetch_all(conn).await?)
}

pub async fn has_parts(conn: &mut PgConnection, item_id: Uuid) -> AppResult<bool> {
    Ok(
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM items WHERE parent_id = $1)")
            .bind(item_id)
            .fetch_one(conn)
            .await?,
    )
}

/// Whether `station` runs on `item`: build, check and review on a part and never on a parent
/// with parts; the others the other way round.
pub fn station_runs(item: &ItemRow, split: bool, station: StationKind) -> bool {
    if item.is_epic() {
        // An epic runs no stations; its members do.
        false
    } else if item.is_part() {
        station.runs_on_part()
    } else if split {
        !station.runs_on_part()
    } else {
        true
    }
}

/// The item whose conversation `item` reads and writes: a part shares its parent's.
pub fn conversation_of(item: &ItemRow) -> Uuid {
    item.parent_id.unwrap_or(item.id)
}

// ---------------------------------------------------------------------------------------
// Waits

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WaitRow {
    pub blocker_id: Uuid,
    pub key: String,
    pub title: String,
    pub state: String,
    pub outcome: Option<String>,
    pub until: String,
    /// The item the blocker is a part of.
    pub blocker_parent: Option<Uuid>,
    /// The blocker's stored branch (a part's).
    pub branch: Option<String>,
    /// Both are parts of one item that change one repository.
    pub same_repository: bool,
    /// The blocker's build passed, or it was filed with its pull request built elsewhere.
    pub built: bool,
    /// Who made the link: `staff` or `agent`; `None` for one the board made when a
    /// spec's parts were filed.
    pub set_by: Option<String>,
    /// The person's name, for a link staff made.
    pub set_by_name: Option<String>,
    /// The station whose passing artifact declared it, for a link an agent made.
    pub station: Option<String>,
    /// Why, in the station's words.
    pub reason: Option<String>,
}

impl WaitRow {
    pub fn until(&self) -> AppResult<WaitFor> {
        from_text(&self.until)
    }

    /// The branch the blocker's build commits to.
    pub fn branch(&self) -> String {
        self.branch
            .clone()
            .unwrap_or_else(|| branch_of_key(&self.key))
    }

    /// A stack in one repository: the waiting part builds on the blocker's branch.
    pub fn stacks_here(&self) -> AppResult<bool> {
        Ok(self.until()? == WaitFor::Stack && self.same_repository)
    }

    pub fn state(&self) -> AppResult<State> {
        from_text(&self.state)
    }

    pub fn standing(&self) -> AppResult<Standing> {
        Ok(Standing {
            state: self.state()?,
            outcome: self.outcome.as_deref().map(from_text).transpose()?,
        })
    }

    pub fn reached(&self) -> AppResult<bool> {
        Ok(self
            .until()?
            .reached_by(self.standing()?, self.built, self.same_repository))
    }
}

const WAIT_COLUMNS: &str = "b.blocker_id, i.key, i.title, i.state, i.outcome, b.until, \
     i.parent_id AS blocker_parent, i.branch, \
     (i.parent_id IS NOT NULL AND i.parent_id = w.parent_id \
      AND i.part ->> 'repository' = w.part ->> 'repository') AS same_repository, \
     (EXISTS (SELECT 1 FROM artifacts a WHERE a.item_id = i.id AND a.station = 'build' \
              AND a.verdict = 'pass') \
      OR EXISTS (SELECT 1 FROM events e WHERE e.item_id = i.id AND e.kind = 'filed' \
                 AND e.data ? 'pull_request')) AS built, \
     b.set_by, (SELECT u.name FROM users u WHERE u.id = b.set_by_user) AS set_by_name, \
     b.station, b.reason";

/// What `item_id` waits for, in the order the links were made.
pub async fn waits(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Vec<WaitRow>> {
    let sql = format!(
        "SELECT {WAIT_COLUMNS} FROM item_blockers b JOIN items i ON i.id = b.blocker_id \
         JOIN items w ON w.id = b.item_id WHERE b.item_id = $1 \
         ORDER BY b.created_at, i.number, (i.part ->> 'number')::int"
    );
    Ok(sqlx::query_as(&sql).bind(item_id).fetch_all(conn).await?)
}

/// What `item_id`'s item waits for, when it is a part: the build of a split item runs on its
/// parts, so a link on the item holds each part's build too. With the item's key.
pub async fn inherited_waits(
    conn: &mut PgConnection,
    item_id: Uuid,
) -> AppResult<Option<(String, Vec<WaitRow>)>> {
    let parent: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.key FROM items i JOIN items p ON p.id = i.parent_id WHERE i.id = $1",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await?;
    match parent {
        Some((parent_id, key)) => Ok(Some((key, waits(conn, parent_id).await?))),
        None => Ok(None),
    }
}

/// Why `item_id`'s build may not start yet, or `None` when nothing holds it: its own links,
/// and for a part those of its item.
pub async fn held_by(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Option<String>> {
    let mut open = Vec::new();
    for w in waits(conn, item_id).await? {
        if !w.reached()? {
            match w.until()? {
                WaitFor::Stack => open.push(format!("{}'s build (it is {})", w.key, w.state)),
                until => open.push(format!("{} to be {until} (it is {})", w.key, w.state)),
            }
        }
    }
    if let Some((parent, inherited)) = inherited_waits(conn, item_id).await? {
        for w in inherited {
            if !w.reached()? {
                open.push(format!(
                    "{} to be {} (it is {}), as its item {parent} does",
                    w.key, w.until, w.state
                ));
            }
        }
    }
    Ok((!open.is_empty()).then(|| format!("it waits for {}", open.join(" and "))))
}

/// Refuse to run `station` on `item` when it does not run there: a parent's work is in its
/// parts, a part is verified and released with its parent, and a blocked item's build waits.
pub async fn refuse_station(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<()> {
    let split = has_parts(conn, item.id).await?;
    if !station_runs(item, split, station) {
        let why = if item.is_epic() {
            "an epic runs no stations; its members do"
        } else if item.is_part() {
            "a part is verified, released and closed with the item it belongs to"
        } else {
            "its work is in its parts"
        };
        return Err(AppError::invalid(
            format!("the {station} station does not run on {}: {why}", item.key),
            Vec::new(),
        ));
    }
    if station == StationKind::Build {
        if let Some(why) = held_by(conn, item.id).await? {
            return Err(AppError::conflict(format!(
                "{}'s build waits: {why}. Drop the link once it is met (thrumctl unblock).",
                item.key
            )));
        }
    }
    Ok(())
}

/// Every item `item_id` waits for, directly or through others.
async fn reaches(conn: &mut PgConnection, from: Uuid, target: Uuid) -> AppResult<bool> {
    let found: bool = sqlx::query_scalar(
        "WITH RECURSIVE up(id) AS ( \
             SELECT blocker_id FROM item_blockers WHERE item_id = $1 \
             UNION SELECT b.blocker_id FROM item_blockers b JOIN up ON b.item_id = up.id) \
         SELECT EXISTS (SELECT 1 FROM up WHERE id = $2)",
    )
    .bind(from)
    .bind(target)
    .fetch_one(conn)
    .await?;
    Ok(found)
}

/// A station's passing artifact that declared a link: which station, which artifact,
/// and why in its words.
#[derive(Debug, Clone, Copy)]
pub struct Declared<'a> {
    pub station: StationKind,
    pub artifact_id: Uuid,
    pub reason: &'a str,
}

/// Staff link two items, or a plan or spec declares the link (`declared`): `item`
/// waits until `blocker` gets to `until`, or builds on it (a `stack`, between parts of one
/// item). A link already there takes the new kind, and whoever sets it now. A queued build of
/// `item`, or of one of its parts, that no one took yet is cancelled while the link holds it;
/// one already running finishes. A link that no longer holds it lets its build start.
pub async fn block(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    blocker: &ItemRow,
    until: WaitFor,
    actor: Actor,
    declared: Option<Declared<'_>>,
) -> AppResult<()> {
    let refuse = |why: String| Err(AppError::invalid(why, Vec::new()));
    // Blockers order an epic's members; an epic itself builds nothing.
    if let Some(epic) = [item, blocker].into_iter().find(|i| i.is_epic()) {
        return refuse(format!(
            "{} is an epic: it waits for nothing and holds nothing; link its members",
            epic.key
        ));
    }
    if blocker.org_id != item.org_id {
        return refuse(format!("{} is in another org", blocker.key));
    }
    if blocker.id == item.id {
        return refuse(format!("{} cannot wait for itself", item.key));
    }
    if item.parent_id == Some(blocker.id) || blocker.parent_id == Some(item.id) {
        return refuse(format!(
            "{} and {} are a part and its item: the item follows its parts already",
            item.key, blocker.key
        ));
    }
    let siblings = item.is_part() && item.parent_id == blocker.parent_id;
    if siblings && !until.allowed_between_parts() {
        return refuse(format!(
            "{} and {} are parts of one item, verified and released together: a part stacks \
             on a sibling or waits for it to be merged only",
            item.key, blocker.key
        ));
    }
    if until == WaitFor::Stack && !siblings {
        return refuse(format!(
            "{} cannot stack on {}: a part stacks on another part of its item",
            item.key, blocker.key
        ));
    }
    if until == WaitFor::Stack && repository(item) == repository(blocker) {
        for w in waits(conn, item.id).await? {
            if w.blocker_id != blocker.id && w.stacks_here()? {
                return refuse(format!(
                    "{} already stacks on {} in {}; it builds on one branch",
                    item.key,
                    w.key,
                    repository(item).unwrap_or_default()
                ));
            }
        }
    }
    if reaches(conn, blocker.id, item.id).await? {
        return refuse(format!(
            "{} already waits for {}: the two would wait for each other",
            blocker.key, item.key
        ));
    }
    // Who set it: a person, or the agent of the station that declared it.
    let set_by = match (actor.kind, declared) {
        (_, Some(_)) => Some("agent"),
        (kind, None) if kind.is_person() => Some("staff"),
        _ => None,
    };
    sqlx::query(
        "INSERT INTO item_blockers \
             (item_id, blocker_id, until, set_by, set_by_user, station, artifact_id, reason) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (item_id, blocker_id) DO UPDATE SET until = EXCLUDED.until, \
             set_by = EXCLUDED.set_by, set_by_user = EXCLUDED.set_by_user, \
             station = EXCLUDED.station, artifact_id = EXCLUDED.artifact_id, \
             reason = EXCLUDED.reason",
    )
    .bind(item.id)
    .bind(blocker.id)
    .bind(until.as_str())
    .bind(set_by)
    .bind(actor.user_id)
    .bind(declared.map(|d| d.station.as_str()))
    .bind(declared.map(|d| d.artifact_id))
    .bind(declared.map(|d| d.reason.trim()))
    .execute(&mut *conn)
    .await?;
    let mut data = json!({ "by": blocker.key, "until": until });
    if let Some(d) = declared {
        data["station"] = json!(d.station);
        data["artifact_id"] = json!(d.artifact_id);
        data["reason"] = json!(d.reason.trim());
    }
    engine::event(conn, item.id, "blocked", actor, data).await?;
    // The build runs on the item, or on its parts when it is split.
    let mut builds = vec![item.id];
    builds.extend(parts_of(conn, item.id).await?.iter().map(|p| p.id));
    for id in builds {
        if held_by(conn, id).await?.is_some() {
            sqlx::query(
                "UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now() \
                 WHERE item_id = $1 AND station = $2 AND status = 'queued'",
            )
            .bind(id)
            .bind(StationKind::Build.as_str())
            .execute(&mut *conn)
            .await?;
        } else {
            start_if_ready(conn, org, id).await?;
        }
    }
    Ok(())
}

/// The repository a part changes.
fn repository(item: &ItemRow) -> Option<&str> {
    item.part.as_ref().map(|p| p.0.repository.as_str())
}

/// Staff drop a link, with the reason ("api#318 is merged"): the by-hand route while the
/// forge cannot tell the board. The item's build starts when nothing else holds it.
pub async fn unblock(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    blocker: &ItemRow,
    reason: &str,
    actor: Actor,
) -> AppResult<()> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(AppError::invalid(
            "dropping a link needs a reason",
            Vec::new(),
        ));
    }
    let gone = sqlx::query("DELETE FROM item_blockers WHERE item_id = $1 AND blocker_id = $2")
        .bind(item.id)
        .bind(blocker.id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if gone == 0 {
        return Err(AppError::not_found(format!(
            "{} does not wait for {}",
            item.key, blocker.key
        )));
    }
    engine::event(
        conn,
        item.id,
        "unblocked",
        actor,
        json!({ "by": blocker.key, "reason": reason }),
    )
    .await?;
    start_waiting(conn, org, item.id).await?;
    Ok(())
}

/// A link that held `item_id` is gone or met: its build starts when nothing else holds it, and
/// so do the builds of its parts, which waited with it.
async fn start_waiting(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<()> {
    start_if_ready(conn, org, item_id).await?;
    for part in parts_of(conn, item_id).await? {
        start_if_ready(conn, org, part.id).await?;
    }
    Ok(())
}

/// A passing plan or spec says what its item's build waits for: the board applies
/// each wait as a link the agent set, in the artifact's transaction. One it cannot apply (no
/// such item in the org, an epic, the item's own part or parent, two items that would wait for
/// each other) is said on the timeline (`wait_refused`) and never refuses the artifact. The
/// station's waits are its own: one an earlier run of it declared and this run no longer names
/// is dropped; a link staff made or changed is never touched.
pub async fn declare_waits(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if !artifact.may_declare_waits() {
        return Ok(());
    }
    let station = artifact.station.kind;
    let mut named = Vec::new();
    for w in &artifact.waits_for {
        let key = w.key.to_string();
        let until = WaitFor::from(w.until);
        let blocker = db::item_by_key(conn, &key, false)
            .await?
            .filter(|b| b.org_id == item.org_id);
        let refused = match blocker {
            None => Some(format!("no item {key} in this org")),
            Some(blocker) => {
                named.push(blocker.id);
                let declared = Declared {
                    station,
                    artifact_id: artifact.id,
                    reason: &w.reason,
                };
                let applied = block(
                    conn,
                    org,
                    item,
                    &blocker,
                    until,
                    Actor::agent(),
                    Some(declared),
                )
                .await;
                match applied {
                    Ok(()) => None,
                    // What `block` refuses of a link, it refuses before it writes anything.
                    Err(e) if e.kind == crate::error::ErrorKind::Invalid => Some(e.message),
                    Err(e) => return Err(e),
                }
            }
        };
        if let Some(why) = refused {
            engine::system_event(
                conn,
                item.id,
                "wait_refused",
                json!({
                    "by": key, "until": until, "station": station,
                    "artifact_id": artifact.id, "reason": w.reason.trim(), "why": why,
                }),
            )
            .await?;
        }
    }
    // What this station declared before and no longer names.
    let stale: Vec<(Uuid, String)> = sqlx::query_as(
        "DELETE FROM item_blockers b USING items i \
         WHERE b.item_id = $1 AND b.set_by = 'agent' AND b.station = $2 \
           AND NOT (b.blocker_id = ANY($3)) AND i.id = b.blocker_id \
         RETURNING b.blocker_id, i.key",
    )
    .bind(item.id)
    .bind(station.as_str())
    .bind(&named)
    .fetch_all(&mut *conn)
    .await?;
    for (_, key) in &stale {
        engine::event(
            conn,
            item.id,
            "unblocked",
            Actor::agent(),
            json!({
                "by": key, "station": station, "artifact_id": artifact.id,
                "reason": format!("the {station} no longer names it"),
            }),
        )
        .await?;
    }
    if !stale.is_empty() {
        start_waiting(conn, org, item.id).await?;
    }
    Ok(())
}

/// Queue `item_id`'s build when it is in Build, nothing holds it, the build runs on it, and it
/// has neither an open run nor an earlier result.
async fn start_if_ready(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<bool> {
    let item = db::item_by_id(conn, item_id, false).await?;
    if item.column()? != State::Build
        || !station_runs(&item, has_parts(conn, item.id).await?, StationKind::Build)
        || held_by(conn, item.id).await?.is_some()
    {
        return Ok(false);
    }
    let built: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM jobs WHERE item_id = $1 AND station = $2 \
                        AND status IN ('queued', 'leased')) \
             OR EXISTS (SELECT 1 FROM artifacts WHERE item_id = $1 AND station = $2)",
    )
    .bind(item.id)
    .bind(StationKind::Build.as_str())
    .fetch_one(&mut *conn)
    .await?;
    if built {
        return Ok(false);
    }
    let Ok((place, step)) = engine::station_here(org, State::Build, StationKind::Build) else {
        return Ok(false);
    };
    let queued = engine::queue_job(conn, org, item.id, State::Build, place, &step, None).await?;
    Ok(queued.is_some())
}

// ---------------------------------------------------------------------------------------
// Stacks

/// `item_id`'s build passed: it is no longer behind, and the parts stacked on it in its
/// repository may start.
pub async fn built(conn: &mut PgConnection, org: &OrgRow, item_id: Uuid) -> AppResult<()> {
    let caught_up = sqlx::query("UPDATE items SET behind = false WHERE id = $1 AND behind")
        .bind(item_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if caught_up > 0 {
        engine::system_event(conn, item_id, "caught_up", json!({})).await?;
    }
    let dependents: Vec<Uuid> =
        sqlx::query_scalar("SELECT item_id FROM item_blockers WHERE blocker_id = $1")
            .bind(item_id)
            .fetch_all(&mut *conn)
            .await?;
    for d in dependents {
        start_waiting(conn, org, d).await?;
    }
    Ok(())
}

/// The branch `item` builds on and its pull request targets: the branch of the part it
/// stacks on in its repository, until that part is merged. `None`: the default branch.
pub async fn stack_base(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<String>> {
    if !item.is_part() {
        return Ok(None);
    }
    for w in waits(conn, item.id).await? {
        let at = w.standing()?;
        if w.stacks_here()? && !at.is_merged() && !at.is_wont_do() {
            return Ok(Some(w.branch()));
        }
    }
    Ok(None)
}

/// The open parts that stack on `item_id` in its repository.
pub async fn stacked_on(conn: &mut PgConnection, item_id: Uuid) -> AppResult<Vec<ItemRow>> {
    let sql = format!(
        "SELECT {} FROM items w WHERE w.id IN ( \
             SELECT b.item_id FROM item_blockers b JOIN items i ON i.id = b.blocker_id \
             JOIN items d ON d.id = b.item_id \
             WHERE b.blocker_id = $1 AND b.until = 'stack' AND i.parent_id = d.parent_id \
               AND i.part ->> 'repository' = d.part ->> 'repository') \
           AND w.state <> 'close' ORDER BY (w.part ->> 'number')::int",
        db::ITEM_COLUMNS
            .split(", ")
            .map(|c| format!("w.{c}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok(sqlx::query_as(&sql).bind(item_id).fetch_all(conn).await?)
}

/// `item`'s pull request got new commits: the parts stacked on it that were built are behind
/// it, and their next build merges it in first.
pub async fn lower_changed(
    conn: &mut PgConnection,
    item: &ItemRow,
    url: Option<&str>,
) -> AppResult<()> {
    for d in stacked_on(conn, item.id).await? {
        let built: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM artifacts WHERE item_id = $1 AND station = 'build' \
                            AND verdict = 'pass')",
        )
        .bind(d.id)
        .fetch_one(&mut *conn)
        .await?;
        if !built || d.behind {
            continue;
        }
        sqlx::query("UPDATE items SET behind = true WHERE id = $1")
            .bind(d.id)
            .execute(&mut *conn)
            .await?;
        engine::system_event(conn, d.id, "behind", json!({ "by": item.key, "url": url })).await?;
    }
    Ok(())
}

/// Each part's place among its parent's parts in its repository, in number order.
pub fn stack_places(parts: &[ItemRow]) -> BTreeMap<Uuid, StackPlace> {
    let mut by_repository: BTreeMap<&str, Vec<Uuid>> = BTreeMap::new();
    for p in parts {
        if let Some(part) = &p.part {
            by_repository
                .entry(part.0.repository.as_str())
                .or_default()
                .push(p.id);
        }
    }
    let mut places = BTreeMap::new();
    for ids in by_repository.values() {
        let size = u32::try_from(ids.len()).unwrap_or(u32::MAX);
        for (i, id) in ids.iter().enumerate() {
            let index = u32::try_from(i + 1).unwrap_or(u32::MAX);
            places.insert(*id, StackPlace { index, size });
        }
    }
    places
}

// ---------------------------------------------------------------------------------------
// Splitting

/// A part as staff give it when they split an item by hand: a [`PartPlan`], and the pull
/// request the item already has that this part takes over.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewPart {
    pub title: String,
    pub repository: String,
    pub tasks: String,
    #[serde(default)]
    pub after: Vec<NewAfter>,
    #[serde(default)]
    pub pull_request: Option<String>,
}

/// A part a hand-split part waits for: a bare number waits for it to be merged,
/// `{part, wait}` says how.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum NewAfter {
    Merged(u32),
    Wait(After),
}

impl NewPart {
    fn plan(&self) -> PartPlan {
        PartPlan {
            title: self.title.trim().to_owned(),
            repository: self.repository.trim().to_owned(),
            tasks: self.tasks.trim().to_owned(),
            after: self
                .after
                .iter()
                .map(|a| match *a {
                    NewAfter::Merged(n) => After::merged(n),
                    NewAfter::Wait(a) => a,
                })
                .collect(),
            thinking: None,
        }
    }
}

/// File `plans` as parts of `parent`, numbered after the `existing` parts it has and keyed
/// by it (`AC-11.1`), and link each to the parts it waits for. Each part's build starts from
/// the thinking `spec_id` asked for it. Starts nothing.
#[allow(clippy::too_many_arguments)]
async fn file_parts(
    conn: &mut PgConnection,
    org: &OrgRow,
    parent: &ItemRow,
    plans: &[PartPlan],
    existing: &[ItemRow],
    spec_id: Option<Uuid>,
    actor: Actor,
    built: &[BuiltElsewhere],
) -> AppResult<Vec<ItemRow>> {
    if parent.is_part() {
        return Err(AppError::invalid(
            format!("{} is a part itself; a part is not split again", parent.key),
            Vec::new(),
        ));
    }
    let first = u32::try_from(existing.len()).unwrap_or(u32::MAX);
    let mut problems: Vec<String> = check_parts(plans, first)
        .iter()
        .map(ToString::to_string)
        .collect();
    // A part changes one of its parent's project's repositories.
    let repositories: Vec<String> =
        sqlx::query_scalar("SELECT name FROM repositories WHERE project_id = $1")
            .bind(parent.project_id)
            .fetch_all(&mut *conn)
            .await?;
    for (i, p) in plans.iter().enumerate() {
        if !repositories.iter().any(|r| *r == p.repository.trim()) {
            problems.push(format!(
                "part {}: {:?} is not one of the project's repositories",
                first as usize + i + 1,
                p.repository
            ));
        }
    }
    let mut by_number: BTreeMap<u32, (Uuid, String, String)> = BTreeMap::new();
    for e in existing {
        if let Some(part) = &e.part {
            by_number.insert(
                part.0.number,
                (e.id, e.key.clone(), part.0.repository.clone()),
            );
        }
    }
    // A stack on an existing part of the same repository counts too: a part builds on one
    // branch (check_parts cannot see the existing parts' repositories).
    for (i, p) in plans.iter().enumerate() {
        let stacked = p
            .after
            .iter()
            .filter(|a| a.wait == PartWait::Stack)
            .filter(|a| {
                let n = a.part;
                if n <= first {
                    by_number
                        .get(&n)
                        .is_some_and(|(_, _, r)| r == p.repository.trim())
                } else {
                    plans
                        .get((n - first - 1) as usize)
                        .is_some_and(|o| o.repository.trim() == p.repository.trim())
                }
            })
            .count();
        let only_new = p
            .after
            .iter()
            .filter(|a| a.wait == PartWait::Stack && a.part > first)
            .filter(|a| {
                plans
                    .get((a.part - first - 1) as usize)
                    .is_some_and(|o| o.repository.trim() == p.repository.trim())
            })
            .count();
        if stacked > 1 && only_new <= 1 {
            problems.push(format!(
                "part {} stacks on two parts in {:?}; it builds on one branch",
                first as usize + i + 1,
                p.repository.trim()
            ));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the parts were refused", problems));
    }
    let mut filed = Vec::new();
    for (i, plan) in plans.iter().enumerate() {
        let number = first + i as u32 + 1;
        let id = Uuid::new_v4();
        let elsewhere = built.get(i);
        let key = parse_key(&parent.key)?
            .part_key(number)
            .map_err(|e| AppError::internal(format!("part key: {e}")))?
            .to_string();
        let part = PartRow {
            number,
            repository: plan.repository.trim().to_owned(),
            tasks: plan.tasks.trim().to_owned(),
        };
        // A part built elsewhere stands in Review with its pull request, on its branch.
        let state = match elsewhere {
            Some(_) => State::Review,
            None => State::Build,
        };
        let branch = elsewhere
            .and_then(|b| b.head.clone())
            .unwrap_or_else(|| branch_of_key(&key));
        sqlx::query(
            "INSERT INTO items (id, org_id, number, key, project_id, space_id, reporter_id, kind, title, body, \
                                state, contract, approved, parent_id, part, branch) \
             VALUES ($1, $2, $3, $4, $5, $6, NULL, 'task', $7, $8, $9, $10, $11, $12, $13, $14)",
        )
        .bind(id)
        .bind(org.id)
        .bind(parent.number)
        .bind(&key)
        .bind(parent.project_id)
        .bind(parent.space_id)
        .bind(plan.title.trim())
        .bind(format!(
            "Part {number} of {}: {}\n\nRepository: {}\n\n{}",
            parent.key,
            parent.title,
            part.repository,
            part.tasks
        ))
        .bind(state.as_str())
        .bind(parent.contract.as_ref())
        .bind(&parent.approved)
        .bind(parent.id)
        .bind(Json(&part))
        .bind(branch)
        .execute(&mut *conn)
        .await?;
        crate::board::thinking::inherit_build(conn, parent, id, plan.thinking.as_ref(), spec_id)
            .await?;
        let mut data = json!({ "state": state, "part_of": parent.key, "number": number });
        if let Some(b) = elsewhere {
            engine::link(conn, id, LinkKind::PullRequest, &b.url, None).await?;
            data["pull_request"] = json!(b.url);
            if b.draft {
                data["drafts"] = json!([b.url]);
            }
        }
        engine::event(conn, id, "filed", actor, data).await?;
        by_number.insert(number, (id, key, part.repository.clone()));
        filed.push(id);
    }
    let mut summary = Vec::new();
    for (i, plan) in plans.iter().enumerate() {
        let number = first + i as u32 + 1;
        let (id, key, _) = by_number[&number].clone();
        let mut after = Vec::new();
        let mut waits = Vec::new();
        for a in &plan.after {
            let (blocker_id, blocker_key, _) = by_number[&a.part].clone();
            let until = match a.wait {
                PartWait::Stack => WaitFor::Stack,
                PartWait::Merged => WaitFor::Merged,
            };
            sqlx::query(
                "INSERT INTO item_blockers (item_id, blocker_id, until) VALUES ($1, $2, $3)",
            )
            .bind(id)
            .bind(blocker_id)
            .bind(until.as_str())
            .execute(&mut *conn)
            .await?;
            waits.push(json!({ "key": blocker_key, "until": until }));
            after.push(blocker_key);
        }
        summary.push(json!({
            "key": key, "number": number, "title": plan.title.trim(),
            "repository": plan.repository.trim(), "after": after, "waits": waits,
        }));
    }
    engine::event(conn, parent.id, "split", actor, json!({ "parts": summary })).await?;
    let mut rows = Vec::new();
    for id in filed {
        rows.push(db::item_by_id(conn, id, false).await?);
    }
    Ok(rows)
}

/// The parent no longer builds, checks or reviews: its open runs of those are moot.
async fn cancel_parent_runs(conn: &mut PgConnection, parent_id: Uuid) -> AppResult<()> {
    let moot: Vec<String> = StationKind::ALL
        .iter()
        .filter(|k| k.runs_on_part())
        .map(|k| k.as_str().to_owned())
        .collect();
    sqlx::query(
        "UPDATE jobs SET status = 'cancelled', token_hash = NULL, finished_at = now() \
         WHERE item_id = $1 AND station = ANY($2) AND status IN ('queued', 'leased')",
    )
    .bind(parent_id)
    .bind(&moot)
    .execute(conn)
    .await?;
    Ok(())
}

/// Staff approved `item`'s spec: when it splits the item, file its parts and start the ones
/// that wait for nothing. Returns whether it split.
pub async fn split_from_spec(
    conn: &mut PgConnection,
    org: &OrgRow,
    item_id: Uuid,
    actor: Actor,
) -> AppResult<bool> {
    let item = db::item_by_id(conn, item_id, false).await?;
    let Some(spec_id) = item.approved.0.get(&StationKind::Spec).copied() else {
        return Ok(false);
    };
    if item.is_part() || has_parts(conn, item.id).await? {
        return Ok(false);
    }
    let spec: Option<Json<Artifact>> =
        sqlx::query_scalar("SELECT payload FROM artifacts WHERE id = $1 AND item_id = $2")
            .bind(spec_id)
            .bind(item.id)
            .fetch_optional(&mut *conn)
            .await?;
    let Some(Json(spec)) = spec else {
        return Ok(false);
    };
    if spec.parts.is_empty() || spec.verdict != Verdict::Pass {
        return Ok(false);
    }
    let parts = file_parts(
        conn,
        org,
        &item,
        &spec.parts,
        &[],
        Some(spec.id),
        actor,
        &[],
    )
    .await?;
    cancel_parent_runs(conn, item.id).await?;
    for p in &parts {
        start_if_ready(conn, org, p.id).await?;
    }
    Ok(true)
}

/// Staff split `item` by hand, or add parts to one already split. A part that names a pull
/// request the item links takes it over; its build does not run again.
pub async fn split_by_hand(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    parts: &[NewPart],
    actor: Actor,
) -> AppResult<Vec<ItemRow>> {
    let state: State = item.column()?;
    if state != State::Build {
        return Err(AppError::invalid(
            format!(
                "{} is in {state}: an item is split in Build, once its spec is approved",
                item.key
            ),
            Vec::new(),
        ));
    }
    let linked: Vec<String> =
        sqlx::query_scalar("SELECT url FROM item_links WHERE item_id = $1 AND kind = $2")
            .bind(item.id)
            .bind(text_of(LinkKind::PullRequest))
            .fetch_all(&mut *conn)
            .await?;
    let mut problems = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if let Some(url) = &p.pull_request {
            if !linked.iter().any(|l| l == url.trim()) {
                problems.push(format!(
                    "part {}: {url} is not a pull request of {}",
                    i + 1,
                    item.key
                ));
            }
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the parts were refused", problems));
    }
    let existing = parts_of(conn, item.id).await?;
    let plans: Vec<PartPlan> = parts.iter().map(NewPart::plan).collect();
    let filed = file_parts(conn, org, item, &plans, &existing, None, actor, &[]).await?;
    cancel_parent_runs(conn, item.id).await?;
    for (new, row) in parts.iter().zip(&filed) {
        let Some(url) = new.pull_request.as_deref().map(str::trim) else {
            start_if_ready(conn, org, row.id).await?;
            continue;
        };
        let title: Option<String> = sqlx::query_scalar(
            "DELETE FROM item_links WHERE item_id = $1 AND kind = $2 AND url = $3 RETURNING title",
        )
        .bind(item.id)
        .bind(text_of(LinkKind::PullRequest))
        .bind(url)
        .fetch_optional(&mut *conn)
        .await?
        .flatten();
        engine::link(conn, row.id, LinkKind::PullRequest, url, title.as_deref()).await?;
    }
    settle(conn, org, item.id).await?;
    let mut rows = Vec::new();
    for row in filed {
        rows.push(db::item_by_id(conn, row.id, false).await?);
    }
    Ok(rows)
}

/// A part's pull request, built outside the board.
#[derive(Debug, Clone)]
pub struct BuiltElsewhere {
    pub url: String,
    /// Its branch, when the board read it on GitHub.
    pub head: Option<String>,
    /// GitHub said it is a draft: it holds the part's check until it is ready.
    pub draft: bool,
}

/// Staff moved `parent`, whose work was built in a session of their own, into Review naming
/// several pull requests: file one part per pull request, `plans[i]` taking
/// `built[i]`, each standing in Review on its pull request's branch. Starts nothing; the move
/// takes the parent to Build and starts the parts' checks.
pub async fn split_built_elsewhere(
    conn: &mut PgConnection,
    org: &OrgRow,
    parent: &ItemRow,
    plans: &[PartPlan],
    built: &[BuiltElsewhere],
    actor: Actor,
) -> AppResult<Vec<ItemRow>> {
    if has_parts(conn, parent.id).await? {
        return Err(AppError::invalid(
            format!("{} has parts already", parent.key),
            Vec::new(),
        ));
    }
    let filed = file_parts(conn, org, parent, plans, &[], None, actor, built).await?;
    cancel_parent_runs(conn, parent.id).await?;
    Ok(filed)
}

// ---------------------------------------------------------------------------------------
// Following

/// After `moved` changed state: start the builds it no longer holds, move its parent after
/// its parts, and its parts after it, until nothing more moves.
pub async fn settle(conn: &mut PgConnection, org: &OrgRow, moved: Uuid) -> AppResult<()> {
    let mut todo = VecDeque::from([moved]);
    let mut steps = 0;
    while let Some(id) = todo.pop_front() {
        steps += 1;
        if steps > 4 * MAX_STEPS {
            return Err(AppError::internal("the parts of an item kept moving"));
        }
        let dependents: Vec<Uuid> =
            sqlx::query_scalar("SELECT item_id FROM item_blockers WHERE blocker_id = $1")
                .bind(id)
                .fetch_all(&mut *conn)
                .await?;
        for d in dependents {
            start_waiting(conn, org, d).await?;
        }
        let item = db::item_by_id(conn, id, false).await?;
        if let Some(parent_id) = item.parent_id {
            let parent = db::item_by_id(conn, parent_id, true).await?;
            let standings: Vec<Standing> = parts_of(conn, parent_id)
                .await?
                .iter()
                .map(engine::standing)
                .collect::<AppResult<_>>()?;
            if let Some(to) = parent_follows(engine::standing(&parent)?, &standings) {
                follow(conn, org, &parent, to, &item.key).await?;
                todo.push_back(parent_id);
            }
        }
        let at = engine::standing(&item)?;
        for part in parts_of(conn, id).await? {
            if let Some(to) = part_follows(at, engine::standing(&part)?) {
                follow(conn, org, &part, to, &item.key).await?;
                todo.push_back(part.id);
            }
        }
    }
    Ok(())
}

/// The most items one change moves through its parts: a parent and its parts.
const MAX_STEPS: usize = thrum_protocol::MAX_PARTS + 1;

/// Move `item` to `to` because `because` moved: the board's move, outside the workflow's
/// moves, and the first station of the column entered that runs on this kind of item.
async fn follow(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    to: Standing,
    because: &str,
) -> AppResult<()> {
    let before = engine::standing(item)?;
    let from: State = item.column()?;
    sqlx::query(
        "UPDATE items SET state = $2, outcome = $3, updated_at = now(), \
         closed_at = CASE WHEN $2 = 'close' THEN coalesce(closed_at, now()) END, \
         behind = behind AND $2 NOT IN ('test', 'ship', 'close') WHERE id = $1",
    )
    .bind(item.id)
    .bind(to.state.as_str())
    .bind(to.outcome.map(Outcome::as_str))
    .execute(&mut *conn)
    .await?;
    engine::cancel_column_runs(conn, item.id, from).await?;
    crate::board::decisions::left_column(conn, org, item.id, from, to.state).await?;
    if to.is_done() {
        crate::triage::examples::confirm(conn, item.id).await?;
        sqlx::query(
            "UPDATE items SET released_version = ( \
                 SELECT released_version FROM items WHERE parent_id = $1 \
                 AND released_version IS NOT NULL ORDER BY updated_at DESC LIMIT 1) \
             WHERE id = $1 AND released_version IS NULL",
        )
        .bind(item.id)
        .execute(&mut *conn)
        .await?;
    }
    let mut data = json!({ "from": from, "to": to.state, "follows": because });
    if let Some(outcome) = to.outcome {
        data["outcome"] = json!(outcome);
    }
    engine::system_event(conn, item.id, "moved", data).await?;
    crate::board::epics::member_moved(conn, item.id, before).await?;
    crate::triage::duplicates::original_moved(conn, item.id, to.state).await?;
    engine::start_column(conn, org, item.id, None).await
}

// ---------------------------------------------------------------------------------------
// What a job carries

fn links_of(rows: Vec<(String, String, Option<String>)>) -> Vec<Link> {
    rows.into_iter()
        .filter_map(|(kind, url, title)| {
            Some(Link {
                kind: from_text(&kind).ok()?,
                url: url.parse().ok()?,
                title,
            })
        })
        .collect()
}

async fn summaries(conn: &mut PgConnection, parent_id: Uuid) -> AppResult<Vec<PartSummary>> {
    let mut out = Vec::new();
    let all = parts_of(conn, parent_id).await?;
    let places = stack_places(&all);
    for p in all {
        let links: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT kind, url, title FROM item_links WHERE item_id = $1 ORDER BY kind, url",
        )
        .bind(p.id)
        .fetch_all(&mut *conn)
        .await?;
        let part = p
            .part
            .as_ref()
            .ok_or_else(|| AppError::internal("a part without its share"))?;
        out.push(PartSummary {
            key: parse_key(&p.key)?,
            number: part.0.number,
            title: p.title.clone(),
            repository: part.0.repository.clone(),
            stack: places.get(&p.id).copied(),
            state: p.column()?,
            links: links_of(links),
        });
    }
    Ok(out)
}

fn parse_key(key: &str) -> AppResult<ItemKey> {
    key.parse()
        .map_err(|e| AppError::internal(format!("stored key: {e}")))
}

/// What a job on `item` carries about parts: the item it is a part of, its own parts, and
/// what it waits for.
pub async fn snapshot(
    conn: &mut PgConnection,
    item: &ItemRow,
) -> AppResult<(Option<PartOf>, Vec<PartSummary>, Vec<Wait>)> {
    let part_of = match (&item.parent_id, &item.part) {
        (Some(parent_id), Some(part)) => {
            let parent = db::item_by_id(conn, *parent_id, false).await?;
            let all = summaries(conn, *parent_id).await?;
            let stack = all
                .iter()
                .find(|s| s.key.to_string() == item.key)
                .and_then(|s| s.stack);
            let siblings = all
                .into_iter()
                .filter(|s| s.key.to_string() != item.key)
                .collect();
            Some(PartOf {
                parent: parse_key(&parent.key)?,
                parent_title: parent.title,
                number: part.0.number,
                repository: part.0.repository.clone(),
                tasks: part.0.tasks.clone(),
                stack,
                behind: item.behind,
                siblings,
            })
        }
        _ => None,
    };
    let parts = summaries(conn, item.id).await?;
    let mut blocked_by = Vec::new();
    for w in waits(conn, item.id).await? {
        blocked_by.push(Wait {
            key: parse_key(&w.key)?,
            until: w.until()?,
            state: w.state()?,
            reached: w.reached()?,
        });
    }
    Ok((part_of, parts, blocked_by))
}
