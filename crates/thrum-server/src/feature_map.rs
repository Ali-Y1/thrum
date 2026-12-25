//! The feature map: what the board knows of each project's app, so a
//! station reaches a screen as described and walks a named flow instead of finding its way
//! each run. Screens (some inside others), the actions that lead from one to the next, and
//! flows, named paths through those actions ([`flows`]).
//!
//! - **Kept by runs, with provenance.** A verify artifact that attaches `feature-map.json`
//!   ([`from_artifact`]) and a survey's report ([`report`]) are merged by [`observe`]: a new
//!   screen is a new entry, a reached one is `seen` again with what the run saw, one the run could
//!   not reach as described is `stale` with why; an action the run saw is seen with where it
//!   leads, one that no longer works is stale. Every change is a row of `feature_map_changes`
//!   under the map's next version. A run's file is read leniently: what does not hold of a
//!   screen is left out of it and named, never the screen with it.
//! - **Staff's fields stand.** A field staff changed ([`edit`]) is theirs: a run that sees it
//!   otherwise leaves a proposal beside it, which staff accept or dismiss ([`decide`]).
//! - **Read by stations.** [`for_job`] gives verify, spec and plan the map (the entries most like
//!   the item in full, a line for each other), and build the entries like the item.
//! - **Surveys.** A board task of kind `feature_survey` walks the app with verify's browser and
//!   secrets, looking only ([`start`], [`leased`], [`report`], [`run_due`]); what it saw a way
//!   to and did not open is the map's backlog, which the next survey visits first.

pub mod flows;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{Effort, StationKind, Workflow};
use thrum_protocol::{
    ActionKind, ActionObservation, ApiCall, FEATURE_MAP_FILE, FEATURE_MAP_MAX_CHARS,
    FeatureMapReport, JobFeatureMap, MapAction, MapEntry, MapIndexEntry, MapStatus, ScreenKind,
    ScreenObservation, Shortcut, action_key,
};
use uuid::Uuid;

use crate::automation::board_tasks::{self, Kind, NewTask};
use crate::db::{self, ItemRow, OrgRow, ProjectRow, RunnerRow};
use crate::error::{AppError, AppResult};
use crate::files::FileStore;
use crate::vault::{self, By};
use crate::{AppState, routines};

/// The org event of a run's observations merged, and of a file that did not read.
pub const EVENT_OBSERVED: &str = "feature_map_observed";
pub const EVENT_REFUSED: &str = "feature_map_refused";
/// The changes a listing holds at most.
const CHANGES_LISTED: i64 = 100;
/// The surveys a listing holds at most.
const SURVEYS_LISTED: i64 = 30;
/// The entries a survey's payload names at most.
const SURVEY_ENTRIES: usize = 500;
/// Two scheduled surveys are at least this far apart (a survey walks the whole app).
pub const MIN_SURVEY_GAP_HOURS: i64 = 24;
const GAP_CHECKS: usize = 20;
pub const SUMMARY_MAX: usize = 300;
pub const REPORT_MAX: usize = 60_000;
/// What a job's index keeps for itself when the entries do not all fit in full.
const INDEX_RESERVE: usize = 3_000;
/// The screens between an entry and the page it lives in, at most.
pub const MAX_DEPTH: usize = 8;
/// What a survey's backlog holds at most.
pub const BACKLOG_MAX: usize = 200;
/// What a survey's agent reads, before the runner's answer format.
const SURVEY_INSTRUCTIONS: &str = include_str!("survey.md");

// ---------------------------------------------------------------------------------------
// Fields

/// The fields of an entry staff edit and runs observe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Field {
    Title,
    Kind,
    Area,
    Parent,
    Step,
    Url,
    Menu,
    Summary,
    Notes,
    Fields,
    Actions,
    Shortcuts,
    Api,
}

impl Field {
    pub const ALL: [Field; 13] = [
        Field::Title,
        Field::Kind,
        Field::Area,
        Field::Parent,
        Field::Step,
        Field::Url,
        Field::Menu,
        Field::Summary,
        Field::Notes,
        Field::Fields,
        Field::Actions,
        Field::Shortcuts,
        Field::Api,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::Kind => "kind",
            Field::Area => "area",
            Field::Parent => "parent",
            Field::Step => "step",
            Field::Url => "url",
            Field::Menu => "menu",
            Field::Summary => "summary",
            Field::Notes => "notes",
            Field::Fields => "fields",
            Field::Actions => "actions",
            Field::Shortcuts => "shortcuts",
            Field::Api => "api",
        }
    }

    pub fn parse(text: &str) -> Option<Field> {
        Field::ALL.into_iter().find(|f| f.as_str() == text)
    }

    /// A list a verify run adds to and a survey replaces. Not the actions: a run adds to
    /// those whatever it is ([`merge_actions`]).
    fn is_list(self) -> bool {
        matches!(
            self,
            Field::Menu | Field::Fields | Field::Shortcuts | Field::Api
        )
    }
}

/// An action of an entry as staff and runs write it (docs/api.md `ActionEdit`): the control,
/// where it leads and whether it changes data. Whether it was seen is an observation, kept
/// beside it. Read from its label alone too: a button that leads nowhere known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ActionAsWritten")]
pub struct ActionSpec {
    pub label: String,
    pub kind: ActionKind,
    /// The entry it leads to, by its slug.
    pub to: Option<String>,
    pub state: Option<String>,
    pub changes_data: bool,
    pub condition: Option<String>,
}

/// [`ActionSpec`] as a body gives it: its label alone, or the action.
#[derive(Deserialize)]
#[serde(untagged)]
enum ActionAsWritten {
    Label(String),
    Action(ActionFields),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionFields {
    label: String,
    #[serde(default)]
    kind: ActionKind,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    changes_data: bool,
    #[serde(default)]
    condition: Option<String>,
}

impl From<ActionAsWritten> for ActionSpec {
    fn from(written: ActionAsWritten) -> ActionSpec {
        match written {
            ActionAsWritten::Label(label) => ActionSpec {
                label,
                kind: ActionKind::Button,
                to: None,
                state: None,
                changes_data: false,
                condition: None,
            },
            ActionAsWritten::Action(a) => ActionSpec {
                label: a.label,
                kind: a.kind,
                to: a.to,
                state: a.state,
                changes_data: a.changes_data,
                condition: a.condition,
            },
        }
    }
}

impl ActionSpec {
    fn key(&self) -> String {
        action_key(&self.label)
    }

    /// As a report's screen names it, for the format's own checks.
    fn observation(&self) -> ActionObservation {
        ActionObservation {
            label: self.label.clone(),
            kind: Some(self.kind),
            to: self.to.clone(),
            state: self.state.clone(),
            changes_data: Some(self.changes_data),
            condition: self.condition.clone(),
            stale: None,
        }
    }

    /// Its texts without the space around them; an empty one is none.
    fn trimmed(&self) -> ActionSpec {
        let text = |o: &Option<String>| o.as_deref().map(trimmed).filter(|t| !t.is_empty());
        ActionSpec {
            label: trimmed(&self.label),
            kind: self.kind,
            to: text(&self.to),
            state: text(&self.state),
            changes_data: self.changes_data,
            condition: text(&self.condition),
        }
    }
}

/// What an entry says, as staff and runs write it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Content {
    pub title: String,
    pub kind: ScreenKind,
    pub area: Option<String>,
    /// The entry it lives in, by its slug.
    pub parent: Option<String>,
    /// How it is reached from its parent.
    pub step: Option<String>,
    pub url: Option<String>,
    pub menu: Vec<String>,
    pub summary: Option<String>,
    pub notes: Option<String>,
    pub fields: Vec<String>,
    pub actions: Vec<ActionSpec>,
    pub shortcuts: Vec<Shortcut>,
    pub api: Vec<ApiCall>,
}

impl Content {
    fn get(&self, field: Field) -> Value {
        match field {
            Field::Title => json!(self.title),
            Field::Kind => json!(self.kind),
            Field::Area => json!(self.area),
            Field::Parent => json!(self.parent),
            Field::Step => json!(self.step),
            Field::Url => json!(self.url),
            Field::Menu => json!(self.menu),
            Field::Summary => json!(self.summary),
            Field::Notes => json!(self.notes),
            Field::Fields => json!(self.fields),
            Field::Actions => json!(self.actions),
            Field::Shortcuts => json!(self.shortcuts),
            Field::Api => json!(self.api),
        }
    }

    /// Set `field` from a value [`Content::get`] or a checked edit made; a value of another shape
    /// leaves it as it was.
    fn set(&mut self, field: Field, value: Value) {
        match field {
            Field::Title => put(&mut self.title, value),
            Field::Kind => put(&mut self.kind, value),
            Field::Area => put(&mut self.area, value),
            Field::Parent => put(&mut self.parent, value),
            Field::Step => put(&mut self.step, value),
            Field::Url => put(&mut self.url, value),
            Field::Menu => put(&mut self.menu, value),
            Field::Summary => put(&mut self.summary, value),
            Field::Notes => put(&mut self.notes, value),
            Field::Fields => put(&mut self.fields, value),
            Field::Actions => put(&mut self.actions, value),
            Field::Shortcuts => put(&mut self.shortcuts, value),
            Field::Api => put(&mut self.api, value),
        }
    }

    /// Every field as JSON, by name: a change's record of a whole entry.
    fn all(&self) -> Value {
        Value::Object(
            Field::ALL
                .into_iter()
                .map(|f| (f.as_str().to_owned(), self.get(f)))
                .collect(),
        )
    }
}

/// Set `slot` from `value` when it has its shape.
fn put<T: serde::de::DeserializeOwned>(slot: &mut T, value: Value) {
    if let Ok(v) = serde_json::from_value(value) {
        *slot = v;
    }
}

fn trimmed(s: &str) -> String {
    s.trim().to_owned()
}

fn trimmed_list(list: &[String]) -> Vec<String> {
    list.iter().map(|s| trimmed(s)).collect()
}

/// The fields a reached screen gives, with their values as an entry holds them (trimmed),
/// its actions apart ([`merge_actions`]). Empty notes say nothing: the entry's stay as they
/// are, and no proposal is made of them.
fn observed(screen: &ScreenObservation) -> Vec<(Field, Value)> {
    let mut out = Vec::new();
    let text = |o: &Option<String>| o.as_deref().map(|s| json!(trimmed(s)));
    let notes = screen
        .notes
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(|n| json!(trimmed(n)));
    for (field, value) in [
        (Field::Title, text(&screen.title)),
        (Field::Kind, screen.kind.map(|k| json!(k))),
        (Field::Area, text(&screen.area)),
        (Field::Parent, text(&screen.parent)),
        (Field::Step, text(&screen.step)),
        (Field::Url, text(&screen.url)),
        (Field::Summary, text(&screen.summary)),
        (Field::Notes, notes),
    ] {
        if let Some(v) = value {
            out.push((field, v));
        }
    }
    let lists = [
        (Field::Menu, json!(trimmed_list(&screen.menu))),
        (Field::Fields, json!(trimmed_list(&screen.fields))),
        (
            Field::Shortcuts,
            json!(
                screen
                    .shortcuts
                    .iter()
                    .map(|s| Shortcut {
                        keys: trimmed(&s.keys),
                        does: trimmed(&s.does),
                    })
                    .collect::<Vec<_>>()
            ),
        ),
        (
            Field::Api,
            json!(
                screen
                    .api
                    .iter()
                    .map(|a| ApiCall {
                        method: a.method,
                        path: trimmed(&a.path),
                    })
                    .collect::<Vec<_>>()
            ),
        ),
    ];
    for (field, value) in lists {
        if value.as_array().is_some_and(|a| !a.is_empty()) {
            out.push((field, value));
        }
    }
    out
}

/// `seen` with what `more` adds to it: a menu path is replaced (it is one path), a shortcut is
/// known by its keys, a field by its words in any case; the most a list holds kept.
fn merged(field: Field, have: &Value, more: &Value) -> Value {
    if field == Field::Menu {
        return more.clone();
    }
    let (Some(have), Some(more)) = (have.as_array(), more.as_array()) else {
        return more.clone();
    };
    let key = |v: &Value| -> String {
        match field {
            Field::Shortcuts => v["keys"].as_str().unwrap_or_default().to_lowercase(),
            Field::Api => format!(
                "{} {}",
                v["method"].as_str().unwrap_or_default(),
                v["path"].as_str().unwrap_or_default()
            ),
            _ => v.as_str().unwrap_or_default().to_lowercase(),
        }
    };
    let mut out: Vec<Value> = Vec::new();
    let mut keys = BTreeSet::new();
    // The run's own first, then what was known: a list cut at its limit keeps the newest.
    for v in more.iter().chain(have.iter()) {
        if keys.insert(key(v)) {
            out.push(v.clone());
        }
    }
    out.truncate(thrum_protocol::feature_map::LIST_MAX);
    Value::Array(out)
}

/// An entry's actions with what a run saw of them.
#[derive(Debug, Default, PartialEq, Eq)]
struct ActionsSeen {
    /// The list as the run leaves it: what was known, changed where the run said more, and
    /// the actions it found that were not known, after them.
    specs: Vec<ActionSpec>,
    /// The actions the run saw there, by key.
    found: Vec<String>,
    /// Those that no longer work as the map says: key, label and why.
    stale: Vec<(String, String, String)>,
    /// What could not be used, in words.
    notes: Vec<String>,
}

