//! The board sorts an item with Jev: it asks a decision model the questions of the
//! org's sort file and sets what it is sure of, unless staff set it by hand.
//!
//! - The **sort file** (`sort_definitions`, versioned like a station definition) holds the
//!   label groups, the priority criteria and the complexity scale with a model and effort per
//!   reasoning station. An org without one is never sorted.
//! - A **run** asks every question at once, outside any transaction, within the file's
//!   `timeout_seconds` ([`SortFile::timeout`]). It
//!   then writes, in one transaction, a job already done and its one artifact (runner
//!   `board`), and applies the answers: a label group's best option at or above its threshold
//!   replaces what an earlier sort set in that group; below it, the two likeliest options
//!   become an open decision. The priority is set once a triage of the item has passed; the
//!   complexity sets the model and effort of plan, spec, build and review.
//! - **Pinned** marks are never changed: a priority whose latest change was a person's, a
//!   label group a person touched (or answered the decision of), a station staff chose the
//!   thinking of.
//! - It runs when an item is filed ([`spawn`]), before a plan, spec, build or review job is
//!   leased (the job waits for it, [`run_pending`], at most [`SortFile::hold_seconds`]), and
//!   when staff
//!   ask (`POST /items/{key}/sort`). A failed sort leaves an `error` artifact and holds
//!   nothing. Epics and parts are never sorted.
//! - A passing run's artifact carries `state.json`, what Jev was given and answered (also
//!   `artifacts.sort_state`): a later correction becomes an example of it ([`crate::triage::examples`]).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use thrum_lifecycle::{Budget, State, StationKind, Thinking, Verdict};
use thrum_protocol::{
    Artifact, ArtifactSchema, Cost, Decision, DecisionOption, FileRef, Inputs, Job, JobSchema,
    ModelRef, RunnerKind, RunnerRef, SUMMARY_MAX_CHARS, Scope, StationRef, StationSpec,
};
use uuid::Uuid;

use crate::board::engine;
use crate::board::marks::{self, Priority};
use crate::db::{self, ItemRow, OrgRow};
use crate::error::{AppError, AppResult};
use crate::triage::examples::{self, Answered, Sent};
use crate::{AppState, FileStore};
use crate::{board::decisions, board::messages, board::stations, board::thinking, vault};

/// OpenRouter's Decisions API.
pub const DECISIONS_API: &str = "https://openrouter.ai/api/alpha/decisions";
/// The board's own secret it calls OpenRouter with: an org secret, else the host's variable.
pub const KEY_NAME: &str = "THRUM_OPENROUTER_KEY";
pub const DEFAULT_MODEL: &str = "typesafe/jev-1.13";
pub const DEFAULT_THRESHOLD: f64 = 0.85;
/// The longest a sort waits for its answers when the file does not say.
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 20;
/// How long a label decision waits for staff before the board settles it.
pub const DEFAULT_SETTLE_HOURS: u32 = 48;
/// The longest `settle_after_hours` may be: thirty days.
pub const MAX_SETTLE_HOURS: u32 = 720;
/// What a file's `timeout_seconds` may be.
pub const TIMEOUT_SECONDS: RangeInclusive<u64> = 1..=60;
/// How much longer than the sort's timeout a queued plan, spec, build or review job waits for
/// its item's sort: the board's time to pick the job up ([`SortFile::hold_seconds`]).
pub const HOLD_MARGIN_SECONDS: u64 = 10;
/// A held job whose sort was claimed this long ago, by a board that stopped, is claimed again:
/// longer than any sort may take.
const RECLAIM_SECONDS: u64 = *TIMEOUT_SECONDS.end() + 3 * HOLD_MARGIN_SECONDS;
/// The stations whose model and effort the sort chooses.
pub const THINKING_STATIONS: [StationKind; 4] = [
    StationKind::Plan,
    StationKind::Spec,
    StationKind::Build,
    StationKind::Review,
];
/// How much of the body, and of the conversation, Jev reads.
const BODY_CHARS: usize = 6_000;
const CONVERSATION_CHARS: usize = 6_000;
/// The most label groups a file holds: each may become one decision of the artifact.
pub const MAX_GROUPS: usize = thrum_protocol::MAX_DECISIONS;
/// The most options one label group or complexity scale offers.
pub const MAX_OPTIONS: usize = 24;
/// The option that sets no label.
pub const NONE: &str = "none";

// ---------------------------------------------------------------------------------------
// The sort file

fn default_model() -> String {
    DEFAULT_MODEL.to_owned()
}

fn default_threshold() -> f64 {
    DEFAULT_THRESHOLD
}

/// An org's sort file (docs/api.md, `GET /orgs/{key}/sort`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SortFile {
    /// The decision model; pinning a version keeps the thresholds stable.
    #[serde(default = "default_model")]
    pub model: String,
    /// The confidence at or above which a label is set; below it, a decision.
    #[serde(default = "default_threshold")]
    pub threshold: f64,
    #[serde(default)]
    pub labels: Vec<LabelGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<PriorityQuestion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingQuestion>,
    /// The text model a tuning run drafts the next file with; default
    /// [`crate::triage::tuning::DEFAULT_TUNER_MODEL`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuner_model: Option<String>,
    /// `false`: the board keeps the org's examples but never tunes its file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning: Option<bool>,
    /// How long a sort waits for Jev, in seconds; default
    /// [`DEFAULT_TIMEOUT_SECONDS`], within [`TIMEOUT_SECONDS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
    /// How long a tuning run waits for its drafting call, in seconds; default
    /// [`crate::triage::tuning::DEFAULT_TUNER_TIMEOUT_SECONDS`], within
    /// [`crate::triage::tuning::TUNER_TIMEOUT_SECONDS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuner_timeout_seconds: Option<u64>,
    /// How long a label decision the sort asked waits for staff before the board takes its
    /// likeliest option, in hours; default [`DEFAULT_SETTLE_HOURS`], 0 never, at
    /// most [`MAX_SETTLE_HOURS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle_after_hours: Option<u32>,
}

/// One label group: an item carries at most one of its labels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelGroup {
    /// Kebab-case: `type`, `module`. Also the key of its decision.
    pub name: String,
    pub instructions: String,
    pub options: Vec<LabelOption>,
    /// Its own threshold instead of the file's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabelOption {
    /// A label, or `none`, which sets no label.
    pub label: String,
    pub criteria: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriorityQuestion {
    pub instructions: String,
    /// When each of `urgent`, `high`, `normal` and `low` applies; all four.
    pub criteria: BTreeMap<Priority, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThinkingQuestion {
    pub instructions: String,
    /// The complexity scale, simplest first.
    pub complexity: Vec<Level>,
}

/// One step of the complexity scale, with what each reasoning station runs with there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Level {
    pub level: String,
    pub criteria: String,
    /// `plan`, `spec`, `build` and `review` only.
    #[serde(default)]
    pub stations: BTreeMap<StationKind, Thinking>,
}

