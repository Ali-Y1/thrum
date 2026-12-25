//! The feature map: what the board knows of a project's app, so a station
//! reaches a screen as described and walks a named flow instead of finding its way each run.
//! The map is screens (some inside others), the actions that lead from one to the next, and
//! flows: named paths through those actions.
//!
//! - [`FeatureMapReport`] (`feature-map/v2`; `feature-map/v1` is read through [`v1`]): what a
//!   run saw, the file a verify run attaches as [`FEATURE_MAP_FILE`] and a survey sends. One
//!   [`ScreenObservation`] per screen: reached (what it shows, the screen it lives in, its
//!   actions and where each leads), or not reached as the map describes it (and why); and one
//!   [`FlowObservation`] per flow the run walked. Parsed strictly;
//!   [`FeatureMapReport::validate`] reports every problem at once. A run's own answer is read
//!   leniently instead ([`lenient`]): what does not hold of a screen is left out of it and
//!   named, never the screen with it.
//! - [`JobFeatureMap`] (`job/v3` `feature_map`): the entries and flows a job carries, in full
//!   ([`MapEntry`], [`MapFlow`]) and as a line ([`MapIndexEntry`], [`MapFlowLine`]), within
//!   [`FEATURE_MAP_MAX_CHARS`].
//!
//! Labels, never values: a map names a screen's fields and actions, not the data a run saw
//! there (a customer's name, an amount).

pub mod lenient;
pub mod v1;

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The name of the file a verify run attaches its observations as.
pub const FEATURE_MAP_FILE: &str = "feature-map.json";
/// The most characters of a job's feature map, its entries, flows and lines together.
pub const FEATURE_MAP_MAX_CHARS: usize = 12_000;
/// The most screens one report names.
pub const MAX_SCREENS: usize = 200;
/// The most flows one report names.
pub const MAX_FLOWS: usize = 20;
/// The most steps of one flow.
pub const MAX_STEPS: usize = 40;
/// A slug: lower-case letters, digits and `-`, starting with a letter or digit.
pub const SLUG_MAX: usize = 64;
pub const TITLE_MAX: usize = 120;
pub const AREA_MAX: usize = 60;
pub const URL_MAX: usize = 300;
/// The most labels of a menu path, each at most [`LABEL_MAX`] characters.
pub const MENU_MAX: usize = 8;
pub const LABEL_MAX: usize = 60;
/// A summary, a note or a reason.
pub const TEXT_MAX: usize = 1_000;
/// The most fields, actions, shortcuts or API calls of one screen.
pub const LIST_MAX: usize = 40;
/// One field's, action's or shortcut's text; the state an action leaves a screen in.
pub const ITEM_MAX: usize = 120;
pub const KEYS_MAX: usize = 40;
pub const API_PATH_MAX: usize = 200;
/// How a screen is reached from its parent, a flow's step that uses no action, and what a
/// person must know before an action works.
pub const STEP_MAX: usize = 300;

/// The report format: `feature-map/v2`. A `v1` document reads through [`v1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum FeatureMapSchema {
    #[serde(rename = "feature-map/v2")]
    V2,
}

/// Whether a screen is reached as its entry describes it.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MapStatus {
    /// The last run that looked reached it as described.
    #[default]
    Seen,
    /// A run could not reach it as described, or staff marked it so.
    Stale,
}

impl MapStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            MapStatus::Seen => "seen",
            MapStatus::Stale => "stale",
        }
    }
}

impl std::fmt::Display for MapStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a screen is: a page of its own, or something inside another screen.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ScreenKind {
    /// A screen with a path of its own: a list, a report, a dashboard.
    #[default]
    Page,
    /// One row of a list opened: its path holds the row's id as `{id}`.
    Record,
    /// A tab of its parent.
    Tab,
    /// A dialog opened over its parent.
    Dialog,
    /// A form or a panel inside its parent: an item form, a side panel.
    Form,
}

impl ScreenKind {
    pub const ALL: [ScreenKind; 5] = [
        ScreenKind::Page,
        ScreenKind::Record,
        ScreenKind::Tab,
        ScreenKind::Dialog,
        ScreenKind::Form,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ScreenKind::Page => "page",
            ScreenKind::Record => "record",
            ScreenKind::Tab => "tab",
            ScreenKind::Dialog => "dialog",
            ScreenKind::Form => "form",
        }
    }

    pub fn parse(text: &str) -> Option<ScreenKind> {
        ScreenKind::ALL.into_iter().find(|k| k.as_str() == text)
    }

    pub fn is_page(&self) -> bool {
        *self == ScreenKind::Page
    }
}

impl std::fmt::Display for ScreenKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The control an action is.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// An entry of the app's menu.
    Menu,
    /// A button: what a label alone is taken for.
    #[default]
    Button,
    Tab,
    /// A tile or card that is clicked.
    Tile,
    /// A row of a list, opened.
    Row,
    Link,
    /// A keyboard shortcut: its label is the keys.
    Shortcut,
}

impl ActionKind {
    pub const ALL: [ActionKind; 7] = [
        ActionKind::Menu,
        ActionKind::Button,
        ActionKind::Tab,
        ActionKind::Tile,
        ActionKind::Row,
        ActionKind::Link,
        ActionKind::Shortcut,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ActionKind::Menu => "menu",
            ActionKind::Button => "button",
            ActionKind::Tab => "tab",
            ActionKind::Tile => "tile",
            ActionKind::Row => "row",
            ActionKind::Link => "link",
            ActionKind::Shortcut => "shortcut",
        }
    }

    pub fn parse(text: &str) -> Option<ActionKind> {
        ActionKind::ALL.into_iter().find(|k| k.as_str() == text)
    }

    pub fn is_button(&self) -> bool {
        *self == ActionKind::Button
    }
}

impl std::fmt::Display for ActionKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A keyboard shortcut of a screen.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    /// As a person presses them: `Ctrl+S`, `g i`.
    pub keys: String,
    /// What they do: `save the invoice`.
    pub does: String,
}

/// An HTTP method of an API call a screen makes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
        }
    }
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An API call a screen makes, by its path with the ids as placeholders
/// (`/api/v1/invoices/{id}`), never a query string.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApiCall {
    pub method: HttpMethod,
    pub path: String,
}

/// What a run saw of one action of a screen: the control, where it leads and whether it changes
/// data. An action the run did not take (a survey never takes one that changes data) says
/// neither `to` nor `state`: where it leads stays as the map has it. One that no longer works
/// as the map says carries only its label and `stale`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ActionObservation {
    /// The control's label as the app shows it: `+ Travel Invoice`, `Save as Draft`.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ActionKind>,
    /// The screen it leads to, by its slug; left out when it stays on the screen it is on, or
    /// when the run did not take it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The state it leaves that screen in, named: `saved as a draft`, `the filter panel is
    /// open`. With no `to`, a state of the screen the action is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// It saves, submits, deletes, approves, sends or otherwise changes data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes_data: Option<bool>,
    /// What a person must know before it works: `Customer is disabled until a Branch is
    /// chosen`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// Why it no longer works as the map says (the control is gone, it leads nowhere); then
    /// nothing else but its label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
}

