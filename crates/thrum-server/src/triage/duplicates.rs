//! Duplicates: every report is an item, and a triage (or staff) rules one a
//! duplicate of another, its original. By where the original stands
//! (`thrum_lifecycle::ruling`):
//!
//! - open, or closed as won't do: the report closes as won't do with `duplicate_of_id`, its
//!   evidence goes to the original's conversation (same space or internal only), and its
//!   reporter hears in their own conversation when the original ships or closes;
//! - closed as done: a possible regression, never closed: it follows the original up and waits for staff.
//!
//! A triage that only suspects one (`needs_human`) leaves a `duplicate_suspected` entry. After
//! each triage, the board looks for the same problem outside the item's space, where the
//! station cannot look, and asks staff an open decision about the best matches.

use serde_json::json;
use sqlx::PgConnection;
use thrum_lifecycle::{
    ActorKind, DuplicateEnd, Outcome, Ruling, State, StationKind, Verdict, check_duplicate, ruling,
};
use thrum_protocol::{Artifact, Decision, DecisionOption, FileRef};
use uuid::Uuid;

use crate::board::engine::{self, Actor};
use crate::board::messages::{self, MAX_FILES};
use crate::db::{self, ItemRow, OrgRow, from_text};
use crate::error::{AppError, AppResult};
use crate::{MAX_MESSAGE_CHARS, board::decisions, board::parts, triage::related};

/// The key prefix of the decisions the board asks about a match outside the item's space.
pub const DECISION_PREFIX: &str = "duplicate-of-";

/// Who ruled: the triage station, or a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Triage,
    Staff,
}

impl By {
    fn as_str(self) -> &'static str {
        match self {
            By::Triage => "triage",
            By::Staff => "staff",
        }
    }
}

/// A triage's artifact was accepted on `item`: act on the duplicate it names, and when the item
/// stays open, ask staff about the same problem outside its space.
pub async fn after_triage(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    artifact: &Artifact,
) -> AppResult<()> {
    if artifact.verdict == Verdict::Error {
        return Ok(());
    }
    let mut closed = false;
    // `Artifact::answers` holds it to the job's related items: this org, this space.
    let named = match &artifact.duplicate_of {
        Some(key) => db::item_by_key(conn, &key.to_string(), true)
            .await?
            .filter(|o| o.org_id == item.org_id),
        None => None,
    };
    if let Some(named) = named {
        let original = root(conn, named).await?;
        if check(conn, item, &original).await?.is_err() {
            suspected(conn, item, &original).await?;
        } else {
            match (ruling(engine::standing(&original)?), artifact.verdict) {
                (Ruling::Regression, _) => {
                    possible_regression(conn, item, &original, Actor::agent()).await?;
                }
                (Ruling::Close, Verdict::Fail) => {
                    let summary = Some(artifact.summary.as_str());
                    close(conn, org, item, &original, None, By::Triage, summary).await?;
                    closed = true;
                }
                (Ruling::Close, _) => suspected(conn, item, &original).await?,
            }
        }
    }
    if !closed {
        ask_across(conn, item, artifact).await?;
    }
    Ok(())
}

/// Staff rule `item` a duplicate of `original_key` (`PUT /items/{key}/duplicate-of`, or a
/// board decision answered "Same problem"): the same rules and acts as a triage's `fail`.
pub async fn mark(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    original_key: &str,
    actor: Actor,
) -> AppResult<()> {
    let key = original_key.trim();
    let named = db::item_by_key(conn, key, true)
        .await?
        .filter(|o| o.org_id == item.org_id)
        .ok_or_else(|| AppError::invalid(format!("no item {key} in this org"), Vec::new()))?;
    let original = root(conn, named).await?;
    if let Err(errors) = check(conn, item, &original).await? {
        return Err(AppError::invalid(
            format!("{} cannot be a duplicate of {}", item.key, original.key),
            errors.iter().map(ToString::to_string).collect(),
        ));
    }
    match ruling(engine::standing(&original)?) {
        Ruling::Close => close(conn, org, item, &original, Some(actor), By::Staff, None).await,
        Ruling::Regression => possible_regression(conn, item, &original, actor).await,
    }
}

/// The original an item stands for: itself, or the original it was closed as a duplicate of.
async fn root(conn: &mut PgConnection, item: ItemRow) -> AppResult<ItemRow> {
    match item.duplicate_of_id {
        Some(id) => db::item_by_id(conn, id, true).await,
        None => Ok(item),
    }
}