fn kebab(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|w| {
            !w.is_empty()
                && w.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn bad_threshold(t: f64) -> bool {
    !(t > 0.0 && t <= 1.0)
}

impl SortFile {
    /// Every problem with the file, in order: its model and threshold, each label group,
    /// the priority, the complexity scale, then whether it asks anything at all.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut p = Vec::new();
        if self.model.trim().is_empty() {
            p.push("model is blank".to_owned());
        }
        if self
            .tuner_model
            .as_deref()
            .is_some_and(|m| m.trim().is_empty())
        {
            p.push("tuner_model is blank".to_owned());
        }
        if bad_threshold(self.threshold) {
            p.push(format!(
                "threshold {} is not above 0 and at most 1",
                self.threshold
            ));
        }
        for (name, value, range) in [
            ("timeout_seconds", self.timeout_seconds, &TIMEOUT_SECONDS),
            (
                "tuner_timeout_seconds",
                self.tuner_timeout_seconds,
                &crate::triage::tuning::TUNER_TIMEOUT_SECONDS,
            ),
        ] {
            if let Some(v) = value.filter(|v| !range.contains(v)) {
                p.push(format!(
                    "{name} {v} is not between {} and {}",
                    range.start(),
                    range.end()
                ));
            }
        }
        if let Some(h) = self.settle_after_hours.filter(|h| *h > MAX_SETTLE_HOURS) {
            p.push(format!(
                "settle_after_hours {h} is more than {MAX_SETTLE_HOURS} (0 never settles)"
            ));
        }
        if self.labels.len() > MAX_GROUPS {
            p.push(format!("at most {MAX_GROUPS} label groups"));
        }
        let mut groups = BTreeSet::new();
        let mut labels = BTreeSet::new();
        for (i, g) in self.labels.iter().enumerate() {
            let at = format!("labels[{i}]");
            if !kebab(&g.name) {
                p.push(format!("{at}: name {:?} is not kebab-case", g.name));
            } else if !groups.insert(g.name.as_str()) {
                p.push(format!("{at}: the group {:?} is listed twice", g.name));
            }
            if g.instructions.trim().is_empty() {
                p.push(format!("{at}: instructions are blank"));
            }
            if g.threshold.is_some_and(bad_threshold) {
                p.push(format!("{at}: threshold is not above 0 and at most 1"));
            }
            if g.options.len() < 2 || g.options.len() > MAX_OPTIONS {
                p.push(format!(
                    "{at}: {} options; between 2 and {MAX_OPTIONS}",
                    g.options.len()
                ));
            }
            let mut own = BTreeSet::new();
            for o in &g.options {
                let l = o.label.as_str();
                if l != NONE {
                    match marks::normalize_labels(std::slice::from_ref(&o.label)) {
                        Ok(n) if n == [o.label.clone()] => {}
                        Ok(_) => p.push(format!(
                            "{at}: {l:?} is not a label as stored (trimmed, lower case)"
                        )),
                        Err(problems) => {
                            p.extend(problems.into_iter().map(|e| format!("{at}: {e}")));
                        }
                    }
                }
                if !own.insert(l) {
                    p.push(format!("{at}: {l:?} is listed twice"));
                } else if l != NONE && !labels.insert(l) {
                    p.push(format!("{at}: {l:?} is already an earlier group's"));
                }
                if o.criteria.trim().is_empty() {
                    p.push(format!("{at}: {l:?}: criteria are blank"));
                }
            }
        }
        if let Some(q) = &self.priority {
            if q.instructions.trim().is_empty() {
                p.push("priority: instructions are blank".to_owned());
            }
            for want in [
                Priority::Urgent,
                Priority::High,
                Priority::Normal,
                Priority::Low,
            ] {
                match q.criteria.get(&want) {
                    None => p.push(format!(
                        "priority: criteria for {} are missing",
                        want.as_str()
                    )),
                    Some(c) if c.trim().is_empty() => {
                        p.push(format!(
                            "priority: criteria for {} are blank",
                            want.as_str()
                        ));
                    }
                    Some(_) => {}
                }
            }
        }
        if let Some(t) = &self.thinking {
            if t.instructions.trim().is_empty() {
                p.push("thinking: instructions are blank".to_owned());
            }
            if t.complexity.len() < 2 || t.complexity.len() > MAX_OPTIONS {
                p.push(format!(
                    "thinking: {} complexity levels; between 2 and {MAX_OPTIONS}",
                    t.complexity.len()
                ));
            }
            let mut names = BTreeSet::new();
            for (i, l) in t.complexity.iter().enumerate() {
                let at = format!("thinking.complexity[{i}]");
                if l.level.trim().is_empty() {
                    p.push(format!("{at}: level is blank"));
                } else if !names.insert(l.level.as_str()) {
                    p.push(format!("{at}: the level {:?} is listed twice", l.level));
                }
                if l.criteria.trim().is_empty() {
                    p.push(format!("{at}: criteria are blank"));
                }
                for (station, think) in &l.stations {
                    if !THINKING_STATIONS.contains(station) {
                        p.push(format!(
                            "{at}: {station}: the sort sets plan, spec, build and review only"
                        ));
                    }
                    if think.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
                        p.push(format!("{at}: {station}: the model is blank"));
                    }
                    if think.is_empty() {
                        p.push(format!(
                            "{at}: {station}: names neither a model nor an effort"
                        ));
                    }
                }
            }
        }
        if self.labels.is_empty() && self.priority.is_none() && self.thinking.is_none() {
            p.push("the file asks nothing: give labels, priority or thinking".to_owned());
        }
        if p.is_empty() { Ok(()) } else { Err(p) }
    }

    pub(crate) fn group(&self, name: &str) -> Option<&LabelGroup> {
        self.labels.iter().find(|g| g.name == name)
    }

    /// The longest a sort with this file waits for Jev.
    pub fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS))
    }

    /// The longest a queued plan, spec, build or review job waits for its item's sort.
    pub fn hold_seconds(&self) -> u64 {
        self.timeout().as_secs() + HOLD_MARGIN_SECONDS
    }

    /// How long an open label decision waits for staff before the board settles it; `None`:
    /// never.
    pub fn settle_after(&self) -> Option<chrono::Duration> {
        match self.settle_after_hours.unwrap_or(DEFAULT_SETTLE_HOURS) {
            0 => None,
            h => Some(chrono::Duration::hours(i64::from(h))),
        }
    }

    /// The longest a tuning run waits for its drafting call.
    pub fn tuner_timeout(&self) -> Duration {
        Duration::from_secs(
            self.tuner_timeout_seconds
                .unwrap_or(crate::triage::tuning::DEFAULT_TUNER_TIMEOUT_SECONDS),
        )
    }
}

impl LabelGroup {
    /// Its labels, `none` left out.
    pub fn labels(&self) -> Vec<String> {
        self.options
            .iter()
            .map(|o| o.label.clone())
            .filter(|l| l != NONE)
            .collect()
    }
}

/// The org's sort file as saved: its version, and `None` where staff removed it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Saved {
    pub version: i32,
    pub body: Option<Json<SortFile>>,
    pub created_at: DateTime<Utc>,
    pub created_by: Option<String>,
}

