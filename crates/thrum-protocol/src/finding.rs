//! Review findings: what the review station found on a pull request, one entry per
//! problem, with how much it matters.
//!
//! - [`Finding`]: one problem an `artifact/v3` of the review station lists: its severity, the
//!   file and line, what is wrong and the fix. The runner posts them on GitHub as one review.
//! - [`Severity`]: `blocking` and `major` fail the review, and in a project with `auto_fix`
//!   send the item back to Build with them as the build's feedback; `minor` and `nit` are
//!   advice, and a review with only those passes.
//! - [`Verification`]: what the runner's independent verifier made of a blocking or major
//!   finding. Only a confirmed or unverified one [counts](Finding::counts).
//! - [`AutoFix`]: where a review job stands in the project's fix loop, as a `job/v3` carries
//!   it.
//! - [`LastReview`] and [`PreviousFinding`]: what the last review of a fix round
//!   found and read, as the next review job carries it, and the status the next review gives
//!   each of those findings.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

/// The most findings one review lists.
pub const MAX_FINDINGS: usize = 100;

/// The longest reason a verification gives, in characters.
pub const VERIFICATION_REASON_MAX_CHARS: usize = 1000;

/// The most other places one finding lists.
pub const MAX_LOCATIONS: usize = 30;

/// The longest reason a previous finding's status gives, in characters.
pub const PREVIOUS_REASON_MAX_CHARS: usize = 1000;

/// How much a finding matters.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Wrong, unsafe or losing data: it must not be merged as it is.
    Blocking,
    /// A real defect or a broken rule of the repository; fixed before the merge.
    Major,
    /// Worth changing, not worth holding the merge for.
    Minor,
    /// Taste: naming, wording, layout.
    Nit,
}

impl Severity {
    pub const ALL: [Severity; 4] = [
        Severity::Blocking,
        Severity::Major,
        Severity::Minor,
        Severity::Nit,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Blocking => "blocking",
            Severity::Major => "major",
            Severity::Minor => "minor",
            Severity::Nit => "nit",
        }
    }

    /// Whether it fails the review: `blocking` and `major` do, `minor` and `nit` are advice.
    pub fn blocks(self) -> bool {
        matches!(self, Severity::Blocking | Severity::Major)
    }
}

impl std::fmt::Display for Severity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One problem the review found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Finding {
    pub severity: Severity,
    /// The repository it is in, by its name in the org; needed only when the item has pull
    /// requests in more than one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The file, relative to the repository's root.
    pub file: String,
    /// The line in the pull request's version of the file, from 1; absent for a finding about
    /// the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The other places of the same problem, in the same repository: what a search
    /// for the same pattern found beyond `file` and `line`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub locations: Vec<Location>,
    /// What is wrong, with a concrete failure: the inputs and the wrong result.
    pub problem: String,
    /// The change that fixes it.
    pub fix: String,
    /// What the runner's verifier made of a blocking or major finding; absent on an
    /// advice finding, one past the verifier's cap and every finding of a person's session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<Verification>,
}

/// Another place of a finding's problem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Location {
    /// The file, relative to the repository's root.
    pub file: String,
    /// The line, from 1; absent for the whole file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

impl Location {
    /// `src/a.rs:12`, or the file alone.
    pub fn place(&self) -> String {
        match self.line {
            Some(l) => format!("{}:{l}", self.file),
            None => self.file.clone(),
        }
    }
}

/// What a verifier that saw only the code and the finding answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerifyResult {
    /// The code shows the failure the finding states.
    Confirmed,
    /// The code alone settles neither way, or the verifier could not run.
    Plausible,
    /// The code shows the failure cannot happen, or the rule cited does not apply.
    Rejected,
}

impl VerifyResult {
    pub fn as_str(self) -> &'static str {
        match self {
            VerifyResult::Confirmed => "confirmed",
            VerifyResult::Plausible => "plausible",
            VerifyResult::Rejected => "rejected",
        }
    }
}

impl std::fmt::Display for VerifyResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A verifier's answer on one finding, with its evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Verification {
    pub result: VerifyResult,
    /// One to three sentences of evidence; starts with `Not verified:` when the verifier could
    /// not answer.
    pub reason: String,
}