/// `thrum_lifecycle::check_duplicate` on the two items.
async fn check(
    conn: &mut PgConnection,
    item: &ItemRow,
    original: &ItemRow,
) -> AppResult<Result<(), Vec<thrum_lifecycle::DuplicateError>>> {
    let mut facts = Vec::new();
    for i in [item, original] {
        let parent = match i.parent_id {
            Some(id) => Some(db::item_by_id(conn, id, false).await?.key),
            None => None,
        };
        let standing = if i.is_epic() {
            None
        } else {
            Some(engine::standing(i)?)
        };
        facts.push((parent, parts::has_parts(conn, i.id).await?, standing));
    }
    fn end<'a>(
        i: &'a ItemRow,
        (parent, split, standing): &'a (Option<String>, bool, Option<thrum_lifecycle::Standing>),
    ) -> DuplicateEnd<'a> {
        DuplicateEnd {
            key: &i.key,
            epic: i.is_epic(),
            part_of: parent.as_deref(),
            split: *split,
            standing: *standing,
        }
    }
    Ok(check_duplicate(
        &end(item, &facts[0]),
        &end(original, &facts[1]),
    ))
}

/// Close `item` as a duplicate of `original`, which is open or closed as won't do.
async fn close(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    original: &ItemRow,
    actor: Option<Actor>,
    by: By,
    triage_summary: Option<&str>,
) -> AppResult<()> {
    // One hop: what duplicated this item now duplicates its original.
    sqlx::query("UPDATE items SET duplicate_of_id = $2 WHERE duplicate_of_id = $1")
        .bind(item.id)
        .bind(original.id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("UPDATE items SET duplicate_of_id = $2 WHERE id = $1")
        .bind(item.id)
        .bind(original.id)
        .execute(&mut *conn)
        .await?;
    // A pair the search should find: the golden set's surest mark.
    crate::triage::related::mark(
        conn,
        item.org_id,
        item.id,
        original.id,
        Some(crate::triage::related::MarkVerdict::Related),
        crate::triage::related::MarkSource::Duplicate,
        actor.and_then(|a| a.user_id),
    )
    .await?;
    // Its open questions about other matches are moot.
    sqlx::query(
        "UPDATE decisions SET status = 'dropped' WHERE item_id = $1 AND status = 'open' \
         AND key LIKE 'duplicate-of-%'",
    )
    .bind(item.id)
    .execute(&mut *conn)
    .await?;
    let from: State = item.column()?;
    engine::board_move(
        conn,
        org,
        item.id,
        from,
        State::Close,
        Some(Outcome::WontDo),
        actor,
        json!({ "duplicate_of": original.key }),
        None,
    )
    .await?;
    let data = json!({ "item": item.key, "original": original.key, "by": by.as_str() });
    for id in [item.id, original.id] {
        match actor {
            Some(actor) => engine::event(conn, id, "duplicate", actor, data.clone()).await?,
            None => engine::system_event(conn, id, "duplicate", data.clone()).await?,
        }
    }
    let line = closed_line(conn, item, original).await?;
    messages::post(conn, item.id, Actor::agent(), None, &line, &[]).await?;
    evidence(conn, item, original, triage_summary).await
}

/// Whether the readers of `item`'s conversation may see `original`: staff only read an
/// internal item's, and a space's readers see their space's items.
fn shown_to_readers_of(item: &ItemRow, original: &ItemRow) -> bool {
    item.space_id.is_none() || item.space_id == original.space_id
}

/// What the duplicate's conversation says once it is closed.
async fn closed_line(
    conn: &mut PgConnection,
    item: &ItemRow,
    original: &ItemRow,
) -> AppResult<String> {
    let shown = shown_to_readers_of(item, original);
    let wont_do = engine::standing(original)?.is_wont_do();
    Ok(match (shown, wont_do) {
        (true, false) => format!(
            "Closed as a duplicate of {}: {}. It is tracked there, and its updates will be \
             posted here.",
            original.key, original.title
        ),
        (true, true) => {
            let why = ruling_reason(conn, original).await?;
            format!(
                "{} ({}) was ruled on before and will not be done{}. This report is closed as its \
                 duplicate; any change to that ruling will be posted here.",
                original.key,
                original.title,
                why.map(|w| format!(": {w}")).unwrap_or_default()
            )
        }
        (false, false) => "Closed as a duplicate of a problem our team already tracks. Its \
                           updates will be posted here."
            .to_owned(),
        (false, true) => "Our team ruled on this problem before, and it will not be done. This \
                          report is closed as a duplicate of that ruling."
            .to_owned(),
    })
}

/// Why `original` will not be done: its close station's summary, else the reason given for
/// the move that closed it.
async fn ruling_reason(conn: &mut PgConnection, original: &ItemRow) -> AppResult<Option<String>> {
    let summary: Option<String> = sqlx::query_scalar(
        "SELECT payload ->> 'summary' FROM artifacts WHERE item_id = $1 AND station = 'close' \
           AND verdict = 'pass' ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(original.id)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
        return Ok(Some(s.trim().trim_end_matches('.').to_owned()));
    }
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT data ->> 'reason' FROM events WHERE item_id = $1 AND kind = 'moved' \
           AND data ->> 'to' = 'close' ORDER BY id DESC LIMIT 1",
    )
    .bind(original.id)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    Ok(reason
        .filter(|r| !r.trim().is_empty())
        .map(|r| r.trim().trim_end_matches('.').to_owned()))
}

