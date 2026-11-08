//! Epics: an item of kind `epic` groups a project's items under one goal, while
//! each member keeps its own life cycle. An epic runs no stations and stands in no column:
//! it is open until every member is closed, then done, unless staff closed it by hand as
//! won't do.
//!
//! - [`check_membership`]: whether an item may join an epic, every broken rule at once.
//! - [`EpicState`]: where an epic stands, derived from its members ([`EpicState::of`]).
//! - [`plan_epic_move`]: closing an epic as won't do, or reopening it, by hand.
//! - [`Progress`]: its members counted per column, closed, held and working.
//! - [`check_space`]: whether an item may move to another space, every broken rule at once.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Standing, State};

/// Where an epic stands. Not a column.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum EpicState {
    /// Some member is not closed yet, or it has none.
    Open,
    /// Every member is closed. Derived, never stored.
    Done,
    /// Staff closed it by hand: it will not be done. Stored.
    WontDo,
}

impl EpicState {
    pub const ALL: [EpicState; 3] = [EpicState::Open, EpicState::Done, EpicState::WontDo];

    pub fn as_str(self) -> &'static str {
        match self {
            EpicState::Open => "open",
            EpicState::Done => "done",
            EpicState::WontDo => "wont_do",
        }
    }

    /// The state of an epic whose members stand at `members`: won't do when staff closed it
    /// (`wont_do`), else done once every member is closed, else open. An epic with no members
    /// is open.
    pub fn of(wont_do: bool, members: &[Standing]) -> EpicState {
        if wont_do {
            EpicState::WontDo
        } else if !members.is_empty() && members.iter().all(|m| m.state.is_terminal()) {
            EpicState::Done
        } else {
            EpicState::Open
        }
    }

    /// A done epic opened again by itself: a member reopened or was added. Only then does the
    /// board say so on the epic's timeline (`epic_reopened` with `because`).
    pub fn reopened(before: EpicState, after: EpicState) -> bool {
        before == EpicState::Done && after == EpicState::Open
    }
}

impl fmt::Display for EpicState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What staff ask of an epic: the only two moves it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EpicMove {
    /// Close it as won't do, with a reason.
    Close,
    /// Reopen an epic closed as won't do.
    Open,
}

impl EpicMove {
    pub fn as_str(self) -> &'static str {
        match self {
            EpicMove::Close => "close",
            EpicMove::Open => "open",
        }
    }

    /// The move staff may make on an epic standing at `state`: close it as won't do while it
    /// is open or done, reopen it while it is closed as won't do.
    pub fn from_state(state: EpicState) -> EpicMove {
        match state {
            EpicState::Open | EpicState::Done => EpicMove::Close,
            EpicState::WontDo => EpicMove::Open,
        }
    }

    /// Whether the person must say why.
    pub fn needs_reason(self) -> bool {
        self == EpicMove::Close
    }
}

/// Why a move of an epic is refused. [`plan_epic_move`] reports every one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EpicMoveError {
    #[error("the epic is closed as won't do already")]
    AlreadyWontDo,
    #[error("the epic is {0}: only an epic closed as won't do is reopened")]
    NotClosed(EpicState),
    #[error("closing an epic as won't do needs a reason")]
    ReasonRequired,
}

