//! What a verify run proved of each sub-feature: `feature-results/v1`, the file a
//! verify run attaches as [`FEATURE_RESULTS_FILE`] beside its pictures, and the rule its
//! verdict follows ([`verdict_problems`]).
//!
//! Parsed strictly ([`FeatureResults::validate`], every problem at once); a run's own answer is
//! read leniently ([`FeatureResults::salvage`]): a sub-feature's result that does not hold is
//! left out and named, never the others with it.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::feature_map::is_slug;

/// The name of the file a verify run attaches its results as.
pub const FEATURE_RESULTS_FILE: &str = "feature-results.json";
/// The most features one report names, and sub-features of one feature.
pub const MAX_RESULT_FEATURES: usize = 40;
pub const MAX_RESULT_SUB_FEATURES: usize = 40;
/// The most notes one report proposes.
pub const MAX_NOTES: usize = 40;
/// The most evidence files or request ids of one result.
pub const MAX_EVIDENCE: usize = 20;
/// A reason, an entry point, a second view or a note.
pub const RESULT_TEXT_MAX: usize = 1_000;
/// A file name or a request id.
pub const EVIDENCE_NAME_MAX: usize = 200;

/// The format: `feature-results/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum FeatureResultsSchema {
    #[serde(rename = "feature-results/v1")]
    V1,
}

/// What a run found of one sub-feature.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SubFeatureStatus {
    /// Driven through every entry point, with evidence that it works.
    Proved,
    /// Driven, and it does not work: what a person saw.
    Failed,
    /// It could not be reached: the unmet precondition and the route tried.
    Unreachable,
    /// Not driven.
    NotRun,
}

impl SubFeatureStatus {
    pub const ALL: [SubFeatureStatus; 4] = [
        SubFeatureStatus::Proved,
        SubFeatureStatus::Failed,
        SubFeatureStatus::Unreachable,
        SubFeatureStatus::NotRun,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SubFeatureStatus::Proved => "proved",
            SubFeatureStatus::Failed => "failed",
            SubFeatureStatus::Unreachable => "unreachable",
            SubFeatureStatus::NotRun => "not_run",
        }
    }

    pub fn parse(text: &str) -> Option<SubFeatureStatus> {
        SubFeatureStatus::ALL
            .into_iter()
            .find(|s| s.as_str() == text)
    }
}

impl std::fmt::Display for SubFeatureStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One sub-feature's result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SubFeatureResult {
    pub id: String,
    pub status: SubFeatureStatus,
    /// The entry points it was driven through, as the feature's file names them. A proof
    /// through one does not count for another.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entry_points: Vec<String>,
    /// The run's files that show it: screenshots, recordings, snapshots, by file name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// The request ids of the calls that show it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<String>,
    /// The read-only second view of what it changed: where, and what it showed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_view: Option<String>,
    /// Why: what failed, or the unmet precondition and the route tried, or why it was not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One feature's results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureResult {
    /// The feature's slug.
    pub id: String,
    /// Its repository's name, as the job names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub sub_features: Vec<SubFeatureResult>,
}

/// What a note proposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// A trap that can waste or invalidate a run, for the file's `Gotchas`.
    Gotcha,
    /// The file no longer says what the app does: a label, a route, a step.
    Drift,
}

impl NoteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NoteKind::Gotcha => "gotcha",
            NoteKind::Drift => "drift",
        }
    }
}

/// A gotcha or a drift a run proposes for a feature's file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureNote {
    pub feature: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    pub kind: NoteKind,
    pub text: String,
}

