//! Items split into parts : what a "blocked
//! by" link waits for, how a parent follows its parts, and which stations run on which.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Outcome, State, StationKind};

/// Where an item stands: its column, and how it ended once closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    pub state: State,
    pub outcome: Option<Outcome>,
}

impl Standing {
    pub fn open(state: State) -> Standing {
        Standing {
            state,
            outcome: None,
        }
    }

    pub fn closed(outcome: Outcome) -> Standing {
        Standing {
            state: State::Close,
            outcome: Some(outcome),
        }
    }

    /// It shipped.
    pub fn is_done(self) -> bool {
        self.state == State::Close && self.outcome == Some(Outcome::Done)
    }

    /// It will not be done.
    pub fn is_wont_do(self) -> bool {
        self.state == State::Close && self.outcome != Some(Outcome::Done)
    }

    /// Merged: on stage or past it.
    pub fn is_merged(self) -> bool {
        matches!(self.state, State::Test | State::Ship) || self.is_done()
    }
}

/// What a "blocked by" link waits for: how far its blocker must get.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Until {
    /// Merged: in Test, Ship, or done.
    Merged,
    /// A tester passed it: in Ship, or done.
    Verified,
    /// The release holding it is tagged: done.
    Released,
}

impl Until {
    pub const ALL: [Until; 3] = [Until::Merged, Until::Verified, Until::Released];

    pub fn as_str(self) -> &'static str {
        match self {
            Until::Merged => "merged",
            Until::Verified => "verified",
            Until::Released => "released",
        }
    }

    /// Whether a blocker standing at `at` got where the link waits for. One that will not be
    /// done never does.
    pub fn reached_by(self, at: Standing) -> bool {
        match self {
            Until::Merged => at.is_merged(),
            Until::Verified => at.state == State::Ship || at.is_done(),
            Until::Released => at.is_done(),
        }
    }

    /// A part may wait for a sibling only to be merged: parts are tested and shipped with
    /// their parent, so a sibling never gets further before the waiting part is done.
    pub fn allowed_between_parts(self) -> bool {
        self == Until::Merged
    }
}

impl fmt::Display for Until {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What a "blocked by" link waits for: to build on its blocker, a `stack`, or for
/// the blocker to get to a column, as [`Until`] says.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum WaitFor {
    /// A part builds on an earlier part of the same item: in the same repository it starts
    /// once that part's build passed, on its branch; in another repository at once.
    Stack,
    /// Merged: in Test, Ship, or done.
    Merged,
    /// A tester passed it: in Ship, or done.
    Verified,
    /// The release holding it is tagged: done.
    Released,
}

impl WaitFor {
    pub const ALL: [WaitFor; 4] = [
        WaitFor::Stack,
        WaitFor::Merged,
        WaitFor::Verified,
        WaitFor::Released,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            WaitFor::Stack => "stack",
            WaitFor::Merged => "merged",
            WaitFor::Verified => "verified",
            WaitFor::Released => "released",
        }
    }

    /// The column the blocker must reach; `None` for a stack.
    pub fn until(self) -> Option<Until> {
        match self {
            WaitFor::Stack => None,
            WaitFor::Merged => Some(Until::Merged),
            WaitFor::Verified => Some(Until::Verified),
            WaitFor::Released => Some(Until::Released),
        }
    }

    /// Whether a blocker standing at `at` no longer holds the waiting item. `built`: the
    /// blocker's build passed; `same_repository`: both are parts of one item in one
    /// repository. A stack across repositories holds nothing: git does not tie them. A stack
    /// on a part that will not be done is never reached, as no wait on one is.
    pub fn reached_by(self, at: Standing, built: bool, same_repository: bool) -> bool {
        match self.until() {
            Some(until) => until.reached_by(at),
            None => !same_repository || at.is_merged() || (built && !at.is_wont_do()),
        }
    }

    /// Parts of one item wait for a sibling to be built on or merged only: they are tested
    /// and shipped with their parent.
    pub fn allowed_between_parts(self) -> bool {
        matches!(self, WaitFor::Stack | WaitFor::Merged)
    }
}

impl From<Until> for WaitFor {
    fn from(until: Until) -> WaitFor {
        match until {
            Until::Merged => WaitFor::Merged,
            Until::Verified => WaitFor::Verified,
            Until::Released => WaitFor::Released,
        }
    }
}

impl fmt::Display for WaitFor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a parent standing at `parent` goes after one of its parts moved, or `None` when
/// it stays. Parts that will not be done do not count; with none left the parent waits for
/// staff. A parent failed in Test waits in Build until a part goes back to work.
pub fn parent_follows(parent: Standing, parts: &[Standing]) -> Option<Standing> {
    let open: Vec<Standing> = parts.iter().copied().filter(|p| !p.is_wont_do()).collect();
    if open.is_empty() {
        return None;
    }
    let all_merged = open.iter().all(|p| p.is_merged());
    let all_done = open.iter().all(|p| p.is_done());
    match parent.state {
        State::Build if all_merged => Some(Standing::open(State::Test)),
        State::Test | State::Ship if !all_merged => Some(Standing::open(State::Build)),
        State::Ship if all_done => Some(Standing::closed(Outcome::Done)),
        _ => None,
    }
}

/// Where a part at `part` goes when its parent reached `parent`, or `None` when it stays:
/// shipped with it, closed with it.
pub fn part_follows(parent: Standing, part: Standing) -> Option<Standing> {
    match (parent.state, part.state) {
        (State::Ship, State::Test) => Some(Standing::open(State::Ship)),
        (State::Close, p) if parent.is_wont_do() && !p.is_terminal() => {
            Some(Standing::closed(Outcome::WontDo))
        }
        _ => None,
    }
}