impl ActionObservation {
    /// An action known by its label alone.
    pub fn label(label: impl Into<String>) -> ActionObservation {
        ActionObservation {
            label: label.into(),
            kind: None,
            to: None,
            state: None,
            changes_data: None,
            condition: None,
            stale: None,
        }
    }

    /// Whether it says anything beside its label and why it is stale.
    fn has_detail(&self) -> bool {
        self.kind.is_some()
            || self.to.is_some()
            || self.state.is_some()
            || self.changes_data.is_some()
            || self.condition.is_some()
    }
}

/// What a run saw of one screen. A reached screen says what it is and how the run got there; a
/// screen the run could not reach as the map describes it carries only its slug and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScreenObservation {
    /// The map's slug when the screen is an entry of it, else a new one.
    pub slug: String,
    /// The run reached it; `false`: it tried as the map describes and could not.
    pub reached: bool,
    /// Why it could not reach it; only when `reached` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Its name as the app shows it; a new entry needs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What it is: a page, one record of a list, or a tab, dialog or form inside its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ScreenKind>,
    /// The module or area it belongs to (`invoices`, `reports`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The screen it lives in, by its slug: the page of a tab, the form a dialog opens over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// How it is reached from its parent: `click the "Ticket" tile`, `open a row`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Its path from the app's base address that what the org knows names, starting with `/`:
    /// `/accounting/invoices`, `/accounting/invoices/{id}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The labels clicked to get there, in order: `["Accounting", "Invoices"]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<String>,
    /// What it shows, in a sentence or two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// What a person must know to use it (a company to pick first, a role it needs); may be
    /// empty when there is nothing to know, and an empty one says nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// The labels of its key fields and columns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// What can be done there, and where each leads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionObservation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shortcuts: Vec<Shortcut>,
    /// The API calls it made while the run was there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api: Vec<ApiCall>,
    /// One of the run's own pictures that shows it, by its file name: `03-invoices.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
}

/// One step of a flow: on screen `entry`, use its action `action`, or do what `note` says
/// (choose a Branch) when the step uses no action of the map.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowStep {
    /// The screen the step happens on, by its slug.
    pub entry: String,
    /// The action of that screen it takes, by its label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// What is done when no action of the map is taken, or what to mind while taking it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A flow a run walked: a named path through the map's actions, step by step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FlowObservation {
    /// The map's slug when the flow is one of its flows, else a new one.
    pub slug: String,
    /// Its name: `Issue a ticket invoice`; a new flow needs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What it does, in a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The steps as the run took them, in order.
    pub steps: Vec<FlowStep>,
}

/// `feature-map/v2`: what a verify run or a survey saw of the project's app. The
/// in-memory form of `feature-map/v1` too.
///
/// Serde: use the traits. The associated functions `FeatureMapReport::serialize` and
/// `FeatureMapReport::deserialize` that `#[serde(remote = "Self")]` generates are the bare `v2`
/// shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(remote = "Self", deny_unknown_fields)]
#[schemars(
    rename = "FeatureMapReport",
    description = "What a verify run or a survey saw of a project's app: one observation per \
                   screen it visited, reached or not as the map describes it, with the actions \
                   that lead from it, and the flows it walked."
)]
pub struct FeatureMapReport {
    pub schema: FeatureMapSchema,
    pub screens: Vec<ScreenObservation>,
    /// The flows the run walked, each a path through the screens' actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<FlowObservation>,
}

impl<'de> Deserialize<'de> for FeatureMapReport {
    /// Reads `feature-map/v1` or `feature-map/v2`, strictly, by the document's `schema`.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<FeatureMapReport, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let parsed = match value.get("schema").and_then(serde_json::Value::as_str) {
            Some("feature-map/v1") => {
                serde_json::from_value::<v1::FeatureMapReport>(value).map(Into::into)
            }
            Some("feature-map/v2") => FeatureMapReport::deserialize(value),
            Some(other) => {
                return Err(D::Error::custom(format!(
                    "schema {other:?}: a report is feature-map/v1 or feature-map/v2"
                )));
            }
            None => return Err(D::Error::missing_field("schema")),
        };
        parsed.map_err(D::Error::custom)
    }
}

impl Serialize for FeatureMapReport {
    /// Writes `feature-map/v2`.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        FeatureMapReport::serialize(self, serializer)
    }
}

/// Why a report is malformed; [`FeatureMapReport::validate`] reports every one, screen by
/// screen in order, then flow by flow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeatureMapError {
    #[error("screens is empty")]
    NoScreens,
    #[error("{0} screens; at most {MAX_SCREENS}")]
    TooManyScreens(usize),
    #[error(
        "screens[{at}]: slug {slug:?} is not lower-case letters, digits and -, starting with a \
         letter or digit, at most {SLUG_MAX}"
    )]
    BadSlug { at: usize, slug: String },
    #[error("screens[{at}]: {slug} is named twice")]
    DuplicateSlug { at: usize, slug: String },
    #[error("screens[{at}] ({slug}): a screen not reached says why in reason")]
    NoReason { at: usize, slug: String },
    #[error("screens[{at}] ({slug}): reason is only for a screen not reached")]
    ReasonWhenReached { at: usize, slug: String },
    #[error(
        "screens[{at}] ({slug}): a screen not reached carries only its slug and reason, not \
         {field}"
    )]
    DetailWhenUnreached {
        at: usize,
        slug: String,
        field: &'static str,
    },
    #[error("screens[{at}] ({slug}): {field} is empty")]
    Blank {
        at: usize,
        slug: String,
        field: &'static str,
    },
    #[error("screens[{at}] ({slug}): {field} is longer than {max} characters")]
    TooLong {
        at: usize,
        slug: String,
        field: &'static str,
        max: usize,
    },
    #[error("screens[{at}] ({slug}): {field} has more than {max} entries")]
    TooMany {
        at: usize,
        slug: String,
        field: &'static str,
        max: usize,
    },
    #[error(
        "screens[{at}] ({slug}): url {url:?} is not a path from the app's base address: it \
         starts with one /, and holds no space"
    )]
    BadUrl {
        at: usize,
        slug: String,
        url: String,
    },
    #[error(
        "screens[{at}] ({slug}): api path {path:?} is not a path: it starts with /, holds no \
         space and no query"
    )]
    BadApiPath {
        at: usize,
        slug: String,
        path: String,
    },
    #[error(
        "screens[{at}] ({slug}): screenshot {name:?} is not the plain file name of a picture \
         (.png, .jpg, .jpeg, .gif, .webp)"
    )]
    BadScreenshot {
        at: usize,
        slug: String,
        name: String,
    },
    #[error("screens[{at}] ({slug}): parent {parent:?} is not the slug of another screen")]
    BadParent {
        at: usize,
        slug: String,
        parent: String,
    },
    #[error("screens[{at}] ({slug}): step says how it is reached from its parent, and it has none")]
    StepWithoutParent { at: usize, slug: String },
    #[error("screens[{at}] ({slug}): action {label:?} is named twice")]
    DuplicateAction {
        at: usize,
        slug: String,
        label: String,
    },
    #[error("screens[{at}] ({slug}): action {label:?} leads to {to:?}, which is not a slug")]
    BadActionTarget {
        at: usize,
        slug: String,
        label: String,
        to: String,
    },
    #[error("screens[{at}] ({slug}): action {label:?} is stale: it carries only its label and why")]
    DetailWhenStale {
        at: usize,
        slug: String,
        label: String,
    },
    #[error("{0} flows; at most {MAX_FLOWS}")]
    TooManyFlows(usize),
    #[error(
        "flows[{at}]: slug {slug:?} is not lower-case letters, digits and -, starting with a \
         letter or digit, at most {SLUG_MAX}"
    )]
    BadFlowSlug { at: usize, slug: String },
    #[error("flows[{at}]: {slug} is named twice")]
    DuplicateFlow { at: usize, slug: String },
    #[error("flows[{at}] ({slug}): {field} is empty")]
    FlowBlank {
        at: usize,
        slug: String,
        field: &'static str,
    },
    #[error("flows[{at}] ({slug}): {field} is longer than {max} characters")]
    FlowTooLong {
        at: usize,
        slug: String,
        field: &'static str,
        max: usize,
    },
    #[error("flows[{at}] ({slug}): {steps} steps; 1 to {MAX_STEPS}")]
    FlowSteps {
        at: usize,
        slug: String,
        steps: usize,
    },
    #[error("flows[{at}] ({slug}): step {step}: entry {entry:?} is not a slug")]
    BadStepEntry {
        at: usize,
        slug: String,
        /// From 1.
        step: usize,
        entry: String,
    },
    #[error("flows[{at}] ({slug}): step {step} names no action and says nothing in note")]
    EmptyStep {
        at: usize,
        slug: String,
        step: usize,
    },
}

