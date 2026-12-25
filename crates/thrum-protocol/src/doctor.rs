//! The doctor: before verify drives anything, whether what stage runs contains the
//! item's merged commits.
//!
//! - [`JobDoctor`] (`job/v3` `doctor`, verify only): for each repository of the project's
//!   `doctor` setting with a merged pull request of the item, the URL that says what commit
//!   stage runs, the JSON pointer to it, and those pull requests with their merge commits.
//! - [`DoctorReport`] (`doctor/v1`): what the runner read, the file it attaches as
//!   [`DOCTOR_FILE`]; the board reads from it what an item waits for.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The name of the file a verify run attaches what its doctor read as.
pub const DOCTOR_FILE: &str = "doctor.json";
/// What a doctor's target is called when its setting names nothing.
pub const DEFAULT_LABEL: &str = "stage";
pub const DOCTOR_URL_MAX: usize = 500;
pub const DOCTOR_LABEL_MAX: usize = 40;

/// One merged pull request of the item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoctorMerge {
    /// The pull request's address.
    pub pull: String,
    /// How staff name it: the repository's name and its number, `api#12`.
    pub name: String,
    /// Its merge commit.
    pub sha: String,
}

/// One repository the doctor checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoctorCheck {
    /// The repository of the project, by its name.
    pub repository: String,
    /// The address that answers JSON with the commit the app runs.
    pub url: String,
    /// The JSON pointer (RFC 6901) to that commit in the answer: `/git_sha`.
    pub pointer: String,
    /// What the app is called in "stage runs 372c9eb".
    pub label: String,
    pub merges: Vec<DoctorMerge>,
}

/// What the doctor checks before verify (`job/v3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct JobDoctor {
    pub checks: Vec<DoctorCheck>,
}

/// The format: `doctor/v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum DoctorSchema {
    #[serde(rename = "doctor/v1")]
    V1,
}

/// What the doctor found of one merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MergeReading {
    pub pull: String,
    pub name: String,
    pub sha: String,
    /// Whether what runs contains it; `null`: the clone could not tell.
    pub deployed: Option<bool>,
}

/// What the doctor read of one repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DoctorReading {
    pub repository: String,
    pub url: String,
    pub label: String,
    /// The commit the app said it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployed: Option<String>,
    /// Why the doctor could not tell: the address did not answer, the pointer named no commit,
    /// the clone has no such commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub merges: Vec<MergeReading>,
}

/// What the runner's doctor read before verify (`doctor/v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "doctor/v1")]
pub struct DoctorReport {
    pub schema: DoctorSchema,
    pub checks: Vec<DoctorReading>,
}

/// The first seven characters of a commit.
pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

impl DoctorReport {
    pub fn new(checks: Vec<DoctorReading>) -> DoctorReport {
        DoctorReport {
            schema: DoctorSchema::V1,
            checks,
        }
    }

    /// The merges what runs does not contain yet, each as staff read it: `api#12 (stage runs
    /// 372c9eb)`.
    pub fn waiting(&self) -> Vec<String> {
        self.checks
            .iter()
            .flat_map(|c| {
                c.merges
                    .iter()
                    .filter(|m| m.deployed == Some(false))
                    .map(move |m| {
                        format!(
                            "{} ({} runs {})",
                            m.name,
                            c.label,
                            c.deployed.as_deref().map_or("?", short)
                        )
                    })
            })
            .collect()
    }

    /// What it could not read, each as `doctor could not read …`.
    pub fn unread(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter_map(|c| {
                c.problem
                    .as_ref()
                    .map(|p| format!("doctor could not read {} for {}: {p}", c.url, c.repository))
            })
            .collect()
    }
}

/// The value at `pointer` (RFC 6901) in `value`.
pub fn at_pointer<'a>(
    value: &'a serde_json::Value,
    pointer: &str,
) -> Option<&'a serde_json::Value> {
    value.pointer(pointer)
}

/// Whether `text` is a JSON pointer: empty, or `/`-separated tokens with `~` only as `~0`/`~1`.
pub fn is_pointer(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    text.starts_with('/') && {
        let bytes = text.as_bytes();
        bytes
            .iter()
            .enumerate()
            .all(|(i, b)| *b != b'~' || matches!(bytes.get(i + 1), Some(b'0' | b'1')))
    }
}

/// Whether `text` reads as a commit sha: 7 to 64 hexadecimal digits.
pub fn is_sha(text: &str) -> bool {
    (7..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_what_waits_and_what_it_could_not_read() {
        let r = DoctorReport::new(vec![
            DoctorReading {
                repository: "api".into(),
                url: "https://api.stage.example.com/version".into(),
                label: "stage".into(),
                deployed: Some("372c9eb0aa".into()),
                problem: None,
                merges: vec![
                    MergeReading {
                        pull: "https://github.com/o/api/pull/12".into(),
                        name: "api#12".into(),
                        sha: "abc1234".into(),
                        deployed: Some(false),
                    },
                    MergeReading {
                        pull: "https://github.com/o/api/pull/13".into(),
                        name: "api#13".into(),
                        sha: "def1234".into(),
                        deployed: Some(true),
                    },
                ],
            },
            DoctorReading {
                repository: "web".into(),
                url: "https://web.stage.example.com/version".into(),
                label: "stage".into(),
                deployed: None,
                problem: Some("it answered 503".into()),
                merges: Vec::new(),
            },
        ]);
        assert_eq!(r.waiting(), ["api#12 (stage runs 372c9eb)"]);
        assert_eq!(
            r.unread(),
            [
                "doctor could not read https://web.stage.example.com/version for web: it answered 503"
            ]
        );
        assert!(is_pointer("/git_sha") && is_pointer("") && is_pointer("/a~1b"));
        assert!(!is_pointer("git_sha") && !is_pointer("/a~2"));
        assert!(is_sha("372c9eb") && !is_sha("372c9e") && !is_sha("xyz1234"));
    }
}