/// `have`, the actions of entry `slug`, with what a run `saw`. No action is dropped
/// because a run did not name it: a run sees a screen in one state, and a control shown only
/// in another (Submit on a draft) is not gone. An action the run did not take says neither
/// where it leads nor in what state, and keeps what is known; one that leads to a screen the
/// map does not have loses that lead, and is said.
fn merge_actions(
    slug: &str,
    have: &[ActionSpec],
    saw: &[ActionObservation],
    known: &BTreeSet<String>,
) -> ActionsSeen {
    let mut out = ActionsSeen {
        specs: have.to_vec(),
        ..ActionsSeen::default()
    };
    for seen in saw {
        let label = trimmed(&seen.label);
        let key = action_key(&label);
        let at = out.specs.iter().position(|s| s.key() == key);
        if let Some(why) = &seen.stale {
            match at {
                Some(_) => out.stale.push((key, label, trimmed(why))),
                None => out
                    .notes
                    .push(format!("{slug}: action {label:?} is stale and not mapped")),
            }
            continue;
        }
        let to = seen.to.as_deref().map(trimmed).filter(|to| {
            let there = known.contains(to);
            if !there {
                out.notes.push(format!(
                    "{slug}: action {label:?} leads to {to}, which is not in the map"
                ));
            }
            there
        });
        let text = |o: &Option<String>| o.as_deref().map(trimmed).filter(|t| !t.is_empty());
        match at {
            Some(at) => {
                let spec = &mut out.specs[at];
                if let Some(kind) = seen.kind {
                    spec.kind = kind;
                }
                if to.is_some() {
                    spec.to = to;
                }
                if let Some(state) = text(&seen.state) {
                    spec.state = Some(state);
                }
                if let Some(changes) = seen.changes_data {
                    spec.changes_data = changes;
                }
                if let Some(condition) = text(&seen.condition) {
                    spec.condition = Some(condition);
                }
            }
            None if out.specs.len() >= thrum_protocol::feature_map::LIST_MAX => {
                out.notes.push(format!(
                    "{slug}: action {label:?} is one more than the {} an entry holds",
                    thrum_protocol::feature_map::LIST_MAX
                ));
                continue;
            }
            None => out.specs.push(ActionSpec {
                label,
                kind: seen.kind.unwrap_or_default(),
                to,
                state: text(&seen.state),
                changes_data: seen.changes_data.unwrap_or(false),
                condition: text(&seen.condition),
            }),
        }
        out.found.push(key);
    }
    out
}

/// Why `slug` cannot live in `parent`, when it cannot: `parents` is each entry's parent as
/// the map stands.
fn nesting(
    parents: &BTreeMap<String, Option<String>>,
    slug: &str,
    parent: &str,
) -> Result<(), String> {
    if parent == slug {
        return Err(format!("{slug} cannot live in itself"));
    }
    if !parents.contains_key(parent) {
        return Err(format!("its parent {parent} is not in the map"));
    }
    let mut at = Some(parent);
    for _ in 0..MAX_DEPTH {
        let Some(up) = at else { return Ok(()) };
        if up == slug {
            return Err(format!("{parent} lives in {slug} itself"));
        }
        at = parents.get(up).and_then(|p| p.as_deref());
    }
    match at {
        None => Ok(()),
        Some(_) => Err(format!(
            "{parent} is already {MAX_DEPTH} screens deep, the most an entry nests"
        )),
    }
}

// ---------------------------------------------------------------------------------------
// Rows and views

/// A picture of an entry: one of a run's files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screenshot {
    pub name: String,
    pub media_type: String,
    pub sha256: String,
    pub bytes: i64,
}

/// What a run saw of a field staff changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredProposal {
    pub value: Value,
    #[serde(default)]
    pub item_id: Option<Uuid>,
    #[serde(default)]
    pub item: Option<String>,
    #[serde(default)]
    pub survey_id: Option<Uuid>,
    pub at: DateTime<Utc>,
}

/// A row's fields as staff and runs share them: a field staff changed is theirs, and what a
/// run sees of it otherwise waits beside it.
struct Shared<'a> {
    staff_fields: &'a [String],
    proposals: &'a mut BTreeMap<String, StoredProposal>,
    source: &'a Source,
    now: DateTime<Utc>,
}

/// What a run's value of a field does to it.
enum Offered {
    /// Nothing: it is what the field holds, or what the run proposed before.
    Nothing,
    /// The field is the runs': it takes the value.
    Takes(Value),
    /// The field is staff's: the value waits as a proposal.
    Proposed(Value),
}