/// What a verify run proved (`feature-results/v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "feature-results/v1")]
pub struct FeatureResults {
    pub schema: FeatureResultsSchema,
    pub features: Vec<FeatureResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<FeatureNote>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire {
    schema: FeatureResultsSchema,
    features: Vec<FeatureResult>,
    #[serde(default)]
    notes: Vec<FeatureNote>,
}

impl<'de> Deserialize<'de> for FeatureResults {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<FeatureResults, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value.get("schema").and_then(Value::as_str) {
            Some("feature-results/v1") => {}
            Some(other) => {
                return Err(D::Error::custom(format!(
                    "schema {other:?}: feature results are feature-results/v1"
                )));
            }
            None => return Err(D::Error::missing_field("schema")),
        }
        let w: Wire = serde_json::from_value(value).map_err(D::Error::custom)?;
        Ok(FeatureResults {
            schema: w.schema,
            features: w.features,
            notes: w.notes,
        })
    }
}

fn text_problem(what: &str, value: Option<&str>) -> Option<String> {
    let v = value?;
    if v.trim().is_empty() {
        return Some(format!("{what} is empty"));
    }
    let n = v.chars().count();
    (n > RESULT_TEXT_MAX).then(|| format!("{what} is {n} characters; at most {RESULT_TEXT_MAX}"))
}

fn name_ok(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= EVIDENCE_NAME_MAX
        && !name.contains(['/', '\\'])
        && !name.starts_with('.')
        && !name.chars().any(char::is_control)
}

impl SubFeatureResult {
    /// Every problem with it.
    pub fn problems(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if !is_slug(&self.id) {
            errors.push(format!("{:?} is not a sub-feature ID", self.id));
        }
        for (what, v) in [
            ("its second view", self.second_view.as_deref()),
            ("its reason", self.reason.as_deref()),
        ] {
            errors.extend(text_problem(what, v));
        }
        for e in &self.entry_points {
            errors.extend(text_problem("an entry point", Some(e)));
        }
        if self.evidence.len() > MAX_EVIDENCE || self.requests.len() > MAX_EVIDENCE {
            errors.push(format!(
                "at most {MAX_EVIDENCE} evidence files and request ids"
            ));
        }
        for e in &self.evidence {
            if !name_ok(e) {
                errors.push(format!("evidence {e:?} is not a file name of the run's"));
            }
        }
        for r in &self.requests {
            if r.trim().is_empty() || r.chars().count() > EVIDENCE_NAME_MAX {
                errors.push(format!("request id {r:?} is empty or too long"));
            }
        }
        match self.status {
            SubFeatureStatus::Proved if self.evidence.is_empty() && self.requests.is_empty() => {
                errors.push("proved without evidence: a file of the run's or a request id".into());
            }
            SubFeatureStatus::Failed | SubFeatureStatus::Unreachable if self.reason.is_none() => {
                errors.push(format!("{} without a reason", self.status));
            }
            _ => {}
        }
        errors
    }
}

impl FeatureResults {
    pub fn new(features: Vec<FeatureResult>) -> FeatureResults {
        FeatureResults {
            schema: FeatureResultsSchema::V1,
            features,
            notes: Vec::new(),
        }
    }