/// The org's latest sort file, when it has one.
pub async fn latest(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Option<Saved>> {
    Ok(sqlx::query_as(
        "SELECT d.version, d.body, d.created_at, u.name AS created_by FROM sort_definitions d \
         LEFT JOIN users u ON u.id = d.created_by WHERE d.org_id = $1 \
         ORDER BY d.version DESC LIMIT 1",
    )
    .bind(org_id)
    .fetch_optional(conn)
    .await?)
}

/// The file the org sorts with, and its version; `None` when it has none.
pub async fn file(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Option<(i32, SortFile)>> {
    Ok(latest(conn, org_id)
        .await?
        .and_then(|s| s.body.map(|Json(b)| (s.version, b))))
}

/// Save a new version of the org's sort file; `None` removes it.
pub async fn save(
    conn: &mut PgConnection,
    org_id: Uuid,
    body: Option<&SortFile>,
    by: Uuid,
) -> AppResult<()> {
    if let Some(b) = body {
        b.validate()
            .map_err(|p| AppError::invalid("the sort file was refused", p))?;
    }
    sqlx::query(
        "INSERT INTO sort_definitions (org_id, version, body, created_by) \
         SELECT $1, coalesce(max(version), 0) + 1, $2, $3 FROM sort_definitions WHERE org_id = $1",
    )
    .bind(org_id)
    .bind(body.map(Json))
    .bind(by)
    .execute(&mut *conn)
    .await?;
    // A proposal drafted from an earlier file no longer says what it would change.
    sqlx::query(
        "UPDATE sort_proposals SET status = 'stale' WHERE org_id = $1 AND status = 'proposed'",
    )
    .bind(org_id)
    .execute(conn)
    .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// What Jev answers

#[derive(Debug, Clone, Default, Deserialize)]
pub(crate) struct Response {
    #[serde(default)]
    answers: BTreeMap<String, Answer>,
    #[serde(default)]
    usage: Usage,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Answer {
    #[serde(default)]
    choice: Option<String>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    probabilities: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Usage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    /// USD, as OpenRouter writes it; read as text into micro-dollars, never a float.
    #[serde(default)]
    cost: Option<serde_json::Number>,
}

/// `text` (a decimal in USD: `0.0001`, `1.5e-5`) in micro-dollars, rounded half up; `None`
/// for anything else.
pub fn usd_micros(text: &str) -> Option<u64> {
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (text, 0),
    };
    if mantissa.starts_with('-') {
        return None;
    }
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty() && fraction.is_empty()
        || !(whole.chars().chain(fraction.chars())).all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let digits: String = format!("{whole}{fraction}");
    // Micro-dollars: the decimal point moves six places right.
    let point = i64::try_from(whole.len()).ok()? + i64::from(exponent) + 6;
    let point = usize::try_from(point.max(0)).ok()?;
    let (int, rest) = if point >= digits.len() {
        (format!("{digits}{}", "0".repeat(point - digits.len())), "")
    } else {
        (digits[..point].to_owned(), &digits[point..])
    };
    let int: u64 = if int.is_empty() { 0 } else { int.parse().ok()? };
    let up = rest.chars().next().is_some_and(|c| c >= '5');
    int.checked_add(u64::from(up))
}

impl Response {
    /// The step of a scale of `levels` a `score` question `key` answered, with its
    /// confidence; `None` when it gave none (the board chat's complexity).
    pub(crate) fn score(&self, key: &str, levels: usize) -> Option<(usize, f64)> {
        level_of(self.answers.get(key)?, levels)
    }

    /// What the call cost, in micro-dollars; 0 when OpenRouter named no cost.
    pub(crate) fn usd_micros(&self) -> u64 {
        self.usage
            .cost
            .as_ref()
            .and_then(|n| usd_micros(&n.to_string()))
            .unwrap_or(0)
    }
}

/// Every answer of `response` as an example keeps it, by question
/// (`label:<group>`, `priority`, `complexity`): the option, a complexity level by its name.
pub(crate) fn read_answers(file: &SortFile, response: &Response) -> BTreeMap<String, Answered> {
    let mut out = BTreeMap::new();
    let mut keep = |question: String, c: Chosen| {
        out.insert(
            question,
            Answered {
                answer: c.choice,
                confidence: round(c.confidence),
                probabilities: c.ranked.into_iter().map(|(o, p)| (o, round(p))).collect(),
            },
        );
    };
    for g in &file.labels {
        let options: Vec<String> = g.options.iter().map(|o| o.label.clone()).collect();
        if let Some(c) = response
            .answers
            .get(&group_key(&g.name))
            .and_then(|a| chosen(a, &options))
        {
            keep(examples::label_question(&g.name), c);
        }
    }
    if file.priority.is_some() {
        let options = ["urgent", "high", "normal", "low"].map(str::to_owned);
        if let Some(c) = response
            .answers
            .get(PRIORITY_KEY)
            .and_then(|a| chosen(a, &options))
        {
            keep(examples::PRIORITY.to_owned(), c);
        }
    }
    if let (Some(t), Some(answer)) = (&file.thinking, response.answers.get(COMPLEXITY_KEY)) {
        if let Some((i, confidence)) = level_of(answer, t.complexity.len()) {
            let ranked = t
                .complexity
                .iter()
                .enumerate()
                .map(|(n, l)| {
                    let p = answer.probabilities.get(&n.to_string()).copied();
                    (l.level.clone(), p.unwrap_or(0.0))
                })
                .collect();
            keep(
                examples::COMPLEXITY.to_owned(),
                Chosen {
                    choice: t.complexity[i].level.clone(),
                    confidence,
                    ranked,
                },
            );
        }
    }
    out
}

/// One label group's answer.
#[derive(Debug, Clone)]
struct Chosen {
    choice: String,
    confidence: f64,
    /// Every option with its probability, likeliest first.
    ranked: Vec<(String, f64)>,
}

fn chosen(answer: &Answer, options: &[String]) -> Option<Chosen> {
    let choice = answer.choice.clone().filter(|c| options.contains(c))?;
    let mut ranked: Vec<(String, f64)> = options
        .iter()
        .map(|o| {
            (
                o.clone(),
                answer.probabilities.get(o).copied().unwrap_or(0.0),
            )
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let confidence = answer
        .confidence
        .or_else(|| answer.probabilities.get(&choice).copied())
        .unwrap_or(0.0);
    Some(Chosen {
        choice,
        confidence,
        ranked,
    })
}

/// The complexity level a score answer names: the likeliest index.
fn level_of(answer: &Answer, levels: usize) -> Option<(usize, f64)> {
    let best = answer
        .probabilities
        .iter()
        .filter_map(|(k, p)| Some((k.parse::<usize>().ok()?, *p)))
        .filter(|(i, _)| *i < levels)
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))?;
    Some((best.0, answer.confidence.unwrap_or(best.1)))
}

fn group_key(name: &str) -> String {
    format!("label-{name}")
}

const PRIORITY_KEY: &str = "priority";
const COMPLEXITY_KEY: &str = "complexity";

// ---------------------------------------------------------------------------------------
// What is pinned

/// What a run may change on the item: everything a person did not set by hand.
#[derive(Debug, Clone, Default)]
pub(crate) struct Open {
    pub(crate) groups: Vec<String>,
    pub(crate) priority: bool,
    pub(crate) thinking: Vec<StationKind>,
}

impl Open {
    /// Only `question` (`label:<group>`, `priority`, `complexity`), as the replay asks it.
    pub(crate) fn only(question: &str) -> Open {
        match question {
            examples::PRIORITY => Open {
                priority: true,
                ..Open::default()
            },
            examples::COMPLEXITY => Open {
                thinking: vec![StationKind::Plan],
                ..Open::default()
            },
            q => Open {
                groups: q
                    .strip_prefix(examples::LABEL_PREFIX)
                    .map(str::to_owned)
                    .into_iter()
                    .collect(),
                ..Open::default()
            },
        }
    }
}

async fn open_marks(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    file: &SortFile,
) -> AppResult<Open> {
    let mut open = Open::default();
    for g in &file.labels {
        let touched: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM events WHERE item_id = $1 AND kind = 'labels' \
               AND actor_kind <> 'system' \
               AND ((data -> 'added') ?| $2 OR (data -> 'removed') ?| $2 OR data ->> 'group' = $3))",
        )
        .bind(item.id)
        .bind(g.labels())
        .bind(&g.name)
        .fetch_one(&mut *conn)
        .await?;
        if !touched {
            open.groups.push(g.name.clone());
        }
    }
    if file.priority.is_some() {
        let last: Option<String> = sqlx::query_scalar(
            "SELECT actor_kind FROM events WHERE item_id = $1 AND kind = 'priority' \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(item.id)
        .fetch_optional(&mut *conn)
        .await?;
        // Ruling 2: from the end of triage, once the reporter discussed the problem.
        let triaged: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM artifacts WHERE item_id = $1 AND station = 'triage' \
             AND verdict = 'pass')",
        )
        .bind(item.id)
        .fetch_one(&mut *conn)
        .await?;
        open.priority = triaged && last.is_none_or(|k| k == "system");
    }
    if file.thinking.is_some() {
        open.thinking = THINKING_STATIONS
            .into_iter()
            .filter(|k| org.workflow.column_of(*k).is_some())
            .filter(|k| item.thinking.0.get(k).is_none_or(|c| c.staff.is_none()))
            .collect();
    }
    Ok(open)
}