impl Shared<'_> {
    /// A run saw `value` of `field`, which holds `have`.
    fn offer(&mut self, field: &str, have: &Value, value: Value) -> Offered {
        if !self.staff_fields.iter().any(|f| f == field) {
            return if value == *have {
                Offered::Nothing
            } else {
                Offered::Takes(value)
            };
        }
        if value == *have {
            // The run sees what staff wrote: an older proposal is moot.
            self.proposals.remove(field);
            return Offered::Nothing;
        }
        if self.proposals.get(field).map(|p| &p.value) == Some(&value) {
            return Offered::Nothing;
        }
        self.proposals.insert(
            field.to_owned(),
            StoredProposal {
                value: value.clone(),
                item_id: self.source.item(),
                item: self.source.item_key(),
                survey_id: self.source.survey(),
                at: self.now,
            },
        );
        Offered::Proposed(value)
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct ActionRow {
    entry_id: Uuid,
    position: i32,
    label: String,
    kind: String,
    /// The slug of the entry it leads to.
    leads_to: Option<String>,
    state: Option<String>,
    changes_data: bool,
    condition: Option<String>,
    status: String,
    status_reason: Option<String>,
    seen_at: Option<DateTime<Utc>>,
    seen_item: Option<String>,
    seen_survey_id: Option<Uuid>,
}

const ACTION_COLUMNS: &str = "a.entry_id, a.position, a.label, a.kind, te.slug AS leads_to, \
    a.state, a.changes_data, a.condition, a.status, a.status_reason, a.seen_at, \
    ai.key AS seen_item, a.seen_survey_id";
const ACTION_FROM: &str = "feature_map_actions a \
    LEFT JOIN feature_map_entries te ON te.id = a.to_entry_id \
    LEFT JOIN items ai ON ai.id = a.seen_item_id";

impl ActionRow {
    fn key(&self) -> String {
        action_key(&self.label)
    }

    fn kind(&self) -> ActionKind {
        ActionKind::parse(&self.kind).unwrap_or_default()
    }

    fn status(&self) -> MapStatus {
        if self.status == "stale" {
            MapStatus::Stale
        } else {
            MapStatus::Seen
        }
    }

    fn spec(&self) -> ActionSpec {
        ActionSpec {
            label: self.label.clone(),
            kind: self.kind(),
            to: self.leads_to.clone(),
            state: self.state.clone(),
            changes_data: self.changes_data,
            condition: self.condition.clone(),
        }
    }

    fn for_job(&self) -> MapAction {
        MapAction {
            label: self.label.clone(),
            kind: self.kind(),
            to: self.leads_to.clone(),
            state: self.state.clone(),
            changes_data: self.changes_data,
            condition: self.condition.clone(),
            status: self.status(),
            stale_reason: self.status_reason.clone(),
        }
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
struct EntryRow {
    id: Uuid,
    slug: String,
    title: String,
    kind: String,
    area: Option<String>,
    parent: Option<String>,
    step: Option<String>,
    url: Option<String>,
    menu: Vec<String>,
    summary: Option<String>,
    notes: Option<String>,
    fields: Vec<String>,
    shortcuts: Json<Vec<Shortcut>>,
    api: Json<Vec<ApiCall>>,
    screenshot: Option<Json<Screenshot>>,
    status: String,
    status_reason: Option<String>,
    staff_fields: Vec<String>,
    proposals: Json<BTreeMap<String, StoredProposal>>,
    seen_at: Option<DateTime<Utc>>,
    seen_item: Option<String>,
    seen_survey_id: Option<Uuid>,
    edited_by_name: Option<String>,
    edited_at: Option<DateTime<Utc>>,
    version: i32,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    /// Its actions, in their order; read beside the row.
    #[sqlx(skip)]
    actions: Vec<ActionRow>,
}

const ENTRY_COLUMNS: &str = "e.id, e.slug, e.title, e.kind, e.area, e.parent, e.step, e.url, \
    e.menu, e.summary, e.notes, e.fields, e.shortcuts, e.api, e.screenshot, e.status, \
    e.status_reason, e.staff_fields, e.proposals, e.seen_at, si.key AS seen_item, \
    e.seen_survey_id, eu.name AS edited_by_name, e.edited_at, e.version, e.created_at, \
    e.updated_at";
const ENTRY_FROM: &str = "feature_map_entries e LEFT JOIN items si ON si.id = e.seen_item_id \
    LEFT JOIN users eu ON eu.id = e.edited_by";

impl EntryRow {
    fn kind(&self) -> ScreenKind {
        ScreenKind::parse(&self.kind).unwrap_or_default()
    }

    fn content(&self) -> Content {
        Content {
            title: self.title.clone(),
            kind: self.kind(),
            area: self.area.clone(),
            parent: self.parent.clone(),
            step: self.step.clone(),
            url: self.url.clone(),
            menu: self.menu.clone(),
            summary: self.summary.clone(),
            notes: self.notes.clone(),
            fields: self.fields.clone(),
            actions: self.actions.iter().map(ActionRow::spec).collect(),
            shortcuts: self.shortcuts.0.clone(),
            api: self.api.0.clone(),
        }
    }

    fn status(&self) -> MapStatus {
        if self.status == "stale" {
            MapStatus::Stale
        } else {
            MapStatus::Seen
        }
    }

    fn staff_owns(&self, field: Field) -> bool {
        self.staff_fields.iter().any(|f| f == field.as_str())
    }

    /// Who last reached it, as a job's entry says: the item's key, or `survey`.
    fn seen_by(&self) -> Option<String> {
        match (&self.seen_item, self.seen_survey_id) {
            (Some(key), _) => Some(key.clone()),
            (None, Some(_)) => Some("survey".to_owned()),
            (None, None) => None,
        }
    }

    fn action(&self, label: &str) -> Option<&ActionRow> {
        let key = action_key(label);
        self.actions.iter().find(|a| a.key() == key)
    }

    fn for_job(&self) -> MapEntry {
        MapEntry {
            slug: self.slug.clone(),
            title: self.title.clone(),
            kind: self.kind(),
            area: self.area.clone(),
            parent: self.parent.clone(),
            step: self.step.clone(),
            url: self.url.clone(),
            menu: self.menu.clone(),
            summary: self.summary.clone(),
            notes: self.notes.clone(),
            fields: self.fields.clone(),
            actions: self.actions.iter().map(ActionRow::for_job).collect(),
            shortcuts: self.shortcuts.0.clone(),
            api: self.api.0.clone(),
            status: self.status(),
            stale_reason: self.status_reason.clone(),
            seen_at: self.seen_at,
            seen_by: self.seen_by(),
        }
    }

    fn index_line(&self) -> MapIndexEntry {
        MapIndexEntry {
            slug: self.slug.clone(),
            title: self.title.clone(),
            parent: self.parent.clone(),
            url: self.url.clone(),
            status: self.status(),
        }
    }
}

/// docs/api.md `MapAction`.
#[derive(Debug, Clone, Serialize)]
pub struct ActionView {
    pub label: String,
    pub kind: ActionKind,
    pub to: Option<String>,
    pub state: Option<String>,
    pub changes_data: bool,
    pub condition: Option<String>,
    pub status: MapStatus,
    pub status_reason: Option<String>,
    pub seen: Option<SeenView>,
}

impl From<&ActionRow> for ActionView {
    fn from(row: &ActionRow) -> ActionView {
        ActionView {
            label: row.label.clone(),
            kind: row.kind(),
            to: row.leads_to.clone(),
            state: row.state.clone(),
            changes_data: row.changes_data,
            condition: row.condition.clone(),
            status: row.status(),
            status_reason: row.status_reason.clone(),
            seen: row.seen_at.map(|at| SeenView {
                at,
                item: row.seen_item.clone(),
                survey: row.seen_survey_id,
            }),
        }
    }
}

/// docs/api.md `MapEntry`.
#[derive(Debug, Clone, Serialize)]
pub struct EntryView {
    pub slug: String,
    pub title: String,
    pub kind: ScreenKind,
    pub area: Option<String>,
    pub parent: Option<String>,
    pub step: Option<String>,
    pub url: Option<String>,
    pub menu: Vec<String>,
    pub summary: Option<String>,
    pub notes: Option<String>,
    pub fields: Vec<String>,
    pub actions: Vec<ActionView>,
    pub shortcuts: Vec<Shortcut>,
    pub api: Vec<ApiCall>,
    pub status: MapStatus,
    pub status_reason: Option<String>,
    pub screenshot: Option<ScreenshotView>,
    pub seen: Option<SeenView>,
    pub staff_fields: Vec<String>,
    pub proposals: Vec<ProposalView>,
    pub edited_by: Option<String>,
    pub edited_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub version: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenshotView {
    pub name: String,
    pub media_type: String,
    pub bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeenView {
    pub at: DateTime<Utc>,
    pub item: Option<String>,
    pub survey: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProposalView {
    pub field: String,
    pub value: Value,
    pub item: Option<String>,
    pub survey: Option<Uuid>,
    pub at: DateTime<Utc>,
}

/// The proposals of `fields`, in their order.
fn proposal_views<'a>(
    fields: impl Iterator<Item = &'a str>,
    proposals: &BTreeMap<String, StoredProposal>,
) -> Vec<ProposalView> {
    fields
        .filter_map(|f| {
            proposals.get(f).map(|p| ProposalView {
                field: f.to_owned(),
                value: p.value.clone(),
                item: p.item.clone(),
                survey: p.survey_id,
                at: p.at,
            })
        })
        .collect()
}

impl From<EntryRow> for EntryView {
    fn from(row: EntryRow) -> EntryView {
        let content = row.content();
        let status = row.status();
        let proposals = proposal_views(Field::ALL.into_iter().map(Field::as_str), &row.proposals.0);
        let staff_fields: Vec<String> = Field::ALL
            .into_iter()
            .filter(|f| row.staff_owns(*f))
            .map(|f| f.as_str().to_owned())
            .collect();
        EntryView {
            actions: row.actions.iter().map(ActionView::from).collect(),
            slug: row.slug,
            title: content.title,
            kind: content.kind,
            area: content.area,
            parent: content.parent,
            step: content.step,
            url: content.url,
            menu: content.menu,
            summary: content.summary,
            notes: content.notes,
            fields: content.fields,
            shortcuts: content.shortcuts,
            api: content.api,
            status,
            status_reason: row.status_reason,
            screenshot: row.screenshot.map(|Json(s)| ScreenshotView {
                name: s.name,
                media_type: s.media_type,
                bytes: s.bytes,
            }),
            seen: row.seen_at.map(|at| SeenView {
                at,
                item: row.seen_item,
                survey: row.seen_survey_id,
            }),
            staff_fields,
            proposals,
            edited_by: row.edited_by_name,
            edited_at: row.edited_at,
            created_at: row.created_at,
            updated_at: row.updated_at,
            version: row.version,
        }
    }
}

/// Something a survey saw a way to and did not open (docs/api.md `BacklogItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BacklogItem {
    /// What it is called where it was seen: `Suppliers`, `+ Receipt Voucher`.
    pub label: String,
    /// Where it was seen: a menu, or a screen and its control.
    #[serde(default, rename = "where")]
    pub seen_where: Option<String>,
    /// Why it was not opened.
    #[serde(default)]
    pub reason: Option<String>,
}

/// docs/api.md `FeatureMap`.
#[derive(Debug, Clone, Serialize)]
pub struct MapView {
    pub project: String,
    pub project_name: String,
    pub version: i32,
    pub entries: Vec<EntryView>,
    pub flows: Vec<flows::FlowView>,
    /// What the last survey that reported saw a way to and did not open.
    pub backlog: Vec<BacklogItem>,
    pub backlog_at: Option<DateTime<Utc>>,
    pub counts: Counts,
    pub survey: SurveyView,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Counts {
    pub seen: usize,
    pub stale: usize,
    pub proposals: usize,
    pub flows: usize,
    /// Flows with a step that no longer holds.
    pub stale_flows: usize,
    pub backlog: usize,
}

/// The actions of the project's entries, or of entry `entry` alone, in each entry's order.
async fn actions(
    conn: &mut PgConnection,
    project_id: Uuid,
    entry: Option<Uuid>,
) -> AppResult<Vec<ActionRow>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {ACTION_COLUMNS} FROM {ACTION_FROM} \
         WHERE a.project_id = $1 AND ($2::uuid IS NULL OR a.entry_id = $2) \
         ORDER BY a.entry_id, a.position, a.label"
    ))
    .bind(project_id)
    .bind(entry)
    .fetch_all(conn)
    .await?)
}

async fn entries(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Vec<EntryRow>> {
    let mut rows: Vec<EntryRow> = sqlx::query_as(&format!(
        "SELECT {ENTRY_COLUMNS} FROM {ENTRY_FROM} WHERE e.project_id = $1 \
         ORDER BY e.area IS NULL, lower(e.area), lower(e.title), e.slug"
    ))
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut theirs: BTreeMap<Uuid, Vec<ActionRow>> = BTreeMap::new();
    for action in actions(conn, project_id, None).await? {
        theirs.entry(action.entry_id).or_default().push(action);
    }
    for row in &mut rows {
        row.actions = theirs.remove(&row.id).unwrap_or_default();
    }
    Ok(rows)
}

async fn entry(
    conn: &mut PgConnection,
    project_id: Uuid,
    slug: &str,
    lock: bool,
) -> AppResult<Option<EntryRow>> {
    let row: Option<EntryRow> = sqlx::query_as(&format!(
        "SELECT {ENTRY_COLUMNS} FROM {ENTRY_FROM} WHERE e.project_id = $1 AND e.slug = $2{}",
        if lock { " FOR UPDATE OF e" } else { "" }
    ))
    .bind(project_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(match row {
        Some(mut row) => {
            row.actions = actions(conn, project_id, Some(row.id)).await?;
            Some(row)
        }
        None => None,
    })
}

async fn entry_view(conn: &mut PgConnection, project_id: Uuid, slug: &str) -> AppResult<EntryView> {
    entry(conn, project_id, slug, false)
        .await?
        .map(EntryView::from)
        .ok_or_else(|| AppError::not_found(format!("no entry {slug} in the feature map")))
}

/// Each entry's parent, by slug: what [`nesting`] walks.
async fn parents(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<BTreeMap<String, Option<String>>> {
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT slug, parent FROM feature_map_entries WHERE project_id = $1")
            .bind(project_id)
            .fetch_all(conn)
            .await?;
    Ok(rows.into_iter().collect())
}

/// A map's own row: its version, its backlog and when a survey left it.
type MapHead = (i32, Json<Vec<BacklogItem>>, Option<DateTime<Utc>>);

/// The project's map: its entries, flows, backlog, counts and survey.
pub async fn view(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<MapView> {
    let head: Option<MapHead> = sqlx::query_as(
        "SELECT version, backlog, backlog_at FROM feature_maps WHERE project_id = $1",
    )
    .bind(project.id)
    .fetch_optional(&mut *conn)
    .await?;
    let (version, backlog, backlog_at) = match head {
        Some((version, Json(backlog), at)) => (version, backlog, at),
        None => (0, Vec::new(), None),
    };
    let rows = entries(conn, project.id).await?;
    let flows = flows::views(flows::all(conn, project.id).await?, &rows);
    let mut counts = Counts {
        flows: flows.len(),
        stale_flows: flows
            .iter()
            .filter(|f| f.status == MapStatus::Stale)
            .count(),
        backlog: backlog.len(),
        ..Counts::default()
    };
    counts.proposals = flows.iter().map(|f| f.proposals.len()).sum();
    let entries: Vec<EntryView> = rows.into_iter().map(EntryView::from).collect();
    for e in &entries {
        match e.status {
            MapStatus::Seen => counts.seen += 1,
            MapStatus::Stale => counts.stale += 1,
        }
        counts.proposals += e.proposals.len();
    }
    Ok(MapView {
        project: project.slug.clone(),
        project_name: project.name.clone(),
        version,
        entries,
        flows,
        backlog,
        backlog_at,
        counts,
        survey: survey_view(conn, project).await?,
    })
}

/// The map's row, made when it has none; locked, so its changes go one after the other.
pub(crate) async fn lock_map(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Uuid,
) -> AppResult<i32> {
    sqlx::query(
        "INSERT INTO feature_maps (project_id, org_id) VALUES ($1, $2) \
         ON CONFLICT (project_id) DO NOTHING",
    )
    .bind(project_id)
    .bind(org_id)
    .execute(&mut *conn)
    .await?;
    Ok(
        sqlx::query_scalar("SELECT version FROM feature_maps WHERE project_id = $1 FOR UPDATE")
            .bind(project_id)
            .fetch_one(conn)
            .await?,
    )
}

/// The map's next version, for one change of it.
async fn next_version(conn: &mut PgConnection, project_id: Uuid) -> AppResult<i32> {
    Ok(sqlx::query_scalar(
        "UPDATE feature_maps SET version = version + 1, updated_at = now() \
         WHERE project_id = $1 RETURNING version",
    )
    .bind(project_id)
    .fetch_one(conn)
    .await?)
}

/// The version one run's changes share: the map's next, taken with the first change.
async fn bump(
    version: &mut Option<i32>,
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<i32> {
    match *version {
        Some(v) => Ok(v),
        None => {
            let v = next_version(conn, project_id).await?;
            *version = Some(v);
            Ok(v)
        }
    }
}

/// Who made a change.
#[derive(Debug, Clone)]
pub enum Source {
    /// A verify job's artifact on an item.
    Verify {
        job_id: Uuid,
        item_id: Uuid,
        item_key: String,
    },
    /// A survey's report.
    Survey { survey_id: Uuid },
    /// A staff member, by hand.
    Staff(Uuid),
}

impl Source {
    fn job(&self) -> Option<Uuid> {
        match self {
            Source::Verify { job_id, .. } => Some(*job_id),
            _ => None,
        }
    }
    fn item(&self) -> Option<Uuid> {
        match self {
            Source::Verify { item_id, .. } => Some(*item_id),
            _ => None,
        }
    }
    fn item_key(&self) -> Option<String> {
        match self {
            Source::Verify { item_key, .. } => Some(item_key.clone()),
            _ => None,
        }
    }
    fn survey(&self) -> Option<Uuid> {
        match self {
            Source::Survey { survey_id } => Some(*survey_id),
            _ => None,
        }
    }
    fn user(&self) -> Option<Uuid> {
        match self {
            Source::Staff(id) => Some(*id),
            _ => None,
        }
    }
}

/// The map a change is made to, and under which version.
#[derive(Debug, Clone, Copy)]
struct Place {
    org_id: Uuid,
    project_id: Uuid,
    version: i32,
}

/// Record one change of `subject` (`entry` or `flow`) `slug`.
async fn log_of(
    conn: &mut PgConnection,
    place: Place,
    subject: &str,
    slug: &str,
    kind: &str,
    fields: Value,
    source: &Source,
) -> AppResult<()> {
    sqlx::query(
        "INSERT INTO feature_map_changes (org_id, project_id, version, subject, slug, kind, \
           fields, by_user, job_id, item_id, survey_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(place.org_id)
    .bind(place.project_id)
    .bind(place.version)
    .bind(subject)
    .bind(slug)
    .bind(kind)
    .bind(Json(fields))
    .bind(source.user())
    .bind(source.job())
    .bind(source.item())
    .bind(source.survey())
    .execute(conn)
    .await?;
    Ok(())
}

/// Record one change of entry `slug`.
async fn log(
    conn: &mut PgConnection,
    place: Place,
    slug: &str,
    kind: &str,
    fields: Value,
    source: &Source,
) -> AppResult<()> {
    log_of(conn, place, "entry", slug, kind, fields, source).await
}

/// Write `content` and ownership of entry `id` back, its actions with it: `had` is what it
/// held. An action that leads to a slug the map does not have leads nowhere.
async fn store(
    conn: &mut PgConnection,
    place: Place,
    id: Uuid,
    content: &Content,
    staff_fields: &[String],
    proposals: &BTreeMap<String, StoredProposal>,
    had: &[ActionRow],
) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_map_entries SET title = $2, kind = $3, area = $4, parent = $5, step = $6, \
           url = $7, menu = $8, summary = $9, notes = $10, fields = $11, shortcuts = $12, \
           api = $13, staff_fields = $14, proposals = $15, version = $16, updated_at = now() \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&content.title)
    .bind(content.kind.as_str())
    .bind(&content.area)
    .bind(&content.parent)
    .bind(content.parent.as_ref().and(content.step.as_ref()))
    .bind(&content.url)
    .bind(&content.menu)
    .bind(&content.summary)
    .bind(&content.notes)
    .bind(&content.fields)
    .bind(Json(&content.shortcuts))
    .bind(Json(&content.api))
    .bind(staff_fields)
    .bind(Json(proposals))
    .bind(place.version)
    .execute(&mut *conn)
    .await?;
    let keep: BTreeSet<String> = content.actions.iter().map(ActionSpec::key).collect();
    for gone in had.iter().filter(|h| !keep.contains(&h.key())) {
        sqlx::query(
            "DELETE FROM feature_map_actions WHERE entry_id = $1 AND lower(btrim(label)) = $2",
        )
        .bind(id)
        .bind(gone.key())
        .execute(&mut *conn)
        .await?;
    }
    for (at, spec) in content.actions.iter().enumerate() {
        let position = i32::try_from(at).unwrap_or(i32::MAX);
        let key = spec.key();
        match had.iter().find(|h| h.key() == key) {
            Some(h) if h.spec() == *spec && h.position == position => {}
            Some(_) => {
                sqlx::query(
                    "UPDATE feature_map_actions SET label = $3, kind = $4, state = $5, \
                       changes_data = $6, condition = $7, position = $8, updated_at = now(), \
                       to_entry_id = (SELECT id FROM feature_map_entries \
                                      WHERE project_id = $9 AND slug = $10) \
                     WHERE entry_id = $1 AND lower(btrim(label)) = $2",
                )
                .bind(id)
                .bind(&key)
                .bind(&spec.label)
                .bind(spec.kind.as_str())
                .bind(&spec.state)
                .bind(spec.changes_data)
                .bind(&spec.condition)
                .bind(position)
                .bind(place.project_id)
                .bind(&spec.to)
                .execute(&mut *conn)
                .await?;
            }
            None => {
                sqlx::query(
                    "INSERT INTO feature_map_actions (org_id, project_id, entry_id, position, \
                       label, kind, state, changes_data, condition, to_entry_id) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, \
                       (SELECT id FROM feature_map_entries WHERE project_id = $2 AND slug = $10))",
                )
                .bind(place.org_id)
                .bind(place.project_id)
                .bind(id)
                .bind(position)
                .bind(&spec.label)
                .bind(spec.kind.as_str())
                .bind(&spec.state)
                .bind(spec.changes_data)
                .bind(&spec.condition)
                .bind(&spec.to)
                .execute(&mut *conn)
                .await?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Observations

/// What merging one run's report did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Observed {
    /// Screens reached (new ones included).
    pub seen: i32,
    pub added: i32,
    /// Entries and actions now stale.
    pub stale: i32,
    /// Fields of staff's that a run saw otherwise.
    pub proposed: i32,
    /// Flows the run walked that the map now holds or was offered.
    pub flows: i32,
    /// What a survey saw a way to and did not open: the map's backlog now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_opened: Option<i32>,
    /// What was left out and why: a screen (new without a title, or unknown and not reached),
    /// a field of one that did not hold, an action or a flow the map cannot place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// Merge `report` into project `project_id`'s map, as `source` saw it (docs/api.md, "How it
/// merges"). `pictures` are the run's files by name; a screen's screenshot names one of them.
pub async fn observe(
    conn: &mut PgConnection,
    org_id: Uuid,
    project_id: Uuid,
    source: &Source,
    report: &FeatureMapReport,
    pictures: &BTreeMap<String, Screenshot>,
) -> AppResult<Observed> {
    lock_map(conn, org_id, project_id).await?;
    let mut version: Option<i32> = None;
    let mut out = Observed::default();
    let survey = matches!(source, Source::Survey { .. });
    let now = Utc::now();
    // The new screens first, by their titles alone: a screen's parent, or the screen one of
    // its actions leads to, may be one the same run adds further down.
    let mut created = BTreeSet::new();
    let mut nest = parents(conn, project_id).await?;
    for screen in &report.screens {
        let slug = screen.slug.as_str();
        let title = screen
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let (Some(title), true, false) = (title, screen.reached, nest.contains_key(slug)) else {
            continue;
        };
        let v = bump(&mut version, conn, project_id).await?;
        sqlx::query(
            "INSERT INTO feature_map_entries (id, org_id, project_id, slug, title, version) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(org_id)
        .bind(project_id)
        .bind(slug)
        .bind(title)
        .bind(v)
        .execute(&mut *conn)
        .await?;
        created.insert(slug.to_owned());
        nest.insert(slug.to_owned(), None);
    }
    let known: BTreeSet<String> = nest.keys().cloned().collect();
    for screen in &report.screens {
        let slug = screen.slug.as_str();
        let Some(row) = entry(conn, project_id, slug, true).await? else {
            out.left_out.push(if screen.reached {
                format!("{slug}: a new screen without a title")
            } else {
                format!("{slug}: not reached and not mapped")
            });
            continue;
        };
        let picture = screen
            .screenshot
            .as_deref()
            .and_then(|n| pictures.get(n))
            .cloned();
        if !screen.reached {
            let reason = screen.reason.as_deref().map(trimmed);
            if row.status() == MapStatus::Stale && row.status_reason == reason {
                continue;
            }
            let v = bump(&mut version, conn, project_id).await?;
            sqlx::query(
                "UPDATE feature_map_entries SET status = 'stale', status_reason = $2, \
                   version = $3, updated_at = now() WHERE id = $1",
            )
            .bind(row.id)
            .bind(&reason)
            .bind(v)
            .execute(&mut *conn)
            .await?;
            let place = Place {
                org_id,
                project_id,
                version: v,
            };
            log(
                conn,
                place,
                slug,
                "stale",
                json!({ "reason": reason }),
                source,
            )
            .await?;
            out.stale += 1;
            continue;
        }
        let is_new = created.contains(slug);
        let mut content = row.content();
        let mut proposals = row.proposals.0.clone();
        let mut updated = serde_json::Map::new();
        let mut proposed = serde_json::Map::new();
        let mut fields = observed(screen);
        // A parent the map cannot place is left out, and the step that came with it.
        if let Some(parent) = screen.parent.as_deref().map(str::trim)
            && let Err(why) = nesting(&nest, slug, parent)
        {
            out.left_out.push(format!("{slug}: parent left out: {why}"));
            fields.retain(|(f, _)| !matches!(f, Field::Parent | Field::Step));
        }
        let acts = merge_actions(slug, &content.actions, &screen.actions, &known);
        out.left_out.extend(acts.notes.iter().cloned());
        if acts.specs != content.actions {
            fields.push((Field::Actions, json!(acts.specs)));
        }
        let mut shared = Shared {
            staff_fields: &row.staff_fields,
            proposals: &mut proposals,
            source,
            now,
        };
        for (field, value) in fields {
            let have = content.get(field);
            let value = if field.is_list() && !survey {
                merged(field, &have, &value)
            } else {
                value
            };
            match shared.offer(field.as_str(), &have, value) {
                Offered::Nothing => {}
                Offered::Takes(value) => {
                    content.set(field, value.clone());
                    updated.insert(field.as_str().to_owned(), value);
                }
                Offered::Proposed(value) => {
                    proposed.insert(field.as_str().to_owned(), value);
                }
            }
        }
        // A step is how the entry is reached from its parent: without one it says nothing.
        if content.parent.is_none() && content.step.take().is_some() {
            updated.remove(Field::Step.as_str());
        }
        nest.insert(slug.to_owned(), content.parent.clone());
        // What the run saw of each action: there, or no longer working as the map says.
        let holds = |key: &String| content.actions.iter().any(|a| a.key() == *key);
        let back: Vec<&ActionRow> = row
            .actions
            .iter()
            .filter(|a| a.status() == MapStatus::Stale && acts.found.contains(&a.key()))
            .collect();
        let gone: Vec<&(String, String, String)> = acts
            .stale
            .iter()
            .filter(|(key, _, why)| {
                holds(key)
                    && row.actions.iter().any(|a| {
                        a.key() == *key
                            && (a.status() != MapStatus::Stale
                                || a.status_reason.as_deref() != Some(why))
                    })
            })
            .collect();
        let entry_back = row.status() == MapStatus::Stale;
        let changed = is_new
            || !updated.is_empty()
            || !proposed.is_empty()
            || entry_back
            || !back.is_empty()
            || !gone.is_empty()
            || proposals != row.proposals.0;
        let v = if changed {
            bump(&mut version, conn, project_id).await?
        } else {
            row.version
        };
        let place = Place {
            org_id,
            project_id,
            version: v,
        };
        store(
            conn,
            place,
            row.id,
            &content,
            &row.staff_fields,
            &proposals,
            &row.actions,
        )
        .await?;
        sqlx::query(
            "UPDATE feature_map_entries SET status = 'seen', status_reason = NULL, \
               seen_at = now(), seen_job_id = $2, seen_item_id = $3, seen_survey_id = $4, \
               screenshot = coalesce($5, screenshot) WHERE id = $1",
        )
        .bind(row.id)
        .bind(source.job())
        .bind(source.item())
        .bind(source.survey())
        .bind(picture.map(Json))
        .execute(&mut *conn)
        .await?;
        let found: Vec<&String> = acts.found.iter().filter(|k| holds(k)).collect();
        if !found.is_empty() {
            sqlx::query(
                "UPDATE feature_map_actions SET status = 'seen', status_reason = NULL, \
                   seen_at = now(), seen_job_id = $3, seen_item_id = $4, seen_survey_id = $5 \
                 WHERE entry_id = $1 AND lower(btrim(label)) = ANY($2)",
            )
            .bind(row.id)
            .bind(&found)
            .bind(source.job())
            .bind(source.item())
            .bind(source.survey())
            .execute(&mut *conn)
            .await?;
        }
        if is_new {
            log(conn, place, slug, "created", content.all(), source).await?;
            out.added += 1;
        } else {
            if entry_back {
                log(conn, place, slug, "seen", json!({}), source).await?;
            }
            if !updated.is_empty() {
                log(conn, place, slug, "updated", Value::Object(updated), source).await?;
            }
        }
        for action in back {
            log(
                conn,
                place,
                slug,
                "seen",
                json!({ "action": action.label }),
                source,
            )
            .await?;
        }
        for (key, label, why) in gone {
            // As the map writes it, whatever case the run gave it.
            let label = row.action(label).map_or(label, |a| &a.label);
            sqlx::query(
                "UPDATE feature_map_actions SET status = 'stale', status_reason = $3, \
                   updated_at = now() WHERE entry_id = $1 AND lower(btrim(label)) = $2",
            )
            .bind(row.id)
            .bind(key)
            .bind(why)
            .execute(&mut *conn)
            .await?;
            log(
                conn,
                place,
                slug,
                "stale",
                json!({ "action": label, "reason": why }),
                source,
            )
            .await?;
            out.stale += 1;
        }
        out.proposed += i32::try_from(proposed.len()).unwrap_or(i32::MAX);
        if !proposed.is_empty() {
            log(
                conn,
                place,
                slug,
                "proposed",
                Value::Object(proposed),
                source,
            )
            .await?;
        }
        out.seen += 1;
    }
    flows::observe(
        conn,
        org_id,
        project_id,
        source,
        report,
        &mut version,
        &mut out,
    )
    .await?;
    Ok(out)
}

/// A verify artifact `artifact` answering `job`: when it attaches [`FEATURE_MAP_FILE`], what
/// holds of it is merged into the item's project's map in the artifact's transaction; a file
/// that is no report, or of which no screen holds, is named in a [`EVENT_REFUSED`] org event
/// and the artifact stands.
pub async fn from_artifact(
    conn: &mut PgConnection,
    files: &FileStore,
    job: &db::JobRow,
    artifact: &thrum_protocol::Artifact,
) -> AppResult<()> {
    if job.payload.station.kind != StationKind::Verify {
        return Ok(());
    }
    let Some(file) = artifact.files.iter().find(|f| f.name == FEATURE_MAP_FILE) else {
        return Ok(());
    };
    let item = db::item_by_id(conn, job.item_id, false).await?;
    let project: String = sqlx::query_scalar("SELECT slug FROM projects WHERE id = $1")
        .bind(item.project_id)
        .fetch_one(&mut *conn)
        .await?;
    let about = json!({ "project": project, "item": item.key, "job_id": job.id });
    let (report, said) = match files.get(&file.sha256).await {
        Ok(bytes) => {
            let salvaged = FeatureMapReport::salvage_file(&bytes);
            (salvaged.report, salvaged.left_out)
        }
        Err(e) => (None, vec![format!("the file could not be read: {e}")]),
    };
    let Some(report) = report else {
        let mut data = about;
        data["problems"] = json!(said);
        vault::org_event(conn, job.org_id, EVENT_REFUSED, By::Board, data).await?;
        return Ok(());
    };
    let pictures: BTreeMap<String, Screenshot> = artifact
        .files
        .iter()
        .filter(|f| thrum_protocol::is_picture_name(&f.name))
        .map(|f| {
            (
                f.name.clone(),
                Screenshot {
                    name: f.name.clone(),
                    media_type: f.media_type.clone(),
                    sha256: f.sha256.as_str().to_owned(),
                    bytes: i64::try_from(f.bytes).unwrap_or(i64::MAX),
                },
            )
        })
        .collect();
    let source = Source::Verify {
        job_id: job.id,
        item_id: item.id,
        item_key: item.key.clone(),
    };
    let mut observed = observe(
        conn,
        job.org_id,
        item.project_id,
        &source,
        &report,
        &pictures,
    )
    .await?;
    // What the file itself did not hold, then what the map could not place.
    observed.left_out.splice(0..0, said);
    let mut data = about;
    data["seen"] = json!(observed.seen);
    data["added"] = json!(observed.added);
    data["stale"] = json!(observed.stale);
    data["proposed"] = json!(observed.proposed);
    data["flows"] = json!(observed.flows);
    if !observed.left_out.is_empty() {
        data["left_out"] = json!(observed.left_out);
    }
    vault::org_event(conn, job.org_id, EVENT_OBSERVED, By::Board, data).await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Staff

/// docs/api.md `EntryEdit`: a field left out stays; `""` or `[]` clears it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntryEdit {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<ScreenKind>,
    #[serde(default)]
    pub area: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub menu: Option<Vec<String>>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    #[serde(default)]
    pub actions: Option<Vec<ActionSpec>>,
    #[serde(default)]
    pub shortcuts: Option<Vec<Shortcut>>,
    #[serde(default)]
    pub api: Option<Vec<ApiCall>>,
}

impl EntryEdit {
    /// The fields it sets, each with the value an entry would then hold (`None` clears a text).
    fn values(&self) -> Vec<(Field, Value)> {
        let text = |o: &Option<String>| {
            o.as_deref().map(|s| {
                if s.trim().is_empty() {
                    Value::Null
                } else {
                    json!(trimmed(s))
                }
            })
        };
        let mut out = Vec::new();
        for (field, value) in [
            (Field::Title, text(&self.title)),
            (Field::Kind, self.kind.map(|k| json!(k))),
            (Field::Area, text(&self.area)),
            (Field::Parent, text(&self.parent)),
            (Field::Step, text(&self.step)),
            (Field::Url, text(&self.url)),
            (
                Field::Menu,
                self.menu.as_ref().map(|l| json!(trimmed_list(l))),
            ),
            (Field::Summary, text(&self.summary)),
            (Field::Notes, text(&self.notes)),
            (
                Field::Fields,
                self.fields.as_ref().map(|l| json!(trimmed_list(l))),
            ),
            (
                Field::Actions,
                self.actions
                    .as_ref()
                    .map(|l| json!(l.iter().map(ActionSpec::trimmed).collect::<Vec<_>>())),
            ),
            (Field::Shortcuts, self.shortcuts.as_ref().map(|l| json!(l))),
            (Field::Api, self.api.as_ref().map(|l| json!(l))),
        ] {
            if let Some(v) = value {
                out.push((field, v));
            }
        }
        out
    }

    /// Every problem, in the order of docs/api.md: the slug, then each field as a report's
    /// screen checks it (a cleared one is not checked). `parent` is the entry's own when the
    /// edit names none: a step is checked against it.
    pub fn problems(&self, slug: &str, creating: bool, parent: Option<&str>) -> Vec<String> {
        let mut out = Vec::new();
        if !thrum_protocol::is_slug(slug) {
            out.push(format!(
                "slug {slug:?} is not lower-case letters, digits and -, starting with a letter or \
                 digit, at most 64"
            ));
        }
        let blank = |o: &Option<String>| o.as_deref().is_some_and(|s| s.trim().is_empty());
        match &self.title {
            None if creating => out.push("a new entry needs a title".to_owned()),
            Some(_) if blank(&self.title) => out.push("title cannot be cleared".to_owned()),
            _ => {}
        }
        let keep = |o: &Option<String>| o.clone().filter(|s| !s.trim().is_empty());
        let screen = ScreenObservation {
            title: keep(&self.title),
            kind: self.kind,
            area: keep(&self.area),
            parent: match &self.parent {
                Some(_) => keep(&self.parent),
                None => parent.map(str::to_owned),
            },
            step: keep(&self.step),
            url: keep(&self.url),
            menu: self.menu.clone().unwrap_or_default(),
            summary: keep(&self.summary),
            notes: keep(&self.notes),
            fields: self.fields.clone().unwrap_or_default(),
            actions: self
                .actions
                .iter()
                .flatten()
                .map(ActionSpec::observation)
                .collect(),
            shortcuts: self.shortcuts.clone().unwrap_or_default(),
            api: self.api.clone().unwrap_or_default(),
            ..ScreenObservation::reached(if thrum_protocol::is_slug(slug) {
                slug
            } else {
                "entry"
            })
        };
        if let Err(errors) = FeatureMapReport::new(vec![screen]).validate() {
            out.extend(errors.iter().map(|e| unplaced(e.to_string())));
        }
        out
    }
}

/// A problem without the place a report gives it: `title is empty`.
fn unplaced(problem: String) -> String {
    problem
        .split_once("): ")
        .map(|(_, rest)| rest.to_owned())
        .unwrap_or(problem)
}

/// Staff's edit of entry `slug` of `project` (made when it has none): each field whose value
/// changes becomes staff's and drops its proposal.
pub async fn edit(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    edit: &EntryEdit,
    by: Uuid,
) -> AppResult<EntryView> {
    lock_map(conn, project.org_id, project.id).await?;
    let row = entry(conn, project.id, slug, true).await?;
    let mut problems = edit.problems(
        slug,
        row.is_none(),
        row.as_ref().and_then(|r| r.parent.as_deref()),
    );
    // What only the map knows: the parent and each action's target are entries of it.
    let nest = parents(conn, project.id).await?;
    if let Some(parent) = edit
        .parent
        .as_deref()
        .map(str::trim)
        .filter(|p| thrum_protocol::is_slug(p) && *p != slug)
    {
        let mut nest = nest.clone();
        nest.entry(slug.to_owned()).or_insert(None);
        if let Err(why) = nesting(&nest, slug, parent) {
            problems.push(format!("parent: {why}"));
        }
    }
    for action in edit.actions.iter().flatten() {
        if let Some(to) = action
            .to
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            && thrum_protocol::is_slug(to)
            && to != slug
            && !nest.contains_key(to)
        {
            problems.push(format!(
                "action {:?} leads to {to}, which is not in the map",
                action.label.trim()
            ));
        }
    }
    if !problems.is_empty() {
        return Err(AppError::invalid(
            "the entry is not valid".to_owned(),
            problems,
        ));
    }
    let source = Source::Staff(by);
    let (id, mut content, mut staff_fields, mut proposals, had, created) = match row {
        Some(r) => (
            r.id,
            r.content(),
            r.staff_fields.clone(),
            r.proposals.0.clone(),
            r.actions,
            false,
        ),
        None => (
            Uuid::new_v4(),
            Content::default(),
            Vec::new(),
            BTreeMap::new(),
            Vec::new(),
            true,
        ),
    };
    let mut values = edit.values();
    // An entry that lives in no other is reached by no step from one.
    let parent_after = values
        .iter()
        .find(|(f, _)| *f == Field::Parent)
        .map_or(content.parent.is_some(), |(_, v)| !v.is_null());
    if !parent_after && content.step.is_some() {
        values.retain(|(f, _)| *f != Field::Step);
        values.push((Field::Step, Value::Null));
    }
    let mut changed = serde_json::Map::new();
    for (field, value) in values {
        if content.get(field) == value {
            continue;
        }
        content.set(field, value.clone());
        if !staff_fields.iter().any(|f| f == field.as_str()) {
            staff_fields.push(field.as_str().to_owned());
        }
        proposals.remove(field.as_str());
        changed.insert(field.as_str().to_owned(), value);
    }
    if changed.is_empty() {
        return entry_view(conn, project.id, slug).await;
    }
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    if created {
        sqlx::query(
            "INSERT INTO feature_map_entries (id, org_id, project_id, slug, title, version) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(id)
        .bind(project.org_id)
        .bind(project.id)
        .bind(slug)
        .bind(&content.title)
        .bind(place.version)
        .execute(&mut *conn)
        .await?;
    }
    store(conn, place, id, &content, &staff_fields, &proposals, &had).await?;
    sqlx::query("UPDATE feature_map_entries SET edited_by = $2, edited_at = now() WHERE id = $1")
        .bind(id)
        .bind(by)
        .execute(&mut *conn)
        .await?;
    log(
        conn,
        place,
        slug,
        if created { "created" } else { "edited" },
        Value::Object(changed),
        &source,
    )
    .await?;
    entry_view(conn, project.id, slug).await
}

async fn existing(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
) -> AppResult<EntryRow> {
    lock_map(conn, project.org_id, project.id).await?;
    entry(conn, project.id, slug, true)
        .await?
        .ok_or_else(|| AppError::not_found(format!("no entry {slug} in the feature map")))
}

/// Staff remove entry `slug`; its last content stays in its `deleted` change. The entries
/// that lived in it stand on their own, and an action that led to it leads nowhere.
pub async fn delete(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    by: Uuid,
) -> AppResult<()> {
    let row = existing(conn, project, slug).await?;
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    let source = Source::Staff(by);
    let mut last = row.content().all();
    last["status"] = json!(row.status());
    let orphans: Vec<String> = sqlx::query_scalar(
        "UPDATE feature_map_entries SET parent = NULL, step = NULL, version = $3, \
           updated_at = now() WHERE project_id = $1 AND parent = $2 RETURNING slug",
    )
    .bind(project.id)
    .bind(slug)
    .bind(place.version)
    .fetch_all(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM feature_map_entries WHERE id = $1")
        .bind(row.id)
        .execute(&mut *conn)
        .await?;
    log(conn, place, slug, "deleted", last, &source).await?;
    for orphan in orphans {
        log(
            conn,
            place,
            &orphan,
            "updated",
            json!({ "parent": null, "step": null }),
            &source,
        )
        .await?;
    }
    Ok(())
}

/// Staff mark entry `slug` seen or stale (with why).
pub async fn mark(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    status: MapStatus,
    reason: Option<&str>,
    by: Uuid,
) -> AppResult<EntryView> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    let mut problems = Vec::new();
    if status == MapStatus::Seen && reason.is_some() {
        problems.push("a reason is for marking it stale".to_owned());
    }
    if reason.is_some_and(|r| r.chars().count() > thrum_protocol::feature_map::TEXT_MAX) {
        problems.push(format!(
            "reason is longer than {} characters",
            thrum_protocol::feature_map::TEXT_MAX
        ));
    }
    if !problems.is_empty() {
        return Err(AppError::invalid("the mark is not valid", problems));
    }
    let row = existing(conn, project, slug).await?;
    if row.status() == status && row.status_reason.as_deref() == reason {
        return Ok(row.into());
    }
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    sqlx::query(
        "UPDATE feature_map_entries SET status = $2, status_reason = $3, version = $4, \
           updated_at = now() WHERE id = $1",
    )
    .bind(row.id)
    .bind(status.as_str())
    .bind(reason)
    .bind(place.version)
    .execute(&mut *conn)
    .await?;
    log(
        conn,
        place,
        slug,
        "marked",
        json!({ "status": status, "reason": reason }),
        &Source::Staff(by),
    )
    .await?;
    entry_view(conn, project.id, slug).await
}

/// Staff accept a run's proposal of `field` (its value replaces theirs, and the field is the
/// runs' again) or dismiss it (theirs stays).
pub async fn decide(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
    field: &str,
    accept: bool,
    by: Uuid,
) -> AppResult<EntryView> {
    let row = existing(conn, project, slug).await?;
    let missing = || AppError::not_found(format!("no proposal of {field} on {slug}"));
    let field = Field::parse(field).ok_or_else(missing)?;
    let mut proposals = row.proposals.0.clone();
    let proposal = proposals.remove(field.as_str()).ok_or_else(missing)?;
    let mut content = row.content();
    let mut staff_fields = row.staff_fields.clone();
    if accept {
        // The map may have changed since the run proposed it.
        if let (Field::Parent, Some(parent)) = (field, proposal.value.as_str()) {
            let nest = parents(conn, project.id).await?;
            nesting(&nest, slug, parent)
                .map_err(|why| AppError::conflict(format!("the proposed parent: {why}")))?;
        }
        content.set(field, proposal.value.clone());
        staff_fields.retain(|f| f != field.as_str());
    }
    let place = Place {
        org_id: project.org_id,
        project_id: project.id,
        version: next_version(conn, project.id).await?,
    };
    store(
        conn,
        place,
        row.id,
        &content,
        &staff_fields,
        &proposals,
        &row.actions,
    )
    .await?;
    log(
        conn,
        place,
        slug,
        if accept { "accepted" } else { "dismissed" },
        json!({ field.as_str(): proposal.value }),
        &Source::Staff(by),
    )
    .await?;
    entry_view(conn, project.id, slug).await
}

/// Entry `slug`'s picture: its file in the store and its media type.
pub async fn screenshot(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: &str,
) -> AppResult<Screenshot> {
    entry(conn, project.id, slug, false)
        .await?
        .and_then(|r| r.screenshot.map(|Json(s)| s))
        .ok_or_else(|| AppError::not_found(format!("{slug} has no screenshot")))
}

/// docs/api.md `MapChange`.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Change {
    pub id: i64,
    pub version: i32,
    /// The entry it changed; `None` for a flow's.
    pub entry: Option<String>,
    /// The flow it changed; `None` for an entry's.
    pub flow: Option<String>,
    pub kind: String,
    pub fields: Json<Value>,
    pub by: Option<String>,
    pub item: Option<String>,
    pub survey: Option<Uuid>,
    pub at: DateTime<Utc>,
}

/// The project's changes, newest first: of entry `slug` only, or of flow `flow` only, when
/// given.
pub async fn changes(
    conn: &mut PgConnection,
    project: &ProjectRow,
    slug: Option<&str>,
    flow: Option<&str>,
) -> AppResult<Vec<Change>> {
    Ok(sqlx::query_as(
        "SELECT c.id, c.version, CASE WHEN c.subject = 'entry' THEN c.slug END AS entry, \
           CASE WHEN c.subject = 'flow' THEN c.slug END AS flow, c.kind, c.fields, \
           u.name AS \"by\", i.key AS item, c.survey_id AS survey, c.created_at AS at \
         FROM feature_map_changes c LEFT JOIN users u ON u.id = c.by_user \
         LEFT JOIN items i ON i.id = c.item_id \
         WHERE c.project_id = $1 \
           AND ($2::text IS NULL OR (c.subject = 'entry' AND c.slug = $2)) \
           AND ($3::text IS NULL OR (c.subject = 'flow' AND c.slug = $3)) \
         ORDER BY c.id DESC LIMIT $4",
    )
    .bind(project.id)
    .bind(slug)
    .bind(flow)
    .bind(CHANGES_LISTED)
    .fetch_all(conn)
    .await?)
}

// ---------------------------------------------------------------------------------------
// What a job reads

/// Words of `text` that can name a screen: lower case, three letters or more, not the
/// commonest.
fn words(text: &str) -> BTreeSet<String> {
    const COMMON: [&str; 24] = [
        "the", "and", "for", "with", "that", "this", "from", "into", "when", "then", "are", "was",
        "not", "all", "can", "has", "have", "its", "our", "you", "your", "but", "any", "each",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|w| !COMMON.contains(&w.as_str()))
        .collect()
}

/// How like `item` an entry is: its labels against the entry's area, its words against the
/// entry's slug, title and area (twice) and its menu and path, and its text naming the
/// entry's path or slug outright.
fn likeness(
    row: &EntryRow,
    labels: &BTreeSet<String>,
    item_words: &BTreeSet<String>,
    text: &str,
) -> u32 {
    let mut score = 0u32;
    if let Some(area) = row.area.as_deref() {
        let area_words = words(area);
        if labels.contains(&area.trim().to_lowercase())
            || labels.iter().any(|l| area_words.contains(l))
        {
            score += 6;
        }
    }
    let strong: BTreeSet<String> = words(&row.slug.replace('-', " "))
        .into_iter()
        .chain(words(&row.title))
        .chain(row.area.as_deref().map(words).unwrap_or_default())
        .collect();
    let weak: BTreeSet<String> = row
        .menu
        .iter()
        .flat_map(|m| words(m))
        .chain(row.url.as_deref().map(words).unwrap_or_default())
        .filter(|w| !strong.contains(w))
        .collect();
    let count = |set: &BTreeSet<String>| {
        u32::try_from(set.intersection(item_words).count()).unwrap_or(u32::MAX)
    };
    score += 2 * count(&strong) + count(&weak);
    let lower = text.to_lowercase();
    let named = row
        .url
        .as_deref()
        .is_some_and(|u| u.len() > 1 && lower.contains(&u.to_lowercase()))
        || words(text).contains(&row.slug);
    if named {
        score += 8;
    }
    score
}

/// How like `item` a flow is: its words against the flow's slug and title (twice) and its
/// summary, its text naming the flow's slug outright, and half the likeness of the screen it
/// walks that is most like the item.
fn flow_likeness(
    row: &flows::FlowRow,
    item_words: &BTreeSet<String>,
    text: &str,
    entries: &BTreeMap<&str, u32>,
) -> u32 {
    let strong: BTreeSet<String> = words(&row.slug.replace('-', " "))
        .into_iter()
        .chain(words(&row.title))
        .collect();
    let weak: BTreeSet<String> = row
        .summary
        .as_deref()
        .map(words)
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !strong.contains(w))
        .collect();
    let count = |set: &BTreeSet<String>| {
        u32::try_from(set.intersection(item_words).count()).unwrap_or(u32::MAX)
    };
    let mut score = 2 * count(&strong) + count(&weak);
    if text.to_lowercase().contains(&row.slug) {
        score += 8;
    }
    let walked = row
        .entries()
        .filter_map(|slug| entries.get(slug))
        .max()
        .copied()
        .unwrap_or(0);
    score + walked / 2
}

/// What an entry a carried flow walks gains in likeness: its screens come with the flow.
const ON_A_FLOW: u32 = 6;

/// What a job of `station` on `item` carries of its project's map: for
/// verify, spec and plan, every entry and flow in full when they fit, else the flows and
/// entries most like the item in full and a line for each other; for build, only the entries
/// and flows like the item. `None` when there is nothing to carry. `flows` is whether the
/// job's reader reads what later versions added: without it the map is flat as the first version carried it
/// (no parent, actions as labels, no flow).
pub async fn for_job(
    conn: &mut PgConnection,
    item: &ItemRow,
    station: StationKind,
    flows: bool,
) -> AppResult<Option<JobFeatureMap>> {
    let whole = match station {
        StationKind::Verify | StationKind::Spec | StationKind::Plan => true,
        StationKind::Build => false,
        _ => return Ok(None),
    };
    let rows = entries(conn, item.project_id).await?;
    let flow_rows = if flows {
        flows::all(conn, item.project_id).await?
    } else {
        Vec::new()
    };
    if rows.is_empty() && flow_rows.is_empty() {
        return Ok(None);
    }
    let version: i32 = sqlx::query_scalar("SELECT version FROM feature_maps WHERE project_id = $1")
        .bind(item.project_id)
        .fetch_optional(&mut *conn)
        .await?
        .unwrap_or(1);
    let mut text = format!("{}\n{}", item.title, item.body);
    if let Some(Json(c)) = &item.contract {
        text.push_str(&format!(
            "\n{}\n{}\n{}",
            c.directive, c.context, c.verification
        ));
    }
    let labels: BTreeSet<String> = item
        .labels
        .iter()
        .map(|l| l.trim().to_lowercase())
        .collect();
    let item_words = words(&text);
    let mut scored: Vec<(u32, usize, &EntryRow)> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (likeness(r, &labels, &item_words, &text), i, r))
        .collect();
    let like: BTreeMap<&str, u32> = scored
        .iter()
        .map(|(score, _, r)| (r.slug.as_str(), *score))
        .collect();
    let by_slug = flows::by_slug(&rows);
    let mut walked: Vec<(u32, usize, &flows::FlowRow)> = flow_rows
        .iter()
        .enumerate()
        .map(|(i, f)| (flow_likeness(f, &item_words, &text, &like), i, f))
        .collect();
    // Most like first; the map's own order (area, title) among equals.
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    walked.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let entry = |row: &EntryRow| {
        if flows {
            row.for_job()
        } else {
            row.for_job().flattened()
        }
    };
    let mut map = JobFeatureMap {
        version: u32::try_from(version.max(1)).unwrap_or(1),
        entries: Vec::new(),
        index: Vec::new(),
        flows: Vec::new(),
        flow_index: Vec::new(),
        omitted: 0,
    };
    let all_chars: usize = scored
        .iter()
        .map(|(_, _, r)| entry(r).chars())
        .sum::<usize>()
        + walked
            .iter()
            .map(|(_, _, f)| f.for_job(&by_slug).chars())
            .sum::<usize>();
    if whole && all_chars <= FEATURE_MAP_MAX_CHARS {
        map.entries = scored.iter().map(|(_, _, r)| entry(r)).collect();
        map.flows = walked.iter().map(|(_, _, f)| f.for_job(&by_slug)).collect();
        return Ok(Some(map));
    }
    let room = if whole {
        FEATURE_MAP_MAX_CHARS - INDEX_RESERVE
    } else {
        FEATURE_MAP_MAX_CHARS
    };
    let mut used = 0;
    // The flows like the item first, in at most a third of the room: a flow is the shortest
    // way to say how its screens connect, and the screens it walks come with it.
    let mut on_a_flow: BTreeSet<&str> = BTreeSet::new();
    let mut flow_lines = Vec::new();
    for (score, _, row) in &walked {
        let flow = row.for_job(&by_slug);
        if *score > 0 && used + flow.chars() <= room / 3 {
            used += flow.chars();
            on_a_flow.extend(row.entries());
            map.flows.push(flow);
        } else if *score > 0 || whole {
            flow_lines.push(flow.line());
        }
    }
    for (score, _, row) in &mut scored {
        if on_a_flow.contains(row.slug.as_str()) {
            *score += ON_A_FLOW;
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut rest = Vec::new();
    for (score, _, row) in &scored {
        let full = entry(row);
        if *score > 0 && used + full.chars() <= room {
            used += full.chars();
            map.entries.push(full);
        } else if *score > 0 || whole {
            rest.push(*row);
        }
    }
    for line in flow_lines {
        if whole && used + line.chars() <= FEATURE_MAP_MAX_CHARS {
            used += line.chars();
            map.flow_index.push(line);
        } else {
            map.omitted += 1;
        }
    }
    for row in rest {
        let mut line = row.index_line();
        if !flows {
            line.parent = None;
        }
        if whole && used + line.chars() <= FEATURE_MAP_MAX_CHARS {
            used += line.chars();
            map.index.push(line);
        } else {
            map.omitted += 1;
        }
    }
    Ok((!map.is_empty()).then_some(map))
}

// ---------------------------------------------------------------------------------------
// Surveys

/// docs/api.md `SurveySettings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurveySettings {
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default = "d_timezone")]
    pub timezone: String,
    #[serde(default = "d_model")]
    pub model: String,
    #[serde(default = "d_effort")]
    pub effort: Effort,
    #[serde(default = "d_max_usd")]
    pub max_usd_micros: u64,
    #[serde(default = "d_max_turns")]
    pub max_turns: u32,
    #[serde(default = "d_timeout")]
    pub timeout_seconds: u32,
    #[serde(default = "d_queue")]
    pub queue_seconds: u32,
    /// The labels a survey's runner needs. `None` (never set): the workflow's verify step's
    /// ([`SurveySettings::labels`]); `Some([])`: any runner that takes tasks.
    #[serde(default)]
    pub runner_labels: Option<Vec<String>>,
}

fn d_timezone() -> String {
    "UTC".to_owned()
}
fn d_model() -> String {
    "claude-sonnet-5-5".to_owned()
}
fn d_effort() -> Effort {
    Effort::Medium
}
fn d_max_usd() -> u64 {
    5_000_000
}
fn d_max_turns() -> u32 {
    150
}
fn d_timeout() -> u32 {
    3_600
}
fn d_queue() -> u32 {
    3_600
}

impl Default for SurveySettings {
    fn default() -> SurveySettings {
        SurveySettings {
            schedule: None,
            timezone: d_timezone(),
            model: d_model(),
            effort: d_effort(),
            max_usd_micros: d_max_usd(),
            max_turns: d_max_turns(),
            timeout_seconds: d_timeout(),
            queue_seconds: d_queue(),
            runner_labels: None,
        }
    }
}

impl SurveySettings {
    /// The schedule, `None` when it is blank.
    pub(crate) fn cron(&self) -> Option<&str> {
        self.schedule
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// The labels a survey's runner needs: the settings' own when staff set them (none: any
    /// runner that takes tasks), else those of `workflow`'s verify step, since a survey reaches
    /// stage with verify's browser and sign-in as a verify job does; any runner when the
    /// workflow has no verify step or its step names no label.
    pub fn labels(&self, workflow: &Workflow) -> Vec<String> {
        match &self.runner_labels {
            Some(labels) => labels.clone(),
            None => workflow
                .column_of(StationKind::Verify)
                .and_then(|column| workflow.step(column, StationKind::Verify))
                .map(|(_, step)| step.runner_labels.iter().cloned().collect())
                .unwrap_or_default(),
        }
    }

    /// Every problem, in a stable order; `now` starts the schedule's check.
    pub fn problems(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut out = Vec::new();
        if self.timezone.parse::<chrono_tz::Tz>().is_err() {
            out.push(format!(
                "timezone {:?} is not an IANA time zone",
                self.timezone
            ));
        }
        if let Some(schedule) = self.cron() {
            match routines::next_after(schedule, &self.timezone, now) {
                None => out.push(format!(
                    "schedule {schedule:?} is not five cron fields that come round"
                )),
                Some(mut at) => {
                    for _ in 0..GAP_CHECKS {
                        let Some(next) = routines::next_after(schedule, &self.timezone, at) else {
                            break;
                        };
                        if next - at < Duration::hours(MIN_SURVEY_GAP_HOURS) {
                            out.push(format!(
                                "schedule {schedule:?} runs more often than once a day; a survey \
                                 walks the whole app"
                            ));
                            break;
                        }
                        at = next;
                    }
                }
            }
        }
        if self.model.trim().is_empty() || self.model.chars().count() > 100 {
            out.push("model is empty or longer than 100 characters".to_owned());
        }
        if self.max_usd_micros == 0 {
            out.push(
                "max_usd_micros must be above 0: a survey no one watches has a ceiling".to_owned(),
            );
        }
        if !(1..=400).contains(&self.max_turns) {
            out.push("max_turns is 1 to 400".to_owned());
        }
        if !(300..=7_200).contains(&self.timeout_seconds) {
            out.push("timeout_seconds is 300 to 7200".to_owned());
        }
        if !(60..=86_400).contains(&self.queue_seconds) {
            out.push("queue_seconds is 60 to 86400".to_owned());
        }
        if let Some(labels) = &self.runner_labels
            && (labels.len() > 20
                || labels
                    .iter()
                    .any(|l| l.trim().is_empty() || l.chars().count() > 64))
        {
            out.push("runner_labels: at most 20, each 1 to 64 characters".to_owned());
        }
        out
    }
}

/// docs/api.md `Survey`.
#[derive(Debug, Clone, Serialize)]
pub struct SurveyView {
    pub settings: SurveySettings,
    pub schedule_text: String,
    pub next_at: Option<DateTime<Utc>>,
    pub last: Option<SurveyRun>,
    pub browser: bool,
}

/// docs/api.md `SurveyRun`.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct SurveyRun {
    pub id: Uuid,
    pub project: String,
    pub status: String,
    pub trigger: String,
    pub started_by: Option<String>,
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[sqlx(default)]
    pub report: Option<String>,
    pub cause: Option<String>,
    pub seen: i32,
    pub added: i32,
    pub stale: i32,
    pub proposed: i32,
    /// What it saw a way to and did not open: the backlog it left.
    pub not_opened: i32,
    pub cost_usd_micros: i64,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(skip)]
    pub org_id: Uuid,
    #[serde(skip)]
    pub project_id: Uuid,
    #[serde(skip)]
    pub reported_at: Option<DateTime<Utc>>,
}

const RUN_COLUMNS: &str = "s.id, p.slug AS project, s.status, s.trigger, u.name AS started_by, \
    s.summary, s.cause, s.seen, s.added, s.stale, s.proposed, s.not_opened, s.cost_usd_micros, \
    s.created_at, s.started_at, s.finished_at, s.org_id, s.project_id, s.reported_at";
const RUN_FROM: &str = "feature_surveys s JOIN projects p ON p.id = s.project_id \
    LEFT JOIN users u ON u.id = s.started_by";

async fn settings(
    conn: &mut PgConnection,
    project_id: Uuid,
) -> AppResult<(SurveySettings, Option<DateTime<Utc>>)> {
    let row: Option<(Json<Value>, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT survey, survey_next_at FROM feature_maps WHERE project_id = $1")
            .bind(project_id)
            .fetch_optional(conn)
            .await?;
    Ok(match row {
        Some((Json(v), next)) => (serde_json::from_value(v).unwrap_or_default(), next),
        None => (SurveySettings::default(), None),
    })
}

/// The enabled connections granted to verify: whether there is one, and whether one of them
/// starts a command.
pub(crate) async fn browser(conn: &mut PgConnection, org_id: Uuid) -> AppResult<(bool, bool)> {
    let rows = crate::automation::connections::all(conn, org_id).await?;
    let granted: Vec<_> = rows
        .iter()
        .filter(|r| r.body.0.enabled)
        .filter(|r| {
            r.body
                .0
                .grants
                .stations
                .iter()
                .any(|g| g.station == StationKind::Verify)
        })
        .collect();
    let commands = granted.iter().any(|r| {
        matches!(
            r.body.0.server,
            crate::automation::connections::Server::Stdio { .. }
        )
    });
    Ok((!granted.is_empty(), commands))
}

async fn survey_view(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<SurveyView> {
    let (settings, next_at) = settings(conn, project.id).await?;
    let last: Option<SurveyRun> = sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS} FROM {RUN_FROM} WHERE s.project_id = $1 \
         ORDER BY s.created_at DESC, s.id LIMIT 1"
    ))
    .bind(project.id)
    .fetch_optional(&mut *conn)
    .await?;
    let (browser, _) = browser(conn, project.org_id).await?;
    Ok(SurveyView {
        schedule_text: settings.cron().map(routines::describe).unwrap_or_default(),
        settings,
        next_at,
        last,
        browser,
    })
}

/// Save the survey's settings; the schedule's next time follows them.
pub async fn put_settings(
    conn: &mut PgConnection,
    project: &ProjectRow,
    mut body: SurveySettings,
) -> AppResult<SurveyView> {
    let now = Utc::now();
    let problems = body.problems(now);
    if !problems.is_empty() {
        return Err(AppError::invalid(
            "the survey's settings are not valid",
            problems,
        ));
    }
    body.schedule = body.cron().map(str::to_owned);
    let next = body
        .cron()
        .and_then(|s| routines::next_after(s, &body.timezone, now));
    lock_map(conn, project.org_id, project.id).await?;
    sqlx::query(
        "UPDATE feature_maps SET survey = $2, survey_next_at = $3, updated_at = now() \
         WHERE project_id = $1",
    )
    .bind(project.id)
    .bind(Json(&body))
    .bind(next)
    .execute(&mut *conn)
    .await?;
    survey_view(conn, project).await
}

/// How a survey was started.
#[derive(Debug, Clone, Copy)]
pub enum Trigger {
    Schedule,
    Manual(Uuid),
}

async fn run_by_id(conn: &mut PgConnection, id: Uuid) -> AppResult<SurveyRun> {
    Ok(sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS}, s.report FROM {RUN_FROM} WHERE s.id = $1"
    ))
    .bind(id)
    .fetch_one(conn)
    .await?)
}

/// Start a survey of `project` now: a board task, or a skipped run with the cause when its
/// last survey is still going, the org's monthly cap is reached or no browser is granted. Staff
/// starting one by hand are refused instead (409, 422).
pub async fn start(
    conn: &mut PgConnection,
    org: &OrgRow,
    project: &ProjectRow,
    trigger: Trigger,
) -> AppResult<SurveyRun> {
    let going: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM feature_surveys WHERE project_id = $1 \
           AND status IN ('queued', 'running'))",
    )
    .bind(project.id)
    .fetch_one(&mut *conn)
    .await?;
    let capped = org.monthly_cap_usd_micros > 0
        && db::month_spend(conn, org.id).await? >= org.monthly_cap_usd_micros;
    let (has_browser, commands) = browser(conn, org.id).await?;
    let skip = if going {
        Some("its last survey was still going")
    } else if capped {
        Some("the org's monthly cap is reached")
    } else if !has_browser {
        Some("no connection is granted to verify: a survey needs the browser")
    } else {
        None
    };
    let (trigger_text, started_by) = match trigger {
        Trigger::Schedule => ("schedule", None),
        Trigger::Manual(user) => ("manual", Some(user)),
    };
    if let (Some(cause), Trigger::Manual(_)) = (skip, trigger) {
        let message = format!("no survey of {} started: {cause}", project.slug);
        return Err(if going || capped {
            AppError::conflict(message)
        } else {
            AppError::invalid(message, Vec::new())
        });
    }
    let (settings, _) = settings(conn, project.id).await?;
    let id = Uuid::new_v4();
    let task_id = match skip {
        Some(_) => None,
        None => {
            let task = NewTask {
                org_id: org.id,
                kind: Kind::FeatureSurvey,
                payload: payload(conn, project, &settings).await?,
                model: settings.model.clone(),
                effort: settings.effort.as_str().to_owned(),
                max_usd_micros: i64::try_from(settings.max_usd_micros).unwrap_or(i64::MAX),
                runner_labels: settings.labels(&org.workflow),
                queue_seconds: i32::try_from(settings.queue_seconds).unwrap_or(i32::MAX),
                needs_commands: commands,
            };
            Some(board_tasks::queue(conn, &task).await?)
        }
    };
    sqlx::query(
        "INSERT INTO feature_surveys (id, org_id, project_id, task_id, trigger, started_by, \
           status, cause, finished_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $7 = 'skipped' THEN now() END)",
    )
    .bind(id)
    .bind(org.id)
    .bind(project.id)
    .bind(task_id)
    .bind(trigger_text)
    .bind(started_by)
    .bind(if skip.is_some() { "skipped" } else { "queued" })
    .bind(skip)
    .execute(&mut *conn)
    .await?;
    let mut run = run_by_id(conn, id).await?;
    run.report = None;
    Ok(run)
}

