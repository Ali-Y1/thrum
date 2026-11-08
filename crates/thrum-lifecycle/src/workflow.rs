use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{ActorKind, PlacedStation, State, StationKind, StationStep};

/// Tag of the configuration format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum WorkflowSchema {
    #[serde(rename = "workflow/v2")]
    V2,
}

/// Who may file an item. A filed item enters the first column, Plan, and its stations run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Intake {
    /// People only.
    pub filed_by: BTreeSet<ActorKind>,
}

/// One move between two columns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub from: State,
    pub to: State,
    pub moved_by: BTreeSet<ActorKind>,
    /// Stations of `from` whose latest artifact on the item must have passed: approving a
    /// plan waits for one.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[schemars(with = "BTreeSet<PlacedStation>")]
    pub requires: BTreeSet<StationKind>,
    /// A person making it says why; the reason becomes the feedback of the first station
    /// of `to`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reason: bool,
}

/// An org's life cycle: who files, which stations run in each column in what
/// order, and every move between columns with who makes it. Every org has the same
/// [`State`]s; this decides the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub schema: WorkflowSchema,
    pub intake: Intake,
    /// Each column's stations, run in order when an item enters it. A column without an
    /// entry runs none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub stations: BTreeMap<State, Vec<StationStep>>,
    pub moves: Vec<Move>,
}

/// Why a workflow is refused. [`Workflow::validate`] reports every one it finds.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkflowError {
    #[error("intake: nobody may file an item")]
    NobodyFiles,
    #[error("intake: {0} may not file an item; only a reporter, a tester or staff")]
    FiledByNonPerson(ActorKind),
    #[error("{from} → {to}: listed more than once")]
    DuplicateMove { from: State, to: State },
    #[error("{0} → {0}: a move must change the column")]
    SelfLoop(State),
    #[error("{from} → {to}: {from} is terminal, nothing leaves it")]
    FromTerminal { from: State, to: State },
    #[error("{from} → {to}: nobody may make this move")]
    NobodyMoves { from: State, to: State },
    #[error("{from} → {to}: an agent never moves an item; people and the forge do")]
    AgentMoves { from: State, to: State },
    #[error("{from} → {to}: requires {station}, which does not run in {from}")]
    RequiresUnrunStation {
        from: State,
        to: State,
        station: StationKind,
    },
    #[error("the {station} station runs in {first} and {second}; a kind runs in one column")]
    StationInTwoPlaces {
        station: StationKind,
        first: State,
        second: State,
    },
    #[error("{at}: {station}: only the board runs it; no column places it")]
    BoardStation { at: State, station: StationKind },
    #[error("{from} → {to}: requires {station}, which only the board runs")]
    RequiresBoardStation {
        from: State,
        to: State,
        station: StationKind,
    },
    #[error("{at}: {station}: the model is blank; leave it out for the runner's default")]
    BlankModel { at: State, station: StationKind },
    #[error("{at}: {station}: the budget must allow some tokens and some seconds")]
    EmptyBudget { at: State, station: StationKind },
    #[error("{at}: {station}: runner label {label:?} is not lowercase kebab-case")]
    BadRunnerLabel {
        at: State,
        station: StationKind,
        label: String,
    },
    #[error("{0}: moves lead into it, but none reaches it from plan")]
    Unreachable(State),
    #[error("{0}: not terminal, but no move leaves it")]
    DeadEnd(State),
    #[error("{0}: no chain of moves leads from it to close")]
    NoWayOut(State),
}

impl Workflow {
    /// The column a filed item enters.
    pub const FIRST: State = State::Plan;