/// The duplicate's reporter as an actor, with their role in the org; `None` for an item
/// filed without one (a handoff, an import).
async fn reporter(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Option<Actor>> {
    let Some(user) = item.reporter_id else {
        return Ok(None);
    };
    let role: Option<String> =
        sqlx::query_scalar("SELECT role FROM memberships WHERE org_id = $1 AND user_id = $2")
            .bind(item.org_id)
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?;
    // An admin files without a membership, as staff.
    let kind = match role.as_deref().map(from_text::<ActorKind>).transpose()? {
        Some(kind) => kind,
        None => ActorKind::Staff,
    };
    Ok(Some(Actor::person(kind, user)))
}

/// The duplicate's evidence, as one note in its reporter's name on the original's
/// conversation: its key, title and report, the captured context, the triage's summary, and
/// the files the reporter put in its conversation. Never into another space's conversation.
async fn evidence(
    conn: &mut PgConnection,
    item: &ItemRow,
    original: &ItemRow,
    triage_summary: Option<&str>,
) -> AppResult<()> {
    if original.space_id.is_some() && original.space_id != item.space_id {
        return Ok(());
    }
    let mut text = format!("Also reported as {}: {}", item.key, item.title);
    if !item.body.trim().is_empty() {
        text.push_str(&format!("\n\n{}", item.body.trim()));
    }
    if !item.context.0.is_empty() {
        text.push_str("\n\nContext:");
        for (k, v) in &item.context.0 {
            text.push_str(&format!("\n- {k}: {v}"));
        }
    }
    if let Some(summary) = triage_summary.map(str::trim).filter(|s| !s.is_empty()) {
        text.push_str(&format!("\n\nTriage: {summary}"));
    }
    let text: String = if text.chars().count() > MAX_MESSAGE_CHARS {
        text.chars()
            .take(MAX_MESSAGE_CHARS - 1)
            .chain(std::iter::once('…'))
            .collect()
    } else {
        text
    };
    let (author, files) = match reporter(conn, item).await? {
        Some(actor) => (actor, reporter_files(conn, item, actor).await?),
        None => (Actor::agent(), Vec::new()),
    };
    messages::post(conn, original.id, author, None, &text, &files).await?;
    Ok(())
}

/// The files the reporter put in `item`'s conversation, oldest first, at most one message's.
async fn reporter_files(
    conn: &mut PgConnection,
    item: &ItemRow,
    reporter: Actor,
) -> AppResult<Vec<FileRef>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT f.name, f.media_type, f.sha256, f.bytes FROM message_files f \
         JOIN messages m ON m.id = f.message_id \
         WHERE m.item_id = $1 AND m.author_user_id = $2 ORDER BY m.id, f.position LIMIT $3",
    )
    .bind(item.id)
    .bind(reporter.user_id)
    .bind(MAX_FILES as i64)
    .fetch_all(&mut *conn)
    .await?;
    let mut seen = std::collections::BTreeSet::new();
    rows.into_iter()
        // Two files of one name would read as one.
        .filter(|(name, ..)| seen.insert(name.clone()))
        .map(|(name, media_type, sha256, bytes)| {
            Ok(FileRef {
                name,
                media_type,
                sha256: thrum_protocol::Sha256::try_from(sha256)
                    .map_err(|e| AppError::internal(format!("stored digest: {e}")))?,
                bytes: u64::try_from(bytes).unwrap_or(0),
            })
        })
        .collect()
}