impl FeatureMapError {
    /// The place of the screen it is about, among the report's; `None` for the whole report
    /// or a flow.
    pub fn screen(&self) -> Option<usize> {
        match self {
            FeatureMapError::BadSlug { at, .. }
            | FeatureMapError::DuplicateSlug { at, .. }
            | FeatureMapError::NoReason { at, .. }
            | FeatureMapError::ReasonWhenReached { at, .. }
            | FeatureMapError::DetailWhenUnreached { at, .. }
            | FeatureMapError::Blank { at, .. }
            | FeatureMapError::TooLong { at, .. }
            | FeatureMapError::TooMany { at, .. }
            | FeatureMapError::BadUrl { at, .. }
            | FeatureMapError::BadApiPath { at, .. }
            | FeatureMapError::BadScreenshot { at, .. }
            | FeatureMapError::BadParent { at, .. }
            | FeatureMapError::StepWithoutParent { at, .. }
            | FeatureMapError::DuplicateAction { at, .. }
            | FeatureMapError::BadActionTarget { at, .. }
            | FeatureMapError::DetailWhenStale { at, .. } => Some(*at),
            _ => None,
        }
    }

    /// The place of the flow it is about, among the report's; `None` for the whole report or
    /// a screen.
    pub fn flow(&self) -> Option<usize> {
        match self {
            FeatureMapError::BadFlowSlug { at, .. }
            | FeatureMapError::DuplicateFlow { at, .. }
            | FeatureMapError::FlowBlank { at, .. }
            | FeatureMapError::FlowTooLong { at, .. }
            | FeatureMapError::FlowSteps { at, .. }
            | FeatureMapError::BadStepEntry { at, .. }
            | FeatureMapError::EmptyStep { at, .. } => Some(*at),
            _ => None,
        }
    }
}

/// Whether `slug` is a map entry's slug.
pub fn is_slug(slug: &str) -> bool {
    (1..=SLUG_MAX).contains(&slug.len())
        && slug.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether `url` is a path from an app's base address: one leading `/`, no whitespace.
pub fn is_app_path(url: &str) -> bool {
    url.starts_with('/') && !url.starts_with("//") && !url.chars().any(char::is_whitespace)
}

/// Whether `path` is an API call's path: a leading `/`, no whitespace, no query.
pub fn is_api_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains(['?', '#'])
        && !path.chars().any(char::is_whitespace)
}

/// Whether `name` is the plain file name of a picture.
pub fn is_picture_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !name.contains(['/', '\\'])
        && !name.starts_with('.')
        && !name.chars().any(char::is_control)
        && [".png", ".jpg", ".jpeg", ".gif", ".webp"]
            .iter()
            .any(|ext| lower.len() > ext.len() && lower.ends_with(ext))
}

/// How an action is known on its screen: its label, whatever its case and the space around it.
pub fn action_key(label: &str) -> String {
    label.trim().to_lowercase()
}

/// The checks of one screen, each problem named with its place.
struct Checker<'a> {
    at: usize,
    slug: &'a str,
    errors: &'a mut Vec<FeatureMapError>,
}

impl Checker<'_> {
    fn text(&mut self, field: &'static str, value: Option<&str>, max: usize) {
        let Some(v) = value else { return };
        if v.trim().is_empty() {
            self.errors.push(FeatureMapError::Blank {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
            });
        } else if v.chars().count() > max {
            self.errors.push(FeatureMapError::TooLong {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
                max,
            });
        }
    }

    /// A text that may be empty: only its length is checked.
    fn note(&mut self, field: &'static str, value: Option<&str>, max: usize) {
        if value.is_some_and(|v| v.chars().count() > max) {
            self.errors.push(FeatureMapError::TooLong {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
                max,
            });
        }
    }

    fn list<'v>(
        &mut self,
        field: &'static str,
        values: impl ExactSizeIterator<Item = &'v str>,
        most: usize,
        max: usize,
    ) {
        if values.len() > most {
            self.errors.push(FeatureMapError::TooMany {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
                max: most,
            });
        }
        self.each(field, values, max);
    }

    /// Texts of a list's entries, each of which must hold one: one problem per kind, however
    /// many entries have it.
    fn each<'v>(&mut self, field: &'static str, values: impl Iterator<Item = &'v str>, max: usize) {
        let mut blank = false;
        let mut long = false;
        for v in values {
            blank |= v.trim().is_empty();
            long |= v.chars().count() > max;
        }
        if blank {
            self.errors.push(FeatureMapError::Blank {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
            });
        }
        if long {
            self.errors.push(FeatureMapError::TooLong {
                at: self.at,
                slug: self.slug.to_owned(),
                field,
                max,
            });
        }
    }
}

impl ScreenObservation {
    /// A screen reached, known by its slug alone: what a run fills in.
    pub fn reached(slug: impl Into<String>) -> ScreenObservation {
        ScreenObservation {
            slug: slug.into(),
            reached: true,
            reason: None,
            title: None,
            kind: None,
            area: None,
            parent: None,
            step: None,
            url: None,
            menu: Vec::new(),
            summary: None,
            notes: None,
            fields: Vec::new(),
            actions: Vec::new(),
            shortcuts: Vec::new(),
            api: Vec::new(),
            screenshot: None,
        }
    }

