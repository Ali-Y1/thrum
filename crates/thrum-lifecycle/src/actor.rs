use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Who causes a move. The first three are people; an agent is a station running on a
/// runner; the forge is a GitHub event (branch pushed, pull request opened or merged,
/// release published).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    /// A client's user who files and follows their client's items.
    Reporter,
    /// A client's user, or staff, who signs the verification on stage.
    Tester,
    /// Works every client of their orgs: triages, accepts, overrides.
    Staff,
    /// A station on a runner. Never accepts, verifies, releases or overrides.
    Agent,
    /// An event from the forge.
    Forge,
}

impl ActorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ActorKind::Reporter => "reporter",
            ActorKind::Tester => "tester",
            ActorKind::Staff => "staff",
            ActorKind::Agent => "agent",
            ActorKind::Forge => "forge",
        }
    }

    /// A reporter, a tester or staff.
    pub fn is_person(self) -> bool {
        matches!(
            self,
            ActorKind::Reporter | ActorKind::Tester | ActorKind::Staff
        )
    }
}

impl fmt::Display for ActorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