impl Finding {
    /// Whether it fails the review and feeds the fix loop: blocking or major, and confirmed or
    /// never verified.
    pub fn counts(&self) -> bool {
        self.severity.blocks()
            && self
                .verification
                .as_ref()
                .is_none_or(|v| v.result == VerifyResult::Confirmed)
    }

    /// Where it is: `api: src/a.rs:12`, the repository only when it names one.
    pub fn place(&self) -> String {
        match (&self.repository, self.line) {
            (Some(r), Some(l)) => format!("{r}: {}:{l}", self.file),
            (Some(r), None) => format!("{r}: {}", self.file),
            (None, Some(l)) => format!("{}:{l}", self.file),
            (None, None) => self.file.clone(),
        }
    }

    /// Every place of it, the first (`file`, `line`) then its `locations`, as file and line.
    pub fn places(&self) -> impl Iterator<Item = (&str, Option<u32>)> {
        std::iter::once((self.file.as_str(), self.line))
            .chain(self.locations.iter().map(|l| (l.file.as_str(), l.line)))
    }

    /// `[major] src/a.rs:12: problem Fix: fix`, one line of the build's feedback; with
    /// locations it ends ` Also at: b.rs:4, c.rs.`
    pub fn line_text(&self) -> String {
        let mut text = format!(
            "[{}] {}: {} Fix: {}",
            self.severity,
            self.place(),
            self.problem.trim(),
            self.fix.trim()
        );
        if !self.locations.is_empty() {
            let others: Vec<String> = self.locations.iter().map(Location::place).collect();
            text.push_str(&format!(" Also at: {}.", others.join(", ")));
        }
        text
    }
}

/// Why a list of findings is malformed. [`check_findings`] reports every one; a finding is
/// named by its place, from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FindingError {
    #[error("a review lists at most {MAX_FINDINGS} findings")]
    TooMany,
    #[error("finding {0}: its {1} is empty")]
    Empty(u32, &'static str),
    #[error("finding {0}: lines count from 1")]
    LineZero(u32),
    #[error("finding {0}: at most {MAX_LOCATIONS} other locations")]
    TooManyLocations(u32),
    #[error("finding {0}: a location's lines count from 1")]
    LocationLineZero(u32),
    #[error("finding {0}: a place is listed twice")]
    RepeatedPlace(u32),
    #[error("finding {0}: only a blocking or major finding is verified")]
    VerificationOnAdvice(u32),
    #[error(
        "finding {0}: its verification reason is longer than {VERIFICATION_REASON_MAX_CHARS} \
         characters"
    )]
    TooLong(u32),
}

/// Every problem with `findings`, in order: the count, then each finding's fields.
pub fn check_findings(findings: &[Finding]) -> Vec<FindingError> {
    let mut errors = Vec::new();
    if findings.len() > MAX_FINDINGS {
        errors.push(FindingError::TooMany);
    }
    for (i, f) in findings.iter().enumerate() {
        let n = i as u32 + 1;
        if f.repository.as_ref().is_some_and(|r| r.trim().is_empty()) {
            errors.push(FindingError::Empty(n, "repository"));
        }
        for (field, value) in [("file", &f.file), ("problem", &f.problem), ("fix", &f.fix)] {
            if value.trim().is_empty() {
                errors.push(FindingError::Empty(n, field));
            }
        }
        if f.line == Some(0) {
            errors.push(FindingError::LineZero(n));
        }
        check_locations(n, f, &mut errors);
        if let Some(v) = &f.verification {
            if !f.severity.blocks() {
                errors.push(FindingError::VerificationOnAdvice(n));
            }
            if v.reason.trim().is_empty() {
                errors.push(FindingError::Empty(n, "verification reason"));
            }
            if v.reason.chars().count() > VERIFICATION_REASON_MAX_CHARS {
                errors.push(FindingError::TooLong(n));
            }
        }
    }
    errors
}

