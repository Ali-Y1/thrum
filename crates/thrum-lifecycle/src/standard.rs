//! The standard life cycle: the workflow a new org starts from.

use std::collections::{BTreeMap, BTreeSet};

use crate::ActorKind::{Forge, Reporter, Staff, Tester};
use crate::State::{Build, Close, Plan, Review, Ship, Spec, Test};
use crate::StationKind;
use crate::{ActorKind, Budget, Intake, Move, State, StationStep, Workflow, WorkflowSchema};

impl Workflow {
    /// The standard life cycle. Budgets and runner labels are first guesses, to tune.
    ///
    /// - Plan: the chat validates the report, then the plan is written; staff approve it.
    /// - Spec: the spec; staff approve it.
    /// - Build: the build's branch and draft pull request.
    /// - Review: the pull request is ready; the check, then the review.
    /// - Test: merged, so on stage; the verification, then a tester passes or fails it.
    /// - Ship: the release notes; the release carries it to Close as done.
    /// - Close: the end; the close station writes why for an item that will not be done.
    pub fn standard() -> Workflow {
        use StationKind as K;
        let stations = BTreeMap::from([
            (Plan, vec![step(K::Triage), step(K::Plan)]),
            (Spec, vec![step(K::Spec)]),
            (Build, vec![step(K::Build)]),
            (Review, vec![step(K::Check), step(K::Review)]),
            (Test, vec![step(K::Verify)]),
            (Ship, vec![step(K::Release)]),
            (Close, vec![step(K::Close)]),
        ]);
        let mut moves = vec![
            approve(Plan, Spec, K::Plan),
            approve(Spec, Build, K::Spec),
            back(Spec, Plan),
            back(Build, Spec),
            mv(Build, Review, &[Forge, Staff]),
            mv(Review, Build, &[Forge, Staff]),
            mv(Review, Test, &[Forge, Staff]),
            mv(Test, Ship, &[Tester, Staff]),
            Move {
                reason: true,
                ..mv(Test, Build, &[Tester, Staff])
            },
            mv(Ship, Close, &[Forge, Staff]),
        ];
        for from in [Plan, Spec, Build, Review, Test] {
            moves.push(Move {
                reason: true,
                ..mv(from, Close, &[Staff])
            });
        }
        Workflow {
            schema: WorkflowSchema::V2,
            intake: Intake {
                filed_by: actors(&[Reporter, Tester, Staff]),
            },
            stations,
            moves,
        }
    }
}

fn actors(list: &[ActorKind]) -> BTreeSet<ActorKind> {
    list.iter().copied().collect()
}

fn mv(from: State, to: State, by: &[ActorKind]) -> Move {
    Move {
        from,
        to,
        moved_by: actors(by),
        requires: BTreeSet::new(),
        reason: false,
    }
}

/// Staff approve what `station` wrote: the move waits for its latest artifact to pass.
fn approve(from: State, to: State, station: StationKind) -> Move {
    Move {
        requires: BTreeSet::from([station]),
        ..mv(from, to, &[Staff])
    }
}

/// Staff take an item back a column, saying what should change.
fn back(from: State, to: State) -> Move {
    Move {
        reason: true,
        ..mv(from, to, &[Staff])
    }
}

fn budget(station: StationKind) -> Budget {
    use StationKind::*;
    let (tokens, seconds, usd_micros) = match station {
        // Tokens count what the model read, cached reads included: an agent exploring two
        // repositories reads a few million (SB-1's plan read 1.9 M for $1.76).
        // A conversation: the seconds are its whole length, the reporter's typing included.
        Triage => (4_000_000, 3_600, 4_000_000),
        Plan => (4_000_000, 1_200, 3_000_000),
        Spec => (5_000_000, 1_200, 4_000_000),
        Build => (30_000_000, 3_600, 20_000_000),
        Check => (5_000_000, 1_800, 4_000_000),
        Review => (5_000_000, 1_200, 4_000_000),
        Verify => (4_000_000, 1_800, 3_000_000),
        Release | Close => (1_000_000, 300, 500_000),
        // Never placed in a column; one decision call reads about 1.5 k tokens.
        Sort => (100_000, 20, 10_000),
    };
    Budget {
        tokens,
        seconds,
        usd_micros,
    }
}

fn labels(station: StationKind) -> BTreeSet<String> {
    let names: &[&str] = match station {
        StationKind::Check => &["build"],
        StationKind::Build => &["build", "push"],
        StationKind::Verify => &["stage-access"],
        _ => &[],
    };
    names.iter().map(|s| (*s).to_owned()).collect()
}

fn step(station: StationKind) -> StationStep {
    StationStep {
        station,
        runner_labels: labels(station),
        budget: budget(station),
        model: None,
        effort: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_column_is_used_and_every_station_runs_once() {
        let w = Workflow::standard();
        for state in State::ALL {
            assert!(
                w.moves.iter().any(|m| m.from == state || m.to == state),
                "{state} unused"
            );
        }
        for kind in StationKind::ALL {
            assert!(w.column_of(kind).is_some(), "{kind} never runs");
        }
    }

    #[test]
    fn every_open_column_can_be_closed_by_staff_with_a_reason() {
        let w = Workflow::standard();
        for state in State::ALL {
            if state.is_terminal() || state == Ship {
                continue;
            }
            let m = w
                .move_between(state, Close)
                .unwrap_or_else(|| panic!("{state}"));
            assert!(m.moved_by.contains(&Staff) && m.reason, "{state}");
        }
    }
}