/// The map's backlog: what the last survey that reported saw a way to and did not open.
async fn backlog(conn: &mut PgConnection, project_id: Uuid) -> AppResult<Vec<BacklogItem>> {
    let stored: Option<Json<Vec<BacklogItem>>> =
        sqlx::query_scalar("SELECT backlog FROM feature_maps WHERE project_id = $1")
            .bind(project_id)
            .fetch_optional(conn)
            .await?;
    Ok(stored.map(|Json(b)| b).unwrap_or_default())
}

/// What a survey's runner is handed (docs/api.md "Feature map"): what the agent reads, the
/// backlog it visits first, and the map's entries with their actions, to keep their slugs and
/// confirm them on the way. Its secrets and browser come with the lease, never here.
async fn payload(
    conn: &mut PgConnection,
    project: &ProjectRow,
    settings: &SurveySettings,
) -> AppResult<Value> {
    let rows = entries(conn, project.id).await?;
    let entries: Vec<Value> = rows
        .iter()
        .take(SURVEY_ENTRIES)
        .map(|r| {
            let actions: Vec<Value> = r
                .actions
                .iter()
                .map(|a| {
                    json!({ "label": a.label, "kind": a.kind(), "to": a.leads_to,
                            "changes_data": a.changes_data, "status": a.status })
                })
                .collect();
            json!({ "slug": r.slug, "title": r.title, "kind": r.kind(), "parent": r.parent,
                    "step": r.step, "url": r.url, "menu": r.menu, "status": r.status,
                    "actions": actions })
        })
        .collect();
    let context = crate::board::context::for_job(conn, project.org_id, project.id).await?;
    Ok(json!({
        "project": project.slug,
        "project_name": project.name,
        "instructions": SURVEY_INSTRUCTIONS,
        "context": context,
        "backlog": backlog(conn, project.id).await?,
        "entries": entries,
        "max_turns": settings.max_turns,
        "timeout_seconds": settings.timeout_seconds,
    }))
}

