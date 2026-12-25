//! Features: what a product says it does, defined in its own repository, and what
//! the verify station proves.
//!
//! - The file format `feature/v1`: `.thrum/features/<slug>.md`, one feature per file, beside
//!   the index `.thrum/features/README.md`. [`parse_feature`] reads one strictly and lists every
//!   problem at once, each with its line; [`read_features`] reads a whole directory, the index
//!   included, as the board, the review and `thrumctl` do. The frontmatter's schema is
//!   [`FeatureFrontmatter`] (`schemas/feature.v1.json`).
//! - [`results`]: what a verify run proved of each sub-feature (`feature-results/v1`), and the
//!   rule its verdict follows.
//! - [`JobFeatures`] (`job/v3` `features`): the features a job carries, in full and as a line,
//!   within [`FEATURES_MAX_CHARS`]; [`FeatureChange`] (`artifact/v3` `features`): what a spec
//!   says its change does to them.
//!
//! Labels and handles only, never real data: a feature names a screen's controls, not what a
//! person typed into them.

pub mod results;

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::feature_map::is_slug;

/// Where a repository keeps its features, from its root.
pub const FEATURES_DIR: &str = ".thrum/features";
/// The index of a repository's features, in [`FEATURES_DIR`].
pub const FEATURES_INDEX: &str = "README.md";
/// The most characters of a job's features: the files in full, the lines and the indexes.
pub const FEATURES_MAX_CHARS: usize = 12_000;
/// The most characters of one feature file, or of an index.
pub const FEATURE_FILE_MAX_CHARS: usize = 20_000;
/// The most features one repository defines.
pub const MAX_FEATURES: usize = 200;
/// The most sub-features of one feature.
pub const MAX_SUB_FEATURES: usize = 40;
/// The most screens one feature names.
pub const MAX_SCREENS: usize = 40;
pub const TITLE_MAX: usize = 120;
pub const AREA_MAX: usize = 60;
/// The most features one spec names.
pub const MAX_FEATURE_CHANGES: usize = 40;

/// The five sections of a feature file, in their order.
pub const SECTIONS: [&str; 5] = [
    "Sub-features",
    "How to get to it (user POV)",
    "Driving it",
    "Proof",
    "Gotchas",
];

/// A feature file's frontmatter (`schemas/feature.v1.json`): YAML, these keys only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "feature/v1 frontmatter")]
pub struct FeatureFrontmatter {
    /// The feature's slug, `[a-z0-9][a-z0-9-]{0,63}`: the file's name without `.md`.
    #[schemars(regex(pattern = r"^[a-z0-9][a-z0-9-]{0,63}$"))]
    pub id: String,
    /// What a person calls it (at most 120 characters); the file's H1 says the same.
    #[schemars(length(min = 1, max = 120))]
    pub title: String,
    /// The part of the app it belongs to (at most 60 characters).
    #[schemars(length(min = 1, max = 60))]
    pub area: String,
    /// The feature map's entries it uses, by their slugs. A slug the map does not
    /// have is a warning, not a problem.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 40))]
    pub screens: Vec<String>,
}

/// One unit of a feature that verify reports on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubFeature {
    pub id: String,
    /// What it does, in one line.
    pub text: String,
}

/// One step of driving a feature: `**Name.** action. Handle: … Expect: …`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DriveStep {
    pub name: String,
    pub action: String,
    /// The stable handle it uses: a route, a role and name, a label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// What a person sees when it worked.
    pub expect: String,
}

/// A feature file, parsed: every section as data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub id: String,
    pub title: String,
    pub area: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<String>,
    /// The user-visible behaviour, from the user's point of view: the paragraph under the H1.
    pub summary: String,
    pub sub_features: Vec<SubFeature>,
    /// How a user gets to it: each entry point verify drives it through.
    pub entry_points: Vec<String>,
    pub preconditions: Vec<String>,
    pub steps: Vec<DriveStep>,
    pub proof: Vec<String>,
    /// Its proof's `Side effects:` say it changes data, so the proof has a second view.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_data: bool,
    pub gotchas: Vec<String>,
}

impl Feature {
    /// Its sub-features' IDs, in order.
    pub fn sub_feature_ids(&self) -> Vec<String> {
        self.sub_features.iter().map(|s| s.id.clone()).collect()
    }
}

/// What is wrong with a feature file or an index: the line (from 1; 0 for the file as a whole)
/// and what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureProblem {
    pub line: usize,
    pub message: String,
}

impl FeatureProblem {
    fn at(line: usize, message: impl Into<String>) -> FeatureProblem {
        FeatureProblem {
            line,
            message: message.into(),
        }
    }

    /// `path:line: message`, or `path: message` for the file as a whole.
    pub fn in_file(&self, path: &str) -> String {
        if self.line == 0 {
            format!("{path}: {}", self.message)
        } else {
            format!("{path}:{}: {}", self.line, self.message)
        }
    }
}

impl std::fmt::Display for FeatureProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 {
            f.write_str(&self.message)
        } else {
            write!(f, "line {}: {}", self.line, self.message)
        }
    }
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

// ---------------------------------------------------------------------------------------
// The frontmatter: a strict subset of YAML

#[derive(Debug, Clone, PartialEq, Eq)]
enum Yaml {
    Text(String),
    List(Vec<String>),
}

/// The text of a value up to an unquoted ` #` comment.
fn without_comment(value: &str) -> &str {
    let mut quote = None;
    let bytes = value.as_bytes();
    for (i, c) in value.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                return value[..i].trim_end();
            }
            _ => {}
        }
    }
    value.trim_end()
}