/// `original` was closed as done: `item` is not its duplicate but may be a regression of it.
/// It follows it up unless it already follows an item up, both timelines say so,
/// and it stays where it is, for staff.
async fn possible_regression(
    conn: &mut PgConnection,
    item: &ItemRow,
    original: &ItemRow,
    actor: Actor,
) -> AppResult<()> {
    match item.follows_up_id {
        // Linked already: nothing new to say.
        Some(id) if id == original.id => return Ok(()),
        Some(_) => return suspected(conn, item, original).await,
        None => {}
    }
    sqlx::query("UPDATE items SET follows_up_id = $2 WHERE id = $1")
        .bind(item.id)
        .bind(original.id)
        .execute(&mut *conn)
        .await?;
    let version = original.released_version.as_deref();
    let data = json!({
        "origin": original.key,
        "follow_up": item.key,
        "released_version": version,
        "possible_regression": true,
    });
    engine::event(conn, original.id, "follow_up", actor, data.clone()).await?;
    engine::event(conn, item.id, "follow_up", actor, data).await?;
    // Never into another space's conversation.
    if original.space_id.is_none() || original.space_id == item.space_id {
        let after = match version {
            Some(v) => format!("after release {v}"),
            None => "since it shipped".to_owned(),
        };
        let author = reporter(conn, item).await?.unwrap_or(Actor::agent());
        messages::post(
            conn,
            original.id,
            author,
            None,
            &format!(
                "{} reports what may be a regression of this {after}: {}",
                item.key, item.title
            ),
            &[],
        )
        .await?;
    }
    Ok(())
}

/// A triage suspects `item` duplicates `original` and leaves it to staff.
async fn suspected(conn: &mut PgConnection, item: &ItemRow, original: &ItemRow) -> AppResult<()> {
    engine::system_event(
        conn,
        item.id,
        "duplicate_suspected",
        json!({ "item": item.key, "original": original.key }),
    )
    .await
}

/// Ask staff, as open decisions on the triage's artifact, about the items most like `item`
/// outside its space: one per match not asked about before (a dropped question is asked
/// again).
async fn ask_across(conn: &mut PgConnection, item: &ItemRow, artifact: &Artifact) -> AppResult<()> {
    for found in related::across(conn, item).await? {
        let key = format!("{DECISION_PREFIX}{}", found.key.to_lowercase());
        let asked: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM decisions WHERE item_id = $1 AND key = $2 \
                            AND status <> 'dropped')",
        )
        .bind(item.id)
        .bind(&key)
        .fetch_one(&mut *conn)
        .await?;
        if asked {
            continue;
        }
        let place = match &found.space {
            Some(space) => format!("in {space}"),
            None => "internal".to_owned(),
        };
        let decision = Decision {
            id: key,
            question: format!(
                "{} may duplicate {} ({place}): {}. Is it the same problem?",
                item.key, found.key, found.title
            ),
            why: Some(format!(
                "The board found it outside {}'s space, where the triage cannot look; its \
                 reporter never sees it.",
                item.key
            )),
            options: vec![
                DecisionOption {
                    label: format!("Same problem: close {} as its duplicate", item.key),
                    effect: Some(format!(
                        "{} closes as won't do, a duplicate of {}; its reporter gets {}'s \
                         updates without seeing it.",
                        item.key, found.key, found.key
                    )),
                    recommended: false,
                },
                DecisionOption {
                    label: "Different problem".to_owned(),
                    effect: Some("Nothing changes.".to_owned()),
                    recommended: false,
                },
            ],
            other: false,
            answered: None,
        };
        decisions::ask(
            conn,
            item.id,
            artifact.id,
            StationKind::Triage,
            &decision,
            false,
            None,
        )
        .await?;
    }
    Ok(())
}

/// The original a board decision asks about, from its key (`duplicate-of-ac-4` → `AC-4`);
/// `None` for any other decision.
pub fn asked_about(station: StationKind, key: &str) -> Option<String> {
    if station != StationKind::Triage {
        return None;
    }
    key.strip_prefix(DECISION_PREFIX)
        .filter(|k| !k.is_empty())
        .map(str::to_uppercase)
}

/// Staff answered a board decision about `original` on `item`: option 0, "Same problem", rules
/// it a duplicate; anything else changes nothing.
pub async fn answered(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    original: &str,
    choice: Option<i32>,
    actor: Actor,
) -> AppResult<()> {
    if choice != Some(0) {
        return Ok(());
    }
    let item = db::item_by_id(conn, item.id, true).await?;
    mark(conn, org, &item, original, actor).await
}