// ---------------------------------------------------------------------------------------
// Asking

/// The last `n` characters of `text`.
pub(crate) fn tail(text: &str, n: usize) -> &str {
    let count = text.chars().count();
    match text.char_indices().nth(count.saturating_sub(n)) {
        Some((at, _)) if count > n => &text[at..],
        _ => text,
    }
}

fn head(text: &str, n: usize) -> &str {
    match text.char_indices().nth(n) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// What Jev reads about the item: its text, its contract, the conversation since the last
/// sort, and its marks.
async fn state_of(conn: &mut PgConnection, item: &ItemRow) -> AppResult<Value> {
    let since: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT max(created_at) FROM artifacts WHERE item_id = $1 AND station = 'sort' \
         AND verdict = 'pass'",
    )
    .bind(item.id)
    .fetch_one(&mut *conn)
    .await?;
    let said = messages::after(conn, item.id, 0).await?;
    let conversation: String = said
        .iter()
        .filter(|m| since.is_none_or(|s| m.at > s))
        .filter(|m| !m.body.trim().is_empty())
        .map(|m| format!("{}: {}\n", m.from.as_str(), m.body.trim()))
        .collect();
    let mut state = json!({
        "title": item.title,
        "kind": item.kind,
        "body": head(&item.body, BODY_CHARS),
        "labels": item.labels,
        "priority": item.priority,
    });
    if let Some(c) = &item.contract {
        state["contract"] = serde_json::to_value(&c.0).unwrap_or(Value::Null);
    }
    if !conversation.is_empty() {
        state["conversation"] = json!(tail(&conversation, CONVERSATION_CHARS));
    }
    Ok(state)
}

pub(crate) fn questions(file: &SortFile, open: &Open) -> serde_json::Map<String, Value> {
    let mut q = serde_json::Map::new();
    for g in file.labels.iter().filter(|g| open.groups.contains(&g.name)) {
        let criteria: serde_json::Map<String, Value> = g
            .options
            .iter()
            .map(|o| (o.label.clone(), json!(o.criteria)))
            .collect();
        q.insert(
            group_key(&g.name),
            json!({ "type": "choice", "instructions": g.instructions, "criteria": criteria }),
        );
    }
    if let Some(p) = file.priority.as_ref().filter(|_| open.priority) {
        let criteria: serde_json::Map<String, Value> = p
            .criteria
            .iter()
            .map(|(k, v)| (k.as_str().to_owned(), json!(v)))
            .collect();
        q.insert(
            PRIORITY_KEY.to_owned(),
            json!({ "type": "choice", "instructions": p.instructions, "criteria": criteria }),
        );
    }
    if let Some(t) = file.thinking.as_ref().filter(|_| !open.thinking.is_empty()) {
        let criteria: Vec<&str> = t.complexity.iter().map(|l| l.criteria.as_str()).collect();
        q.insert(
            COMPLEXITY_KEY.to_owned(),
            json!({ "type": "score", "instructions": t.instructions, "criteria": criteria }),
        );
    }
    q
}

/// Ask Jev with `file`'s model, within its timeout. The error is the cause as the artifact
/// names it, never the key.
pub(crate) async fn ask(
    state: &AppState,
    key: &str,
    file: &SortFile,
    item_state: &Value,
    questions: &serde_json::Map<String, Value>,
) -> Result<Response, String> {
    ask_within(
        state,
        key,
        &file.model,
        item_state,
        questions,
        file.timeout(),
    )
    .await
}

/// Ask Jev `model`, waiting at most `timeout` for the whole answer, its start and its body.
pub(crate) async fn ask_within(
    state: &AppState,
    key: &str,
    model: &str,
    item_state: &Value,
    questions: &serde_json::Map<String, Value>,
    timeout: Duration,
) -> Result<Response, String> {
    let deadline = tokio::time::Instant::now() + timeout;
    let late = || format!("OpenRouter did not answer within {} s", timeout.as_secs());
    // The request's own timeout replaces the board client's 20 s, which a longer file would
    // otherwise never reach.
    let call = state
        .http
        .post(&state.config.openrouter_api)
        .bearer_auth(key)
        .timeout(timeout)
        .json(&json!({ "model": model, "state": item_state, "questions": questions }))
        .send();
    let response = tokio::time::timeout_at(deadline, call)
        .await
        .map_err(|_| late())?
        .map_err(|e| {
            if e.is_timeout() {
                late()
            } else {
                format!("OpenRouter could not be reached: {}", e.without_url())
            }
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("OpenRouter answered {status}"));
    }
    let body = tokio::time::timeout_at(deadline, response.bytes())
        .await
        .map_err(|_| late())?
        .map_err(|e| format!("OpenRouter's answer broke off: {}", e.without_url()))?;
    serde_json::from_slice(&body).map_err(|e| format!("OpenRouter's answer is not one: {e}"))
}

// ---------------------------------------------------------------------------------------
// Running

/// Sort `item_id` now: ask, then record and apply in one transaction. The artifact's id, or
/// `None` when nothing is asked (no sort file, an epic or a part, every mark pinned).
pub async fn run(state: &AppState, item_id: Uuid) -> AppResult<Option<Uuid>> {
    let mut conn = state.db.acquire().await?;
    let item = db::item_by_id(&mut conn, item_id, false).await?;
    if item.is_epic() || item.is_part() {
        return Ok(None);
    }
    let org = db::org_by_id(&mut conn, item.org_id).await?;
    let Some((version, file)) = file(&mut conn, org.id).await? else {
        return Ok(None);
    };
    let open = open_marks(&mut conn, &org, &item, &file).await?;
    let questions = questions(&file, &open);
    if questions.is_empty() {
        return Ok(None);
    }
    let item_state = state_of(&mut conn, &item).await?;
    drop(conn);
    let started = Utc::now();
    let asked = match vault::board_value(state, org.id, KEY_NAME).await {
        None => Err(format!(
            "the board holds no {KEY_NAME}: set it as an org secret or on the board's host"
        )),
        Some(key) => ask(state, &key, &file, &item_state, &questions).await,
    };
    let finished = Utc::now();
    let mut tx = state.db.begin().await?;
    let item = db::item_by_id(&mut tx, item_id, true).await?;
    let run = Run {
        org: &org,
        version,
        file: &file,
        item_state: &item_state,
        files: &state.files,
        started,
        finished,
    };
    let id = match asked {
        Ok(response) => run.apply(&mut tx, &item, &response).await?,
        Err(cause) => {
            tracing::warn!(item = %item.key, %cause, "a sort failed");
            run.failed(&mut tx, &item, &cause).await?
        }
    };
    tx.commit().await?;
    Ok(Some(id))
}