    /// Every problem with it, in order, each named by its feature and sub-feature.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.features.len() > MAX_RESULT_FEATURES {
            errors.push(format!("at most {MAX_RESULT_FEATURES} features"));
        }
        if self.notes.len() > MAX_NOTES {
            errors.push(format!("at most {MAX_NOTES} notes"));
        }
        let mut features = BTreeSet::new();
        for f in &self.features {
            if !is_slug(&f.id) {
                errors.push(format!("{:?} is not a feature's slug", f.id));
            }
            if !features.insert((&f.repository, &f.id)) {
                errors.push(format!("{} is reported twice", f.id));
            }
            if f.sub_features.len() > MAX_RESULT_SUB_FEATURES {
                errors.push(format!(
                    "{}: at most {MAX_RESULT_SUB_FEATURES} sub-features",
                    f.id
                ));
            }
            let mut subs = BTreeSet::new();
            for s in &f.sub_features {
                if !subs.insert(&s.id) {
                    errors.push(format!("{} › {}: reported twice", f.id, s.id));
                }
                for p in s.problems() {
                    errors.push(format!("{} › {}: {p}", f.id, s.id));
                }
            }
        }
        for (i, n) in self.notes.iter().enumerate() {
            if !is_slug(&n.feature) {
                errors.push(format!(
                    "note {}: {:?} is not a feature's slug",
                    i + 1,
                    n.feature
                ));
            }
            errors.extend(
                text_problem("its text", Some(&n.text)).map(|p| format!("note {}: {p}", i + 1)),
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Read a file strictly: the results, or every problem with them.
    pub fn parse(bytes: &[u8]) -> Result<FeatureResults, Vec<String>> {
        let r: FeatureResults = serde_json::from_slice(bytes).map_err(|e| vec![e.to_string()])?;
        r.validate()?;
        Ok(r)
    }

    /// Read what a run answered, leniently: `{ features, notes? }` (or the features as a list),
    /// each sub-feature's result kept when it holds and named when it does not, each note the
    /// same. `None` when nothing holds.
    pub fn salvage(given: &Value) -> (Option<FeatureResults>, Vec<String>) {
        let mut said = Vec::new();
        let (features, notes) = match given {
            Value::Array(list) => (list.clone(), Vec::new()),
            Value::Object(o) => (
                o.get("features")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                o.get("notes")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
            ),
            _ => {
                return (
                    None,
                    vec!["feature_results is not a list of features".to_owned()],
                );
            }
        };
        let mut out: Vec<FeatureResult> = Vec::new();
        for (i, f) in features.iter().take(MAX_RESULT_FEATURES).enumerate() {
            let id = f.get("id").and_then(Value::as_str).unwrap_or_default();
            if !is_slug(id) {
                said.push(format!("feature {}: no feature slug", i + 1));
                continue;
            }
            let repository = f
                .get("repository")
                .and_then(Value::as_str)
                .filter(|r| !r.trim().is_empty())
                .map(str::to_owned);
            if out.iter().any(|o| o.id == id && o.repository == repository) {
                said.push(format!("{id}: reported twice"));
                continue;
            }
            let mut subs: Vec<SubFeatureResult> = Vec::new();
            let given = f
                .get("sub_features")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for s in given.iter().take(MAX_RESULT_SUB_FEATURES) {
                let sid = s
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or("?")
                    .to_owned();
                match serde_json::from_value::<SubFeatureResult>(s.clone()) {
                    Ok(r) if subs.iter().any(|o| o.id == r.id) => {
                        said.push(format!("{id} › {sid}: reported twice"));
                    }
                    Ok(r) => match r.problems() {
                        p if p.is_empty() => subs.push(r),
                        p => said.push(format!("{id} › {sid}: {}", p.join("; "))),
                    },
                    Err(e) => said.push(format!("{id} › {sid}: {e}")),
                }
            }
            if subs.is_empty() {
                said.push(format!("{id}: no sub-feature's result holds"));
                continue;
            }
            out.push(FeatureResult {
                id: id.to_owned(),
                repository,
                sub_features: subs,
            });
        }
        let mut kept_notes = Vec::new();
        for (i, n) in notes.iter().take(MAX_NOTES).enumerate() {
            match serde_json::from_value::<FeatureNote>(n.clone()) {
                Ok(note)
                    if is_slug(&note.feature) && text_problem("", Some(&note.text)).is_none() =>
                {
                    kept_notes.push(note);
                }
                _ => said.push(format!("note {} does not hold", i + 1)),
            }
        }
        if out.is_empty() && kept_notes.is_empty() {
            return (None, said);
        }
        let mut r = FeatureResults::new(out);
        r.notes = kept_notes;
        (Some(r), said)
    }

    /// The result of `sub_feature` of feature `id` (of `repository`, when the report names
    /// one).
    pub fn of(&self, repository: &str, id: &str, sub_feature: &str) -> Option<&SubFeatureResult> {
        self.features
            .iter()
            .filter(|f| f.id == id && f.repository.as_deref().is_none_or(|r| r == repository))
            .flat_map(|f| &f.sub_features)
            .find(|s| s.id == sub_feature)
    }
}

/// What verify's verdict must follow, from the sub-features the job names
/// (`(repository, feature, sub-features)`) and what the run reported: the failed ones, then the
/// ones not proved (unreachable, not run, or not reported), each as `feature › sub-feature:
/// status (reason)`. A failed one fails the run; a pass with any not proved is `needs_human`.
pub fn verdict_problems(
    named: &[(&str, &str, &[String])],
    results: Option<&FeatureResults>,
) -> (Vec<String>, Vec<String>) {
    let mut failed = Vec::new();
    let mut unproved = Vec::new();
    for (repository, id, subs) in named {
        for sub in subs.iter() {
            let got = results.and_then(|r| r.of(repository, id, sub));
            let line = |status: &str, reason: Option<&str>| match reason {
                Some(r) => format!("{id} › {sub}: {status} ({r})"),
                None => format!("{id} › {sub}: {status}"),
            };
            match got {
                Some(r) if r.status == SubFeatureStatus::Proved => {}
                Some(r) if r.status == SubFeatureStatus::Failed => {
                    failed.push(line("failed", r.reason.as_deref()));
                }
                Some(r) => unproved.push(line(r.status.as_str(), r.reason.as_deref())),
                None => unproved.push(line("not reported", None)),
            }
        }
    }
    (failed, unproved)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_report_holds_or_says_every_problem() {
        let r = FeatureResults::parse(
            json!({
                "schema": "feature-results/v1",
                "features": [{ "id": "issue", "sub_features": [
                    { "id": "add", "status": "proved", "evidence": ["01-add.png"] },
                    { "id": "save", "status": "failed" },
                    { "id": "save", "status": "proved" }
                ]}]
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap_err();
        assert_eq!(
            r,
            [
                "issue › save: failed without a reason",
                "issue › save: reported twice",
                "issue › save: proved without evidence: a file of the run's or a request id",
            ]
        );
        assert!(
            FeatureResults::parse(br#"{"schema": "feature-results/v2", "features": []}"#)
                .unwrap_err()[0]
                .contains("feature-results/v1")
        );
    }

    #[test]
    fn a_runs_answer_keeps_what_holds() {
        let (r, said) = FeatureResults::salvage(&json!({
            "features": [
                { "id": "issue", "sub_features": [
                    { "id": "add", "status": "proved", "requests": ["req-1"] },
                    { "id": "save", "status": "unreachable" },
                    { "id": "post", "status": "done" }
                ]},
                { "id": "Bad" }
            ],
            "notes": [{ "feature": "issue", "kind": "gotcha", "text": "Branch first." }, 3]
        }));
        let r = r.unwrap();
        assert_eq!(r.features[0].sub_features.len(), 1);
        assert_eq!(r.notes.len(), 1);
        assert_eq!(said.len(), 4, "{said:?}");
        assert!(r.validate().is_ok());
        assert_eq!(FeatureResults::salvage(&json!("x")).0, None);
    }

    #[test]
    fn the_verdict_follows_every_named_sub_feature() {
        let (r, _) = FeatureResults::salvage(&json!([
            { "id": "issue", "sub_features": [
                { "id": "add", "status": "proved", "evidence": ["a.png"] },
                { "id": "save", "status": "failed", "reason": "Save did nothing" },
                { "id": "post", "status": "unreachable", "reason": "no customer" }
            ]}
        ]));
        let subs = ["add", "save", "post", "print"].map(String::from).to_vec();
        let (failed, unproved) = verdict_problems(&[("api", "issue", &subs)], r.as_ref());
        assert_eq!(failed, ["issue › save: failed (Save did nothing)"]);
        assert_eq!(
            unproved,
            [
                "issue › post: unreachable (no customer)",
                "issue › print: not reported"
            ]
        );
        let (f, u) = verdict_problems(&[("api", "issue", &subs[..1])], r.as_ref());
        assert!(f.is_empty() && u.is_empty());
    }
}
