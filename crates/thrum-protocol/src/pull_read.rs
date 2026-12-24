//! The pull requests a check or a review read: each one's head commit and the branch
//! it targeted when the runner checked it out, and for a review the contract files it touches, as
//! the runner found them in `.thrum/contract-paths`.
//!
//! - [`PullRead`]: one of them, as an `artifact/v3` of the check or the review lists it. The
//!   board merges a pull request itself only when the latest passing check and review read the
//!   head and the base it has now, and the review found it touches no contract file.
//! - [`ContractRead`]: what the runner found of its contract files.
//! - [`check_pull_reads`]: every problem with a list of them, in order.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use url::Url;

/// The most pull requests one check or review lists.
pub const MAX_PULL_READS: usize = 20;

/// The most contract files one pull request lists.
pub const MAX_CONTRACT_FILES: usize = 500;

/// One pull request a check or a review read, as the runner checked it out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PullRead {
    /// The pull request, as the item links it.
    pub url: Url,
    /// The repository's name in the org.
    pub repository: String,
    /// The commit the run read: the pull request's head when it was checked out, 40 (or 64)
    /// lowercase hexadecimal characters.
    pub head_sha: String,
    /// The branch the pull request targeted then.
    pub base: String,
    /// For a review: the contract files it touches. Absent on a check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_files: Option<ContractRead>,
}

/// What the runner found of a pull request's contract files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "found", rename_all = "snake_case", deny_unknown_fields)]
pub enum ContractRead {
    /// The files of the list it touches, in the diff's order; none when it touches none.
    Touched { files: Vec<String> },
    /// The branch it targets has no `.thrum/contract-paths`, and it adds none.
    NoList {},
    /// The list or the diff could not be read: why.
    Unknown { reason: String },
}

impl ContractRead {
    /// It touches none of the files its repository lists: the only answer that lets the board
    /// merge it. A repository without a list, or a list the runner could not read,
    /// keeps the merge for staff.
    pub fn touches_none(&self) -> bool {
        matches!(self, ContractRead::Touched { files } if files.is_empty())
    }
}

/// Why a list of pull requests read is malformed. [`check_pull_reads`] reports every one; a
/// pull request is named by its place, from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PullReadError {
    #[error("a check or a review lists at most {MAX_PULL_READS} pull requests it read")]
    TooMany,
    #[error("pull request read {0}: {1} is empty")]
    Empty(u32, &'static str),
    #[error("pull request read {0}: head_sha {1:?} is no commit (40 or 64 lowercase hex digits)")]
    BadSha(u32, String),
    #[error("pull request read {0}: {1} is listed twice")]
    Twice(u32, Url),
    #[error("pull request read {0}: at most {MAX_CONTRACT_FILES} contract files")]
    TooManyContractFiles(u32),
    #[error("pull request read {0}: a contract file's path is empty")]
    EmptyContractFile(u32),
}