    /// The fields only a reached screen carries, by name, that this one has.
    fn details(&self) -> Vec<&'static str> {
        [
            ("title", self.title.is_some()),
            ("kind", self.kind.is_some()),
            ("area", self.area.is_some()),
            ("parent", self.parent.is_some()),
            ("step", self.step.is_some()),
            ("url", self.url.is_some()),
            ("menu", !self.menu.is_empty()),
            ("summary", self.summary.is_some()),
            (
                "notes",
                self.notes.as_deref().is_some_and(|n| !n.trim().is_empty()),
            ),
            ("fields", !self.fields.is_empty()),
            ("actions", !self.actions.is_empty()),
            ("shortcuts", !self.shortcuts.is_empty()),
            ("api", !self.api.is_empty()),
            ("screenshot", self.screenshot.is_some()),
        ]
        .into_iter()
        .filter_map(|(f, present)| present.then_some(f))
        .collect()
    }

    fn check(&self, at: usize, errors: &mut Vec<FeatureMapError>) {
        let slug = self.slug.as_str();
        if !is_slug(slug) {
            errors.push(FeatureMapError::BadSlug {
                at,
                slug: slug.to_owned(),
            });
        }
        if !self.reached {
            match self.reason.as_deref() {
                None => errors.push(FeatureMapError::NoReason {
                    at,
                    slug: slug.to_owned(),
                }),
                Some(_) => {
                    Checker { at, slug, errors }.text("reason", self.reason.as_deref(), TEXT_MAX)
                }
            }
            for field in self.details() {
                errors.push(FeatureMapError::DetailWhenUnreached {
                    at,
                    slug: slug.to_owned(),
                    field,
                });
            }
            return;
        }
        if self.reason.is_some() {
            errors.push(FeatureMapError::ReasonWhenReached {
                at,
                slug: slug.to_owned(),
            });
        }
        let mut c = Checker { at, slug, errors };
        c.text("title", self.title.as_deref(), TITLE_MAX);
        c.text("area", self.area.as_deref(), AREA_MAX);
        c.text("step", self.step.as_deref(), STEP_MAX);
        c.text("url", self.url.as_deref(), URL_MAX);
        c.list(
            "menu",
            self.menu.iter().map(String::as_str),
            MENU_MAX,
            LABEL_MAX,
        );
        c.text("summary", self.summary.as_deref(), TEXT_MAX);
        // A screen with nothing to know about it is no less a screen.
        c.note("notes", self.notes.as_deref(), TEXT_MAX);
        c.list(
            "fields",
            self.fields.iter().map(String::as_str),
            LIST_MAX,
            ITEM_MAX,
        );
        c.list(
            "actions",
            self.actions.iter().map(|a| a.label.as_str()),
            LIST_MAX,
            ITEM_MAX,
        );
        c.each(
            "actions[].state",
            self.actions.iter().filter_map(|a| a.state.as_deref()),
            ITEM_MAX,
        );
        c.each(
            "actions[].condition",
            self.actions.iter().filter_map(|a| a.condition.as_deref()),
            STEP_MAX,
        );
        c.each(
            "actions[].stale",
            self.actions.iter().filter_map(|a| a.stale.as_deref()),
            TEXT_MAX,
        );
        c.list(
            "shortcuts",
            self.shortcuts.iter().map(|s| s.keys.as_str()),
            LIST_MAX,
            KEYS_MAX,
        );
        c.list(
            "shortcuts[].does",
            self.shortcuts.iter().map(|s| s.does.as_str()),
            usize::MAX,
            ITEM_MAX,
        );
        if self.api.len() > LIST_MAX {
            errors.push(FeatureMapError::TooMany {
                at,
                slug: slug.to_owned(),
                field: "api",
                max: LIST_MAX,
            });
        }
        if let Some(url) = self.url.as_deref().filter(|u| !u.trim().is_empty())
            && !is_app_path(url)
        {
            errors.push(FeatureMapError::BadUrl {
                at,
                slug: slug.to_owned(),
                url: url.to_owned(),
            });
        }
        for call in &self.api {
            if !is_api_path(&call.path) || call.path.chars().count() > API_PATH_MAX {
                errors.push(FeatureMapError::BadApiPath {
                    at,
                    slug: slug.to_owned(),
                    path: call.path.clone(),
                });
            }
        }
        if let Some(name) = self.screenshot.as_deref()
            && !is_picture_name(name)
        {
            errors.push(FeatureMapError::BadScreenshot {
                at,
                slug: slug.to_owned(),
                name: name.to_owned(),
            });
        }
        match self.parent.as_deref() {
            Some(parent) if !is_slug(parent) || parent == slug => {
                errors.push(FeatureMapError::BadParent {
                    at,
                    slug: slug.to_owned(),
                    parent: parent.to_owned(),
                });
            }
            None if self.step.is_some() => errors.push(FeatureMapError::StepWithoutParent {
                at,
                slug: slug.to_owned(),
            }),
            _ => {}
        }
        let mut labels = BTreeSet::new();
        for action in &self.actions {
            let key = action_key(&action.label);
            if !key.is_empty() && !labels.insert(key) {
                errors.push(FeatureMapError::DuplicateAction {
                    at,
                    slug: slug.to_owned(),
                    label: action.label.clone(),
                });
            }
            if let Some(to) = action.to.as_deref()
                && !is_slug(to)
            {
                errors.push(FeatureMapError::BadActionTarget {
                    at,
                    slug: slug.to_owned(),
                    label: action.label.clone(),
                    to: to.to_owned(),
                });
            }
            if action.stale.is_some() && action.has_detail() {
                errors.push(FeatureMapError::DetailWhenStale {
                    at,
                    slug: slug.to_owned(),
                    label: action.label.clone(),
                });
            }
        }
    }
}

impl FlowObservation {
    fn check(&self, at: usize, errors: &mut Vec<FeatureMapError>) {
        let slug = self.slug.as_str();
        if !is_slug(slug) {
            errors.push(FeatureMapError::BadFlowSlug {
                at,
                slug: slug.to_owned(),
            });
        }
        for (field, value, max) in [
            ("title", self.title.as_deref(), TITLE_MAX),
            ("summary", self.summary.as_deref(), TEXT_MAX),
        ] {
            let Some(v) = value else { continue };
            if v.trim().is_empty() {
                errors.push(FeatureMapError::FlowBlank {
                    at,
                    slug: slug.to_owned(),
                    field,
                });
            } else if v.chars().count() > max {
                errors.push(FeatureMapError::FlowTooLong {
                    at,
                    slug: slug.to_owned(),
                    field,
                    max,
                });
            }
        }
        if !(1..=MAX_STEPS).contains(&self.steps.len()) {
            errors.push(FeatureMapError::FlowSteps {
                at,
                slug: slug.to_owned(),
                steps: self.steps.len(),
            });
        }
        check_steps(&self.steps, at, slug, errors);
    }
}

/// The checks of a flow's steps, each problem named with the flow's place and the step's
/// number.
fn check_steps(steps: &[FlowStep], at: usize, slug: &str, errors: &mut Vec<FeatureMapError>) {
    let mut long = [false; 2];
    for (n, step) in steps.iter().enumerate() {
        if !is_slug(&step.entry) {
            errors.push(FeatureMapError::BadStepEntry {
                at,
                slug: slug.to_owned(),
                step: n + 1,
                entry: step.entry.clone(),
            });
        }
        let said = |o: &Option<String>| o.as_deref().is_some_and(|t| !t.trim().is_empty());
        if !said(&step.action) && !said(&step.note) {
            errors.push(FeatureMapError::EmptyStep {
                at,
                slug: slug.to_owned(),
                step: n + 1,
            });
        }
        long[0] |= step
            .action
            .as_deref()
            .is_some_and(|a| a.chars().count() > ITEM_MAX);
        long[1] |= step
            .note
            .as_deref()
            .is_some_and(|a| a.chars().count() > STEP_MAX);
    }
    for (is_long, field, max) in [
        (long[0], "steps[].action", ITEM_MAX),
        (long[1], "steps[].note", STEP_MAX),
    ] {
        if is_long {
            errors.push(FeatureMapError::FlowTooLong {
                at,
                slug: slug.to_owned(),
                field,
                max,
            });
        }
    }
}