/// Whether staff may make `to` on an epic standing at `state`, with `reason`: every problem
/// at once, the state's first. Closing as won't do takes an open or a done epic; reopening, one
/// closed as won't do.
pub fn plan_epic_move(
    state: EpicState,
    to: EpicMove,
    reason: Option<&str>,
) -> Result<(), Vec<EpicMoveError>> {
    let mut errors = Vec::new();
    match (to, state) {
        (EpicMove::Close, EpicState::WontDo) => errors.push(EpicMoveError::AlreadyWontDo),
        (EpicMove::Open, EpicState::Open | EpicState::Done) => {
            errors.push(EpicMoveError::NotClosed(state));
        }
        _ => {}
    }
    if to.needs_reason() && reason.is_none_or(|r| r.trim().is_empty()) {
        errors.push(EpicMoveError::ReasonRequired);
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// One side of a membership link, as the rules see it: the epic, or the item that joins it.
/// `org` and `project` are opaque: equal means the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Linked<'a> {
    pub key: &'a str,
    /// It is an item of kind `epic`.
    pub epic: bool,
    /// The item it is a part of.
    pub part_of: Option<&'a str>,
    /// The epic it belongs to.
    pub in_epic: Option<&'a str>,
    /// An epic that staff closed as won't do.
    pub wont_do: bool,
    pub org: &'a str,
    pub project: &'a str,
    /// Its space; `None`: internal. Opaque like `org`.
    pub space: Option<&'a str>,
}

/// A broken membership rule. [`check_membership`] reports every one, in this order.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MembershipError {
    #[error("{target} is not an epic")]
    NotAnEpic { target: String },
    #[error("{item} is an epic: an epic does not belong to another")]
    Nesting { item: String },
    #[error("{item} is a part of {parent}: {parent} joins the epic instead")]
    Part { item: String, parent: String },
    #[error(
        "{item} already belongs to {epic}: give a reason to move it, or take it out of {epic} \
         first"
    )]
    AlreadyInEpic { item: String, epic: String },
    #[error("{item} is in another org than {epic}")]
    OtherOrg { item: String, epic: String },
    #[error("{item} is in another project than {epic}: an epic's members are its project's")]
    OtherProject { item: String, epic: String },
    #[error(
        "{item} is in another space than {epic}: an epic in a space holds that space's items \
         and internal ones"
    )]
    OtherSpace { item: String, epic: String },
    #[error("{epic} is closed as won't do: reopen it first")]
    WontDo { epic: String },
}

/// Whether `item` may join `epic`, every broken rule at once, in a stable order: the target is
/// not an epic; the item is an epic itself (no nesting); the item is a part (its item joins
/// instead); it already belongs to another epic (at most one); it is in another org, or in
/// another project (an org's projects are its own, so another org is not also another
/// project); it is in another space than an epic that has one (a space's epic holds
/// that space's items and internal ones); the epic is closed as won't do (reopen it first). An item already in `epic` breaks
/// none: joining again changes nothing. `moving`: staff gave a reason to move the item from
/// the epic it is in, so rule 4 does not hold it.
pub fn check_membership(
    epic: &Linked,
    item: &Linked,
    moving: bool,
) -> Result<(), Vec<MembershipError>> {
    let mut errors = Vec::new();
    let (target, member) = (epic.key.to_owned(), item.key.to_owned());
    if !epic.epic {
        errors.push(MembershipError::NotAnEpic {
            target: target.clone(),
        });
    }
    if item.epic {
        errors.push(MembershipError::Nesting {
            item: member.clone(),
        });
    }
    if let Some(parent) = item.part_of {
        errors.push(MembershipError::Part {
            item: member.clone(),
            parent: parent.to_owned(),
        });
    }
    if let Some(other) = item.in_epic.filter(|e| *e != epic.key && !moving) {
        errors.push(MembershipError::AlreadyInEpic {
            item: member.clone(),
            epic: other.to_owned(),
        });
    }
    if item.org != epic.org {
        errors.push(MembershipError::OtherOrg {
            item: member.clone(),
            epic: target.clone(),
        });
    } else {
        if item.project != epic.project {
            errors.push(MembershipError::OtherProject {
                item: member.clone(),
                epic: target.clone(),
            });
        }
        if epic.epic && epic.space.is_some() && item.space.is_some() && item.space != epic.space {
            errors.push(MembershipError::OtherSpace {
                item: member,
                epic: target.clone(),
            });
        }
    }
    if epic.epic && epic.wont_do {
        errors.push(MembershipError::WontDo { epic: target });
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// One item as the space rules see it: its key and its space (`None`: internal; opaque, equal
/// means the same).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spaced<'a> {
    pub key: &'a str,
    pub space: Option<&'a str>,
}

/// Why an item may not move to a space. [`check_space`] reports every one, in this order.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpaceError {
    #[error("{item} is a part of {parent}: a part is in its item's space; set {parent}'s")]
    Part { item: String, parent: String },
    #[error(
        "{item} belongs to {epic}, an epic in another space: take it out of {epic} first, or \
         make it internal"
    )]
    EpicElsewhere { item: String, epic: String },
    #[error(
        "{member} is in another space: {epic} may hold only its own space's items and internal \
         ones; take {member} out first"
    )]
    MemberElsewhere { epic: String, member: String },
}