/// Whether a person may move a parent with parts from `from` to `to`: a tester passes or
/// fails it, staff close it. The rest follows its parts.
pub fn person_may_move_parent(from: State, to: State) -> bool {
    matches!(
        (from, to),
        (State::Test, State::Ship) | (State::Test, State::Build) | (_, State::Close)
    ) && from != State::Ship
}

impl StationKind {
    /// Build, check and review work on a pull request, so they run on a part, never on a
    /// parent with parts.
    pub fn runs_on_part(self) -> bool {
        matches!(
            self,
            StationKind::Build | StationKind::Check | StationKind::Review
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use State::*;

    fn at(state: State) -> Standing {
        Standing::open(state)
    }

    fn done() -> Standing {
        Standing::closed(Outcome::Done)
    }

    fn wont() -> Standing {
        Standing::closed(Outcome::WontDo)
    }

    #[test]
    fn until_reached() {
        assert!(Until::Merged.reached_by(at(Test)));
        assert!(Until::Merged.reached_by(done()));
        assert!(!Until::Merged.reached_by(at(Review)));
        assert!(!Until::Merged.reached_by(wont()));
        assert!(!Until::Verified.reached_by(at(Test)));
        assert!(Until::Verified.reached_by(at(Ship)));
        assert!(!Until::Released.reached_by(at(Ship)));
        assert!(Until::Released.reached_by(done()));
        for u in Until::ALL {
            let json = serde_json::to_string(&u).unwrap();
            assert_eq!(json, format!("\"{}\"", u.as_str()));
        }
        assert!(Until::Merged.allowed_between_parts());
        assert!(!Until::Verified.allowed_between_parts());
    }

    #[test]
    fn wait_for_reached() {
        // A stack in one repository waits for the blocker's build; across repositories it
        // holds nothing.
        assert!(!WaitFor::Stack.reached_by(at(Build), false, true));
        assert!(WaitFor::Stack.reached_by(at(Build), true, true));
        assert!(WaitFor::Stack.reached_by(at(Build), false, false));
        assert!(WaitFor::Stack.reached_by(at(Test), false, true));
        assert!(!WaitFor::Stack.reached_by(wont(), true, true));
        for u in Until::ALL {
            let w = WaitFor::from(u);
            assert_eq!(w.until(), Some(u));
            assert_eq!(w.as_str(), u.as_str());
            for at in [at(Build), at(Test), at(Ship), done(), wont()] {
                assert_eq!(w.reached_by(at, true, true), u.reached_by(at));
            }
        }
        assert_eq!(WaitFor::Stack.until(), None);
        for w in WaitFor::ALL {
            let json = serde_json::to_string(&w).unwrap();
            assert_eq!(json, format!("\"{}\"", w.as_str()));
        }
        assert!(WaitFor::Stack.allowed_between_parts());
        assert!(WaitFor::Merged.allowed_between_parts());
        assert!(!WaitFor::Released.allowed_between_parts());
    }

    #[test]
    fn a_parent_goes_to_test_with_its_last_merged_part() {
        assert_eq!(parent_follows(at(Build), &[at(Build), at(Review)]), None);
        assert_eq!(parent_follows(at(Build), &[at(Test), at(Review)]), None);
        assert_eq!(
            parent_follows(at(Build), &[at(Test), at(Test)]),
            Some(at(Test))
        );
        // A part that will not be done does not hold the parent back; all of them is for staff.
        assert_eq!(
            parent_follows(at(Build), &[at(Test), wont()]),
            Some(at(Test))
        );
        assert_eq!(parent_follows(at(Build), &[wont(), wont()]), None);
    }

    #[test]
    fn a_parent_goes_back_to_build_with_a_part() {
        assert_eq!(
            parent_follows(at(Test), &[at(Test), at(Build)]),
            Some(at(Build))
        );
        assert_eq!(
            parent_follows(at(Ship), &[at(Ship), at(Review)]),
            Some(at(Build))
        );
        assert_eq!(parent_follows(at(Test), &[at(Test), at(Test)]), None);
    }

    #[test]
    fn a_parent_is_done_once_shipped_and_every_part_done() {
        assert_eq!(parent_follows(at(Test), &[done(), done()]), None);
        assert_eq!(parent_follows(at(Ship), &[done(), at(Ship)]), None);
        assert_eq!(parent_follows(at(Ship), &[done(), done()]), Some(done()));
        assert_eq!(parent_follows(done(), &[done()]), None);
        assert_eq!(parent_follows(wont(), &[at(Build)]), None);
    }

    #[test]
    fn parts_follow_a_shipped_or_dropped_parent() {
        assert_eq!(part_follows(at(Ship), at(Test)), Some(at(Ship)));
        assert_eq!(part_follows(at(Ship), done()), None);
        assert_eq!(part_follows(wont(), at(Review)), Some(wont()));
        assert_eq!(part_follows(wont(), done()), None);
        assert_eq!(part_follows(done(), at(Ship)), None);
        assert_eq!(part_follows(at(Test), at(Test)), None);
    }

    #[test]
    fn people_move_a_parent_only_where_its_parts_cannot() {
        assert!(person_may_move_parent(Test, Ship));
        assert!(person_may_move_parent(Test, Build));
        assert!(person_may_move_parent(Build, Close));
        assert!(
            !person_may_move_parent(Ship, Close),
            "the release closes it"
        );
        assert!(!person_may_move_parent(Build, Review));
        assert!(!person_may_move_parent(Build, Spec));
        let on_parts: Vec<StationKind> = StationKind::ALL
            .into_iter()
            .filter(|k| k.runs_on_part())
            .collect();
        assert_eq!(
            on_parts,
            [StationKind::Build, StationKind::Check, StationKind::Review]
        );
    }
}