/// Whether `sha` names a commit: 40 (SHA-1) or 64 (SHA-256) lowercase hexadecimal digits.
pub fn is_commit(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Every problem with `reads`, in order: the count, then each one's fields.
pub fn check_pull_reads(reads: &[PullRead]) -> Vec<PullReadError> {
    let mut errors = Vec::new();
    if reads.len() > MAX_PULL_READS {
        errors.push(PullReadError::TooMany);
    }
    for (i, r) in reads.iter().enumerate() {
        let n = i as u32 + 1;
        if r.repository.trim().is_empty() {
            errors.push(PullReadError::Empty(n, "repository"));
        }
        if r.base.trim().is_empty() {
            errors.push(PullReadError::Empty(n, "base"));
        }
        if !is_commit(&r.head_sha) {
            errors.push(PullReadError::BadSha(n, r.head_sha.clone()));
        }
        if reads[..i].iter().any(|earlier| earlier.url == r.url) {
            errors.push(PullReadError::Twice(n, r.url.clone()));
        }
        match &r.contract_files {
            Some(ContractRead::Touched { files }) => {
                if files.len() > MAX_CONTRACT_FILES {
                    errors.push(PullReadError::TooManyContractFiles(n));
                }
                if files.iter().any(|f| f.trim().is_empty()) {
                    errors.push(PullReadError::EmptyContractFile(n));
                }
            }
            Some(ContractRead::Unknown { reason }) if reason.trim().is_empty() => {
                errors.push(PullReadError::Empty(n, "contract_files.reason"));
            }
            _ => {}
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn read(url: &str, sha: &str, contract: Option<ContractRead>) -> PullRead {
        PullRead {
            url: url.parse().unwrap(),
            repository: "api".to_owned(),
            head_sha: sha.to_owned(),
            base: "main".to_owned(),
            contract_files: contract,
        }
    }

    #[test]
    fn every_problem_with_a_list_of_reads_is_named() {
        let a = "https://github.com/o/api/pull/1";
        assert_eq!(check_pull_reads(&[read(a, SHA, None)]), []);
        let mut empty = read("https://github.com/o/api/pull/2", "ABC", None);
        empty.repository = " ".to_owned();
        empty.base = String::new();
        assert_eq!(
            check_pull_reads(&[
                read(a, SHA, Some(ContractRead::Touched { files: vec![] })),
                empty,
                read(
                    a,
                    SHA,
                    Some(ContractRead::Touched {
                        files: vec!["a.rs".to_owned(), " ".to_owned()]
                    })
                ),
                read(
                    "https://github.com/o/api/pull/3",
                    SHA,
                    Some(ContractRead::Unknown {
                        reason: String::new()
                    })
                ),
            ]),
            [
                PullReadError::Empty(2, "repository"),
                PullReadError::Empty(2, "base"),
                PullReadError::BadSha(2, "ABC".to_owned()),
                PullReadError::Twice(3, a.parse().unwrap()),
                PullReadError::EmptyContractFile(3),
                PullReadError::Empty(4, "contract_files.reason"),
            ]
        );
        let many: Vec<PullRead> = (1..=MAX_PULL_READS + 1)
            .map(|n| read(&format!("https://github.com/o/api/pull/{n}"), SHA, None))
            .collect();
        assert_eq!(check_pull_reads(&many), [PullReadError::TooMany]);
    }

    #[test]
    fn only_a_list_that_names_no_file_lets_the_board_merge() {
        assert!(ContractRead::Touched { files: vec![] }.touches_none());
        assert!(
            !ContractRead::Touched {
                files: vec!["migrations/1.sql".to_owned()]
            }
            .touches_none()
        );
        assert!(!ContractRead::NoList {}.touches_none());
        assert!(
            !ContractRead::Unknown {
                reason: "git failed".to_owned()
            }
            .touches_none()
        );
    }

    #[test]
    fn a_read_parses_strictly() {
        let r: PullRead = serde_json::from_str(&format!(
            r#"{{"url":"https://github.com/o/api/pull/1","repository":"api","head_sha":"{SHA}",
                "base":"main","contract_files":{{"found":"touched","files":["a.sql"]}}}}"#
        ))
        .unwrap();
        assert_eq!(
            r.contract_files,
            Some(ContractRead::Touched {
                files: vec!["a.sql".to_owned()]
            })
        );
        let none: ContractRead = serde_json::from_str(r#"{"found":"no_list"}"#).unwrap();
        assert_eq!(none, ContractRead::NoList {});
        for bad in [
            r#"{"found":"no_list","files":[]}"#,
            r#"{"found":"touched"}"#,
            r#"{"found":"maybe"}"#,
        ] {
            assert!(serde_json::from_str::<ContractRead>(bad).is_err(), "{bad}");
        }
        assert!(
            serde_json::from_str::<PullRead>(&format!(
                r#"{{"url":"https://github.com/o/api/pull/1","repository":"api",
                    "head_sha":"{SHA}","base":"main","title":"x"}}"#
            ))
            .is_err()
        );
        assert!(is_commit(SHA));
        assert!(is_commit(&"a".repeat(64)));
        assert!(!is_commit(&SHA.to_uppercase()));
        assert!(!is_commit("abc"));
    }
}
