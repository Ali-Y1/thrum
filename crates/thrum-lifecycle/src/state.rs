use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A column of the board. The set is the same for every org; an org's
/// [`Workflow`](crate::Workflow) decides which stations run in each and which moves exist.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Filed: the chat with the reporter validates it, then the plan is written. Staff
    /// approve the plan.
    Plan,
    /// The specification is written; staff approve it.
    Spec,
    /// The build implements the spec on its branch and opens a draft pull request.
    Build,
    /// The pull request is ready: the check runs its gates, then the review.
    Review,
    /// Merged, so on stage: the verification runs, and a tester passes or fails it.
    Test,
    /// Tested: the release notes are written, and it waits for the release.
    Ship,
    /// The end: shipped (done), or it will not be done.
    Close,
}

impl State {
    pub const ALL: [State; 7] = [
        State::Plan,
        State::Spec,
        State::Build,
        State::Review,
        State::Test,
        State::Ship,
        State::Close,
    ];

    /// No move leaves a terminal state.
    pub fn is_terminal(self) -> bool {
        self == State::Close
    }

    /// The name used on the wire and in the configuration.
    pub fn as_str(self) -> &'static str {
        match self {
            State::Plan => "plan",
            State::Spec => "spec",
            State::Build => "build",
            State::Review => "review",
            State::Test => "test",
            State::Ship => "ship",
            State::Close => "close",
        }
    }
}

impl fmt::Display for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a closed item ended.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// It shipped: it reached Close from Ship.
    Done,
    /// It will not be done: a duplicate, cannot reproduce, out of scope.
    WontDo,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::WontDo => "wont_do",
        }
    }

    /// How an item moving from `from` into Close ends: done from Ship, won't do otherwise.
    pub fn of_closing(from: State) -> Outcome {
        if from == State::Ship {
            Outcome::Done
        } else {
            Outcome::WontDo
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_match_as_str() {
        for state in State::ALL {
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(json, format!("\"{}\"", state.as_str()));
            let back: State = serde_json::from_str(&json).unwrap();
            assert_eq!(back, state);
        }
        for outcome in [Outcome::Done, Outcome::WontDo] {
            let json = serde_json::to_string(&outcome).unwrap();
            assert_eq!(json, format!("\"{}\"", outcome.as_str()));
        }
    }

    #[test]
    fn only_close_is_terminal_and_only_ship_closes_as_done() {
        let terminal: Vec<State> = State::ALL.into_iter().filter(|s| s.is_terminal()).collect();
        assert_eq!(terminal, [State::Close]);
        for from in State::ALL {
            let expected = if from == State::Ship {
                Outcome::Done
            } else {
                Outcome::WontDo
            };
            assert_eq!(Outcome::of_closing(from), expected, "{from}");
        }
    }
}