    /// Every problem with this configuration, or `Ok` when there is none.
    pub fn validate(&self) -> Result<(), Vec<WorkflowError>> {
        let mut errors = Vec::new();
        if self.intake.filed_by.is_empty() {
            errors.push(WorkflowError::NobodyFiles);
        }
        for actor in &self.intake.filed_by {
            if !actor.is_person() {
                errors.push(WorkflowError::FiledByNonPerson(*actor));
            }
        }
        self.check_stations(&mut errors);
        self.check_moves(&mut errors);
        self.check_graph(&mut errors);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    fn check_stations(&self, errors: &mut Vec<WorkflowError>) {
        let mut placed: BTreeMap<StationKind, State> = BTreeMap::new();
        for (&at, steps) in &self.stations {
            for step in steps {
                let station = step.station;
                if station.is_board_run() {
                    errors.push(WorkflowError::BoardStation { at, station });
                }
                if step.model.as_deref().is_some_and(|m| m.trim().is_empty()) {
                    errors.push(WorkflowError::BlankModel { at, station });
                }
                if step.budget.tokens == 0 || step.budget.seconds == 0 {
                    errors.push(WorkflowError::EmptyBudget { at, station });
                }
                for label in &step.runner_labels {
                    if !is_kebab(label) {
                        errors.push(WorkflowError::BadRunnerLabel {
                            at,
                            station,
                            label: label.clone(),
                        });
                    }
                }
                match placed.get(&station) {
                    Some(&first) => errors.push(WorkflowError::StationInTwoPlaces {
                        station,
                        first,
                        second: at,
                    }),
                    None => {
                        placed.insert(station, at);
                    }
                }
            }
        }
    }

    fn check_moves(&self, errors: &mut Vec<WorkflowError>) {
        let mut seen = BTreeSet::new();
        for m in &self.moves {
            let (from, to) = (m.from, m.to);
            if !seen.insert((from, to)) {
                errors.push(WorkflowError::DuplicateMove { from, to });
            }
            if from == to {
                errors.push(WorkflowError::SelfLoop(from));
            }
            if from.is_terminal() {
                errors.push(WorkflowError::FromTerminal { from, to });
            }
            if m.moved_by.is_empty() {
                errors.push(WorkflowError::NobodyMoves { from, to });
            }
            if m.moved_by.contains(&ActorKind::Agent) {
                errors.push(WorkflowError::AgentMoves { from, to });
            }
            for station in &m.requires {
                if station.is_board_run() {
                    errors.push(WorkflowError::RequiresBoardStation {
                        from,
                        to,
                        station: *station,
                    });
                } else if self.step(from, *station).is_none() {
                    errors.push(WorkflowError::RequiresUnrunStation {
                        from,
                        to,
                        station: *station,
                    });
                }
            }
        }
    }

    /// Every column moves touch must be reachable from Plan, and every reachable column must
    /// lead on to Close. Columns no move touches are unused, which is allowed.
    fn check_graph(&self, errors: &mut Vec<WorkflowError>) {
        let mut forward: BTreeMap<State, Vec<State>> = BTreeMap::new();
        let mut backward: BTreeMap<State, Vec<State>> = BTreeMap::new();
        let mut touched = BTreeSet::from([Workflow::FIRST]);
        for m in &self.moves {
            forward.entry(m.from).or_default().push(m.to);
            backward.entry(m.to).or_default().push(m.from);
            touched.insert(m.from);
            touched.insert(m.to);
        }
        let reachable = closure([Workflow::FIRST], &forward);
        let terminals = State::ALL.into_iter().filter(|s| s.is_terminal());
        let can_finish = closure(terminals, &backward);
        for state in touched {
            if !reachable.contains(&state) {
                errors.push(WorkflowError::Unreachable(state));
            } else if !state.is_terminal() && !forward.contains_key(&state) {
                errors.push(WorkflowError::DeadEnd(state));
            } else if !can_finish.contains(&state) {
                errors.push(WorkflowError::NoWayOut(state));
            }
        }
    }

    /// The stations of `column`, in the order they run.
    pub fn stations_in(&self, column: State) -> &[StationStep] {
        self.stations.get(&column).map_or(&[], Vec::as_slice)
    }

    /// Where `station` runs in `column`: its place and its step.
    pub fn step(&self, column: State, station: StationKind) -> Option<(usize, &StationStep)> {
        self.stations_in(column)
            .iter()
            .enumerate()
            .find(|(_, s)| s.station == station)
    }

    /// The column `station` runs in.
    pub fn column_of(&self, station: StationKind) -> Option<State> {
        self.stations
            .iter()
            .find(|(_, steps)| steps.iter().any(|s| s.station == station))
            .map(|(column, _)| *column)
    }

    /// The moves that leave `from`.
    pub fn moves_from(&self, from: State) -> impl Iterator<Item = &Move> {
        self.moves.iter().filter(move |m| m.from == from)
    }

    /// The move from `from` to `to`, when the workflow has it.
    pub fn move_between(&self, from: State, to: State) -> Option<&Move> {
        self.moves.iter().find(|m| m.from == from && m.to == to)
    }
}

fn is_kebab(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && !label.contains("--")
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn closure(
    start: impl IntoIterator<Item = State>,
    edges: &BTreeMap<State, Vec<State>>,
) -> BTreeSet<State> {
    let mut seen: BTreeSet<State> = BTreeSet::new();
    let mut queue: Vec<State> = start.into_iter().collect();
    while let Some(state) = queue.pop() {
        if seen.insert(state) {
            if let Some(next) = edges.get(&state) {
                queue.extend(next.iter().copied());
            }
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Budget;
    use State::*;

    fn budget() -> Budget {
        Budget {
            tokens: 1_000,
            seconds: 60,
            usd_micros: 10_000,
        }
    }

    fn step(station: StationKind) -> StationStep {
        StationStep {
            station,
            runner_labels: BTreeSet::new(),
            budget: budget(),
            model: None,
            effort: None,
        }
    }

    fn mv(from: State, to: State, by: &[ActorKind]) -> Move {
        Move {
            from,
            to,
            moved_by: by.iter().copied().collect(),
            requires: BTreeSet::new(),
            reason: false,
        }
    }

    fn minimal() -> Workflow {
        Workflow {
            schema: WorkflowSchema::V2,
            intake: Intake {
                filed_by: BTreeSet::from([ActorKind::Staff]),
            },
            stations: BTreeMap::from([(Plan, vec![step(StationKind::Plan)])]),
            moves: vec![mv(Plan, Close, &[ActorKind::Staff])],
        }
    }

    fn errors_of(w: &Workflow) -> Vec<WorkflowError> {
        w.validate().err().unwrap_or_default()
    }

    #[test]
    fn minimal_and_standard_workflows_are_valid() {
        assert_eq!(minimal().validate(), Ok(()));
        assert_eq!(Workflow::standard().validate(), Ok(()));
    }

    #[test]
    fn intake_needs_people() {
        let mut w = minimal();
        w.intake.filed_by.clear();
        assert_eq!(errors_of(&w), [WorkflowError::NobodyFiles]);
        w.intake.filed_by = BTreeSet::from([ActorKind::Forge]);
        assert_eq!(
            errors_of(&w),
            [WorkflowError::FiledByNonPerson(ActorKind::Forge)]
        );
    }

    #[test]
    fn move_shape_errors() {
        let mut w = minimal();
        w.moves.push(mv(Plan, Close, &[ActorKind::Staff]));
        w.moves.push(mv(Plan, Plan, &[ActorKind::Staff]));
        w.moves.push(mv(Close, Plan, &[ActorKind::Staff]));
        w.moves.push(mv(Plan, Spec, &[]));
        w.moves.push(mv(Spec, Close, &[ActorKind::Agent]));
        assert_eq!(
            errors_of(&w),
            [
                WorkflowError::DuplicateMove {
                    from: Plan,
                    to: Close
                },
                WorkflowError::SelfLoop(Plan),
                WorkflowError::FromTerminal {
                    from: Close,
                    to: Plan
                },
                WorkflowError::NobodyMoves {
                    from: Plan,
                    to: Spec
                },
                WorkflowError::AgentMoves {
                    from: Spec,
                    to: Close
                },
            ]
        );
    }

    #[test]
    fn the_board_runs_sort_and_no_column_places_it() {
        let mut w = minimal();
        w.stations.insert(Spec, vec![step(StationKind::Sort)]);
        w.moves[0].requires.insert(StationKind::Sort);
        let first = (w.moves[0].from, w.moves[0].to);
        assert_eq!(
            errors_of(&w),
            [
                WorkflowError::BoardStation {
                    at: Spec,
                    station: StationKind::Sort
                },
                WorkflowError::RequiresBoardStation {
                    from: first.0,
                    to: first.1,
                    station: StationKind::Sort
                },
            ]
        );
        assert!(!StationKind::ALL.contains(&StationKind::Sort));
        assert_eq!(
            crate::PlacedStation::try_from(StationKind::Sort),
            Err(StationKind::Sort)
        );
        for kind in StationKind::ALL {
            let placed = crate::PlacedStation::try_from(kind).unwrap();
            assert_eq!(StationKind::from(placed), kind);
            assert_eq!(
                serde_json::to_value(placed).unwrap(),
                serde_json::to_value(kind).unwrap()
            );
        }
    }

    #[test]
    fn station_errors() {
        let mut w = minimal();
        let mut odd = step(StationKind::Build);
        odd.model = Some(" ".to_owned());
        odd.budget.tokens = 0;
        odd.runner_labels = BTreeSet::from(["Build".to_owned()]);
        w.stations.insert(Spec, vec![step(StationKind::Spec), odd]);
        w.stations.insert(Build, vec![step(StationKind::Spec)]);
        assert_eq!(
            errors_of(&w),
            [
                WorkflowError::BlankModel {
                    at: Spec,
                    station: StationKind::Build
                },
                WorkflowError::EmptyBudget {
                    at: Spec,
                    station: StationKind::Build
                },
                WorkflowError::BadRunnerLabel {
                    at: Spec,
                    station: StationKind::Build,
                    label: "Build".to_owned()
                },
                WorkflowError::StationInTwoPlaces {
                    station: StationKind::Spec,
                    first: Spec,
                    second: Build
                },
            ]
        );
    }

    #[test]
    fn a_required_station_runs_in_the_column_left() {
        let mut w = minimal();
        let mut approve = mv(Plan, Spec, &[ActorKind::Staff]);
        approve.requires = BTreeSet::from([StationKind::Plan, StationKind::Spec]);
        w.moves.push(approve);
        w.moves.push(mv(Spec, Close, &[ActorKind::Staff]));
        assert_eq!(
            errors_of(&w),
            [WorkflowError::RequiresUnrunStation {
                from: Plan,
                to: Spec,
                station: StationKind::Spec
            }]
        );
    }

    #[test]
    fn graph_errors() {
        let mut w = minimal();
        w.moves.push(mv(Review, Close, &[ActorKind::Staff]));
        w.moves.push(mv(Plan, Spec, &[ActorKind::Staff]));
        w.moves.push(mv(Plan, Build, &[ActorKind::Staff]));
        w.moves.push(mv(Build, Test, &[ActorKind::Staff]));
        w.moves.push(mv(Test, Build, &[ActorKind::Staff]));
        assert_eq!(
            errors_of(&w),
            [
                WorkflowError::DeadEnd(Spec),
                WorkflowError::NoWayOut(Build),
                WorkflowError::Unreachable(Review),
                WorkflowError::NoWayOut(Test),
            ]
        );
    }

    #[test]
    fn where_stations_run() {
        let w = Workflow::standard();
        let kinds =
            |c| -> Vec<StationKind> { w.stations_in(c).iter().map(|s| s.station).collect() };
        assert_eq!(kinds(Plan), [StationKind::Triage, StationKind::Plan]);
        assert_eq!(kinds(Review), [StationKind::Check, StationKind::Review]);
        assert_eq!(w.step(Review, StationKind::Review).map(|(i, _)| i), Some(1));
        assert_eq!(w.step(Plan, StationKind::Review), None);
        assert_eq!(w.column_of(StationKind::Verify), Some(Test));
        assert!(w.move_between(Test, Build).is_some_and(|m| m.reason));
    }

    #[test]
    fn kebab_labels() {
        for ok in ["build", "stage-access", "gpu2"] {
            assert!(is_kebab(ok), "{ok}");
        }
        for bad in ["", "-a", "a-", "a--b", "Build", "a_b"] {
            assert!(!is_kebab(bad), "{bad}");
        }
    }

    #[test]
    fn json_round_trip_and_unknown_fields_refused() {
        let w = Workflow::standard();
        let json = serde_json::to_value(&w).unwrap();
        assert_eq!(json["schema"], "workflow/v2");
        assert!(json["stations"]["plan"].is_array());
        let back: Workflow = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back, w);
        let mut extra = json;
        extra["gates"] = serde_json::json!([]);
        assert!(serde_json::from_value::<Workflow>(extra).is_err());
    }
}