/// Every problem with a flow's `steps` as staff write them, without the flow's place: `step 2:
/// entry "X" is not a slug`.
pub fn step_problems(steps: &[FlowStep]) -> Vec<String> {
    let mut errors = Vec::new();
    if !(1..=MAX_STEPS).contains(&steps.len()) {
        errors.push(FeatureMapError::FlowSteps {
            at: 0,
            slug: String::new(),
            steps: steps.len(),
        });
    }
    check_steps(steps, 0, "", &mut errors);
    errors
        .iter()
        .map(|e| {
            let text = e.to_string();
            text.split_once("): ")
                .map(|(_, rest)| rest.to_owned())
                .unwrap_or(text)
        })
        .collect()
}

impl FeatureMapReport {
    /// A `feature-map/v2` report of `screens`, with no flow.
    pub fn new(screens: Vec<ScreenObservation>) -> FeatureMapReport {
        FeatureMapReport {
            schema: FeatureMapSchema::V2,
            screens,
            flows: Vec::new(),
        }
    }

    /// The same report with the flows the run walked.
    pub fn with_flows(mut self, flows: Vec<FlowObservation>) -> FeatureMapReport {
        self.flows = flows;
        self
    }

    /// Every problem with this report, screen by screen then flow by flow, or `Ok` when there
    /// is none.
    pub fn validate(&self) -> Result<(), Vec<FeatureMapError>> {
        let mut errors = Vec::new();
        if self.screens.is_empty() {
            errors.push(FeatureMapError::NoScreens);
        }
        if self.screens.len() > MAX_SCREENS {
            errors.push(FeatureMapError::TooManyScreens(self.screens.len()));
        }
        let mut seen = BTreeSet::new();
        for (at, screen) in self.screens.iter().enumerate() {
            if !seen.insert(screen.slug.as_str()) {
                errors.push(FeatureMapError::DuplicateSlug {
                    at,
                    slug: screen.slug.clone(),
                });
            }
            screen.check(at, &mut errors);
        }
        if self.flows.len() > MAX_FLOWS {
            errors.push(FeatureMapError::TooManyFlows(self.flows.len()));
        }
        let mut seen = BTreeSet::new();
        for (at, flow) in self.flows.iter().enumerate() {
            if !seen.insert(flow.slug.as_str()) {
                errors.push(FeatureMapError::DuplicateFlow {
                    at,
                    slug: flow.slug.clone(),
                });
            }
            flow.check(at, &mut errors);
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// The report a file holds, `feature-map/v1` or `v2`, read strictly and checked; every
    /// problem otherwise.
    pub fn parse(bytes: &[u8]) -> Result<FeatureMapReport, Vec<String>> {
        let report: FeatureMapReport = serde_json::from_slice(bytes)
            .map_err(|e| vec![format!("not feature-map/v1 or feature-map/v2: {e}")])?;
        report
            .validate()
            .map_err(|errors| errors.iter().map(ToString::to_string).collect::<Vec<_>>())?;
        Ok(report)
    }

    /// The pictures its screens name, in order, once each.
    pub fn screenshots(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        self.screens
            .iter()
            .filter_map(|s| s.screenshot.as_deref())
            .filter(|n| seen.insert(*n))
            .collect()
    }
}

/// One action of a screen as the map holds it and a job carries it: the control, where it
/// leads and whether it changes data. On the wire, an action nothing more is known of than its
/// label is the label alone (`"Export"`), as an older `job/v3` carried every action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(from = "MapActionWire", into = "MapActionWire")]
pub struct MapAction {
    pub label: String,
    pub kind: ActionKind,
    /// The entry it leads to, by its slug; `None`: it stays on its screen, or nobody took it
    /// yet.
    pub to: Option<String>,
    /// The state it leaves that screen in, named.
    pub state: Option<String>,
    pub changes_data: bool,
    /// What a person must know before it works.
    pub condition: Option<String>,
    pub status: MapStatus,
    /// Why it is stale: what the run that tried it found.
    pub stale_reason: Option<String>,
}

impl MapAction {
    /// An action known by its label alone: a button, seen, leading nowhere known.
    pub fn label(label: impl Into<String>) -> MapAction {
        MapAction {
            label: label.into(),
            kind: ActionKind::Button,
            to: None,
            state: None,
            changes_data: false,
            condition: None,
            status: MapStatus::Seen,
            stale_reason: None,
        }
    }

    /// Whether nothing more is known of it than its label.
    pub fn is_plain(&self) -> bool {
        self.kind == ActionKind::Button
            && self.to.is_none()
            && self.state.is_none()
            && !self.changes_data
            && self.condition.is_none()
            && self.status == MapStatus::Seen
            && self.stale_reason.is_none()
    }

    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        chars(&self.label)
            + chars_of(self.to.as_ref())
            + chars_of(self.state.as_ref())
            + chars_of(self.condition.as_ref())
            + chars_of(self.stale_reason.as_ref())
    }
}

/// [`MapAction`] on the wire: its label alone, or everything known of it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
#[schemars(rename = "MapAction")]
enum MapActionWire {
    /// An action nothing more is known of than its label: a button, seen.
    Label(String),
    Full(MapActionFull),
}

/// An action of a screen with where it leads.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "MapActionDetail")]
struct MapActionFull {
    /// The control's label as the app shows it.
    label: String,
    #[serde(default, skip_serializing_if = "ActionKind::is_button")]
    kind: ActionKind,
    /// The entry it leads to, by its slug; left out when it stays on its screen, or nobody
    /// took it yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    /// The state it leaves that screen in, named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    /// It saves, submits, deletes, approves, sends or otherwise changes data.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    changes_data: bool,
    /// What a person must know before it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    condition: Option<String>,
    #[serde(default, skip_serializing_if = "is_seen")]
    status: MapStatus,
    /// Why it is stale: what the run that tried it found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stale_reason: Option<String>,
}

fn is_seen(status: &MapStatus) -> bool {
    *status == MapStatus::Seen
}

impl From<MapActionWire> for MapAction {
    fn from(wire: MapActionWire) -> MapAction {
        match wire {
            MapActionWire::Label(label) => MapAction::label(label),
            MapActionWire::Full(f) => MapAction {
                label: f.label,
                kind: f.kind,
                to: f.to,
                state: f.state,
                changes_data: f.changes_data,
                condition: f.condition,
                status: f.status,
                stale_reason: f.stale_reason,
            },
        }
    }
}

impl From<MapAction> for MapActionWire {
    fn from(a: MapAction) -> MapActionWire {
        if a.is_plain() {
            return MapActionWire::Label(a.label);
        }
        MapActionWire::Full(MapActionFull {
            label: a.label,
            kind: a.kind,
            to: a.to,
            state: a.state,
            changes_data: a.changes_data,
            condition: a.condition,
            status: a.status,
            stale_reason: a.stale_reason,
        })
    }
}

/// One screen of the project's map as a job carries it in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapEntry {
    pub slug: String,
    pub title: String,
    /// What it is; a page when left out.
    #[serde(default, skip_serializing_if = "ScreenKind::is_page")]
    pub kind: ScreenKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// The entry it lives in, by its slug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// How it is reached from its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// Its path from the app's base address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub menu: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    /// What can be done there, and where each leads: a label alone, or the action in full.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<MapAction>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shortcuts: Vec<Shortcut>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api: Vec<ApiCall>,
    pub status: MapStatus,
    /// Why it is stale: what the run that could not reach it found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    /// When a run last reached it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<DateTime<Utc>>,
    /// Which run: the item whose verify saw it (`AC-12`), or `survey`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_by: Option<String>,
}

