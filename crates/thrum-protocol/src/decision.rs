//! Decisions: what a station asks staff to choose, and what they chose.
//!
//! - [`Decision`]: one question an `artifact/v3` asks, with its options. On a `needs_human`
//!   artifact it is *blocking* (the item waits for the answers); on a passing plan or spec
//!   it is *open* (staff answer it before they approve). Whether it blocks follows from the
//!   verdict, never from a flag.
//! - [`DecisionMade`]: one answered decision, as a `job/v3` carries it to every later
//!   station on the item.
//! - [`Answered`]: a decision the person answered in the session that asked it:
//!   an artifact from a person's session may carry their answer with the question, and the
//!   board records the decision answered, never open.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thrum_lifecycle::StationKind;

/// The most decisions one artifact asks.
pub const MAX_DECISIONS: usize = 10;
/// The most options one decision offers.
pub const MAX_OPTIONS: usize = 6;

/// A question a station asks staff, with the choices it sees and the one it recommends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// Short kebab-case, unique in the artifact: `adr-number`.
    pub id: String,
    /// One sentence.
    pub question: String,
    /// What depends on the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Between 1 and 6, at least 2 unless `other` is allowed.
    pub options: Vec<DecisionOption>,
    /// A free-text answer is allowed besides the options.
    #[serde(default = "other_by_default")]
    pub other: bool,
    /// The person's answer, given in the session that asked: only on an artifact
    /// from a person's session. Absent, the decision is asked of staff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<Answered>,
}

impl Decision {
    /// Whether staff still answer it: it carries no answer of the session that asked it.
    pub fn is_open(&self) -> bool {
        self.answered.is_none()
    }

    /// The option `answered` chose, by its label (trimmed), if it names one.
    pub fn chosen(&self) -> Option<usize> {
        let answer = self.answered.as_ref()?.answer.trim();
        self.options.iter().position(|o| o.label.trim() == answer)
    }
}

/// What the person answered in their session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    /// An option's label, as offered, or the person's own answer when `other` allows it.
    pub answer: String,
    /// What the person added to their answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn other_by_default() -> bool {
    true
}

/// One choice a decision offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionOption {
    pub label: String,
    /// What choosing it leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
    /// The station's recommendation; at most one option of a decision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}

/// An answered decision of the item (or of the part's parent), as a `job/v3` carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionMade {
    /// The station that asked it.
    pub station: StationKind,
    pub question: String,
    /// The chosen option's label, or the person's own answer.
    pub answer: String,
    /// What the person added to their answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Why a list of decisions is malformed. [`check_decisions`] reports every one; a decision
/// is named by its place, from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecisionError {
    #[error("an artifact asks at most {MAX_DECISIONS} decisions")]
    TooMany,
    #[error("decision {0}: its {1} is empty")]
    Empty(u32, &'static str),
    #[error("decision {0}: its id {1:?} is not kebab-case (a-z, 0-9 and single dashes)")]
    BadId(u32, String),
    #[error("decision {0}: the id {1:?} is already an earlier decision's")]
    DuplicateId(u32, String),
    #[error("decision {0}: it offers {1} options; between 1 and {MAX_OPTIONS}")]
    Options(u32, usize),
    #[error("decision {0}: without a free-text answer it offers at least two options")]
    OneOptionWithoutOther(u32),
    #[error("decision {0}: more than one option is recommended")]
    TwoRecommended(u32),
    #[error("decision {0}: its answer is none of its options, and it allows no answer of its own")]
    AnswerNotAnOption(u32),
}

/// Every problem with `decisions`, in order: the count, then each decision's id, question,
/// why, options and their texts.
pub fn check_decisions(decisions: &[Decision]) -> Vec<DecisionError> {
    let mut errors = Vec::new();
    if decisions.len() > MAX_DECISIONS {
        errors.push(DecisionError::TooMany);
    }
    let mut ids = BTreeSet::new();
    for (i, d) in decisions.iter().enumerate() {
        let n = i as u32 + 1;
        if d.id.trim().is_empty() {
            errors.push(DecisionError::Empty(n, "id"));
        } else if !is_kebab_case(&d.id) {
            errors.push(DecisionError::BadId(n, d.id.clone()));
        } else if !ids.insert(d.id.as_str()) {
            errors.push(DecisionError::DuplicateId(n, d.id.clone()));
        }
        if d.question.trim().is_empty() {
            errors.push(DecisionError::Empty(n, "question"));
        }
        if d.why.as_ref().is_some_and(|w| w.trim().is_empty()) {
            errors.push(DecisionError::Empty(n, "why"));
        }
        match d.options.len() {
            0 => errors.push(DecisionError::Options(n, 0)),
            1 if !d.other => errors.push(DecisionError::OneOptionWithoutOther(n)),
            count if count > MAX_OPTIONS => errors.push(DecisionError::Options(n, count)),
            _ => {}
        }
        if d.options.iter().any(|o| o.label.trim().is_empty()) {
            errors.push(DecisionError::Empty(n, "options[].label"));
        }
        if d.options
            .iter()
            .any(|o| o.effect.as_ref().is_some_and(|e| e.trim().is_empty()))
        {
            errors.push(DecisionError::Empty(n, "options[].effect"));
        }
        if d.options.iter().filter(|o| o.recommended).count() > 1 {
            errors.push(DecisionError::TwoRecommended(n));
        }
        if let Some(a) = &d.answered {
            if a.answer.trim().is_empty() {
                errors.push(DecisionError::Empty(n, "answered.answer"));
            } else if !d.other && d.chosen().is_none() {
                errors.push(DecisionError::AnswerNotAnOption(n));
            }
            if a.note.as_ref().is_some_and(|t| t.trim().is_empty()) {
                errors.push(DecisionError::Empty(n, "answered.note"));
            }
        }
    }
    errors
}

/// `adr-number`: lowercase letters and digits in words joined by single dashes.
pub fn is_kebab_case(text: &str) -> bool {
    !text.is_empty()
        && text.split('-').all(|w| {
            !w.is_empty()
                && w.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kebab_case() {
        for ok in ["adr-number", "a", "step-2", "x1-y2-z3"] {
            assert!(is_kebab_case(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "Adr", "a_b", "a b", "ä"] {
            assert!(!is_kebab_case(bad), "{bad}");
        }
    }
}