async fn run_of_task(conn: &mut PgConnection, task_id: Uuid) -> AppResult<Option<SurveyRun>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS} FROM {RUN_FROM} WHERE s.task_id = $1 FOR UPDATE OF s"
    ))
    .bind(task_id)
    .fetch_optional(conn)
    .await?)
}

async fn ended(
    conn: &mut PgConnection,
    id: Uuid,
    status: &str,
    cause: Option<&str>,
    cost: i64,
) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_surveys SET status = $2, cause = $3, cost_usd_micros = $4, \
           finished_at = now() WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(cause)
    .bind(cost.max(0))
    .execute(conn)
    .await?;
    Ok(())
}

/// Runner `runner` leased survey task `task`: verify's connections and secrets, and the survey
/// is running. `None` when it cannot go (its survey is gone, no connection granted to verify
/// reached this runner); the task and the survey are failed with why.
pub async fn leased(
    conn: &mut PgConnection,
    keys: vault::Keys<'_>,
    task: &board_tasks::Task,
    runner: &RunnerRow,
    commands: bool,
) -> AppResult<Option<(vault::Env, crate::automation::connections::Delivery)>> {
    let Some(run) = run_of_task(conn, task.id).await? else {
        board_tasks::finish(conn, task.id, Some("its survey was deleted"), 0).await?;
        return Ok(None);
    };
    let delivery = crate::automation::connections::deliver(
        conn,
        keys,
        run.org_id,
        Some(run.project_id),
        crate::automation::connections::Target::Station(StationKind::Verify),
        crate::automation::connections::Receiver::Runner(runner),
        commands,
    )
    .await?;
    if delivery.is_empty() {
        let mut cause = "no connection granted to verify reached the runner".to_owned();
        if !delivery.withheld.is_empty() {
            cause.push_str(&format!(": {}", delivery.withheld.join("; ")));
        }
        board_tasks::finish(conn, task.id, Some(&cause), 0).await?;
        ended(conn, run.id, "failed", Some(&cause), 0).await?;
        return Ok(None);
    }
    let env =
        vault::deliver_survey(conn, keys, run.org_id, run.project_id, run.id, runner.id).await?;
    sqlx::query("UPDATE feature_surveys SET status = 'running', started_at = now() WHERE id = $1")
        .bind(run.id)
        .execute(conn)
        .await?;
    Ok(Some((env, delivery)))
}

