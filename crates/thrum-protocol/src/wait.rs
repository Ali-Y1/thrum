//! What a plan or a spec says its item's build waits for.
//!
//! - [`WaitAsk`]: one item of the org this one builds on, how far it must get, and why. A
//!   passing plan or spec lists them in its `artifact/v3` (`waits_for`); the board applies each
//!   as a "blocked by" link, set by the agent, shown to staff and theirs to drop.
//! - [`check_waits`]: every problem with a list of them, in order.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thrum_lifecycle::Until;

use crate::ItemKey;

/// The most waits one plan or spec declares.
pub const MAX_WAITS: usize = 10;

/// The most characters of a wait's reason: one line staff read on the item.
pub const WAIT_REASON_MAX_CHARS: usize = 300;

/// An item this one's build waits for, as a plan or spec declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitAsk {
    /// The item, or one of its parts, in the same org; never the artifact's own item or one
    /// of its parts.
    pub key: ItemKey,
    /// How far it must get before this item's build starts.
    pub until: Until,
    /// What of it this item builds on, in one line: what staff read before they keep or drop
    /// the wait.
    pub reason: String,
}

/// Why a list of waits is malformed. [`check_waits`] reports every one; a wait is named by its
/// place, from 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WaitError {
    #[error("a plan or spec declares at most {MAX_WAITS} waits")]
    TooMany,
    #[error("wait {0}: its reason is empty")]
    NoReason(u32),
    #[error("wait {0}: its reason is {1} characters; at most {WAIT_REASON_MAX_CHARS}")]
    ReasonTooLong(u32, usize),
    #[error("wait {0}: {1} is the item itself")]
    Itself(u32, ItemKey),
    #[error("wait {0}: {1} is a part of the item itself; parts wait through a spec's parts")]
    OwnPart(u32, ItemKey),
    #[error("wait {0}: {1} is named twice")]
    Twice(u32, ItemKey),
}

/// Every problem with the `waits` an artifact of `item` declares, in order: the count, then
/// each wait's fields.
pub fn check_waits(item: &ItemKey, waits: &[WaitAsk]) -> Vec<WaitError> {
    let mut errors = Vec::new();
    if waits.len() > MAX_WAITS {
        errors.push(WaitError::TooMany);
    }
    // The item a part belongs to, else the item: a wait names neither it nor a part of it.
    let own = item.parent().unwrap_or_else(|| item.clone());
    for (i, w) in waits.iter().enumerate() {
        let n = i as u32 + 1;
        if w.reason.trim().is_empty() {
            errors.push(WaitError::NoReason(n));
        }
        let chars = w.reason.chars().count();
        if chars > WAIT_REASON_MAX_CHARS {
            errors.push(WaitError::ReasonTooLong(n, chars));
        }
        if w.key == own {
            errors.push(WaitError::Itself(n, w.key.clone()));
        } else if w.key.parent().as_ref() == Some(&own) {
            errors.push(WaitError::OwnPart(n, w.key.clone()));
        }
        if waits[..i].iter().any(|earlier| earlier.key == w.key) {
            errors.push(WaitError::Twice(n, w.key.clone()));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(key: &str, reason: &str) -> WaitAsk {
        WaitAsk {
            key: key.parse().unwrap(),
            until: Until::Merged,
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn every_problem_with_a_list_of_waits_is_named() {
        let item: ItemKey = "AC-56".parse().unwrap();
        assert_eq!(
            check_waits(
                &item,
                &[wait("AC-40", "It extends AC-40's hotel list endpoint.")]
            ),
            []
        );
        let long = "x".repeat(WAIT_REASON_MAX_CHARS + 1);
        assert_eq!(
            check_waits(
                &item,
                &[
                    wait("AC-40", " "),
                    wait("AC-56", "itself"),
                    wait("AC-56.2", "its own part"),
                    wait("AC-40", &long),
                    wait("AC-41.1", "another item's part is fine"),
                ]
            ),
            [
                WaitError::NoReason(1),
                WaitError::Itself(2, "AC-56".parse().unwrap()),
                WaitError::OwnPart(3, "AC-56.2".parse().unwrap()),
                WaitError::ReasonTooLong(4, WAIT_REASON_MAX_CHARS + 1),
                WaitError::Twice(4, "AC-40".parse().unwrap()),
            ]
        );
        let many: Vec<WaitAsk> = (1..=MAX_WAITS + 1)
            .map(|n| wait(&format!("AC-{n}"), "needed"))
            .collect();
        assert_eq!(check_waits(&item, &many), [WaitError::TooMany]);
    }

    #[test]
    fn a_wait_reads_strictly() {
        let w: WaitAsk = serde_json::from_str(
            r#"{"key":"AC-40","until":"verified","reason":"Its migration must be on stage."}"#,
        )
        .unwrap();
        assert_eq!(w.until, Until::Verified);
        for bad in [
            r#"{"key":"AC-40","until":"stack","reason":"x"}"#,
            r#"{"key":"AC-40","reason":"x"}"#,
            r#"{"key":"AC-40","until":"merged","reason":"x","why":"y"}"#,
            r#"{"key":"ac 40","until":"merged","reason":"x"}"#,
        ] {
            assert!(serde_json::from_str::<WaitAsk>(bad).is_err(), "{bad}");
        }
    }
}
