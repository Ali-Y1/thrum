//! Duplicates: every report is an item, and triage (or staff) decides that one
//! duplicates another, its original. What the board then does depends on where the original
//! stands: an open one, or one closed as won't do, takes the report in and the report closes
//! as won't do; one closed as done did not hold its fix, so the report is a possible
//! regression and stays open.

use crate::{Standing, State};

/// One end of a duplicate: its key, whether it is an epic (which stands in no column), the
/// item it is a part of, whether it is split into parts, and where it stands (`None` for an
/// epic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DuplicateEnd<'a> {
    pub key: &'a str,
    pub epic: bool,
    pub part_of: Option<&'a str>,
    pub split: bool,
    pub standing: Option<Standing>,
}

/// Why an item may not be ruled a duplicate of another. [`check_duplicate`] reports every
/// one, in this order.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DuplicateError {
    #[error("{item} is an epic: an epic duplicates nothing")]
    ItemEpic { item: String },
    #[error("{item} is a part of {parent}: rule on {parent}")]
    ItemPart { item: String, parent: String },
    #[error("{item} is split into parts: close it instead")]
    ItemSplit { item: String },
    #[error("{item} is closed already")]
    ItemClosed { item: String },
    #[error("{item} cannot duplicate itself")]
    Itself { item: String },
    #[error("{original} is an epic: name the member the report is about")]
    OriginalEpic { original: String },
    #[error("{original} is a part of {parent}: name {parent}")]
    OriginalPart { original: String, parent: String },
}

/// What ruling an item a duplicate of an original standing at `standing` leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ruling {
    /// The original is open (Ship included: its fix is on the way), or was closed as won't do:
    /// the item closes as won't do, a duplicate of it.
    Close,
    /// The original was closed as done: its fix may not have held. The item stays open, a
    /// follow-up of it, for staff.
    Regression,
}

/// The ruling for an original standing at `standing`.
pub fn ruling(standing: Standing) -> Ruling {
    if standing.is_done() {
        Ruling::Regression
    } else {
        Ruling::Close
    }
}

/// Whether `item` may be ruled a duplicate of `original`, every broken rule at once, in a
/// stable order: the item is an epic, a part, split, or closed; it names itself; the original
/// is an epic or a part.
pub fn check_duplicate(
    item: &DuplicateEnd,
    original: &DuplicateEnd,
) -> Result<(), Vec<DuplicateError>> {
    let mut errors = Vec::new();
    let key = || item.key.to_owned();
    if item.epic {
        errors.push(DuplicateError::ItemEpic { item: key() });
    }
    if let Some(parent) = item.part_of {
        errors.push(DuplicateError::ItemPart {
            item: key(),
            parent: parent.to_owned(),
        });
    }
    if item.split {
        errors.push(DuplicateError::ItemSplit { item: key() });
    }
    if item.standing.is_some_and(|s| s.state == State::Close) {
        errors.push(DuplicateError::ItemClosed { item: key() });
    }
    if item.key == original.key {
        errors.push(DuplicateError::Itself { item: key() });
    }
    if original.epic {
        errors.push(DuplicateError::OriginalEpic {
            original: original.key.to_owned(),
        });
    }
    if let Some(parent) = original.part_of {
        errors.push(DuplicateError::OriginalPart {
            original: original.key.to_owned(),
            parent: parent.to_owned(),
        });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Outcome;

    fn end(key: &'static str, standing: Standing) -> DuplicateEnd<'static> {
        DuplicateEnd {
            key,
            epic: false,
            part_of: None,
            split: false,
            standing: Some(standing),
        }
    }

    #[test]
    fn the_original_decides_the_ruling() {
        for state in [
            State::Plan,
            State::Spec,
            State::Build,
            State::Review,
            State::Test,
            State::Ship,
        ] {
            assert_eq!(ruling(Standing::open(state)), Ruling::Close, "{state}");
        }
        assert_eq!(ruling(Standing::closed(Outcome::WontDo)), Ruling::Close);
        assert_eq!(ruling(Standing::closed(Outcome::Done)), Ruling::Regression);
    }

    #[test]
    fn an_open_item_duplicates_another_item() {
        let item = end("SB-9", Standing::open(State::Plan));
        for original in [
            Standing::open(State::Build),
            Standing::closed(Outcome::Done),
            Standing::closed(Outcome::WontDo),
        ] {
            assert_eq!(check_duplicate(&item, &end("SB-4", original)), Ok(()));
        }
    }

    #[test]
    fn every_broken_rule_at_once() {
        let item = DuplicateEnd {
            key: "SB-9.1",
            epic: false,
            part_of: Some("SB-9"),
            split: false,
            standing: Some(Standing::closed(Outcome::Done)),
        };
        let original = DuplicateEnd {
            key: "SB-9.1",
            epic: true,
            part_of: None,
            split: false,
            standing: None,
        };
        let errors = check_duplicate(&item, &original).unwrap_err();
        assert_eq!(
            errors,
            [
                DuplicateError::ItemPart {
                    item: "SB-9.1".to_owned(),
                    parent: "SB-9".to_owned(),
                },
                DuplicateError::ItemClosed {
                    item: "SB-9.1".to_owned()
                },
                DuplicateError::Itself {
                    item: "SB-9.1".to_owned()
                },
                DuplicateError::OriginalEpic {
                    original: "SB-9.1".to_owned()
                },
            ]
        );
        assert_eq!(
            errors[0].to_string(),
            "SB-9.1 is a part of SB-9: rule on SB-9"
        );
        let split = DuplicateEnd {
            split: true,
            ..end("SB-9", Standing::open(State::Build))
        };
        let part = DuplicateEnd {
            part_of: Some("SB-4"),
            ..end("SB-4.2", Standing::open(State::Build))
        };
        assert_eq!(
            check_duplicate(&split, &part).unwrap_err(),
            [
                DuplicateError::ItemSplit {
                    item: "SB-9".to_owned()
                },
                DuplicateError::OriginalPart {
                    original: "SB-4.2".to_owned(),
                    parent: "SB-4".to_owned(),
                },
            ]
        );
    }
}