/// Whether `item` may move to space `to` (`None`: internal), every broken rule at once, in a
/// stable order: it is a part (a part is in its item's space); it belongs to `epic`,
/// which has another space, and `to` is not internal; it is an epic and some of `members` are
/// in a space other than `to`, one problem per member in the order given. Making an item
/// internal breaks no rule but the first.
pub fn check_space(
    item: &Spaced,
    part_of: Option<&str>,
    to: Option<&str>,
    epic: Option<&Spaced>,
    members: &[Spaced],
) -> Result<(), Vec<SpaceError>> {
    let mut errors = Vec::new();
    if let Some(parent) = part_of {
        errors.push(SpaceError::Part {
            item: item.key.to_owned(),
            parent: parent.to_owned(),
        });
    }
    if let (Some(to), Some(epic)) = (to, epic) {
        if epic.space.is_some_and(|s| s != to) {
            errors.push(SpaceError::EpicElsewhere {
                item: item.key.to_owned(),
                epic: epic.key.to_owned(),
            });
        }
    }
    if let Some(to) = to {
        for m in members {
            if m.space.is_some_and(|s| s != to) {
                errors.push(SpaceError::MemberElsewhere {
                    epic: item.key.to_owned(),
                    member: m.key.to_owned(),
                });
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// What the progress of an epic counts of one member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemberFacts {
    pub standing: Standing,
    /// A station holds it, or one of its parts: its last run needed a person, failed or
    /// errored.
    pub held: bool,
    /// A station is queued or running on it, or on one of its parts.
    pub working: bool,
    /// It, or one of its parts, waits for the person reading the epic and no station works on
    /// it: the board decides it per reader with [`crate::WaitsOn::needs`].
    pub needs_you: bool,
}

/// An epic's open members per column. Close is never here: closed members are counted as
/// done or won't do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OpenByState {
    pub plan: u32,
    pub spec: u32,
    pub build: u32,
    pub review: u32,
    pub test: u32,
    pub ship: u32,
}

impl OpenByState {
    /// The count in `state`; 0 for Close.
    pub fn get(&self, state: State) -> u32 {
        match state {
            State::Plan => self.plan,
            State::Spec => self.spec,
            State::Build => self.build,
            State::Review => self.review,
            State::Test => self.test,
            State::Ship => self.ship,
            State::Close => 0,
        }
    }

    fn add(&mut self, state: State) {
        let slot = match state {
            State::Plan => &mut self.plan,
            State::Spec => &mut self.spec,
            State::Build => &mut self.build,
            State::Review => &mut self.review,
            State::Test => &mut self.test,
            State::Ship => &mut self.ship,
            State::Close => return,
        };
        *slot += 1;
    }
}

/// How far an epic got, derived from its members on every read: "3 of 10 closed, 2 in Build,
/// 1 held".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Progress {
    pub total: u32,
    pub closed_done: u32,
    pub closed_wont_do: u32,
    pub by_state: OpenByState,
    /// Open members a station holds.
    pub held: u32,
    /// Open members a station works on.
    pub working: u32,
    /// Open members that wait for the person reading it.
    pub needs_you: u32,
}

impl Progress {
    pub fn of(members: &[MemberFacts]) -> Progress {
        let mut p = Progress {
            total: u32::try_from(members.len()).unwrap_or(u32::MAX),
            ..Progress::default()
        };
        for m in members {
            if m.standing.is_done() {
                p.closed_done += 1;
            } else if m.standing.is_wont_do() {
                p.closed_wont_do += 1;
            } else {
                p.by_state.add(m.standing.state);
                p.held += u32::from(m.held);
                p.working += u32::from(m.working);
                p.needs_you += u32::from(m.needs_you);
            }
        }
        p
    }

    /// The members that are closed, done or won't do.
    pub fn closed(&self) -> u32 {
        self.closed_done + self.closed_wont_do
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Outcome;

    fn at(state: State) -> Standing {
        Standing::open(state)
    }

    fn done() -> Standing {
        Standing::closed(Outcome::Done)
    }

    fn wont() -> Standing {
        Standing::closed(Outcome::WontDo)
    }

    fn side<'a>(key: &'a str, epic: bool) -> Linked<'a> {
        Linked {
            key,
            epic,
            part_of: None,
            in_epic: None,
            wont_do: false,
            org: "SB",
            project: "main",
            space: None,
        }
    }

    #[test]
    fn an_epic_is_open_until_every_member_is_closed() {
        assert_eq!(EpicState::of(false, &[]), EpicState::Open, "no members");
        assert_eq!(
            EpicState::of(false, &[done(), at(State::Build)]),
            EpicState::Open
        );
        assert_eq!(EpicState::of(false, &[done(), wont()]), EpicState::Done);
        assert_eq!(EpicState::of(true, &[done()]), EpicState::WontDo);
        assert_eq!(EpicState::of(true, &[]), EpicState::WontDo);
        for s in EpicState::ALL {
            let json = serde_json::to_string(&s).unwrap();
            assert_eq!(json, format!("\"{}\"", s.as_str()));
        }
    }

    #[test]
    fn a_done_epic_reopens_when_a_member_reopens_or_is_added() {
        let before = EpicState::of(false, &[done(), done()]);
        // A member goes back to work.
        let after = EpicState::of(false, &[done(), at(State::Build)]);
        assert!(EpicState::reopened(before, after));
        // A member is added that is not closed.
        let added = EpicState::of(false, &[done(), done(), at(State::Plan)]);
        assert!(EpicState::reopened(before, added));
        // A closed member added keeps it done; an open epic does not "reopen".
        let closed_added = EpicState::of(false, &[done(), done(), wont()]);
        assert!(!EpicState::reopened(before, closed_added));
        assert!(!EpicState::reopened(EpicState::Open, EpicState::Open));
        // Won't do is by hand only.
        assert!(!EpicState::reopened(EpicState::WontDo, EpicState::Open));
    }

    #[test]
    fn staff_close_an_open_epic_and_reopen_a_wont_do_one() {
        use EpicMoveError::*;
        assert_eq!(
            plan_epic_move(EpicState::Open, EpicMove::Close, Some("Dropped")),
            Ok(())
        );
        assert_eq!(
            plan_epic_move(EpicState::Open, EpicMove::Close, Some(" ")),
            Err(vec![ReasonRequired])
        );
        // A done epic may be closed as won't do too.
        assert_eq!(
            plan_epic_move(EpicState::Done, EpicMove::Close, Some("Superseded")),
            Ok(())
        );
        assert_eq!(
            plan_epic_move(EpicState::Done, EpicMove::Close, None),
            Err(vec![ReasonRequired])
        );
        assert_eq!(
            plan_epic_move(EpicState::WontDo, EpicMove::Close, Some("again")),
            Err(vec![AlreadyWontDo])
        );
        assert_eq!(
            plan_epic_move(EpicState::WontDo, EpicMove::Open, None),
            Ok(())
        );
        assert_eq!(
            plan_epic_move(EpicState::Open, EpicMove::Open, None),
            Err(vec![NotClosed(EpicState::Open)])
        );
        assert_eq!(
            plan_epic_move(EpicState::Done, EpicMove::Open, Some("why")),
            Err(vec![NotClosed(EpicState::Done)])
        );
        assert_eq!(EpicMove::from_state(EpicState::Open), EpicMove::Close);
        assert_eq!(EpicMove::from_state(EpicState::Done), EpicMove::Close);
        assert_eq!(EpicMove::from_state(EpicState::WontDo), EpicMove::Open);
        assert_eq!(
            NotClosed(EpicState::Done).to_string(),
            "the epic is done: only an epic closed as won't do is reopened"
        );
    }

    #[test]
    fn an_item_joins_one_epic_of_its_own_project() {
        let epic = side("SB-25", true);
        assert_eq!(check_membership(&epic, &side("SB-4", false), false), Ok(()));
        // Joining the epic it is in again breaks nothing.
        let member = Linked {
            in_epic: Some("SB-25"),
            ..side("SB-4", false)
        };
        assert_eq!(check_membership(&epic, &member, false), Ok(()));
        // In another epic: refused, unless staff move it with a reason.
        let elsewhere = Linked {
            in_epic: Some("SB-30"),
            ..side("SB-4", false)
        };
        let rule4 = MembershipError::AlreadyInEpic {
            item: "SB-4".to_owned(),
            epic: "SB-30".to_owned(),
        };
        assert_eq!(
            check_membership(&epic, &elsewhere, false),
            Err(vec![rule4.clone()])
        );
        assert_eq!(
            rule4.to_string(),
            "SB-4 already belongs to SB-30: give a reason to move it, or take it out of SB-30 first"
        );
        assert_eq!(check_membership(&epic, &elsewhere, true), Ok(()));
    }

    #[test]
    fn every_broken_membership_rule_is_reported_in_order() {
        use MembershipError::*;
        // Everything wrong at once: the target is a bug, the item a part that is an epic
        // (impossible on a board, which the rules do not need to know), already elsewhere,
        // in another project.
        let target = Linked {
            project: "web",
            ..side("SB-3", false)
        };
        let item = Linked {
            epic: true,
            part_of: Some("SB-11"),
            in_epic: Some("SB-30"),
            ..side("SB-11.1", false)
        };
        assert_eq!(
            check_membership(&target, &item, false),
            Err(vec![
                NotAnEpic {
                    target: "SB-3".to_owned()
                },
                Nesting {
                    item: "SB-11.1".to_owned()
                },
                Part {
                    item: "SB-11.1".to_owned(),
                    parent: "SB-11".to_owned()
                },
                AlreadyInEpic {
                    item: "SB-11.1".to_owned(),
                    epic: "SB-30".to_owned()
                },
                OtherProject {
                    item: "SB-11.1".to_owned(),
                    epic: "SB-3".to_owned()
                },
            ])
        );
        // Another org is not also another project; a won't-do epic is refused last.
        let epic = Linked {
            org: "XX",
            project: "other",
            wont_do: true,
            ..side("XX-1", true)
        };
        assert_eq!(
            check_membership(&epic, &side("SB-4", false), true),
            Err(vec![
                OtherOrg {
                    item: "SB-4".to_owned(),
                    epic: "XX-1".to_owned()
                },
                WontDo {
                    epic: "XX-1".to_owned()
                },
            ])
        );
        assert_eq!(
            Part {
                item: "SB-11.1".to_owned(),
                parent: "SB-11".to_owned()
            }
            .to_string(),
            "SB-11.1 is a part of SB-11: SB-11 joins the epic instead"
        );
    }

    #[test]
    fn an_epic_in_a_space_holds_its_space_and_internal_items() {
        let epic = Linked {
            space: Some("acme"),
            ..side("SB-50", true)
        };
        let of = |space| Linked {
            space,
            ..side("SB-4", false)
        };
        assert_eq!(check_membership(&epic, &of(Some("acme")), false), Ok(()));
        assert_eq!(check_membership(&epic, &of(None), false), Ok(()));
        let other = MembershipError::OtherSpace {
            item: "SB-4".to_owned(),
            epic: "SB-50".to_owned(),
        };
        assert_eq!(
            check_membership(&epic, &of(Some("globex")), false),
            Err(vec![other.clone()])
        );
        assert_eq!(
            other.to_string(),
            "SB-4 is in another space than SB-50: an epic in a space holds that space's items \
             and internal ones"
        );
        // An internal epic holds any space's items.
        assert_eq!(
            check_membership(&side("SB-25", true), &of(Some("globex")), false),
            Ok(())
        );
        // In order: after another project, before won't do.
        let closed = Linked {
            wont_do: true,
            ..epic
        };
        let elsewhere = Linked {
            project: "web",
            ..of(Some("globex"))
        };
        assert_eq!(
            check_membership(&closed, &elsewhere, false),
            Err(vec![
                MembershipError::OtherProject {
                    item: "SB-4".to_owned(),
                    epic: "SB-50".to_owned()
                },
                other,
                MembershipError::WontDo {
                    epic: "SB-50".to_owned()
                },
            ])
        );
    }

    #[test]
    fn an_item_moves_space_unless_a_part_or_its_epic_says_no() {
        use SpaceError::*;
        let item = Spaced {
            key: "SB-4",
            space: None,
        };
        let epic = |space| Spaced {
            key: "SB-50",
            space,
        };
        // Free: no epic, an internal epic, the epic's own space, internal.
        assert_eq!(check_space(&item, None, Some("acme"), None, &[]), Ok(()));
        assert_eq!(
            check_space(&item, None, Some("acme"), Some(&epic(None)), &[]),
            Ok(())
        );
        assert_eq!(
            check_space(&item, None, Some("acme"), Some(&epic(Some("acme"))), &[]),
            Ok(())
        );
        assert_eq!(
            check_space(&item, None, None, Some(&epic(Some("acme"))), &[]),
            Ok(())
        );
        assert_eq!(
            check_space(&item, None, Some("globex"), Some(&epic(Some("acme"))), &[]),
            Err(vec![EpicElsewhere {
                item: "SB-4".to_owned(),
                epic: "SB-50".to_owned()
            }])
        );
        // An epic: every member of another space is named; internal members never are.
        let members = [
            Spaced {
                key: "SB-1",
                space: Some("acme"),
            },
            Spaced {
                key: "SB-2",
                space: None,
            },
            Spaced {
                key: "SB-3",
                space: Some("globex"),
            },
            Spaced {
                key: "SB-5",
                space: Some("initech"),
            },
        ];
        let e = epic(None);
        assert_eq!(
            check_space(&e, None, Some("acme"), None, &members),
            Err(vec![
                MemberElsewhere {
                    epic: "SB-50".to_owned(),
                    member: "SB-3".to_owned()
                },
                MemberElsewhere {
                    epic: "SB-50".to_owned(),
                    member: "SB-5".to_owned()
                },
            ])
        );
        assert_eq!(check_space(&e, None, None, None, &members), Ok(()));
        // A part: refused, even to internal; listed first.
        let part = Spaced {
            key: "SB-11.1",
            space: Some("acme"),
        };
        assert_eq!(
            check_space(&part, Some("SB-11"), None, None, &[]),
            Err(vec![Part {
                item: "SB-11.1".to_owned(),
                parent: "SB-11".to_owned()
            }])
        );
        assert_eq!(
            Part {
                item: "SB-11.1".to_owned(),
                parent: "SB-11".to_owned()
            }
            .to_string(),
            "SB-11.1 is a part of SB-11: a part is in its item's space; set SB-11's"
        );
    }

    #[test]
    fn progress_counts_members_per_state() {
        let facts = |standing, held, working| MemberFacts {
            standing,
            held,
            working,
            needs_you: held,
        };
        let p = Progress::of(&[
            facts(done(), false, false),
            facts(done(), false, false),
            facts(wont(), false, false),
            facts(at(State::Build), false, true),
            facts(at(State::Build), true, false),
            facts(at(State::Plan), false, false),
            facts(at(State::Spec), false, true),
            facts(at(State::Review), false, false),
            facts(at(State::Test), false, false),
            facts(at(State::Ship), false, false),
        ]);
        assert_eq!(
            p,
            Progress {
                total: 10,
                closed_done: 2,
                closed_wont_do: 1,
                by_state: OpenByState {
                    plan: 1,
                    spec: 1,
                    build: 2,
                    review: 1,
                    test: 1,
                    ship: 1,
                },
                held: 1,
                working: 2,
                needs_you: 1,
            }
        );
        assert_eq!(p.closed(), 3);
        assert_eq!(p.by_state.get(State::Build), 2);
        assert_eq!(p.by_state.get(State::Close), 0);
        // A closed member is never held, working or waiting for anyone.
        let closed = Progress::of(&[facts(done(), true, true)]);
        assert_eq!((closed.held, closed.working, closed.needs_you), (0, 0, 0));
        assert_eq!(
            serde_json::to_value(Progress::of(&[])).unwrap(),
            serde_json::json!({
                "total": 0, "closed_done": 0, "closed_wont_do": 0,
                "by_state": { "plan": 0, "spec": 0, "build": 0, "review": 0, "test": 0, "ship": 0 },
                "held": 0, "working": 0, "needs_you": 0,
            })
        );
    }
}