/// The survey of a leased task, refused for any other kind of task.
async fn survey_task(conn: &mut PgConnection, task: &board_tasks::TaskRow) -> AppResult<SurveyRun> {
    if task.kind != Kind::FeatureSurvey.as_str() {
        return Err(AppError::conflict("this task is no survey"));
    }
    run_of_task(conn, task.id)
        .await?
        .ok_or_else(|| AppError::not_found("its survey was deleted"))
}

/// A picture a survey's runner uploaded: kept for the report to name.
pub async fn task_file(
    conn: &mut PgConnection,
    files: &FileStore,
    task: &board_tasks::TaskRow,
    name: &str,
    media_type: &str,
    bytes: &[u8],
) -> AppResult<Screenshot> {
    let run = survey_task(conn, task).await?;
    let digest = files.put(bytes).await.map_err(AppError::internal)?;
    let size = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    sqlx::query(
        "INSERT INTO feature_survey_files (survey_id, name, media_type, sha256, bytes) \
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT (survey_id, name) DO UPDATE SET \
           media_type = EXCLUDED.media_type, sha256 = EXCLUDED.sha256, bytes = EXCLUDED.bytes",
    )
    .bind(run.id)
    .bind(name)
    .bind(media_type)
    .bind(digest.as_str())
    .bind(size)
    .execute(conn)
    .await?;
    Ok(Screenshot {
        name: name.to_owned(),
        media_type: media_type.to_owned(),
        sha256: digest.as_str().to_owned(),
        bytes: size,
    })
}

