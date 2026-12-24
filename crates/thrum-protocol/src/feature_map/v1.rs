//! `feature-map/v1`, frozen: the report exactly as it first shipped.
//!
//! These are wire types only. [`crate::FeatureMapReport`] is the in-memory form of both
//! versions: its serde reads a `v1` document through these types and converts it. They also
//! generate `schemas/feature-map.v1.json`, so their shapes and doc comments (the schema's
//! descriptions) are never edited (CLAUDE.md: a change of meaning is a `v2` file beside the
//! `v1` one). Nothing writes `v1` any more: a board reads it from an older runner.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ActionObservation, ApiCall, Shortcut};

/// The report format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum FeatureMapSchema {
    #[serde(rename = "feature-map/v1")]
    V1,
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
    /// The module or area it belongs to (`invoices`, `reports`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<String>,
    /// Its path from the app's base address that what the org knows names, starting with `/`:
    /// `/accounting/invoices`, `/#/items/new`.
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
    /// What can be done there: its buttons and menu actions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shortcuts: Vec<Shortcut>,
    /// The API calls it made while the run was there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub api: Vec<ApiCall>,
    /// One of the run's own pictures that shows it, by its file name: `03-invoices.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<String>,
}

/// `feature-map/v1`: what a verify run or a survey saw of the project's screens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(
    rename = "FeatureMapReport",
    description = "What a verify run or a survey saw of a project's screens: one observation \
                   per screen it visited, reached or not as the map describes it."
)]
pub struct FeatureMapReport {
    pub schema: FeatureMapSchema,
    pub screens: Vec<ScreenObservation>,
}

impl From<ScreenObservation> for super::ScreenObservation {
    /// A `v1` screen as the in-memory form holds it: a page with no parent, each action its
    /// label alone.
    fn from(s: ScreenObservation) -> super::ScreenObservation {
        super::ScreenObservation {
            slug: s.slug,
            reached: s.reached,
            reason: s.reason,
            title: s.title,
            kind: None,
            area: s.area,
            parent: None,
            step: None,
            url: s.url,
            menu: s.menu,
            summary: s.summary,
            notes: s.notes,
            fields: s.fields,
            actions: s
                .actions
                .into_iter()
                .map(ActionObservation::label)
                .collect(),
            shortcuts: s.shortcuts,
            api: s.api,
            screenshot: s.screenshot,
        }
    }
}

impl From<FeatureMapReport> for super::FeatureMapReport {
    fn from(r: FeatureMapReport) -> super::FeatureMapReport {
        super::FeatureMapReport {
            schema: super::FeatureMapSchema::V2,
            screens: r.screens.into_iter().map(Into::into).collect(),
            flows: Vec::new(),
        }
    }
}