/// A scalar: plain, `"double"` (with `\"` and `\\`) or `'single'` (with `''`).
fn scalar(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .ok_or_else(|| format!("{raw} has no closing quote"))?;
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next() {
                    Some(e @ ('"' | '\\')) => out.push(e),
                    Some(e) => {
                        return Err(format!("{raw} has an escape \\{e} this format has not"));
                    }
                    None => return Err(format!("{raw} ends in \\")),
                },
                '"' => return Err(format!("{raw} has a quote inside it")),
                c => out.push(c),
            }
        }
        return Ok(out);
    }
    if let Some(inner) = raw.strip_prefix('\'') {
        let inner = inner
            .strip_suffix('\'')
            .ok_or_else(|| format!("{raw} has no closing quote"))?;
        if inner.replace("''", "").contains('\'') {
            return Err(format!("{raw} has a quote inside it"));
        }
        return Ok(inner.replace("''", "'"));
    }
    if raw.starts_with(['[', '{', '&', '*', '!', '|', '>', '@', '`']) {
        return Err(format!("{raw} is not a plain value: quote it"));
    }
    Ok(raw.to_owned())
}

/// A flow list `[a, b, "c"]`.
fn flow_list(raw: &str) -> Result<Vec<String>, String> {
    let inner = raw
        .strip_prefix('[')
        .and_then(|r| r.strip_suffix(']'))
        .ok_or_else(|| format!("{raw} is not a list `[a, b]`"))?;
    if inner.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    let mut quote = None;
    let mut start = 0;
    for (i, c) in inner.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, ',') => {
                items.push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    items.push(&inner[start..]);
    items
        .into_iter()
        .map(|item| match scalar(item)? {
            s if s.is_empty() => Err(format!("{raw} has an empty item")),
            s => Ok(s),
        })
        .collect()
}

/// The frontmatter's keys, each with its value and line, and every problem with its lines.
fn yaml(lines: &[(usize, &str)], problems: &mut Vec<FeatureProblem>) -> Vec<(String, Yaml, usize)> {
    let mut out: Vec<(String, Yaml, usize)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (n, line) = lines[i];
        i += 1;
        let text = without_comment(line);
        if text.trim().is_empty() {
            continue;
        }
        if line.starts_with([' ', '\t']) || text.trim_start().starts_with("- ") {
            problems.push(FeatureProblem::at(
                n,
                format!("{:?} belongs to no key", text.trim()),
            ));
            continue;
        }
        let Some((key, value)) = text.split_once(':') else {
            problems.push(FeatureProblem::at(
                n,
                format!("{:?} is not `key: value`", text.trim()),
            ));
            continue;
        };
        let key = key.trim().to_owned();
        let value = value.trim();
        let parsed = if value.is_empty() {
            // A block list: the indented `- item` lines that follow.
            let mut items = Vec::new();
            let mut bad = None;
            while i < lines.len() {
                let (m, next) = lines[i];
                let t = without_comment(next);
                if t.trim().is_empty() {
                    i += 1;
                    continue;
                }
                let Some(item) = t.trim_start().strip_prefix("- ") else {
                    break;
                };
                i += 1;
                match scalar(item) {
                    Ok(s) if !s.is_empty() => items.push(s),
                    Ok(_) => bad = Some((m, format!("{key} has an empty item"))),
                    Err(e) => bad = Some((m, e)),
                }
            }
            if let Some((m, e)) = bad {
                problems.push(FeatureProblem::at(m, e));
                continue;
            }
            if items.is_empty() {
                Yaml::Text(String::new())
            } else {
                Yaml::List(items)
            }
        } else if value.starts_with('[') {
            match flow_list(value) {
                Ok(items) => Yaml::List(items),
                Err(e) => {
                    problems.push(FeatureProblem::at(n, e));
                    continue;
                }
            }
        } else {
            match scalar(value) {
                Ok(s) => Yaml::Text(s),
                Err(e) => {
                    problems.push(FeatureProblem::at(n, e));
                    continue;
                }
            }
        };
        if out.iter().any(|(k, _, _)| *k == key) {
            problems.push(FeatureProblem::at(n, format!("{key} is given twice")));
            continue;
        }
        out.push((key, parsed, n));
    }
    out
}

/// The frontmatter, checked against [`FeatureFrontmatter`]: every problem, each with its line.
fn frontmatter(
    lines: &[(usize, &str)],
    first: usize,
    problems: &mut Vec<FeatureProblem>,
) -> FeatureFrontmatter {
    let fields = yaml(lines, problems);
    for (key, _, n) in &fields {
        if !["id", "title", "area", "screens"].contains(&key.as_str()) {
            problems.push(FeatureProblem::at(
                *n,
                format!(
                    "unknown key {key}: a feature's frontmatter has id, title, area and screens"
                ),
            ));
        }
    }
    let text = |key: &str, max: usize, problems: &mut Vec<FeatureProblem>| -> String {
        match fields.iter().find(|(k, _, _)| k == key) {
            None => {
                problems.push(FeatureProblem::at(first, format!("{key} is missing")));
                String::new()
            }
            Some((_, Yaml::List(_), n)) => {
                problems.push(FeatureProblem::at(
                    *n,
                    format!("{key} is a list, not a text"),
                ));
                String::new()
            }
            Some((_, Yaml::Text(v), n)) => {
                let v = v.trim();
                if v.is_empty() {
                    problems.push(FeatureProblem::at(*n, format!("{key} is empty")));
                } else if chars(v) > max {
                    problems.push(FeatureProblem::at(
                        *n,
                        format!("{key} is {} characters; at most {max}", chars(v)),
                    ));
                }
                v.to_owned()
            }
        }
    };
    let id = text("id", 64, problems);
    if !id.is_empty() && !is_slug(&id) {
        let n = fields
            .iter()
            .find(|(k, _, _)| k == "id")
            .map_or(first, |f| f.2);
        problems.push(FeatureProblem::at(
            n,
            format!("id {id:?} is not a slug: lower-case letters, digits and -, at most 64"),
        ));
    }
    let title = text("title", TITLE_MAX, problems);
    let area = text("area", AREA_MAX, problems);
    let screens = match fields.iter().find(|(k, _, _)| k == "screens") {
        None => Vec::new(),
        Some((_, Yaml::Text(v), _)) if v.is_empty() => Vec::new(),
        Some((_, Yaml::Text(_), n)) => {
            problems.push(FeatureProblem::at(*n, "screens is not a list `[a, b]`"));
            Vec::new()
        }
        Some((_, Yaml::List(items), n)) => {
            if items.len() > MAX_SCREENS {
                problems.push(FeatureProblem::at(
                    *n,
                    format!("screens names {}; at most {MAX_SCREENS}", items.len()),
                ));
            }
            let mut seen = BTreeSet::new();
            for s in items {
                if !is_slug(s) {
                    problems.push(FeatureProblem::at(
                        *n,
                        format!("screen {s:?} is not a slug"),
                    ));
                } else if !seen.insert(s.as_str()) {
                    problems.push(FeatureProblem::at(*n, format!("screen {s} is named twice")));
                }
            }
            items.clone()
        }
    };
    FeatureFrontmatter {
        id,
        title,
        area,
        screens,
    }
}