/// docs/api.md: a survey's report, once. Its `map` is read leniently, as a verify's file is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SurveyReport {
    pub summary: String,
    #[serde(default)]
    pub report: Option<String>,
    /// `feature-map/v1` or `feature-map/v2`.
    pub map: Value,
    /// What it saw a way to and did not open: the map's backlog from now. Left out: the
    /// backlog stays as it is.
    #[serde(default)]
    pub not_opened: Option<Value>,
}

/// What holds of a survey's `not_opened`, and what of it was left out: each one a label
/// alone, or `{ label, where?, reason? }`, at most [`BACKLOG_MAX`], once each.
fn read_backlog(given: &Value) -> (Vec<BacklogItem>, Vec<String>) {
    use thrum_protocol::feature_map::{ITEM_MAX, STEP_MAX};
    let mut notes = Vec::new();
    let Some(list) = given.as_array() else {
        return (Vec::new(), vec!["not_opened is not a list".to_owned()]);
    };
    let cut = |v: &Value| -> Option<String> {
        v.as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| t.chars().take(STEP_MAX).collect())
    };
    let mut kept: Vec<BacklogItem> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut bad = 0usize;
    for v in list {
        let (label, seen_where, reason) = match v {
            Value::String(label) => (Some(label.as_str()), None, None),
            Value::Object(o) => (
                o.get("label").and_then(Value::as_str),
                o.get("where").and_then(cut),
                o.get("reason").and_then(cut),
            ),
            _ => (None, None, None),
        };
        let Some(label) = label
            .map(str::trim)
            .filter(|l| !l.is_empty() && l.chars().count() <= ITEM_MAX)
        else {
            bad += 1;
            continue;
        };
        let key = (
            label.to_lowercase(),
            seen_where.as_deref().unwrap_or_default().to_lowercase(),
        );
        if !seen.insert(key) {
            continue;
        }
        kept.push(BacklogItem {
            label: label.to_owned(),
            seen_where,
            reason,
        });
    }
    if bad > 0 {
        notes.push(format!(
            "{bad} of not_opened left out: a label of 1 to {ITEM_MAX} characters is what names \
             one"
        ));
    }
    if kept.len() > BACKLOG_MAX {
        notes.push(format!(
            "not_opened cut at {BACKLOG_MAX}, {} left out",
            kept.len() - BACKLOG_MAX
        ));
        kept.truncate(BACKLOG_MAX);
    }
    (kept, notes)
}

/// A survey's report: what holds of it is merged into the map, and what it did not open is
/// the map's backlog from now. 422 with every problem when its summary or report does not
/// hold, or no screen of its map does.
pub async fn report(
    conn: &mut PgConnection,
    task: &board_tasks::TaskRow,
    body: &SurveyReport,
) -> AppResult<Observed> {
    let run = survey_task(conn, task).await?;
    if run.reported_at.is_some() {
        return Err(AppError::conflict("the survey already reported"));
    }
    let uploaded: Vec<Screenshot> = sqlx::query_as::<_, (String, String, String, i64)>(
        "SELECT name, media_type, sha256, bytes FROM feature_survey_files WHERE survey_id = $1",
    )
    .bind(run.id)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|(name, media_type, sha256, bytes)| Screenshot {
        name,
        media_type,
        sha256,
        bytes,
    })
    .collect();
    let pictures: BTreeMap<String, Screenshot> =
        uploaded.into_iter().map(|s| (s.name.clone(), s)).collect();
    let mut problems = Vec::new();
    let summary = body.summary.trim();
    if summary.is_empty() || summary.chars().count() > SUMMARY_MAX {
        problems.push(format!("summary is 1 to {SUMMARY_MAX} characters"));
    }
    if body
        .report
        .as_deref()
        .is_some_and(|r| r.chars().count() > REPORT_MAX)
    {
        problems.push(format!("report is longer than {REPORT_MAX} characters"));
    }
    let salvaged = match serde_json::to_vec(&body.map) {
        Ok(bytes) => FeatureMapReport::salvage_file(&bytes),
        Err(e) => return Err(AppError::internal(e)),
    };
    let mut said = salvaged.left_out;
    if salvaged.report.is_none() {
        problems.extend(said.iter().map(|p| format!("map: {p}")));
    }
    let Some(mut map) = salvaged.report.filter(|_| problems.is_empty()) else {
        return Err(AppError::invalid(
            "the survey's report is not valid",
            problems,
        ));
    };
    // A picture the runner did not upload is no picture of its screen; the screen stays.
    for screen in &mut map.screens {
        if let Some(name) = screen.screenshot.clone()
            && !pictures.contains_key(&name)
        {
            said.push(format!(
                "{}: screenshot left out: {name} was not uploaded",
                screen.slug
            ));
            screen.screenshot = None;
        }
    }
    // A survey looks only: it walks no flow.
    for flow in std::mem::take(&mut map.flows) {
        said.push(format!("flow {}: a survey walks no flow", flow.slug));
    }
    let mut observed = observe(
        conn,
        run.org_id,
        run.project_id,
        &Source::Survey { survey_id: run.id },
        &map,
        &pictures,
    )
    .await?;
    observed.left_out.splice(0..0, said);
    let mut summary = summary.to_owned();
    if let Some(given) = &body.not_opened {
        let (left, notes) = read_backlog(given);
        observed.left_out.extend(notes);
        let count = i32::try_from(left.len()).unwrap_or(i32::MAX);
        sqlx::query(
            "UPDATE feature_maps SET backlog = $2, backlog_at = now(), backlog_survey_id = $3, \
               updated_at = now() WHERE project_id = $1",
        )
        .bind(run.project_id)
        .bind(Json(&left))
        .bind(run.id)
        .execute(&mut *conn)
        .await?;
        observed.not_opened = Some(count);
        // A run that leaves a backlog says so where its summary is read.
        if count > 0 {
            summary.push_str(&format!(
                " {count} seen and not opened yet: the next survey starts with {}.",
                if count == 1 { "it" } else { "them" }
            ));
        }
    }
    sqlx::query(
        "UPDATE feature_surveys SET summary = $2, report = $3, seen = $4, added = $5, \
           stale = $6, proposed = $7, not_opened = $8, reported_at = now() WHERE id = $1",
    )
    .bind(run.id)
    .bind(&summary)
    .bind(
        body.report
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty()),
    )
    .bind(observed.seen)
    .bind(observed.added)
    .bind(observed.stale)
    .bind(observed.proposed)
    .bind(observed.not_opened.unwrap_or(0))
    .execute(conn)
    .await?;
    Ok(observed)
}

