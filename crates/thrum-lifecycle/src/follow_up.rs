//! Follow-ups: a problem found once an item shipped is a new bug that points at it,
//! its origin. A shipped item is never reopened: Ship moves only to Close, and Close is
//! terminal. An item still in Test fails back to Build instead, and one closed as won't do
//! shipped nothing.

use crate::{Outcome, Standing, State};

/// The item a follow-up would point at: its key, whether it is an epic (which stands in no
/// column), the item it is a part of, and where it stands (`None` for an epic).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FollowUpOrigin<'a> {
    pub key: &'a str,
    pub epic: bool,
    pub part_of: Option<&'a str>,
    pub standing: Option<Standing>,
}

/// Why no follow-up may point at an item. [`check_follow_up`] reports every one, in this
/// order.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FollowUpError {
    #[error("{origin} is an epic: report the problem on the member it is about")]
    Epic { origin: String },
    #[error("{origin} is a part of {parent}: report the problem on {parent}")]
    Part { origin: String, parent: String },
    #[error(
        "{origin} is in {state}: a problem is reported this way once an item is in Ship or \
         closed as done; until then, say what is wrong in its conversation"
    )]
    NotShipped { origin: String, state: State },
    #[error("{origin} was closed as won't do: nothing of it shipped; file a new item instead")]
    WontDo { origin: String },
}

/// Whether an item standing at `standing` may be followed up: it is in Ship, or closed as
/// done. The apps show "Report a problem with this" then (`can_follow_up`).
pub fn may_follow_up(standing: Standing) -> bool {
    standing.state == State::Ship || standing.is_done()
}

/// Whether a follow-up may point at `origin`, every broken rule at once, in a stable order:
/// it is an epic; it is a part (the problem is its item's); it is not in Ship or closed as
/// done (still on its way, or closed as won't do).
pub fn check_follow_up(origin: &FollowUpOrigin) -> Result<(), Vec<FollowUpError>> {
    let mut errors = Vec::new();
    let key = || origin.key.to_owned();
    if origin.epic {
        errors.push(FollowUpError::Epic { origin: key() });
    }
    if let Some(parent) = origin.part_of {
        errors.push(FollowUpError::Part {
            origin: key(),
            parent: parent.to_owned(),
        });
    }
    match origin.standing {
        Some(s) if may_follow_up(s) => {}
        Some(s) if s.state == State::Close && s.outcome != Some(Outcome::Done) => {
            errors.push(FollowUpError::WontDo { origin: key() });
        }
        Some(s) => errors.push(FollowUpError::NotShipped {
            origin: key(),
            state: s.state,
        }),
        // An epic, reported above.
        None => {}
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

    fn item(standing: Standing) -> FollowUpOrigin<'static> {
        FollowUpOrigin {
            key: "SB-12",
            epic: false,
            part_of: None,
            standing: Some(standing),
        }
    }

    #[test]
    fn only_a_shipped_or_released_item_is_followed_up() {
        assert_eq!(check_follow_up(&item(Standing::open(State::Ship))), Ok(()));
        assert_eq!(
            check_follow_up(&item(Standing::closed(Outcome::Done))),
            Ok(())
        );
        for state in [
            State::Plan,
            State::Spec,
            State::Build,
            State::Review,
            State::Test,
        ] {
            assert!(!may_follow_up(Standing::open(state)));
            assert_eq!(
                check_follow_up(&item(Standing::open(state))),
                Err(vec![FollowUpError::NotShipped {
                    origin: "SB-12".to_owned(),
                    state,
                }])
            );
        }
        assert!(!may_follow_up(Standing::closed(Outcome::WontDo)));
        assert_eq!(
            check_follow_up(&item(Standing::closed(Outcome::WontDo))),
            Err(vec![FollowUpError::WontDo {
                origin: "SB-12".to_owned()
            }])
        );
    }

    #[test]
    fn an_epic_or_a_part_is_never_an_origin() {
        let epic = FollowUpOrigin {
            key: "SB-30",
            epic: true,
            part_of: None,
            standing: None,
        };
        assert_eq!(
            check_follow_up(&epic),
            Err(vec![FollowUpError::Epic {
                origin: "SB-30".to_owned()
            }])
        );
        let part = FollowUpOrigin {
            key: "SB-12.1",
            epic: false,
            part_of: Some("SB-12"),
            standing: Some(Standing::open(State::Build)),
        };
        let errors = check_follow_up(&part).unwrap_err();
        assert_eq!(
            errors,
            [
                FollowUpError::Part {
                    origin: "SB-12.1".to_owned(),
                    parent: "SB-12".to_owned(),
                },
                FollowUpError::NotShipped {
                    origin: "SB-12.1".to_owned(),
                    state: State::Build,
                },
            ]
        );
        assert_eq!(
            errors[0].to_string(),
            "SB-12.1 is a part of SB-12: report the problem on SB-12"
        );
    }
}