// ---------------------------------------------------------------------------------------
// The body

/// One list item of a section: its first line's number and its text, continuation lines
/// joined with a space.
#[derive(Debug, Clone)]
struct ListItem {
    line: usize,
    text: String,
}

/// A section's lines as list items; a line that is neither an item, the continuation of one
/// (indented, right after it) nor blank is a problem.
fn list_items(
    section: &str,
    lines: &[(usize, &str)],
    problems: &mut Vec<FeatureProblem>,
) -> Vec<ListItem> {
    let mut items: Vec<ListItem> = Vec::new();
    let mut after_blank = false;
    for &(n, line) in lines {
        if line.trim().is_empty() {
            after_blank = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            items.push(ListItem {
                line: n,
                text: rest.trim().to_owned(),
            });
        } else if line.starts_with([' ', '\t']) && !items.is_empty() && !after_blank {
            let last = items.last_mut().expect("checked above");
            last.text.push(' ');
            last.text.push_str(line.trim());
        } else {
            problems.push(FeatureProblem::at(
                n,
                format!(
                    "`## {section}` holds a list; {:?} is no list item",
                    line.trim()
                ),
            ));
        }
        after_blank = false;
    }
    for item in &items {
        if item.text.is_empty() {
            problems.push(FeatureProblem::at(
                item.line,
                format!("an empty item in `## {section}`"),
            ));
        }
    }
    items
}

fn sub_features(lines: &[(usize, &str)], problems: &mut Vec<FeatureProblem>) -> Vec<SubFeature> {
    let section = SECTIONS[0];
    let items = list_items(section, lines, problems);
    if items.is_empty() {
        problems.push(FeatureProblem::at(
            lines.first().map_or(0, |l| l.0),
            "`## Sub-features` lists no sub-feature",
        ));
    }
    if items.len() > MAX_SUB_FEATURES {
        problems.push(FeatureProblem::at(
            items[MAX_SUB_FEATURES].line,
            format!("{} sub-features; at most {MAX_SUB_FEATURES}", items.len()),
        ));
    }
    let mut out: Vec<SubFeature> = Vec::new();
    for item in items {
        let parsed = item.text.strip_prefix('`').and_then(|r| r.split_once('`'));
        let Some((id, text)) = parsed else {
            problems.push(FeatureProblem::at(
                item.line,
                "a sub-feature starts with its backticked ID: - `ticket-add` adds …",
            ));
            continue;
        };
        let text = text.trim();
        if !is_slug(id) {
            problems.push(FeatureProblem::at(
                item.line,
                format!("sub-feature ID {id:?} is not a slug: lower-case letters, digits and -"),
            ));
            continue;
        }
        if text.is_empty() {
            problems.push(FeatureProblem::at(
                item.line,
                format!("sub-feature {id} says nothing of what it does"),
            ));
        }
        if out.iter().any(|s| s.id == id) {
            problems.push(FeatureProblem::at(
                item.line,
                format!("sub-feature {id} is listed twice"),
            ));
            continue;
        }
        out.push(SubFeature {
            id: id.to_owned(),
            text: text.to_owned(),
        });
    }
    out
}

/// A step's text after its name: `action. Handle: … Expect: …`.
fn step(n: usize, text: &str, problems: &mut Vec<FeatureProblem>) -> Option<DriveStep> {
    let Some((name, rest)) = text.strip_prefix("**").and_then(|r| r.split_once("**")) else {
        problems.push(FeatureProblem::at(
            n,
            "a step starts with its name in bold: - **Open the form.** …",
        ));
        return None;
    };
    let name = name.trim().trim_end_matches('.').trim();
    if name.is_empty() {
        problems.push(FeatureProblem::at(n, "a step's name is empty"));
    }
    let rest = rest.trim_start_matches('.').trim();
    let Some(expect_at) = rest.find("Expect:") else {
        problems.push(FeatureProblem::at(
            n,
            format!("step {name:?} says no `Expect:`: what a person sees when it worked"),
        ));
        return None;
    };
    let expect = rest[expect_at + "Expect:".len()..].trim();
    let before = &rest[..expect_at];
    let (action, handle) = match before.find("Handle:") {
        Some(h) => (&before[..h], Some(before[h + "Handle:".len()..].trim())),
        None => (before, None),
    };
    if expect.contains("Handle:") {
        problems.push(FeatureProblem::at(
            n,
            format!("step {name:?} gives `Handle:` after `Expect:`; the handle comes first"),
        ));
    }
    // The bold name is itself the action ("**Choose the branch.** Handle: …"), so a step may
    // leave the action out when it names a handle; with neither, nobody knows what to do.
    let mut action = action.trim();
    let mut ok = true;
    if action.is_empty() {
        if handle.is_some_and(|h| !h.is_empty()) {
            action = name;
        } else {
            problems.push(FeatureProblem::at(
                n,
                format!("step {name:?} says neither what to do nor a `Handle:`"),
            ));
            ok = false;
        }
    }
    if expect.is_empty() {
        problems.push(FeatureProblem::at(
            n,
            format!("step {name:?} has an empty `Expect:`"),
        ));
        ok = false;
    }
    if handle.is_some_and(str::is_empty) {
        problems.push(FeatureProblem::at(
            n,
            format!("step {name:?} has an empty `Handle:`"),
        ));
        ok = false;
    }
    (ok && !name.is_empty()).then(|| DriveStep {
        name: name.to_owned(),
        action: action.to_owned(),
        handle: handle.map(str::to_owned),
        expect: expect.to_owned(),
    })
}