/// Task `task_id` finished on its runner: its survey, if it is one, ends with it. A survey whose
/// task is done but sent no report failed.
pub async fn task_finished(conn: &mut PgConnection, task_id: Uuid) -> AppResult<()> {
    let Some(run) = run_of_task(conn, task_id).await? else {
        return Ok(());
    };
    let (status, cost, cause): (String, i64, Option<String>) =
        sqlx::query_as("SELECT status, cost_usd_micros, cause FROM board_tasks WHERE id = $1")
            .bind(task_id)
            .fetch_one(&mut *conn)
            .await?;
    match status.as_str() {
        "done" if run.reported_at.is_some() => ended(conn, run.id, "done", None, cost).await,
        "done" => {
            ended(
                conn,
                run.id,
                "failed",
                Some("the survey sent no report"),
                cost,
            )
            .await
        }
        _ => ended(conn, run.id, "failed", cause.as_deref(), cost).await,
    }
}

/// End the surveys whose task ended without its runner: a lease lost too often, or no runner
/// took it in time.
pub async fn settle(conn: &mut PgConnection) -> AppResult<()> {
    sqlx::query(
        "UPDATE feature_surveys s SET \
           status = CASE WHEN t.status = 'expired' THEN 'expired' ELSE 'failed' END, \
           cause = coalesce(t.cause, 'its task ended'), cost_usd_micros = t.cost_usd_micros, \
           finished_at = coalesce(t.finished_at, now()) \
         FROM board_tasks t WHERE t.id = s.task_id AND s.status IN ('queued', 'running') \
           AND t.status IN ('failed', 'expired')",
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Start the surveys whose schedule is due, and move each one's next time after now; then
/// settle the surveys whose task ended without them.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let err = |e: AppError| anyhow::anyhow!("{}: {}", e.code, e.message);
    let mut tx = state.db.begin().await?;
    let due: Vec<(Uuid, Json<Value>)> = sqlx::query_as(
        "SELECT project_id, survey FROM feature_maps WHERE survey_next_at <= now() \
         ORDER BY survey_next_at LIMIT 20 FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (project_id, Json(body)) in due {
        let project: ProjectRow = sqlx::query_as(&format!(
            "SELECT {} FROM projects WHERE id = $1",
            db::PROJECT_COLUMNS
        ))
        .bind(project_id)
        .fetch_one(&mut *tx)
        .await?;
        let org = db::org_by_id(&mut tx, project.org_id).await.map_err(err)?;
        start(&mut tx, &org, &project, Trigger::Schedule)
            .await
            .map_err(err)?;
        let settings: SurveySettings = serde_json::from_value(body).unwrap_or_default();
        let next = settings
            .cron()
            .and_then(|s| routines::next_after(s, &settings.timezone, Utc::now()));
        sqlx::query("UPDATE feature_maps SET survey_next_at = $2 WHERE project_id = $1")
            .bind(project_id)
            .bind(next)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    let mut conn = state.db.acquire().await?;
    settle(&mut conn).await.map_err(err)?;
    Ok(())
}

/// The project's surveys, newest first, without their reports.
pub async fn surveys(conn: &mut PgConnection, project: &ProjectRow) -> AppResult<Vec<SurveyRun>> {
    Ok(sqlx::query_as(&format!(
        "SELECT {RUN_COLUMNS} FROM {RUN_FROM} WHERE s.project_id = $1 \
         ORDER BY s.created_at DESC, s.id LIMIT $2"
    ))
    .bind(project.id)
    .bind(SURVEYS_LISTED)
    .fetch_all(conn)
    .await?)
}

/// Survey `id` with its report, for a staff member of its org; not found for anyone else.
pub async fn survey_for_staff(
    conn: &mut PgConnection,
    user: &db::UserRow,
    id: Uuid,
) -> AppResult<SurveyRun> {
    let missing = || AppError::not_found("survey not found");
    let org: Option<Uuid> = sqlx::query_scalar("SELECT org_id FROM feature_surveys WHERE id = $1")
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let org = db::org_by_id(conn, org.ok_or_else(missing)?).await?;
    let access = db::access(conn, user, &org.key)
        .await
        .map_err(|_| missing())?;
    if !access.is_staff() {
        return Err(missing());
    }
    run_by_id(conn, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verify_adds_to_a_list_and_replaces_a_menu() {
        let have = json!(["Number", "Customer"]);
        let more = json!(["customer", "Total"]);
        assert_eq!(
            merged(Field::Fields, &have, &more),
            json!(["customer", "Total", "Number"])
        );
        assert_eq!(
            merged(Field::Menu, &json!(["A", "B"]), &json!(["C"])),
            json!(["C"])
        );
        let calls = merged(
            Field::Api,
            &json!([{ "method": "GET", "path": "/a" }]),
            &json!([{ "method": "GET", "path": "/a" }, { "method": "POST", "path": "/a" }]),
        );
        assert_eq!(calls.as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn an_edit_names_every_problem() {
        let edit = EntryEdit {
            title: Some(" ".to_owned()),
            url: Some("invoices".to_owned()),
            menu: Some(vec!["a".to_owned(); 9]),
            ..EntryEdit::default()
        };
        assert_eq!(
            edit.problems("Invoices", false, None),
            [
                "slug \"Invoices\" is not lower-case letters, digits and -, starting with a \
                 letter or digit, at most 64",
                "title cannot be cleared",
                "menu has more than 8 entries",
                "url \"invoices\" is not a path from the app's base address: it starts with one \
                 /, and holds no space",
            ]
        );
        assert_eq!(
            EntryEdit::default().problems("invoices", true, None),
            ["a new entry needs a title"]
        );
        // A step is checked against the parent the entry has, or the one the edit gives it.
        let step = EntryEdit {
            step: Some("open a row".to_owned()),
            ..EntryEdit::default()
        };
        assert_eq!(
            step.problems("invoice", false, None),
            ["step says how it is reached from its parent, and it has none"]
        );
        assert!(step.problems("invoice", false, Some("invoices")).is_empty());
        let actions = EntryEdit {
            parent: Some("invoice".to_owned()),
            actions: Some(vec![
                ActionSpec {
                    to: Some("The List".to_owned()),
                    ..spec("Back")
                },
                spec("back"),
            ]),
            ..EntryEdit::default()
        };
        assert_eq!(
            actions.problems("invoice", false, None),
            [
                "parent \"invoice\" is not the slug of another screen",
                "action \"Back\" leads to \"The List\", which is not a slug",
                "action \"back\" is named twice",
            ]
        );
    }

    fn spec(label: &str) -> ActionSpec {
        ActionSpec {
            label: label.to_owned(),
            kind: ActionKind::Button,
            to: None,
            state: None,
            changes_data: false,
            condition: None,
        }
    }

    #[test]
    fn a_run_adds_to_the_actions_and_never_drops_one_it_did_not_name() {
        let known: BTreeSet<String> = ["invoices", "invoices-new", "invoice"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let have = vec![
            ActionSpec {
                to: Some("invoice".to_owned()),
                state: Some("saved as a draft".to_owned()),
                changes_data: true,
                ..spec("Save as Draft")
            },
            spec("Export"),
            spec("Import"),
        ];
        let saw = vec![
            // Seen and not taken: where it leads stays.
            ActionObservation {
                changes_data: Some(true),
                ..ActionObservation::label("save as draft")
            },
            ActionObservation {
                kind: Some(ActionKind::Tile),
                to: Some("invoices-new-ticket".to_owned()),
                condition: Some(" Customer is disabled until a Branch is chosen ".to_owned()),
                ..ActionObservation::label("Ticket")
            },
            ActionObservation {
                stale: Some("the form has no Import button".to_owned()),
                ..ActionObservation::label("Import")
            },
            ActionObservation {
                stale: Some("never there".to_owned()),
                ..ActionObservation::label("Print")
            },
        ];
        let seen = merge_actions("invoices-new", &have, &saw, &known);
        assert_eq!(
            seen.specs,
            [
                have[0].clone(),
                spec("Export"),
                spec("Import"),
                ActionSpec {
                    kind: ActionKind::Tile,
                    condition: Some("Customer is disabled until a Branch is chosen".to_owned()),
                    ..spec("Ticket")
                },
            ]
        );
        assert_eq!(seen.found, ["save as draft", "ticket"]);
        assert_eq!(
            seen.stale,
            [(
                "import".to_owned(),
                "Import".to_owned(),
                "the form has no Import button".to_owned()
            )]
        );
        assert_eq!(
            seen.notes,
            [
                "invoices-new: action \"Ticket\" leads to invoices-new-ticket, which is not in \
                 the map",
                "invoices-new: action \"Print\" is stale and not mapped",
            ]
        );
    }

    #[test]
    fn an_entry_nests_in_another_but_never_in_itself_or_too_deep() {
        let mut parents: BTreeMap<String, Option<String>> = BTreeMap::from([
            ("invoices".to_owned(), None),
            ("invoice".to_owned(), Some("invoices".to_owned())),
            ("invoice-refund".to_owned(), Some("invoice".to_owned())),
        ]);
        assert_eq!(nesting(&parents, "invoice-refund", "invoice"), Ok(()));
        assert_eq!(
            nesting(&parents, "invoices", "invoice-refund"),
            Err("invoice-refund lives in invoices itself".to_owned())
        );
        assert_eq!(
            nesting(&parents, "invoice", "gone"),
            Err("its parent gone is not in the map".to_owned())
        );
        assert_eq!(
            nesting(&parents, "invoice", "invoice"),
            Err("invoice cannot live in itself".to_owned())
        );
        let mut up = "invoice-refund".to_owned();
        for n in 0..MAX_DEPTH {
            let slug = format!("deep-{n}");
            parents.insert(slug.clone(), Some(up));
            up = slug;
        }
        assert!(
            nesting(&parents, "one-more", &up)
                .unwrap_err()
                .contains("8 screens deep")
        );
    }

    #[test]
    fn a_backlog_keeps_what_names_something_once() {
        let (kept, notes) = read_backlog(&json!([
            "Suppliers",
            { "label": " Banks ", "where": "Accounting menu", "reason": "ran out of turns" },
            { "label": "banks", "where": "accounting menu" },
            { "label": "Banks", "where": "Settings" },
            { "where": "nowhere" },
            { "label": "x".repeat(121) },
            7,
        ]));
        assert_eq!(
            kept,
            [
                BacklogItem {
                    label: "Suppliers".to_owned(),
                    seen_where: None,
                    reason: None
                },
                BacklogItem {
                    label: "Banks".to_owned(),
                    seen_where: Some("Accounting menu".to_owned()),
                    reason: Some("ran out of turns".to_owned())
                },
                BacklogItem {
                    label: "Banks".to_owned(),
                    seen_where: Some("Settings".to_owned()),
                    reason: None
                },
            ]
        );
        assert_eq!(
            notes,
            ["3 of not_opened left out: a label of 1 to 120 characters is what names one"]
        );
        assert_eq!(
            read_backlog(&json!("Suppliers")),
            (Vec::new(), vec!["not_opened is not a list".to_owned()])
        );
        assert_eq!(
            serde_json::to_value(&kept[1]).unwrap(),
            json!({ "label": "Banks", "where": "Accounting menu", "reason": "ran out of turns" })
        );
    }

    #[test]
    fn a_schedule_runs_at_most_daily() {
        let now = Utc::now();
        let hourly = SurveySettings {
            schedule: Some("0 * * * *".to_owned()),
            ..SurveySettings::default()
        };
        assert_eq!(
            hourly.problems(now),
            [
                "schedule \"0 * * * *\" runs more often than once a day; a survey walks the whole app"
            ]
        );
        let weekly = SurveySettings {
            schedule: Some("0 6 * * 1".to_owned()),
            timezone: "Europe/Berlin".to_owned(),
            ..SurveySettings::default()
        };
        assert!(weekly.problems(now).is_empty());
        let bad = SurveySettings {
            timezone: "Mars/Olympus".to_owned(),
            max_usd_micros: 0,
            ..SurveySettings::default()
        };
        assert_eq!(bad.problems(now).len(), 2);
        let blank = SurveySettings {
            runner_labels: Some(vec![" ".to_owned()]),
            ..SurveySettings::default()
        };
        assert_eq!(
            blank.problems(now),
            ["runner_labels: at most 20, each 1 to 64 characters"]
        );
    }

    #[test]
    fn a_survey_goes_where_verify_goes_unless_staff_say_otherwise() {
        let standard = Workflow::standard();
        let unset = SurveySettings::default();
        assert_eq!(unset.labels(&standard), ["stage-access"]);
        let any = SurveySettings {
            runner_labels: Some(Vec::new()),
            ..SurveySettings::default()
        };
        assert!(any.labels(&standard).is_empty());
        let own = SurveySettings {
            runner_labels: Some(vec!["browser".to_owned()]),
            ..SurveySettings::default()
        };
        assert_eq!(own.labels(&standard), ["browser"]);
        // A verify step that names no label, or no verify step: any runner that takes tasks.
        let mut plain = Workflow::standard();
        for steps in plain.stations.values_mut() {
            for step in steps.iter_mut() {
                step.runner_labels.clear();
            }
        }
        assert!(unset.labels(&plain).is_empty());
        let mut no_verify = Workflow::standard();
        for steps in no_verify.stations.values_mut() {
            steps.retain(|s| s.station != StationKind::Verify);
        }
        assert!(unset.labels(&no_verify).is_empty());
        // Never set reads as unset; an empty list stays explicit.
        let read: SurveySettings = serde_json::from_value(json!({})).unwrap();
        assert_eq!(read.runner_labels, None);
        let read: SurveySettings = serde_json::from_value(json!({ "runner_labels": [] })).unwrap();
        assert_eq!(read.runner_labels, Some(Vec::new()));
        assert_eq!(
            serde_json::to_value(&unset).unwrap()["runner_labels"],
            Value::Null
        );
    }
}