/// A finding's other places: at most [`MAX_LOCATIONS`], each with a file and a line from 1, and
/// no place twice, the first included. Each kind of problem is reported once per finding.
fn check_locations(n: u32, f: &Finding, errors: &mut Vec<FindingError>) {
    if f.locations.is_empty() {
        return;
    }
    if f.locations.len() > MAX_LOCATIONS {
        errors.push(FindingError::TooManyLocations(n));
    }
    if f.locations.iter().any(|l| l.file.trim().is_empty()) {
        errors.push(FindingError::Empty(n, "locations[].file"));
    }
    if f.locations.iter().any(|l| l.line == Some(0)) {
        errors.push(FindingError::LocationLineZero(n));
    }
    let mut seen = std::collections::BTreeSet::new();
    if !f
        .places()
        .all(|(file, line)| seen.insert((file.trim(), line)))
    {
        errors.push(FindingError::RepeatedPlace(n));
    }
}

/// Where a review job stands in its project's fix loop: how many times a failing
/// review already sent the item back to Build since a person last moved it or sent a station
/// back, and how many the project allows. When `rounds` has reached `max_rounds`, a review
/// that still finds blocking or major problems answers `needs_human`: the item stays in
/// Review for staff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AutoFix {
    pub rounds: u32,
    pub max_rounds: u32,
}

impl AutoFix {
    /// Whether this review is the last: a failing one no longer goes back to Build.
    pub fn exhausted(self) -> bool {
        self.rounds >= self.max_rounds
    }
}

/// What the review that sent the item back to Build found and read, as the next
/// review job of the fix round carries it: the next review gives each finding a status and
/// reviews for new ones only what changed since the heads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LastReview {
    /// That review's artifact.
    pub artifact_id: Uuid,
    /// Its findings in order, every severity, without those its verifier rejected; the next
    /// review's `previous_findings` number them from 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    /// The head of each pull request it read; absent for a review answered from a person's
    /// session, which records none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heads: Vec<ReviewedHead>,
}

/// The commit a review read of one pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewedHead {
    /// The pull request, as the item links it.
    pub url: Url,
    /// The repository's name in the org.
    pub repository: String,
    /// 40 (or 64) lowercase hexadecimal characters.
    pub head_sha: String,
}

/// What became of one of the last review's findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PreviousStatus {
    /// The code no longer has the problem.
    Fixed,
    /// The problem is still there; a blocking or major one is listed again in `findings`.
    NotFixed,
    /// The finding no longer applies: the code it points at is gone, or it was wrong.
    NotApplicable,
}

impl PreviousStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviousStatus::Fixed => "fixed",
            PreviousStatus::NotFixed => "not_fixed",
            PreviousStatus::NotApplicable => "not_applicable",
        }
    }
}