fn driving(
    lines: &[(usize, &str)],
    heading: usize,
    problems: &mut Vec<FeatureProblem>,
) -> (Vec<String>, Vec<DriveStep>) {
    let section = SECTIONS[2];
    let first = lines.iter().position(|(_, l)| !l.trim().is_empty());
    let Some(first) = first else {
        problems.push(FeatureProblem::at(heading, "`## Driving it` is empty"));
        return (Vec::new(), Vec::new());
    };
    let rest = if lines[first].1.trim() == "Preconditions:" {
        &lines[first + 1..]
    } else {
        problems.push(FeatureProblem::at(
            lines[first].0,
            "`## Driving it` starts with `Preconditions:` and its list",
        ));
        &lines[first..]
    };
    let items = list_items(section, rest, problems);
    let mut preconditions = Vec::new();
    let mut steps = Vec::new();
    let mut stepping = false;
    for item in items {
        if item.text.starts_with("**") {
            stepping = true;
            if let Some(s) = step(item.line, &item.text, problems) {
                steps.push(s);
            }
        } else if stepping {
            problems.push(FeatureProblem::at(
                item.line,
                "after the preconditions every item is a step: - **Name.** action. Expect: …",
            ));
        } else {
            preconditions.push(item.text);
        }
    }
    if preconditions.is_empty() {
        problems.push(FeatureProblem::at(
            lines[first].0,
            "`Preconditions:` lists nothing",
        ));
    }
    if !stepping {
        problems.push(FeatureProblem::at(heading, "`## Driving it` has no step"));
    }
    (preconditions, steps)
}

/// The text after `label` (`Side effects:`, case aside), when the item starts with it.
fn labelled<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let head = text.get(..label.len())?;
    head.eq_ignore_ascii_case(label)
        .then(|| &text[label.len()..])
}

fn proof(
    lines: &[(usize, &str)],
    heading: usize,
    problems: &mut Vec<FeatureProblem>,
) -> (Vec<String>, bool) {
    let items = list_items(SECTIONS[3], lines, problems);
    if items.is_empty() {
        problems.push(FeatureProblem::at(heading, "`## Proof` has no item"));
    }
    let second_view = items
        .iter()
        .any(|i| labelled(&i.text, "second view").is_some());
    let mut changes_data = false;
    for item in &items {
        let Some(after) = labelled(&item.text, "side effects") else {
            continue;
        };
        let said = after
            .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
            .trim_end_matches('.')
            .trim()
            .to_lowercase();
        if !(said.is_empty() || said == "none" || said == "none known") {
            changes_data = true;
            if !second_view {
                problems.push(FeatureProblem::at(
                    item.line,
                    "its side effects change data, so the proof needs a `Second view` item: \
                     a read-only view of what changed",
                ));
            }
        }
    }
    (items.into_iter().map(|i| i.text).collect(), changes_data)
}

fn plain_list(
    section: &str,
    lines: &[(usize, &str)],
    heading: usize,
    problems: &mut Vec<FeatureProblem>,
) -> Vec<String> {
    let items = list_items(section, lines, problems);
    if items.is_empty() {
        problems.push(FeatureProblem::at(
            heading,
            format!("`## {section}` has no item"),
        ));
    }
    items.into_iter().map(|i| i.text).collect()
}