/// Sort `item_id` in the background: a filing never waits for it.
pub fn spawn(state: &AppState, item_id: Uuid) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = run(&state, item_id).await {
            tracing::warn!(%item_id, error = %e.message, "a sort failed");
        }
    });
}

/// How long a job of `station` on `item` waits for the item's sort before it is leased, in
/// seconds; `None` when it does not wait.
pub async fn holds(
    conn: &mut PgConnection,
    org: &OrgRow,
    item: &ItemRow,
    station: StationKind,
) -> AppResult<Option<u64>> {
    if !THINKING_STATIONS.contains(&station) || item.is_part() || item.is_epic() {
        return Ok(None);
    }
    Ok(file(conn, org.id)
        .await?
        .map(|(_, file)| file.hold_seconds()))
}

/// Sort the items whose plan, spec, build or review job waits, then let each job go with the
/// model and effort its item has now. How many jobs went.
pub async fn run_pending(state: &AppState) -> anyhow::Result<usize> {
    let taken: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "UPDATE jobs SET sort_claimed_at = now() WHERE id IN ( \
           SELECT id FROM jobs WHERE status = 'queued' AND sort_hold_until IS NOT NULL \
             AND (sort_claimed_at IS NULL OR sort_claimed_at < now() - make_interval(secs => $1)) \
           ORDER BY created_at LIMIT 8 FOR UPDATE SKIP LOCKED) \
         RETURNING id, item_id",
    )
    .bind(RECLAIM_SECONDS as f64)
    .fetch_all(&state.db)
    .await?;
    let mut sorted = BTreeSet::new();
    for (job_id, item_id) in &taken {
        if sorted.insert(*item_id) {
            if let Err(e) = run(state, *item_id).await {
                tracing::warn!(%item_id, error = %e.message, "a sort failed");
            }
        }
        release(state, *job_id)
            .await
            .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
    }
    Ok(taken.len())
}

/// The job may be leased: it runs with what its item chose now.
async fn release(state: &AppState, job_id: Uuid) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    let row: Option<(Uuid, Uuid, String, Json<Job>)> = sqlx::query_as(
        "SELECT org_id, item_id, status, payload FROM jobs WHERE id = $1 FOR UPDATE",
    )
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((org_id, item_id, status, Json(mut job))) = row else {
        return Ok(());
    };
    if status == "queued" {
        let org = db::org_by_id(&mut tx, org_id).await?;
        let item = db::item_by_id(&mut tx, item_id, false).await?;
        let step = org
            .workflow
            .stations_in(job.column)
            .get(job.step as usize)
            .filter(|s| s.station == job.station.kind)
            .cloned();
        if let Some(step) = step {
            let chosen = thinking::chosen_for(&mut tx, &item, step.station).await?;
            let r = thinking::resolve(chosen.as_ref(), &step);
            job.station.model = r.thinking.model;
            job.station.effort = r.thinking.effort;
            job.station.chosen_by = Some(r.chosen_by);
            job.station.capped = r.capped;
        }
    }
    sqlx::query(
        "UPDATE jobs SET payload = $2, sort_hold_until = NULL, sort_claimed_at = NULL WHERE id = $1",
    )
    .bind(job_id)
    .bind(Json(&job))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// One run's settings.
struct Run<'a> {
    org: &'a OrgRow,
    version: i32,
    file: &'a SortFile,
    /// What Jev was given.
    item_state: &'a Value,
    files: &'a FileStore,
    started: DateTime<Utc>,
    finished: DateTime<Utc>,
}

/// What a run sets, decided before anything is written.
#[derive(Debug, Default)]
struct Plan {
    rows: Vec<String>,
    applied: Vec<String>,
    labels: Vec<LabelChange>,
    unsure: Vec<Decision>,
    priority: Option<(Priority, f64)>,
    thinking: Vec<(StationKind, Thinking, String, f64)>,
    summary: Vec<String>,
}

#[derive(Debug)]
struct LabelChange {
    group: String,
    add: Vec<String>,
    remove: Vec<String>,
    confidence: f64,
}

fn percent(p: f64) -> String {
    format!("{:.0}%", p * 100.0)
}