/// One screen of the project's map as a job's index names it: the entries a job does not carry
/// in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapIndexEntry {
    pub slug: String,
    pub title: String,
    /// The entry it lives in, by its slug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub status: MapStatus,
}

/// One step of a flow as a job carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapFlowStep {
    /// The screen the step happens on, by its slug.
    pub entry: String,
    /// The action of that screen it takes, by its label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// What is done when no action of the map is taken, or what to mind while taking it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the step no longer holds: its screen or its action is stale, or gone from the map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<String>,
}

/// A flow of the project's map as a job carries it in full: a named path through
/// the map's actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapFlow {
    pub slug: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub steps: Vec<MapFlowStep>,
    /// `stale` when one of its steps no longer holds.
    pub status: MapStatus,
    /// When a run last walked it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walked_at: Option<DateTime<Utc>>,
    /// For which item: the one whose verify walked it (`AC-12`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walked_by: Option<String>,
}

/// A flow of the project's map as a job names it without its steps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MapFlowLine {
    pub slug: String,
    pub title: String,
    pub status: MapStatus,
}

/// The project's feature map as a job carries it (`job/v3`): its version,
/// the entries and flows most relevant to the item in full, and a line for each other one,
/// within [`FEATURE_MAP_MAX_CHARS`]. At least one entry, flow or line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobFeatureMap {
    /// The map's version when the job was leased: it grows with every change.
    pub version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<MapEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub index: Vec<MapIndexEntry>,
    /// The flows in full.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<MapFlow>,
    /// A line for each flow not carried in full.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow_index: Vec<MapFlowLine>,
    /// Entries and flows left out for the size.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn chars_of(o: Option<&String>) -> usize {
    o.map_or(0, |s| chars(s))
}