/// Read one feature file, `file_name` (`<slug>.md`) with `text`, strictly: the feature, or
/// every problem with it, each with its line.
pub fn parse_feature(file_name: &str, text: &str) -> Result<Feature, Vec<FeatureProblem>> {
    let mut problems = Vec::new();
    let slug = file_name.strip_suffix(".md").unwrap_or(file_name);
    if !file_name.ends_with(".md") || !is_slug(slug) {
        problems.push(FeatureProblem::at(
            0,
            format!(
                "{file_name} is not `<slug>.md` with a slug of lower-case letters, digits and -"
            ),
        ));
    }
    if chars(text) > FEATURE_FILE_MAX_CHARS {
        problems.push(FeatureProblem::at(
            0,
            format!(
                "{} characters; at most {FEATURE_FILE_MAX_CHARS}",
                chars(text)
            ),
        ));
    }
    let lines: Vec<(usize, &str)> = text
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim_end_matches('\r')))
        .collect();
    // The frontmatter, between the first two `---` lines.
    let mut body_from = 0;
    let front = if lines.first().is_some_and(|(_, l)| l.trim_end() == "---") {
        match lines[1..].iter().position(|(_, l)| l.trim_end() == "---") {
            Some(end) => {
                body_from = end + 2;
                frontmatter(&lines[1..end + 1], 1, &mut problems)
            }
            None => {
                problems.push(FeatureProblem::at(
                    1,
                    "the frontmatter has no closing `---`",
                ));
                body_from = lines.len();
                frontmatter(&[], 1, &mut problems)
            }
        }
    } else {
        problems.push(FeatureProblem::at(
            1,
            "a feature file starts with its frontmatter between `---` lines",
        ));
        frontmatter(&[], 1, &mut problems)
    };
    if !front.id.is_empty() && is_slug(slug) && front.id != slug {
        let id_line = lines[..body_from.min(lines.len())]
            .iter()
            .find(|(_, l)| l.starts_with("id:"))
            .map_or(1, |l| l.0);
        problems.push(FeatureProblem::at(
            id_line,
            format!(
                "id is {:?}, but the file is {file_name}: they are the same slug",
                front.id
            ),
        ));
    }
    let body = &lines[body_from.min(lines.len())..];
    // The H1, then one paragraph, then the sections.
    let mut at = body
        .iter()
        .position(|(_, l)| !l.trim().is_empty())
        .unwrap_or(body.len());
    let mut h1_title = None;
    if let Some((n, l)) = body.get(at) {
        if let Some(t) = l.strip_prefix("# ") {
            h1_title = Some((*n, t.trim().to_owned()));
            at += 1;
        } else {
            problems.push(FeatureProblem::at(
                *n,
                "the body starts with an H1: `# <title>`",
            ));
        }
    } else {
        problems.push(FeatureProblem::at(
            0,
            "the file has no body after its frontmatter",
        ));
    }
    if let Some((n, t)) = &h1_title {
        if !front.title.is_empty() && *t != front.title {
            problems.push(FeatureProblem::at(
                *n,
                format!(
                    "the H1 is {t:?}, the title {:?}: they are the same",
                    front.title
                ),
            ));
        }
    }
    let sections_at: Vec<usize> = (at..body.len())
        .filter(|&i| body[i].1.starts_with("## ") || body[i].1.starts_with("# "))
        .collect();
    let intro_end = sections_at.first().copied().unwrap_or(body.len());
    let mut paragraphs = 0;
    let mut summary = Vec::new();
    let mut in_paragraph = false;
    for (_, l) in &body[at..intro_end] {
        if l.trim().is_empty() {
            in_paragraph = false;
        } else {
            if !in_paragraph {
                paragraphs += 1;
                in_paragraph = true;
            }
            summary.push(l.trim());
        }
    }
    let heading_line = h1_title.as_ref().map_or(0, |h| h.0);
    if paragraphs == 0 {
        problems.push(FeatureProblem::at(
            heading_line,
            "one paragraph of the user-visible behaviour follows the H1",
        ));
    } else if paragraphs > 1 {
        problems.push(FeatureProblem::at(
            heading_line,
            format!("{paragraphs} paragraphs follow the H1; one says the user-visible behaviour"),
        ));
    }
    // The H2s: exactly the five, in order.
    let mut found: Vec<(usize, usize, &str)> = Vec::new(); // (index in body, line, name)
    for &i in &sections_at {
        let (n, l) = body[i];
        if l.starts_with("# ") {
            problems.push(FeatureProblem::at(n, "a feature file has one H1"));
            continue;
        }
        let name = l["## ".len()..].trim();
        if !SECTIONS.contains(&name) {
            problems.push(FeatureProblem::at(
                n,
                format!(
                    "unknown section `## {name}`; the sections are {}",
                    SECTIONS.map(|s| format!("`{s}`")).join(", ")
                ),
            ));
        } else if found.iter().any(|f| f.2 == name) {
            problems.push(FeatureProblem::at(n, format!("`## {name}` comes twice")));
        } else {
            found.push((i, n, name));
        }
    }
    for s in SECTIONS {
        if !found.iter().any(|f| f.2 == s) {
            problems.push(FeatureProblem::at(0, format!("`## {s}` is missing")));
        }
    }
    let order: Vec<usize> = found
        .iter()
        .map(|f| SECTIONS.iter().position(|s| *s == f.2).unwrap_or(0))
        .collect();
    if order.windows(2).any(|w| w[0] > w[1]) {
        problems.push(FeatureProblem::at(
            found.first().map_or(0, |f| f.1),
            format!(
                "the sections are out of order; they are {}",
                SECTIONS.map(|s| format!("`{s}`")).join(", ")
            ),
        ));
    }
    // Each section's lines run to the next heading of either level.
    let lines_of = |name: &str| -> Option<(usize, &[(usize, &str)])> {
        let (i, n, _) = found.iter().find(|f| f.2 == name)?;
        let end = sections_at
            .iter()
            .copied()
            .find(|&j| j > *i)
            .unwrap_or(body.len());
        Some((*n, &body[i + 1..end]))
    };
    let mut feature = Feature {
        id: front.id,
        title: front.title,
        area: front.area,
        screens: front.screens,
        summary: summary.join(" "),
        sub_features: Vec::new(),
        entry_points: Vec::new(),
        preconditions: Vec::new(),
        steps: Vec::new(),
        proof: Vec::new(),
        changes_data: false,
        gotchas: Vec::new(),
    };
    if let Some((_, l)) = lines_of(SECTIONS[0]) {
        feature.sub_features = sub_features(l, &mut problems);
    }
    if let Some((n, l)) = lines_of(SECTIONS[1]) {
        feature.entry_points = plain_list(SECTIONS[1], l, n, &mut problems);
    }
    if let Some((n, l)) = lines_of(SECTIONS[2]) {
        (feature.preconditions, feature.steps) = driving(l, n, &mut problems);
    }
    if let Some((n, l)) = lines_of(SECTIONS[3]) {
        (feature.proof, feature.changes_data) = proof(l, n, &mut problems);
    }
    if let Some((n, l)) = lines_of(SECTIONS[4]) {
        feature.gotchas = plain_list(SECTIONS[4], l, n, &mut problems);
    }
    problems.sort_by_key(|p| p.line);
    if problems.is_empty() {
        Ok(feature)
    } else {
        Err(problems)
    }
}

// ---------------------------------------------------------------------------------------
// The index and a whole directory

/// One feature the index lists: `- [Title](./slug.md) one line`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IndexEntry {
    pub slug: String,
    pub title: String,
    pub line: usize,
}