impl std::fmt::Display for PreviousStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A review's status for one of its job's `last_review.findings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviousFinding {
    /// Its number in `last_review.findings`, from 1.
    pub finding: u32,
    pub status: PreviousStatus,
    /// Why, in one or two sentences; required unless it is fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(severity: Severity) -> Finding {
        Finding {
            severity,
            repository: None,
            file: "src/lib.rs".to_owned(),
            line: Some(3),
            locations: Vec::new(),
            problem: "It panics on an empty list.".to_owned(),
            fix: "Return None.".to_owned(),
            verification: None,
        }
    }

    fn at(file: &str, line: Option<u32>) -> Location {
        Location {
            file: file.to_owned(),
            line,
        }
    }

    fn verified(severity: Severity, result: VerifyResult) -> Finding {
        Finding {
            verification: Some(Verification {
                result,
                reason: "src/lib.rs:3 indexes [0] unchecked.".to_owned(),
            }),
            ..finding(severity)
        }
    }

    #[test]
    fn only_confirmed_or_unverified_blocking_and_major_count() {
        assert!(finding(Severity::Major).counts());
        assert!(!finding(Severity::Minor).counts());
        assert!(verified(Severity::Blocking, VerifyResult::Confirmed).counts());
        assert!(!verified(Severity::Major, VerifyResult::Plausible).counts());
        assert!(!verified(Severity::Major, VerifyResult::Rejected).counts());
    }

    #[test]
    fn a_verification_is_checked_after_the_finding() {
        let mut advice = verified(Severity::Nit, VerifyResult::Rejected);
        advice.fix = String::new();
        let mut empty = verified(Severity::Major, VerifyResult::Confirmed);
        empty.verification.as_mut().unwrap().reason = " ".to_owned();
        let mut long = verified(Severity::Blocking, VerifyResult::Plausible);
        long.verification.as_mut().unwrap().reason = "x".repeat(VERIFICATION_REASON_MAX_CHARS + 1);
        let fine = verified(Severity::Major, VerifyResult::Rejected);
        assert_eq!(
            check_findings(&[advice, empty, long, fine]),
            [
                FindingError::Empty(1, "fix"),
                FindingError::VerificationOnAdvice(1),
                FindingError::Empty(2, "verification reason"),
                FindingError::TooLong(3),
            ]
        );
    }

    #[test]
    fn blocking_and_major_block() {
        let blocking: Vec<Severity> = Severity::ALL.into_iter().filter(|s| s.blocks()).collect();
        assert_eq!(blocking, [Severity::Blocking, Severity::Major]);
    }

    #[test]
    fn every_problem_is_reported_in_order() {
        let mut bad = finding(Severity::Nit);
        bad.file = " ".to_owned();
        bad.fix = String::new();
        bad.line = Some(0);
        bad.repository = Some(String::new());
        assert_eq!(
            check_findings(&[finding(Severity::Major), bad]),
            [
                FindingError::Empty(2, "repository"),
                FindingError::Empty(2, "file"),
                FindingError::Empty(2, "fix"),
                FindingError::LineZero(2),
            ]
        );
        let many = vec![finding(Severity::Minor); MAX_FINDINGS + 1];
        assert_eq!(check_findings(&many), [FindingError::TooMany]);
    }

    #[test]
    fn a_line_of_feedback_names_the_place() {
        let mut f = finding(Severity::Blocking);
        assert_eq!(
            f.line_text(),
            "[blocking] src/lib.rs:3: It panics on an empty list. Fix: Return None."
        );
        f.repository = Some("api".to_owned());
        f.line = None;
        assert_eq!(
            f.line_text(),
            "[blocking] api: src/lib.rs: It panics on an empty list. Fix: Return None."
        );
    }

    #[test]
    fn locations_are_checked_with_the_rest() {
        let mut swept = finding(Severity::Major);
        swept.locations = vec![at("src/b.rs", Some(4)), at("src/c.rs", None)];
        assert_eq!(check_findings(std::slice::from_ref(&swept)), []);
        assert_eq!(
            swept.places().collect::<Vec<_>>(),
            [
                ("src/lib.rs", Some(3)),
                ("src/b.rs", Some(4)),
                ("src/c.rs", None)
            ]
        );
        let mut bad = finding(Severity::Major);
        bad.fix = String::new();
        bad.locations = vec![
            at(" ", Some(2)),
            at("src/b.rs", Some(0)),
            at("src/lib.rs", Some(3)),
            at("src/d.rs", Some(0)),
        ];
        let mut many = finding(Severity::Minor);
        many.locations = (1..=MAX_LOCATIONS as u32 + 1)
            .map(|l| at("src/e.rs", Some(l)))
            .collect();
        let mut twice = finding(Severity::Nit);
        twice.locations = vec![at("src/f.rs", None), at("src/f.rs", None)];
        assert_eq!(
            check_findings(&[swept, bad, many, twice]),
            [
                FindingError::Empty(2, "fix"),
                FindingError::Empty(2, "locations[].file"),
                FindingError::LocationLineZero(2),
                FindingError::RepeatedPlace(2),
                FindingError::TooManyLocations(3),
                FindingError::RepeatedPlace(4),
            ]
        );
    }

    #[test]
    fn a_line_of_feedback_names_every_place() {
        let mut f = finding(Severity::Major);
        f.locations = vec![at("src/b.rs", Some(4)), at("src/c.rs", None)];
        assert_eq!(
            f.line_text(),
            "[major] src/lib.rs:3: It panics on an empty list. Fix: Return None. Also at: \
             src/b.rs:4, src/c.rs."
        );
    }

    #[test]
    fn the_loop_ends_at_its_rounds() {
        assert!(
            !AutoFix {
                rounds: 2,
                max_rounds: 3
            }
            .exhausted()
        );
        assert!(
            AutoFix {
                rounds: 3,
                max_rounds: 3
            }
            .exhausted()
        );
    }
}
