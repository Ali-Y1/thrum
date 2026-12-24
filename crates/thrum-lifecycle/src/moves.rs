use crate::{ActorKind, Outcome, State, StationKind, Workflow};

/// A move the workflow allows `actor` to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovePlan {
    pub from: State,
    pub to: State,
    /// Stations of `from` whose latest artifact on the item must have passed first.
    pub requires: Vec<StationKind>,
    /// The person making it must say why.
    pub reason: bool,
    /// How the item ends, when the move closes it.
    pub outcome: Option<Outcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoveError {
    #[error("{from} → {to} is not a move in this workflow")]
    NoSuchMove { from: State, to: State },
    #[error("{actor} may not move an item from {from} to {to}")]
    NotPermitted {
        actor: ActorKind,
        from: State,
        to: State,
    },
    #[error("{0} may not file an item")]
    MayNotFile(ActorKind),
    #[error("{from} → {to} waits for a passed {station} artifact")]
    RequirementNotMet {
        from: State,
        to: State,
        station: StationKind,
    },
    #[error("{from} → {to} needs a reason")]
    ReasonRequired { from: State, to: State },
}

impl Workflow {
    /// What moving an item from `from` to `to` takes, when `actor` asks for it.
    pub fn plan_move(
        &self,
        from: State,
        to: State,
        actor: ActorKind,
    ) -> Result<MovePlan, MoveError> {
        let m = self
            .move_between(from, to)
            .ok_or(MoveError::NoSuchMove { from, to })?;
        if !m.moved_by.contains(&actor) {
            return Err(MoveError::NotPermitted { actor, from, to });
        }
        Ok(MovePlan {
            from,
            to,
            requires: m.requires.iter().copied().collect(),
            reason: m.reason && actor.is_person(),
            outcome: to.is_terminal().then(|| Outcome::of_closing(from)),
        })
    }

    /// Whether `actor` may file an item.
    pub fn may_file(&self, actor: ActorKind) -> Result<(), MoveError> {
        if self.intake.filed_by.contains(&actor) {
            Ok(())
        } else {
            Err(MoveError::MayNotFile(actor))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ActorKind::*;
    use State::*;

    #[test]
    fn approving_waits_for_the_plan_and_the_spec() {
        let w = Workflow::standard();
        let plan = w.plan_move(Plan, Spec, Staff).unwrap();
        assert_eq!(plan.requires, [StationKind::Plan]);
        assert!(!plan.reason);
        let spec = w.plan_move(Spec, Build, Staff).unwrap();
        assert_eq!(spec.requires, [StationKind::Spec]);
        assert_eq!(
            w.plan_move(Plan, Spec, Reporter),
            Err(MoveError::NotPermitted {
                actor: Reporter,
                from: Plan,
                to: Spec
            })
        );
    }

    #[test]
    fn the_forge_carries_a_pull_request_through_review_to_test() {
        let w = Workflow::standard();
        for (from, to) in [
            (Build, Review),
            (Review, Test),
            (Review, Build),
            (Ship, Close),
        ] {
            assert!(w.plan_move(from, to, Forge).is_ok(), "{from} → {to}");
        }
        assert!(
            w.plan_move(Test, Ship, Forge).is_err(),
            "a tester passes it"
        );
        assert!(
            w.plan_move(Spec, Build, Forge).is_err(),
            "staff approve the spec"
        );
    }

    #[test]
    fn a_tester_passes_or_fails_with_a_reason() {
        let w = Workflow::standard();
        assert!(!w.plan_move(Test, Ship, Tester).unwrap().reason);
        assert!(w.plan_move(Test, Build, Tester).unwrap().reason);
    }

    #[test]
    fn closing_from_ship_is_done_and_anywhere_else_wont_do_with_a_reason() {
        let w = Workflow::standard();
        let shipped = w.plan_move(Ship, Close, Forge).unwrap();
        assert_eq!(shipped.outcome, Some(Outcome::Done));
        assert!(!shipped.reason);
        assert_eq!(
            w.plan_move(Ship, Close, Staff).unwrap().outcome,
            Some(Outcome::Done)
        );
        for from in [Plan, Spec, Build, Review, Test] {
            let closed = w.plan_move(from, Close, Staff).unwrap();
            assert_eq!(closed.outcome, Some(Outcome::WontDo), "{from}");
            assert!(closed.reason, "{from}");
        }
        assert_eq!(w.plan_move(Build, Review, Staff).unwrap().outcome, None);
    }

    #[test]
    fn work_shipped_elsewhere_reaches_ship_and_closes_as_done() {
        let w = Workflow::standard();
        for from in [Plan, Spec, Build, Review] {
            let shipped = w.plan_move(from, Ship, Staff).unwrap();
            assert_eq!(shipped.outcome, None, "{from}");
            assert!(shipped.reason, "{from}: the reason names the pull requests");
            assert!(shipped.requires.is_empty(), "{from}");
            for actor in [Reporter, Tester, Forge] {
                assert_eq!(
                    w.plan_move(from, Ship, actor),
                    Err(MoveError::NotPermitted {
                        actor,
                        from,
                        to: Ship
                    }),
                    "{from}"
                );
            }
        }
        // From Ship it closes as any shipped item does.
        assert_eq!(
            w.plan_move(Ship, Close, Staff).unwrap().outcome,
            Some(Outcome::Done)
        );
    }

    #[test]
    fn work_built_elsewhere_reaches_review_with_a_reason() {
        let w = Workflow::standard();
        for from in [Plan, Spec] {
            let built = w.plan_move(from, Review, Staff).unwrap();
            assert_eq!(built.outcome, None, "{from}");
            assert!(built.reason, "{from}: the reason names the pull requests");
            assert!(built.requires.is_empty(), "{from}");
            for actor in [Reporter, Tester, Forge] {
                assert_eq!(
                    w.plan_move(from, Review, actor),
                    Err(MoveError::NotPermitted {
                        actor,
                        from,
                        to: Review
                    }),
                    "{from}"
                );
            }
        }
    }

    #[test]
    fn people_file_others_do_not() {
        let w = Workflow::standard();
        for actor in [Reporter, Tester, Staff] {
            assert!(w.may_file(actor).is_ok());
        }
        assert_eq!(w.may_file(Agent), Err(MoveError::MayNotFile(Agent)));
    }
}