/// Read the index, `README.md`: the features its `## Features` section lists, and every problem
/// with it, each with its line.
pub fn parse_index(text: &str) -> (Vec<IndexEntry>, Vec<FeatureProblem>) {
    let mut problems = Vec::new();
    if chars(text) > FEATURE_FILE_MAX_CHARS {
        problems.push(FeatureProblem::at(
            0,
            format!(
                "{} characters; at most {FEATURE_FILE_MAX_CHARS}",
                chars(text)
            ),
        ));
    }
    let lines: Vec<(usize, &str)> = text
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.trim_end_matches('\r')))
        .collect();
    let Some(start) = lines
        .iter()
        .position(|(_, l)| l.trim_end() == "## Features")
    else {
        problems.push(FeatureProblem::at(
            0,
            "the index has no `## Features` section listing `- [Title](./slug.md) one line`",
        ));
        return (Vec::new(), problems);
    };
    let end = lines[start + 1..]
        .iter()
        .position(|(_, l)| l.starts_with("# ") || l.starts_with("## "))
        .map_or(lines.len(), |e| start + 1 + e);
    let items = list_items("Features", &lines[start + 1..end], &mut problems);
    let mut entries: Vec<IndexEntry> = Vec::new();
    for item in items {
        let parsed = item
            .text
            .strip_prefix('[')
            .and_then(|r| r.split_once("]("))
            .and_then(|(title, r)| r.split_once(')').map(|(link, _)| (title, link)));
        let Some((title, link)) = parsed else {
            problems.push(FeatureProblem::at(
                item.line,
                "a feature is listed as `- [Title](./slug.md) one line`",
            ));
            continue;
        };
        let file = link.strip_prefix("./").unwrap_or(link);
        let slug = file.strip_suffix(".md").unwrap_or("");
        if !is_slug(slug) {
            problems.push(FeatureProblem::at(
                item.line,
                format!("{link} is not `./<slug>.md` beside the index"),
            ));
            continue;
        }
        if entries.iter().any(|e| e.slug == slug) {
            problems.push(FeatureProblem::at(
                item.line,
                format!("{slug} is listed twice"),
            ));
            continue;
        }
        entries.push(IndexEntry {
            slug: slug.to_owned(),
            title: title.trim().to_owned(),
            line: item.line,
        });
    }
    (entries, problems)
}

/// One file of a repository's features, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureRead {
    /// Its file name in [`FEATURES_DIR`].
    pub file: String,
    pub slug: String,
    pub text: String,
    /// The feature, when the file has no problem.
    pub feature: Option<Feature>,
    pub problems: Vec<FeatureProblem>,
    /// What is odd but does not keep it from use: the index does not list it.
    pub warnings: Vec<String>,
}

/// A repository's features as read from its [`FEATURES_DIR`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FeatureSet {
    /// The index's text, when there is one.
    pub index: Option<String>,
    pub index_problems: Vec<FeatureProblem>,
    /// By file name.
    pub features: Vec<FeatureRead>,
    /// What of the directory was not read: a file that is not Markdown, too many.
    pub ignored: Vec<String>,
}

/// Read a repository's feature directory from its files (`(file name, text)`): the index, each
/// feature file and every problem; the index's entries are checked against the files and each
/// file against the index.
pub fn read_features(files: &[(String, String)]) -> FeatureSet {
    let mut set = FeatureSet::default();
    let mut names: Vec<&(String, String)> = files.iter().collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    let mut listed = None;
    for (name, text) in &names {
        if name == FEATURES_INDEX {
            let (entries, problems) = parse_index(text);
            set.index = Some(text.clone());
            set.index_problems = problems;
            listed = Some(entries);
        }
    }
    for (name, text) in names {
        if name == FEATURES_INDEX {
            continue;
        }
        if !name.ends_with(".md") {
            set.ignored.push(format!("{name} is not a Markdown file"));
            continue;
        }
        if set.features.len() >= MAX_FEATURES {
            set.ignored
                .push(format!("{name}: more than {MAX_FEATURES} features"));
            continue;
        }
        let slug = name.strip_suffix(".md").unwrap_or(name).to_owned();
        let (feature, problems) = match parse_feature(name, text) {
            Ok(f) => (Some(f), Vec::new()),
            Err(p) => (None, p),
        };
        let mut warnings = Vec::new();
        if let Some(entries) = &listed {
            if !entries.iter().any(|e| e.slug == slug) {
                warnings.push(format!("{FEATURES_INDEX} does not list it"));
            }
        }
        set.features.push(FeatureRead {
            file: name.clone(),
            slug,
            text: text.clone(),
            feature,
            problems,
            warnings,
        });
    }
    if let Some(entries) = listed {
        for e in entries {
            if !set.features.iter().any(|f| f.slug == e.slug) {
                set.index_problems.push(FeatureProblem::at(
                    e.line,
                    format!("it lists {}.md, which is not there", e.slug),
                ));
            }
        }
        set.index_problems.sort_by_key(|p| p.line);
    }
    set
}

// ---------------------------------------------------------------------------------------
// What a spec says, and what a job carries

/// What a spec's change does to a feature.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FeatureChangeKind {
    /// It adds the feature (build writes its file).
    Add,
    /// It changes what the feature does (build updates its file).
    Change,
    /// It removes the feature (build removes its file; verify does not drive it).
    Remove,
    /// It relies on the feature as it is (verify proves it still works).
    Uses,
}

impl FeatureChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FeatureChangeKind::Add => "add",
            FeatureChangeKind::Change => "change",
            FeatureChangeKind::Remove => "remove",
            FeatureChangeKind::Uses => "uses",
        }
    }
}

impl std::fmt::Display for FeatureChangeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A feature a spec's change touches (`artifact/v3` `features`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureChange {
    /// The feature's slug.
    pub id: String,
    /// The repository of the project that defines it, by its name; needed only when two do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub change: FeatureChangeKind,
    /// The sub-features it touches, by their IDs; empty: all of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_features: Vec<String>,
}

