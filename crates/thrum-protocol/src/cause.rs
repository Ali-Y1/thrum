//! Why a run ended in `error`, when its runner can tell: the runner's own trouble
//! (infrastructure), which the board answers by queueing the job again on a healthy runner, or
//! the run's budget, which the board answers by running the station once more with a larger
//! one. Every other error (the agent broke, its answer was malformed) names no cause.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Why a run ended in `error`, as an `artifact/v3` names it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The agent could not sign in: Claude Code's sign-in expired, was refused, or its account
    /// cannot run. Infrastructure.
    AgentSignIn,
    /// The runner's disk is full. Infrastructure.
    DiskFull,
    /// The runner could not reach a repository: its credentials were refused or missing, or
    /// the host did not answer. Infrastructure.
    RepositoryAccess,
    /// The model provider was overloaded, rate-limited or unreachable. Infrastructure.
    ModelProvider,
    /// The agent ran past the job's time budget and was stopped. The run's work.
    TimeBudget,
    /// The agent spent the job's dollar budget and was stopped. The run's work.
    DollarBudget,
    /// What stage runs does not contain the item's merged commits yet: verify's
    /// doctor ran no agent. Neither the runner's trouble nor the work's: the board queues
    /// verify again later.
    NotDeployed,
}

impl Cause {
    pub const ALL: [Cause; 7] = [
        Cause::AgentSignIn,
        Cause::DiskFull,
        Cause::RepositoryAccess,
        Cause::ModelProvider,
        Cause::TimeBudget,
        Cause::DollarBudget,
        Cause::NotDeployed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Cause::AgentSignIn => "agent_sign_in",
            Cause::DiskFull => "disk_full",
            Cause::RepositoryAccess => "repository_access",
            Cause::ModelProvider => "model_provider",
            Cause::TimeBudget => "time_budget",
            Cause::DollarBudget => "dollar_budget",
            Cause::NotDeployed => "not_deployed",
        }
    }

    /// Whether it is the runner's trouble rather than the work's: the same job may pass on a
    /// healthy runner, so the board queues it again and the runner stops taking jobs.
    pub fn is_infrastructure(self) -> bool {
        !self.is_budget() && !self.is_waiting()
    }

    /// Whether the run waits for something outside it (a deploy): the board queues
    /// it again later, and the runner keeps working.
    pub fn is_waiting(self) -> bool {
        self == Cause::NotDeployed
    }

    /// Whether the run stopped at its budget: of time or of dollars.
    pub fn is_budget(self) -> bool {
        matches!(self, Cause::TimeBudget | Cause::DollarBudget)
    }
}

impl std::fmt::Display for Cause {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Cause {
    type Err = String;

    fn from_str(s: &str) -> Result<Cause, String> {
        Cause::ALL
            .into_iter()
            .find(|c| c.as_str() == s)
            .ok_or_else(|| format!("{s:?} is no cause"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_causes_are_the_runners_two_the_budgets_and_one_a_wait() {
        let infra: Vec<Cause> = Cause::ALL
            .into_iter()
            .filter(|c| c.is_infrastructure())
            .collect();
        assert_eq!(
            infra,
            [
                Cause::AgentSignIn,
                Cause::DiskFull,
                Cause::RepositoryAccess,
                Cause::ModelProvider
            ]
        );
        for c in Cause::ALL {
            assert_eq!(c.as_str().parse::<Cause>(), Ok(c));
            assert_eq!(serde_json::to_value(c).unwrap(), c.as_str());
            assert_eq!(
                [c.is_budget(), c.is_infrastructure(), c.is_waiting()]
                    .iter()
                    .filter(|b| **b)
                    .count(),
                1,
                "{c}"
            );
        }
        assert!("tired".parse::<Cause>().is_err());
    }
}