impl MapEntry {
    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`]: the characters of its texts.
    pub fn chars(&self) -> usize {
        chars(&self.slug)
            + chars(&self.title)
            + chars_of(self.area.as_ref())
            + chars_of(self.parent.as_ref())
            + chars_of(self.step.as_ref())
            + chars_of(self.url.as_ref())
            + self.menu.iter().map(|m| chars(m)).sum::<usize>()
            + chars_of(self.summary.as_ref())
            + chars_of(self.notes.as_ref())
            + self.fields.iter().map(|m| chars(m)).sum::<usize>()
            + self.actions.iter().map(MapAction::chars).sum::<usize>()
            + self
                .shortcuts
                .iter()
                .map(|s| chars(&s.keys) + chars(&s.does))
                .sum::<usize>()
            + self
                .api
                .iter()
                .map(|a| a.method.as_str().len() + chars(&a.path))
                .sum::<usize>()
            + chars_of(self.stale_reason.as_ref())
            + chars_of(self.seen_by.as_ref())
    }

    /// The entry as an older `job/v3` carried it, for a runner that reads no more: a
    /// page with no parent, its actions their labels alone.
    pub fn flattened(mut self) -> MapEntry {
        self.kind = ScreenKind::Page;
        self.parent = None;
        self.step = None;
        self.actions = self
            .actions
            .into_iter()
            .map(|a| MapAction::label(a.label))
            .collect();
        self
    }
}

impl MapIndexEntry {
    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        chars(&self.slug)
            + chars(&self.title)
            + chars_of(self.parent.as_ref())
            + chars_of(self.url.as_ref())
    }
}

impl MapFlow {
    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        chars(&self.slug)
            + chars(&self.title)
            + chars_of(self.summary.as_ref())
            + self
                .steps
                .iter()
                .map(|s| {
                    chars(&s.entry)
                        + chars_of(s.action.as_ref())
                        + chars_of(s.note.as_ref())
                        + chars_of(s.stale.as_ref())
                })
                .sum::<usize>()
            + chars_of(self.walked_by.as_ref())
    }

    /// Its line, for a job that does not carry its steps.
    pub fn line(&self) -> MapFlowLine {
        MapFlowLine {
            slug: self.slug.clone(),
            title: self.title.clone(),
            status: self.status,
        }
    }
}

impl MapFlowLine {
    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        chars(&self.slug) + chars(&self.title)
    }
}

impl JobFeatureMap {
    /// What it weighs against [`FEATURE_MAP_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        self.entries.iter().map(MapEntry::chars).sum::<usize>()
            + self.index.iter().map(MapIndexEntry::chars).sum::<usize>()
            + self.flows.iter().map(MapFlow::chars).sum::<usize>()
            + self
                .flow_index
                .iter()
                .map(MapFlowLine::chars)
                .sum::<usize>()
    }

    /// Whether it carries nothing: no entry, no flow, no line.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
            && self.index.is_empty()
            && self.flows.is_empty()
            && self.flow_index.is_empty()
    }

    /// The slugs named more than once, in order: the entries and their index together, then
    /// the flows and their lines together.
    pub fn repeated(&self) -> Vec<&str> {
        fn twice<'a>(slugs: impl Iterator<Item = &'a str>, out: &mut Vec<&'a str>) {
            let mut seen = BTreeSet::new();
            for slug in slugs {
                if !seen.insert(slug) && !out.contains(&slug) {
                    out.push(slug);
                }
            }
        }
        let mut out = Vec::new();
        twice(
            self.entries
                .iter()
                .map(|e| e.slug.as_str())
                .chain(self.index.iter().map(|e| e.slug.as_str())),
            &mut out,
        );
        twice(
            self.flows
                .iter()
                .map(|f| f.slug.as_str())
                .chain(self.flow_index.iter().map(|f| f.slug.as_str())),
            &mut out,
        );
        out
    }

    /// The map as an older `job/v3` carried it, for a runner that reads no more: flat
    /// entries, actions as labels, no flow.
    pub fn flattened(mut self) -> JobFeatureMap {
        self.entries = self.entries.into_iter().map(MapEntry::flattened).collect();
        for line in &mut self.index {
            line.parent = None;
        }
        self.flows.clear();
        self.flow_index.clear();
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reached(slug: &str) -> ScreenObservation {
        ScreenObservation {
            title: Some("Invoices".to_owned()),
            area: Some("invoices".to_owned()),
            url: Some("/accounting/invoices".to_owned()),
            menu: vec!["Accounting".to_owned(), "Invoices".to_owned()],
            summary: Some("The list of invoices.".to_owned()),
            fields: vec!["Number".to_owned()],
            actions: vec![ActionObservation::label("New invoice")],
            shortcuts: vec![Shortcut {
                keys: "Ctrl+K".to_owned(),
                does: "search".to_owned(),
            }],
            api: vec![ApiCall {
                method: HttpMethod::Get,
                path: "/api/v1/invoices".to_owned(),
            }],
            screenshot: Some("02-invoices.png".to_owned()),
            ..ScreenObservation::reached(slug)
        }
    }

    fn unreached(slug: &str) -> ScreenObservation {
        ScreenObservation {
            reached: false,
            reason: Some("the Reports menu has no Aging entry".to_owned()),
            ..ScreenObservation::reached(slug)
        }
    }

    fn texts(report: &FeatureMapReport) -> Vec<String> {
        report
            .validate()
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn a_report_of_reached_and_unreached_screens_is_valid() {
        let report = FeatureMapReport::new(vec![reached("invoices"), unreached("reports-aging")]);
        assert_eq!(report.validate(), Ok(()));
        let json = serde_json::to_vec(&report).unwrap();
        assert_eq!(FeatureMapReport::parse(&json), Ok(report));
    }

    #[test]
    fn a_screen_with_empty_notes_is_kept() {
        let mut empty = reached("invoices");
        empty.notes = Some(String::new());
        let mut blank = reached("payment-vouchers");
        blank.notes = Some("  ".to_owned());
        let mut gone = unreached("reports-aging");
        gone.notes = Some(String::new());
        let report = FeatureMapReport::new(vec![empty, blank, gone]);
        assert_eq!(report.validate(), Ok(()));
        // Still no longer than any other text.
        let mut long = reached("suppliers");
        long.notes = Some("n".repeat(TEXT_MAX + 1));
        assert_eq!(
            texts(&FeatureMapReport::new(vec![long])),
            [format!(
                "screens[0] (suppliers): notes is longer than {TEXT_MAX} characters"
            )]
        );
    }

    #[test]
    fn every_problem_is_reported_at_once_in_order() {
        let mut bad = reached("Invoices");
        bad.url = Some("https://stage.example.test/invoices".to_owned());
        bad.title = Some(" ".to_owned());
        bad.api[0].path = "/api/v1/invoices?page=2".to_owned();
        bad.screenshot = Some("../x.png".to_owned());
        bad.menu = vec!["a".to_owned(); MENU_MAX + 1];
        let mut no_reason = unreached("aging");
        no_reason.reason = None;
        no_reason.url = Some("/aging".to_owned());
        let mut reason = reached("aging");
        reason.reason = Some("no".to_owned());
        let report = FeatureMapReport::new(vec![bad, no_reason, reason]);
        assert_eq!(
            texts(&report),
            [
                "screens[0]: slug \"Invoices\" is not lower-case letters, digits and -, starting \
                 with a letter or digit, at most 64",
                "screens[0] (Invoices): title is empty",
                "screens[0] (Invoices): menu has more than 8 entries",
                "screens[0] (Invoices): url \"https://stage.example.test/invoices\" is not a path \
                 from the app's base address: it starts with one /, and holds no space",
                "screens[0] (Invoices): api path \"/api/v1/invoices?page=2\" is not a path: it \
                 starts with /, holds no space and no query",
                "screens[0] (Invoices): screenshot \"../x.png\" is not the plain file name of a \
                 picture (.png, .jpg, .jpeg, .gif, .webp)",
                "screens[1] (aging): a screen not reached says why in reason",
                "screens[1] (aging): a screen not reached carries only its slug and reason, not \
                 url",
                "screens[2]: aging is named twice",
                "screens[2] (aging): reason is only for a screen not reached",
            ]
        );
    }

    #[test]
    fn an_empty_report_and_an_unknown_field_are_refused() {
        assert_eq!(
            FeatureMapReport::new(Vec::new()).validate(),
            Err(vec![FeatureMapError::NoScreens])
        );
        for schema in ["feature-map/v1", "feature-map/v2"] {
            let unknown = format!(
                r#"{{"schema":"{schema}","screens":[{{"slug":"a","reached":true,"colour":"red"}}]}}"#
            );
            let problems = FeatureMapReport::parse(unknown.as_bytes()).unwrap_err();
            assert_eq!(problems.len(), 1);
            assert!(
                problems[0].contains("unknown field `colour`"),
                "{problems:?}"
            );
        }
        let other = br#"{"schema":"feature-map/v3","screens":[]}"#;
        assert_eq!(
            FeatureMapReport::parse(other).unwrap_err(),
            [
                "not feature-map/v1 or feature-map/v2: schema \"feature-map/v3\": a report is \
                 feature-map/v1 or feature-map/v2"
            ]
        );
        assert!(FeatureMapReport::parse(br#"{"screens":[]}"#).is_err());
    }

    #[test]
    fn a_v1_report_reads_as_screens_whose_actions_are_labels() {
        let v1 = br#"{"schema":"feature-map/v1","screens":[
            {"slug":"invoices","reached":true,"title":"Invoices","actions":["New invoice","Export"]},
            {"slug":"aging","reached":false,"reason":"gone"}]}"#;
        let report = FeatureMapReport::parse(v1).unwrap();
        assert_eq!(report.schema, FeatureMapSchema::V2);
        assert_eq!(
            report.screens[0].actions,
            [
                ActionObservation::label("New invoice"),
                ActionObservation::label("Export")
            ]
        );
        assert!(report.flows.is_empty());
        // What v2 added is no part of v1: a v1 file that carries it is refused.
        for more in [
            r#""kind":"tab""#,
            r#""parent":"invoices""#,
            r#""actions":[{"label":"Export"}]"#,
        ] {
            let file = format!(
                r#"{{"schema":"feature-map/v1","screens":[{{"slug":"a","reached":true,{more}}}]}}"#
            );
            assert!(FeatureMapReport::parse(file.as_bytes()).is_err(), "{more}");
        }
        let flows =
            br#"{"schema":"feature-map/v1","screens":[{"slug":"a","reached":true}],"flows":[]}"#;
        assert!(FeatureMapReport::parse(flows).is_err());
        // It is written back as v2.
        let written = serde_json::to_value(&report).unwrap();
        assert_eq!(written["schema"], "feature-map/v2");
        assert_eq!(
            written["screens"][0]["actions"][0],
            serde_json::json!({ "label": "New invoice" })
        );
    }

    #[test]
    fn a_screen_inside_another_says_its_parent_and_its_actions_where_they_lead() {
        let mut form = reached("invoices-new-ticket");
        form.kind = Some(ScreenKind::Form);
        form.parent = Some("invoices-new".to_owned());
        form.step = Some("click the \"Ticket\" tile".to_owned());
        form.actions = vec![
            ActionObservation {
                kind: Some(ActionKind::Button),
                to: Some("invoices-new".to_owned()),
                state: Some("an item line is added".to_owned()),
                ..ActionObservation::label("Add")
            },
            ActionObservation {
                changes_data: Some(true),
                condition: Some("Customer is disabled until a Branch is chosen".to_owned()),
                ..ActionObservation::label("Save as Draft")
            },
            ActionObservation {
                stale: Some("the form has no Import button any more".to_owned()),
                ..ActionObservation::label("Import")
            },
        ];
        let flow = FlowObservation {
            slug: "issue-a-ticket-invoice".to_owned(),
            title: Some("Issue a ticket invoice".to_owned()),
            summary: None,
            steps: vec![
                FlowStep {
                    entry: "invoices-new".to_owned(),
                    action: None,
                    note: Some("Choose a Branch".to_owned()),
                },
                FlowStep {
                    entry: "invoices-new-ticket".to_owned(),
                    action: Some("Add".to_owned()),
                    note: None,
                },
            ],
        };
        let report = FeatureMapReport::new(vec![reached("invoices-new"), form.clone()])
            .with_flows(vec![flow.clone()]);
        assert_eq!(report.validate(), Ok(()));
        let json = serde_json::to_vec(&report).unwrap();
        assert_eq!(FeatureMapReport::parse(&json), Ok(report));

        // Every problem of a nested screen, its actions and a flow, in order.
        let mut bad = form;
        bad.parent = Some("invoices-new-ticket".to_owned());
        bad.actions[0].to = Some("Invoices New".to_owned());
        bad.actions[1].label = "add".to_owned();
        bad.actions[1].state = Some(" ".to_owned());
        bad.actions[2].kind = Some(ActionKind::Button);
        let mut orphan = reached("orphan");
        orphan.step = Some("open a row".to_owned());
        let mut steps = flow.clone();
        steps.slug = "Bad Flow".to_owned();
        steps.title = Some(String::new());
        steps.steps[0].entry = "Invoices".to_owned();
        steps.steps[1].action = None;
        let mut none = flow.clone();
        none.steps.clear();
        let report = FeatureMapReport::new(vec![bad, orphan]).with_flows(vec![steps, none, flow]);
        assert_eq!(
            texts(&report),
            [
                "screens[0] (invoices-new-ticket): actions[].state is empty",
                "screens[0] (invoices-new-ticket): parent \"invoices-new-ticket\" is not the slug \
                 of another screen",
                "screens[0] (invoices-new-ticket): action \"Add\" leads to \"Invoices New\", which \
                 is not a slug",
                "screens[0] (invoices-new-ticket): action \"add\" is named twice",
                "screens[0] (invoices-new-ticket): action \"Import\" is stale: it carries only its \
                 label and why",
                "screens[1] (orphan): step says how it is reached from its parent, and it has none",
                "flows[0]: slug \"Bad Flow\" is not lower-case letters, digits and -, starting \
                 with a letter or digit, at most 64",
                "flows[0] (Bad Flow): title is empty",
                "flows[0] (Bad Flow): step 1: entry \"Invoices\" is not a slug",
                "flows[0] (Bad Flow): step 2 names no action and says nothing in note",
                "flows[1] (issue-a-ticket-invoice): 0 steps; 1 to 40",
                "flows[2]: issue-a-ticket-invoice is named twice",
            ]
        );
        let errors = report.validate().unwrap_err();
        assert_eq!(errors[0].screen(), Some(0));
        assert_eq!(errors[0].flow(), None);
        assert_eq!(errors[7].flow(), Some(0));
        assert_eq!(errors[7].screen(), None);
        assert_eq!(
            step_problems(&[FlowStep {
                entry: "X".to_owned(),
                action: None,
                note: None
            }]),
            [
                "step 1: entry \"X\" is not a slug",
                "step 1 names no action and says nothing in note"
            ]
        );
        assert_eq!(step_problems(&[]), ["0 steps; 1 to 40"]);
    }

    fn entry() -> MapEntry {
        MapEntry {
            slug: "invoices".to_owned(),
            title: "Invoices".to_owned(),
            kind: ScreenKind::Page,
            area: None,
            parent: None,
            step: None,
            url: Some("/invoices".to_owned()),
            menu: Vec::new(),
            summary: None,
            notes: None,
            fields: Vec::new(),
            actions: Vec::new(),
            shortcuts: Vec::new(),
            api: vec![ApiCall {
                method: HttpMethod::Get,
                path: "/a".to_owned(),
            }],
            status: MapStatus::Seen,
            stale_reason: None,
            seen_at: None,
            seen_by: None,
        }
    }

    #[test]
    fn a_job_map_weighs_its_texts_and_names_repeated_slugs() {
        let flow = MapFlow {
            slug: "issue".to_owned(),
            title: "Issue".to_owned(),
            summary: None,
            steps: vec![MapFlowStep {
                entry: "invoices".to_owned(),
                action: Some("New".to_owned()),
                note: None,
                stale: None,
            }],
            status: MapStatus::Seen,
            walked_at: None,
            walked_by: None,
        };
        let map = JobFeatureMap {
            version: 3,
            index: vec![MapIndexEntry {
                slug: "invoices".to_owned(),
                title: "Invoices".to_owned(),
                parent: None,
                url: None,
                status: MapStatus::Stale,
            }],
            entries: vec![entry()],
            flow_index: vec![flow.line()],
            flows: vec![flow],
            omitted: 0,
        };
        assert_eq!(
            map.chars(),
            (8 + 8 + 9 + 3 + 2) + (8 + 8) + (5 + 5 + 8 + 3) + (5 + 5)
        );
        assert_eq!(map.repeated(), ["invoices", "issue"]);
        assert!(!map.is_empty());
    }

    #[test]
    fn an_action_is_its_label_alone_until_more_is_known_of_it() {
        let mut e = entry();
        e.kind = ScreenKind::Form;
        e.parent = Some("invoices-new".to_owned());
        e.step = Some("click the tile".to_owned());
        e.actions = vec![
            MapAction::label("Export"),
            MapAction {
                kind: ActionKind::Tile,
                to: Some("invoices-new-ticket".to_owned()),
                ..MapAction::label("Ticket")
            },
            MapAction {
                changes_data: true,
                status: MapStatus::Stale,
                stale_reason: Some("the button is gone".to_owned()),
                ..MapAction::label("Save as Draft")
            },
        ];
        let value = serde_json::to_value(&e).unwrap();
        assert_eq!(
            value["actions"],
            serde_json::json!([
                "Export",
                { "label": "Ticket", "kind": "tile", "to": "invoices-new-ticket" },
                { "label": "Save as Draft", "changes_data": true, "status": "stale",
                  "stale_reason": "the button is gone" }
            ])
        );
        assert_eq!(serde_json::from_value::<MapEntry>(value).unwrap(), e);
        assert_eq!(
            e.chars(),
            entry().chars() + 12 + 14 + 6 + (6 + 19) + (13 + 18)
        );
        // An unknown field of an action is refused like any other.
        let unknown = serde_json::json!({ "slug": "a", "title": "A", "status": "seen",
            "actions": [{ "label": "Go", "colour": "red" }] });
        assert!(serde_json::from_value::<MapEntry>(unknown).is_err());
        // Flattened, it is what job/v3 carried before: a page whose actions are labels.
        let flat = serde_json::to_value(e.flattened()).unwrap();
        assert_eq!(
            flat["actions"],
            serde_json::json!(["Export", "Ticket", "Save as Draft"])
        );
        for gone in ["kind", "parent", "step"] {
            assert!(flat.get(gone).is_none(), "{gone}");
        }
    }
}