/// Every problem with the features a spec names, in order.
pub fn check_feature_changes(changes: &[FeatureChange]) -> Vec<String> {
    let mut errors = Vec::new();
    if changes.len() > MAX_FEATURE_CHANGES {
        errors.push(format!(
            "a spec names at most {MAX_FEATURE_CHANGES} features"
        ));
    }
    for (i, c) in changes.iter().enumerate() {
        let n = i + 1;
        if !is_slug(&c.id) {
            errors.push(format!("feature {n}: {:?} is not a slug", c.id));
        }
        if c.repository.as_deref().is_some_and(|r| r.trim().is_empty()) {
            errors.push(format!("feature {n}: its repository is empty"));
        }
        if c.sub_features.len() > MAX_SUB_FEATURES {
            errors.push(format!(
                "feature {n}: at most {MAX_SUB_FEATURES} sub-features"
            ));
        }
        let mut seen = BTreeSet::new();
        for s in &c.sub_features {
            if !is_slug(s) {
                errors.push(format!("feature {n}: sub-feature {s:?} is not a slug"));
            } else if !seen.insert(s) {
                errors.push(format!("feature {n}: sub-feature {s} is named twice"));
            }
        }
        if changes[..i]
            .iter()
            .any(|e| e.id == c.id && e.repository == c.repository)
        {
            errors.push(format!("feature {n}: {} is named twice", c.id));
        }
    }
    errors
}

/// A sub-feature's last result, as a job carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubFeatureLast {
    pub id: String,
    pub status: results::SubFeatureStatus,
    pub at: DateTime<Utc>,
    /// The item whose verify reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// A feature a job carries in full: its file, and what the item's spec said of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobFeature {
    /// The repository of the project that defines it, by its name.
    pub repository: String,
    pub id: String,
    pub title: String,
    pub area: String,
    /// Its file, from the repository's root.
    pub path: String,
    /// The default branch's commit the board read it at.
    pub sha: String,
    /// The file's whole text.
    pub text: String,
    /// What the item's approved spec says its change does to it; none: the spec did not name
    /// it, it is like the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<FeatureChangeKind>,
    /// The sub-features verify proves, by their IDs: the ones the spec names, else all; none
    /// for a feature the change removes or the spec did not name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prove: Vec<String>,
    /// Each sub-feature's last result, when a verify reported one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub last: Vec<SubFeatureLast>,
}

/// A feature a job names in a line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureLine {
    pub repository: String,
    pub id: String,
    pub title: String,
    pub area: String,
}

/// A repository's index (`README.md`): its baseline preconditions, driving conventions and
/// proof rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureIndexText {
    pub repository: String,
    pub text: String,
}

/// The project's features as a job carries them (`job/v3`): the named ones in full,
/// a line for each other one, and for verify the repositories' indexes, within
/// [`FEATURES_MAX_CHARS`]. At least one feature or line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobFeatures {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<JobFeature>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub index: Vec<FeatureLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub readme: Vec<FeatureIndexText>,
    /// Features left out for the size.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl JobFeature {
    /// What it weighs against [`FEATURES_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        chars(&self.text) + chars(&self.title) + self.prove.iter().map(|p| chars(p)).sum::<usize>()
    }
}

impl FeatureLine {
    pub fn chars(&self) -> usize {
        chars(&self.id) + chars(&self.title) + chars(&self.area) + chars(&self.repository)
    }
}

impl JobFeatures {
    /// What it weighs against [`FEATURES_MAX_CHARS`].
    pub fn chars(&self) -> usize {
        self.named.iter().map(JobFeature::chars).sum::<usize>()
            + self.index.iter().map(FeatureLine::chars).sum::<usize>()
            + self.readme.iter().map(|r| chars(&r.text)).sum::<usize>()
    }

    pub fn is_empty(&self) -> bool {
        self.named.is_empty() && self.index.is_empty()
    }

    /// What verify proves: each named feature's repository, ID and sub-features to prove.
    pub fn to_prove(&self) -> Vec<(&str, &str, &[String])> {
        self.named
            .iter()
            .filter(|f| !f.prove.is_empty())
            .map(|f| (f.repository.as_str(), f.id.as_str(), f.prove.as_slice()))
            .collect()
    }