/// `item` moved to `to`: when it is an original in Ship or closed, each of its duplicates'
/// conversations hears it, without its key or title where those readers may not see it.
pub async fn original_moved(conn: &mut PgConnection, item_id: Uuid, to: State) -> AppResult<()> {
    if !matches!(to, State::Ship | State::Close) {
        return Ok(());
    }
    let sql = format!(
        "SELECT {} FROM items WHERE duplicate_of_id = $1 ORDER BY number",
        db::ITEM_COLUMNS
    );
    let duplicates: Vec<ItemRow> = sqlx::query_as(&sql)
        .bind(item_id)
        .fetch_all(&mut *conn)
        .await?;
    if duplicates.is_empty() {
        return Ok(());
    }
    let original = db::item_by_id(conn, item_id, false).await?;
    let standing = engine::standing(&original)?;
    for d in duplicates {
        let name = if shown_to_readers_of(&d, &original) {
            format!(
                "{} ({}), which this report duplicates,",
                original.key, original.title
            )
        } else {
            "The problem this report duplicates".to_owned()
        };
        let what = if to == State::Ship {
            "is fixed and waits for its release".to_owned()
        } else if standing.is_done() {
            match original.released_version.as_deref() {
                Some(v) => format!("was released in {v}"),
                None => "is done".to_owned(),
            }
        } else {
            "was closed and will not be done".to_owned()
        };
        messages::post(
            conn,
            d.id,
            Actor::agent(),
            None,
            &format!("{name} {what}."),
            &[],
        )
        .await?;
    }
    Ok(())
}

/// An item at the other end of a duplicate, as `Item.duplicate_of` shows it: `key` and `title`
/// `null` when the reader cannot see it.
#[derive(Debug, Clone, serde::Serialize)]
pub struct DuplicateOfRef {
    pub key: Option<String>,
    pub title: Option<String>,
    pub state: State,
    pub outcome: Option<String>,
    pub released_version: Option<String>,
}

/// One of an item's duplicates, as `Item.duplicates` shows it: "also reported by".
#[derive(Debug, Clone, serde::Serialize)]
pub struct AlsoReported {
    pub key: String,
    pub title: String,
    pub reporter: Option<String>,
    /// Its space's name; `null` for an internal one.
    pub space: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

/// What `item` duplicates, as the reader sees it.
pub async fn of_view(
    conn: &mut PgConnection,
    access: &db::Access,
    item: &ItemRow,
) -> AppResult<Option<DuplicateOfRef>> {
    let Some(id) = item.duplicate_of_id else {
        return Ok(None);
    };
    let original = db::item_by_id(conn, id, false).await?;
    let shown = access.can_see(&original);
    Ok(Some(DuplicateOfRef {
        key: shown.then(|| original.key.clone()),
        title: shown.then(|| original.title.clone()),
        state: original.column()?,
        outcome: original.outcome.clone(),
        released_version: original.released_version.clone(),
    }))
}

/// The duplicates of `item` the reader sees, oldest first.
pub async fn also_reported(
    conn: &mut PgConnection,
    access: &db::Access,
    item: &ItemRow,
) -> AppResult<Vec<AlsoReported>> {
    let sql = format!(
        "SELECT {} FROM items WHERE duplicate_of_id = $1 ORDER BY number",
        db::ITEM_COLUMNS
    );
    let rows: Vec<ItemRow> = sqlx::query_as(&sql)
        .bind(item.id)
        .fetch_all(&mut *conn)
        .await?;
    let mut out = Vec::new();
    for d in rows.into_iter().filter(|d| access.can_see(d)) {
        let (reporter, space): (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT (SELECT name FROM users WHERE id = $1), (SELECT name FROM spaces WHERE id = $2)",
        )
        .bind(d.reporter_id)
        .bind(d.space_id)
        .fetch_one(&mut *conn)
        .await?;
        // When it was ruled a duplicate: its latest `duplicate` entry, else its filing.
        let at: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT max(created_at) FROM events WHERE item_id = $1 AND kind = 'duplicate'",
        )
        .bind(d.id)
        .fetch_one(&mut *conn)
        .await?;
        out.push(AlsoReported {
            key: d.key,
            title: d.title,
            reporter,
            space,
            at: at.unwrap_or(d.created_at),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_decision_names_its_original() {
        assert_eq!(
            asked_about(StationKind::Triage, "duplicate-of-ac-4").as_deref(),
            Some("AC-4")
        );
        assert_eq!(asked_about(StationKind::Triage, "duplicate-of-"), None);
        assert_eq!(asked_about(StationKind::Triage, "adr-number"), None);
        assert_eq!(asked_about(StationKind::Plan, "duplicate-of-ac-4"), None);
    }
}