fn ranked_text(ranked: &[(String, f64)]) -> String {
    ranked
        .iter()
        .filter(|(_, p)| *p > 0.0)
        .map(|(o, p)| format!("{o} {p:.2}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Run<'_> {
    fn plan(&self, item: &ItemRow, open: &Open, response: &Response) -> Plan {
        let mut plan = Plan::default();
        for g in &self.file.labels {
            let Some(answer) = response.answers.get(&group_key(&g.name)) else {
                continue;
            };
            let options: Vec<String> = g.options.iter().map(|o| o.label.clone()).collect();
            let Some(c) = chosen(answer, &options) else {
                plan.rows.push(format!("| {} | no answer | | |", g.name));
                continue;
            };
            plan.rows.push(format!(
                "| {} | {} | {:.2} | {} |",
                g.name,
                c.choice,
                c.confidence,
                ranked_text(&c.ranked)
            ));
            if !open.groups.contains(&g.name) {
                plan.applied
                    .push(format!("{}: set by a person since; left as it is", g.name));
                continue;
            }
            let threshold = g.threshold.unwrap_or(self.file.threshold);
            if c.confidence >= threshold {
                let current: Vec<String> = item
                    .labels
                    .iter()
                    .filter(|l| g.labels().contains(l))
                    .cloned()
                    .collect();
                let add: Vec<String> = (c.choice != NONE && !current.contains(&c.choice))
                    .then(|| c.choice.clone())
                    .into_iter()
                    .collect();
                let remove: Vec<String> = current.into_iter().filter(|l| *l != c.choice).collect();
                plan.summary.push(format!("{} {}", g.name, c.choice));
                if add.is_empty() && remove.is_empty() {
                    plan.applied
                        .push(format!("{}: {} already", g.name, c.choice));
                } else {
                    plan.applied.push(format!(
                        "{}: {}{}",
                        g.name,
                        add.iter().map(|l| format!("+{l} ")).collect::<String>(),
                        remove.iter().map(|l| format!("-{l} ")).collect::<String>()
                    ));
                    plan.labels.push(LabelChange {
                        group: g.name.clone(),
                        add,
                        remove,
                        confidence: c.confidence,
                    });
                }
            } else {
                plan.applied.push(format!(
                    "{}: unsure ({} below {threshold:.2}); asked staff",
                    g.name,
                    percent(c.confidence)
                ));
                plan.summary.push(format!("{} unsure", g.name));
                plan.unsure.push(Decision {
                    id: g.name.clone(),
                    question: format!("Which {} label fits {}?", g.name, item.key),
                    why: Some(format!(
                        "The sort was {} sure of {}, below its threshold of {}.",
                        percent(c.confidence),
                        c.choice,
                        percent(threshold)
                    )),
                    options: c
                        .ranked
                        .iter()
                        .take(2)
                        .enumerate()
                        .map(|(i, (label, p))| DecisionOption {
                            label: label.clone(),
                            effect: Some(format!("{} likely", percent(*p))),
                            recommended: i == 0,
                        })
                        .collect(),
                    other: true,
                    answered: None,
                });
            }
        }
        if let Some(answer) = response.answers.get(PRIORITY_KEY) {
            let options = ["urgent", "high", "normal", "low"].map(str::to_owned);
            match chosen(answer, &options) {
                Some(c) => {
                    plan.rows.push(format!(
                        "| priority | {} | {:.2} | {} |",
                        c.choice,
                        c.confidence,
                        ranked_text(&c.ranked)
                    ));
                    if let Some(p) = Priority::parse(&c.choice).filter(|_| open.priority) {
                        plan.summary.push(format!("priority {}", p.as_str()));
                        if p.as_str() == item.priority {
                            plan.applied
                                .push(format!("priority: {} already", p.as_str()));
                        } else {
                            plan.applied.push(format!(
                                "priority: {} → {}",
                                item.priority,
                                p.as_str()
                            ));
                            plan.priority = Some((p, c.confidence));
                        }
                    } else {
                        plan.applied
                            .push("priority: set by a person since; left as it is".to_owned());
                    }
                }
                None => plan.rows.push("| priority | no answer | | |".to_owned()),
            }
        }
        if let (Some(t), Some(answer)) = (&self.file.thinking, response.answers.get(COMPLEXITY_KEY))
        {
            match level_of(answer, t.complexity.len()) {
                Some((i, confidence)) => {
                    let level = &t.complexity[i];
                    let probabilities: Vec<(String, f64)> = t
                        .complexity
                        .iter()
                        .enumerate()
                        .map(|(n, l)| {
                            let p = answer.probabilities.get(&n.to_string()).copied();
                            (l.level.clone(), p.unwrap_or(0.0))
                        })
                        .collect();
                    plan.rows.push(format!(
                        "| complexity | {} | {confidence:.2} | {} |",
                        level.level,
                        ranked_text(&probabilities)
                    ));
                    plan.summary.push(format!("complexity {}", level.level));
                    for station in &open.thinking {
                        if let Some(think) = level.stations.get(station) {
                            plan.thinking.push((
                                *station,
                                think.clone(),
                                level.level.clone(),
                                confidence,
                            ));
                        }
                    }
                }
                None => plan.rows.push("| complexity | no answer | | |".to_owned()),
            }
        }
        plan
    }

    /// Record a run that answered, and apply what it is sure of.
    async fn apply(
        &self,
        conn: &mut PgConnection,
        item: &ItemRow,
        response: &Response,
    ) -> AppResult<Uuid> {
        // Staff may have set a mark while Jev answered: what is pinned now wins.
        let open = open_marks(conn, self.org, item, self.file).await?;
        let plan = self.plan(item, &open, response);
        let mut thinking_lines = Vec::new();
        for (station, think, level, confidence) in &plan.thinking {
            if thinking::set_by_sort(conn, item, *station, think).await? {
                thinking_lines.push(format!(
                    "{station}: {} {} ({level})",
                    think.model.as_deref().unwrap_or("default"),
                    think.effort.map_or("default", |e| e.as_str())
                ));
                engine::system_event(
                    conn,
                    item.id,
                    "thinking",
                    json!({
                        "station": station, "model": think.model, "effort": think.effort,
                        "by": "sort", "complexity": level, "confidence": round(*confidence),
                    }),
                )
                .await?;
            }
        }
        let mut body = String::from(
            "## Answers\n\n| Question | Answer | Confidence | Probabilities |\n|---|---|---|---|\n",
        );
        for r in &plan.rows {
            body.push_str(r);
            body.push('\n');
        }
        body.push_str("\n## Applied\n\n");
        let mut applied = plan.applied.clone();
        applied.extend(thinking_lines);
        if applied.is_empty() {
            applied.push("nothing changed".to_owned());
        }
        for a in &applied {
            body.push_str(&format!("- {a}\n"));
        }
        let summary = if plan.summary.is_empty() {
            "Sorted: nothing answered.".to_owned()
        } else {
            format!("Sorted: {}.", plan.summary.join(", "))
        };
        let usage = &response.usage;
        let cost = Cost {
            tokens_in: usage.input_tokens,
            tokens_out: usage.output_tokens,
            usd_micros: response.usd_micros(),
        };
        // what Jev was given and answered, so a later correction becomes an example.
        let sent = Sent {
            sort_version: self.version,
            model: self.file.model.clone(),
            state: self.item_state.clone(),
            answers: read_answers(self.file, response),
        };
        let id = self
            .record(
                conn,
                item,
                Verdict::Pass,
                &summary,
                &body,
                cost,
                plan.unsure,
                Some(&sent),
            )
            .await?;
        for change in &plan.labels {
            let fresh = db::item_by_id(conn, item.id, false).await?;
            if let Some(mut data) =
                marks::apply_labels(conn, &fresh, &change.add, &change.remove).await?
            {
                data["by"] = json!("sort");
                data["group"] = json!(change.group);
                data["confidence"] = json!(round(change.confidence));
                engine::system_event(conn, item.id, "labels", data).await?;
            }
        }
        if let Some((to, confidence)) = plan.priority {
            let fresh = db::item_by_id(conn, item.id, false).await?;
            if let Some(mut data) = marks::apply_priority(conn, &fresh, to).await? {
                data["by"] = json!("sort");
                data["confidence"] = json!(round(confidence));
                engine::system_event(conn, item.id, "priority", data).await?;
            }
        }
        Ok(id)
    }

    /// Record a run that broke: nothing changes, the item moves on.
    async fn failed(
        &self,
        conn: &mut PgConnection,
        item: &ItemRow,
        cause: &str,
    ) -> AppResult<Uuid> {
        let summary = format!("The sort did not run: {}", head(cause, 300));
        let body = format!("## Error\n\n{cause}\n");
        let cost = Cost {
            tokens_in: 0,
            tokens_out: 0,
            usd_micros: 0,
        };
        self.record(
            conn,
            item,
            Verdict::Error,
            &summary,
            &body,
            cost,
            Vec::new(),
            None,
        )
        .await
    }

    /// The run's job, already done, and its one artifact, with its decisions and, when Jev
    /// answered, the file `state.json` of what it was given and answered.
    #[allow(clippy::too_many_arguments)]
    async fn record(
        &self,
        conn: &mut PgConnection,
        item: &ItemRow,
        verdict: Verdict,
        summary: &str,
        body: &str,
        cost: Cost,
        unsure: Vec<Decision>,
        sent: Option<&Sent>,
    ) -> AppResult<Uuid> {
        let column: State = item.column()?;
        let state_file = match sent {
            Some(sent) => {
                let bytes = serde_json::to_vec_pretty(sent).map_err(AppError::internal)?;
                let sha256 = self.files.put(&bytes).await.map_err(AppError::internal)?;
                Some(FileRef {
                    name: examples::STATE_FILE.to_owned(),
                    media_type: "application/json".to_owned(),
                    sha256,
                    bytes: bytes.len() as u64,
                })
            }
            None => None,
        };
        let snapshot = engine::snapshot(conn, item).await?;
        let version = format!("sort-{}", self.version);
        let job = Job {
            schema: JobSchema::V3,
            id: Uuid::new_v4(),
            item: snapshot,
            column,
            step: 0,
            station: StationSpec {
                kind: StationKind::Sort,
                name: StationKind::Sort.as_str().to_owned(),
                version: version.clone(),
                instructions: stations::builtin(StationKind::Sort).to_owned(),
                model: Some(self.file.model.clone()),
                effort: None,
                chosen_by: None,
                capped: false,
            },
            readable_artifacts: Vec::new(),
            approved: BTreeMap::new(),
            feedback: None,
            conversation: None,
            related: Vec::new(),
            context: None,
            feature_map: None,
            features: None,
            doctor: None,
            decisions: Vec::new(),
            epic: None,
            follows_up: None,
            auto_fix: None,
            last_review: None,
            agent_resolves_conflicts: false,
            fix_without_spec: false,
            continues: None,
            scopes: BTreeSet::from([Scope::ReadItem, Scope::WriteArtifact]),
            budget: Budget {
                tokens: 100_000,
                seconds: self.file.timeout().as_secs(),
                usd_micros: 10_000,
            },
            runner_labels: BTreeSet::new(),
            issued_at: self.started,
            deadline: self.started
                + chrono::Duration::seconds(
                    i64::try_from(self.file.timeout().as_secs()).unwrap_or(i64::MAX / 4) + 1,
                ),
        };
        let mut summary = summary.to_owned();
        if summary.chars().count() > SUMMARY_MAX_CHARS {
            summary = head(&summary, SUMMARY_MAX_CHARS - 1).to_owned() + "…";
        }
        let artifact = Artifact {
            schema: ArtifactSchema::V3,
            id: Uuid::new_v4(),
            job: job.id,
            item: job.item.key.clone(),
            column,
            step: 0,
            station: StationRef {
                kind: StationKind::Sort,
                name: job.station.name.clone(),
                version,
            },
            runner: RunnerRef {
                kind: RunnerKind::Board,
                id: "board".to_owned(),
                run_url: None,
                fresh: false,
            },
            model: Some(ModelRef {
                name: self.file.model.clone(),
                settings: BTreeMap::new(),
            }),
            started_at: self.started,
            finished_at: self.finished.max(self.started),
            verdict,
            summary,
            body: body.to_owned(),
            files: state_file.iter().cloned().collect(),
            links: Vec::new(),
            parts: Vec::new(),
            next: None,
            decisions: unsure,
            findings: Vec::new(),
            previous_findings: Vec::new(),
            duplicate_of: None,
            waits_for: Vec::new(),
            features: Vec::new(),
            cause: None,
            pull_requests: Vec::new(),
            inputs: Inputs {
                item_digest: job.item.digest(),
                artifacts: Vec::new(),
            },
            cost,
        };
        let problems: Vec<String> = job
            .validate()
            .err()
            .unwrap_or_default()
            .iter()
            .map(ToString::to_string)
            .chain(
                artifact
                    .validate()
                    .err()
                    .unwrap_or_default()
                    .iter()
                    .map(ToString::to_string),
            )
            .collect();
        if !problems.is_empty() {
            return Err(AppError::internal(format!(
                "built a malformed sort: {problems:?}"
            )));
        }
        sqlx::query(
            "INSERT INTO jobs (id, org_id, item_id, station, step_index, column_state, payload, \
             status, created_at, finished_at) \
             VALUES ($1, $2, $3, 'sort', 0, $4, $5, 'done', $6, $7)",
        )
        .bind(job.id)
        .bind(self.org.id)
        .bind(item.id)
        .bind(column.as_str())
        .bind(Json(&job))
        .bind(self.started)
        .bind(artifact.finished_at)
        .execute(&mut *conn)
        .await?;
        if let Some(f) = &state_file {
            sqlx::query(
                "INSERT INTO job_files (job_id, name, media_type, sha256, bytes) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(job.id)
            .bind(&f.name)
            .bind(&f.media_type)
            .bind(f.sha256.as_str())
            .bind(i64::try_from(f.bytes).unwrap_or(i64::MAX))
            .execute(&mut *conn)
            .await?;
        }
        sqlx::query(
            "INSERT INTO artifacts (id, job_id, item_id, org_id, station, verdict, payload, \
             cost_usd_micros, tokens, sort_state) VALUES ($1, $2, $3, $4, 'sort', $5, $6, $7, $8, $9)",
        )
        .bind(artifact.id)
        .bind(job.id)
        .bind(item.id)
        .bind(self.org.id)
        .bind(verdict.as_str())
        .bind(Json(&artifact))
        .bind(i64::try_from(cost.usd_micros).unwrap_or(i64::MAX))
        .bind(i64::try_from(cost.tokens_in.saturating_add(cost.tokens_out)).unwrap_or(i64::MAX))
        .bind(sent.map(Json))
        .execute(&mut *conn)
        .await?;
        engine::system_event(
            conn,
            item.id,
            "artifact",
            json!({
                "artifact_id": artifact.id, "station": StationKind::Sort,
                "verdict": verdict, "summary": artifact.summary,
                "cost_usd_micros": cost.usd_micros, "flags": [],
            }),
        )
        .await?;
        // A new sort makes the last one's open decisions moot; an error asks none
        // and keeps them.
        if verdict == Verdict::Pass {
            decisions::drop_open(conn, item.id, StationKind::Sort).await?;
            decisions::record(conn, item.id, &artifact, None).await?;
        }
        Ok(artifact.id)
    }
}

/// A confidence as events keep it: three decimals.
pub(crate) fn round(p: f64) -> f64 {
    (p * 1000.0).round() / 1000.0
}

// ---------------------------------------------------------------------------------------
// Answering its decision

/// How long the org's sort file lets a label decision wait before the board settles it; `None`
/// when it has no sort file or settles none.
pub async fn settle_after_for(
    conn: &mut PgConnection,
    org_id: Uuid,
) -> AppResult<Option<chrono::Duration>> {
    Ok(file(conn, org_id)
        .await?
        .and_then(|(_, f)| f.settle_after()))
}

/// What setting `label` as the item's one label of `group` adds and removes (`none`: no label),
/// applied; `None` when it changes nothing.
async fn set_group(
    conn: &mut PgConnection,
    item: &ItemRow,
    group: &str,
    label: &str,
    offered: &[String],
) -> AppResult<Option<Value>> {
    let file = file(conn, item.org_id).await?.map(|(_, f)| f);
    let mut members: Vec<String> = offered.iter().filter(|l| *l != NONE).cloned().collect();
    if let Some(g) = file.as_ref().and_then(|f| f.group(group)) {
        members.extend(g.labels());
    }
    let add: Vec<String> = if label == NONE {
        Vec::new()
    } else {
        vec![label.to_owned()]
    };
    let remove: Vec<String> = item
        .labels
        .iter()
        .filter(|l| members.contains(l) && l.as_str() != label)
        .cloned()
        .collect();
    marks::apply_labels(conn, item, &add, &remove).await
}

/// The board settled the sort's decision `group` with `label`: the label is the
/// board's, as the sort's own are, so a later sort or staff may change it; no example is kept.
pub async fn settled(
    conn: &mut PgConnection,
    item: &ItemRow,
    group: &str,
    label: &str,
    offered: &[String],
) -> AppResult<()> {
    if let Some(mut data) = set_group(conn, item, group, label, offered).await? {
        data["group"] = json!(group);
        data["by"] = json!("settled");
        engine::system_event(conn, item.id, "labels", data).await?;
    }
    Ok(())
}

/// Staff answered the sort's decision `group` with `label`: set it as theirs, which pins the
/// group, and remove the group's other labels. `none` sets no label.
pub async fn answered(
    conn: &mut PgConnection,
    item: &ItemRow,
    group: &str,
    label: &str,
    offered: &[String],
    artifact_id: Uuid,
    actor: engine::Actor,
) -> AppResult<()> {
    let file = file(conn, item.org_id).await?.map(|(_, f)| f);
    let mut members: Vec<String> = offered.iter().filter(|l| *l != NONE).cloned().collect();
    if let Some(g) = file.as_ref().and_then(|f| f.group(group)) {
        members.extend(g.labels());
    }
    let add: Vec<String> = if label == NONE {
        Vec::new()
    } else {
        vec![label.to_owned()]
    };
    let remove: Vec<String> = item
        .labels
        .iter()
        .filter(|l| members.contains(l) && l.as_str() != label)
        .cloned()
        .collect();
    let mut data = marks::apply_labels(conn, item, &add, &remove)
        .await?
        .unwrap_or_else(|| json!({ "added": [], "removed": [] }));
    data["group"] = json!(group);
    engine::event(conn, item.id, "labels", actor, data).await?;
    // The answer is what the sort should have been sure of.
    examples::record(
        conn,
        item,
        &examples::label_question(group),
        examples::Source::Answered,
        json!(label),
        Some(artifact_id),
    )
    .await?;
    Ok(())
}

/// The label an answer to a sort decision sets: the option as offered, or a person's own text
/// once it is a valid label.
pub fn answer_label(text: &str) -> AppResult<String> {
    let t = text.trim().to_lowercase();
    if t == NONE {
        return Ok(t);
    }
    marks::normalize_labels(&[t])
        .map_err(|p| AppError::invalid("the answer is not a label", p))
        .map(|mut l| l.remove(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ac() -> SortFile {
        serde_json::from_str(include_str!("../../../../docs/examples/sort-example.json")).unwrap()
    }

    #[test]
    fn the_ac_example_is_valid() {
        let f = ac();
        assert_eq!(f.validate(), Ok(()));
        assert_eq!(f.model, DEFAULT_MODEL);
        assert_eq!(f.labels.len(), 2);
        // Without timeouts of its own, the board's defaults.
        assert_eq!(f.timeout(), Duration::from_secs(20));
        assert_eq!(f.hold_seconds(), 30);
        assert_eq!(f.tuner_timeout(), Duration::from_secs(180));
        let own: SortFile = serde_json::from_value(json!({
            "priority": f.priority, "timeout_seconds": 5, "tuner_timeout_seconds": 60
        }))
        .unwrap();
        assert_eq!(own.validate(), Ok(()));
        assert_eq!(
            (own.timeout(), own.hold_seconds(), own.tuner_timeout()),
            (Duration::from_secs(5), 15, Duration::from_secs(60))
        );
    }

    #[test]
    fn every_problem_of_a_file_is_named() {
        let f: SortFile = serde_json::from_value(json!({
            "model": " ",
            "threshold": 1.5,
            "timeout_seconds": 0,
            "tuner_timeout_seconds": 601,
            "labels": [
                { "name": "Type", "instructions": "", "options": [
                    { "label": "error", "criteria": "x" },
                    { "label": "error", "criteria": "" }
                ] },
                { "name": "module", "instructions": "m", "threshold": 0.0, "options": [
                    { "label": "error", "criteria": "x" },
                    { "label": "two words", "criteria": "y" }
                ] }
            ],
            "priority": { "instructions": "p", "criteria": { "urgent": "u", "high": " " } },
            "thinking": { "instructions": "t", "complexity": [
                { "level": "simple", "criteria": "c", "stations": { "check": { "model": "sonnet" } } }
            ] }
        }))
        .unwrap();
        assert_eq!(
            f.validate(),
            Err(vec![
                "model is blank".to_owned(),
                "threshold 1.5 is not above 0 and at most 1".to_owned(),
                "timeout_seconds 0 is not between 1 and 60".to_owned(),
                "tuner_timeout_seconds 601 is not between 10 and 600".to_owned(),
                "labels[0]: name \"Type\" is not kebab-case".to_owned(),
                "labels[0]: instructions are blank".to_owned(),
                "labels[0]: \"error\" is listed twice".to_owned(),
                "labels[0]: \"error\": criteria are blank".to_owned(),
                "labels[1]: threshold is not above 0 and at most 1".to_owned(),
                "labels[1]: \"error\" is already an earlier group's".to_owned(),
                "labels[1]: \"two words\": a label is letters, digits, '-', '_', ':' and '.'"
                    .to_owned(),
                "priority: criteria for high are blank".to_owned(),
                "priority: criteria for normal are missing".to_owned(),
                "priority: criteria for low are missing".to_owned(),
                "thinking: 1 complexity levels; between 2 and 24".to_owned(),
                "thinking.complexity[0]: check: the sort sets plan, spec, build and review only"
                    .to_owned(),
            ])
        );
        let empty: SortFile = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            empty.validate(),
            Err(vec![
                "the file asks nothing: give labels, priority or thinking".to_owned()
            ])
        );
        assert!(serde_json::from_value::<SortFile>(json!({ "labelz": [] })).is_err());
    }

    #[test]
    fn a_cost_is_read_as_text_into_micro_dollars() {
        assert_eq!(usd_micros("0.0001"), Some(100));
        assert_eq!(usd_micros("0.00000149"), Some(1));
        assert_eq!(usd_micros("0.0000014"), Some(1));
        assert_eq!(usd_micros("0.0000004"), Some(0));
        assert_eq!(usd_micros("1.5e-5"), Some(15));
        assert_eq!(usd_micros("2"), Some(2_000_000));
        assert_eq!(usd_micros("1E2"), Some(100_000_000));
        assert_eq!(usd_micros("-1"), None);
        assert_eq!(usd_micros("x"), None);
        assert_eq!(usd_micros(""), None);
    }

    #[test]
    fn an_answer_ranks_its_options_and_a_score_names_its_likeliest_level() {
        let a: Answer = serde_json::from_value(json!({
            "type": "choice", "choice": "mod-billing", "confidence": 0.7,
            "probabilities": { "mod-billing": 0.6, "mod-payments": 0.3, "none": 0.1 }
        }))
        .unwrap();
        let options = ["mod-payments", "mod-billing", "none"].map(str::to_owned);
        let c = chosen(&a, &options).unwrap();
        assert_eq!(c.choice, "mod-billing");
        assert_eq!(c.confidence, 0.7);
        assert_eq!(
            c.ranked.iter().map(|(l, _)| l.as_str()).collect::<Vec<_>>(),
            ["mod-billing", "mod-payments", "none"]
        );
        // A choice outside the options is no answer.
        assert!(chosen(&a, &options[..1]).is_none());
        let s: Answer = serde_json::from_value(json!({
            "type": "score", "score": 1.2, "confidence": 0.8,
            "probabilities": { "0": 0.1, "1": 0.7, "2": 0.2, "9": 0.9 }
        }))
        .unwrap();
        assert_eq!(level_of(&s, 3), Some((1, 0.8)));
    }

    #[test]
    fn text_is_cut_by_characters() {
        assert_eq!(head("héllo", 2), "hé");
        assert_eq!(tail("héllo", 3), "llo");
        assert_eq!(tail("hé", 5), "hé");
    }
}