    /// Every problem with it: its size, a feature named twice.
    pub fn problems(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.is_empty() {
            errors.push("features names no feature".to_owned());
        }
        let total = self.chars();
        if total > FEATURES_MAX_CHARS {
            errors.push(format!(
                "features is {total} characters; at most {FEATURES_MAX_CHARS}"
            ));
        }
        let mut seen = BTreeSet::new();
        for (r, id) in self
            .named
            .iter()
            .map(|f| (&f.repository, &f.id))
            .chain(self.index.iter().map(|l| (&l.repository, &l.id)))
        {
            if !seen.insert((r, id)) {
                errors.push(format!("features names {r}/{id} more than once"));
            }
        }
        errors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const GOOD: &str = "---
id: issue-ticket-invoice
title: Issue a ticket invoice
area: Sales
screens: [invoices, invoices-new]   # optional: map entries
---

# Issue a ticket invoice

A user issues an invoice for a ticket sold to a customer.

## Sub-features

- `ticket-add` adds a ticket line to a new invoice.
- `ticket-save-draft` saves the invoice as a draft.

## How to get to it (user POV)

- Daily Operations › + Travel Invoice.
- Invoices list › `New` button.

## Driving it

Preconditions:

- Signed in to the test company with a branch and a customer.

- **Open the form.** Choose Daily Operations › + Travel Invoice. Handle: route `/e/invoices/edit/new`. Expect: a form named `New Invoice`.
- **Choose a branch.** Pick the first branch. Handle: combobox `Branch`.
  Expect: `Customer` becomes enabled.

## Proof

- End state: the invoice is a draft.
- Second view (read-only): reopen it from the Invoices list; the line and totals match.
- Side effects: a draft invoice is stored.

## Gotchas

- None known.
";

    #[test]
    fn a_good_file_reads_into_its_sections() {
        let f = parse_feature("issue-ticket-invoice.md", GOOD).unwrap();
        assert_eq!(f.id, "issue-ticket-invoice");
        assert_eq!(f.screens, ["invoices", "invoices-new"]);
        assert_eq!(
            f.summary,
            "A user issues an invoice for a ticket sold to a customer."
        );
        assert_eq!(f.sub_feature_ids(), ["ticket-add", "ticket-save-draft"]);
        assert_eq!(f.entry_points.len(), 2);
        assert_eq!(f.preconditions.len(), 1);
        assert_eq!(f.steps.len(), 2);
        assert_eq!(f.steps[0].name, "Open the form");
        assert_eq!(
            f.steps[0].handle.as_deref(),
            Some("route `/e/invoices/edit/new`.")
        );
        assert_eq!(f.steps[1].expect, "`Customer` becomes enabled.");
        assert!(f.changes_data);
        assert_eq!(f.gotchas, ["None known."]);
    }

    #[test]
    fn a_step_whose_name_says_what_to_do_needs_no_second_action() {
        let named = GOOD.replace(
            "- **Choose a branch.** Pick the first branch. Handle:",
            "- **Choose a branch.** Handle:",
        );
        let f = parse_feature("issue-ticket-invoice.md", &named).unwrap();
        assert_eq!(f.steps[1].action, "Choose a branch");
        assert_eq!(f.steps[1].handle.as_deref(), Some("combobox `Branch`."));

        let bare = GOOD.replace(
            "- **Choose a branch.** Pick the first branch. Handle: combobox `Branch`.",
            "- **Choose a branch.**",
        );
        let problems = parse_feature("issue-ticket-invoice.md", &bare).unwrap_err();
        assert!(
            problems.iter().any(|p| p
                .message
                .contains("says neither what to do nor a `Handle:`")),
            "{problems:?}"
        );
    }

    #[test]
    fn every_problem_comes_at_once_with_its_line() {
        let bad = "---
id: other-slug
title: Issue
area: Sales
colour: blue
screens: [Invoices]
---

# Issue a ticket invoice

One.

Two.

## Sub-features

- `ticket-add` adds.
- ticket-save saves.
- `ticket-add` again.

## Proof

- Side effects: a draft is stored.

## Driving it

- **Open.** Choose it.

## Extra

- x
";
        let problems: Vec<String> = parse_feature("issue-ticket-invoice.md", bad)
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            problems,
            [
                "`## How to get to it (user POV)` is missing",
                "`## Gotchas` is missing",
                "line 2: id is \"other-slug\", but the file is issue-ticket-invoice.md: they are the same slug",
                "line 5: unknown key colour: a feature's frontmatter has id, title, area and screens",
                "line 6: screen \"Invoices\" is not a slug",
                "line 9: the H1 is \"Issue a ticket invoice\", the title \"Issue\": they are the same",
                "line 9: 2 paragraphs follow the H1; one says the user-visible behaviour",
                "line 15: the sections are out of order; they are `Sub-features`, `How to get to it (user POV)`, `Driving it`, `Proof`, `Gotchas`",
                "line 18: a sub-feature starts with its backticked ID: - `ticket-add` adds …",
                "line 19: sub-feature ticket-add is listed twice",
                "line 23: its side effects change data, so the proof needs a `Second view` item: a read-only view of what changed",
                "line 27: `## Driving it` starts with `Preconditions:` and its list",
                "line 27: step \"Open\" says no `Expect:`: what a person sees when it worked",
                "line 27: `Preconditions:` lists nothing",
                "line 29: unknown section `## Extra`; the sections are `Sub-features`, `How to get to it (user POV)`, `Driving it`, `Proof`, `Gotchas`",
            ]
        );
    }

    #[test]
    fn the_frontmatter_takes_quotes_block_lists_and_comments() {
        let text = GOOD
            .replace(
                "screens: [invoices, invoices-new]   # optional: map entries",
                "screens:\n  - invoices\n  - 'invoices-new'",
            )
            .replace("area: Sales", "area: \"Sales # and more\"");
        let f = parse_feature("issue-ticket-invoice.md", &text).unwrap();
        assert_eq!(f.screens, ["invoices", "invoices-new"]);
        assert_eq!(f.area, "Sales # and more");
        let missing: Vec<String> = parse_feature("x.md", "# X\n")
            .unwrap_err()
            .iter()
            .map(ToString::to_string)
            .collect();
        assert!(missing.contains(
            &"line 1: a feature file starts with its frontmatter between `---` lines".to_owned()
        ));
        assert!(missing.contains(&"line 1: id is missing".to_owned()));
    }

    #[test]
    fn a_directory_checks_its_index_against_its_files() {
        let index = "# Features\n\nBaseline.\n\n## Features\n\n- [Issue](./issue-ticket-invoice.md) issues.\n- [Gone](./gone.md) is gone.\n- not a link\n";
        let set = read_features(&[
            ("README.md".to_owned(), index.to_owned()),
            ("issue-ticket-invoice.md".to_owned(), GOOD.to_owned()),
            ("other.md".to_owned(), "nothing".to_owned()),
            ("notes.txt".to_owned(), String::new()),
        ]);
        let index_problems: Vec<String> = set
            .index_problems
            .iter()
            .map(|p| p.in_file("README.md"))
            .collect();
        assert_eq!(
            index_problems,
            [
                "README.md:8: it lists gone.md, which is not there",
                "README.md:9: a feature is listed as `- [Title](./slug.md) one line`",
            ]
        );
        assert_eq!(set.features.len(), 2);
        assert!(set.features[0].feature.is_some());
        assert!(set.features[0].warnings.is_empty());
        assert!(set.features[1].feature.is_none());
        assert_eq!(set.features[1].warnings, ["README.md does not list it"]);
        assert_eq!(set.ignored, ["notes.txt is not a Markdown file"]);
    }

    #[test]
    fn a_spec_names_features_once_each_by_slug() {
        let change = |id: &str, subs: &[&str]| FeatureChange {
            id: id.to_owned(),
            repository: None,
            change: FeatureChangeKind::Change,
            sub_features: subs.iter().map(|s| (*s).to_owned()).collect(),
        };
        assert!(check_feature_changes(&[change("a", &["x"])]).is_empty());
        assert_eq!(
            check_feature_changes(&[change("A", &["x", "x"]), change("b", &[]), change("b", &[])]),
            [
                "feature 1: \"A\" is not a slug",
                "feature 1: sub-feature x is named twice",
                "feature 3: b is named twice",
            ]
        );
    }
}
