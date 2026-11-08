//! Review findings: what the review station found on a pull request, one entry per
//! problem, with how much it matters.
//!
//! - [`Finding`]: one problem an `artifact/v3` of the review station lists: its severity, the
//!   file and line, what is wrong and the fix. The runner posts them on GitHub as one review.
//! - [`Severity`]: `blocking` and `major` fail the review, and in a project with `auto_fix`
//!   send the item back to Build with them as the build's feedback; `minor` and `nit` are
//!   advice, and a review with only those passes.
//! - [`AutoFix`]: where a review job stands in the project's fix loop, as a `job/v3` carries
//!   it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The most findings one review lists.
pub const MAX_FINDINGS: usize = 100;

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
    /// What is wrong, with a concrete failure: the inputs and the wrong result.
    pub problem: String,
    /// The change that fixes it.
    pub fix: String,
}

impl Finding {
    /// `[major] src/a.rs:12: problem Fix: fix`, one line of the build's feedback.
    pub fn line_text(&self) -> String {
        let place = match (&self.repository, self.line) {
            (Some(r), Some(l)) => format!("{r}: {}:{l}", self.file),
            (Some(r), None) => format!("{r}: {}", self.file),
            (None, Some(l)) => format!("{}:{l}", self.file),
            (None, None) => self.file.clone(),
        };
        format!(
            "[{}] {place}: {} Fix: {}",
            self.severity,
            self.problem.trim(),
            self.fix.trim()
        )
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
    }
    errors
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

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(severity: Severity) -> Finding {
        Finding {
            severity,
            repository: None,
            file: "src/lib.rs".to_owned(),
            line: Some(3),
            problem: "It panics on an empty list.".to_owned(),
            fix: "Return None.".to_owned(),
        }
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
