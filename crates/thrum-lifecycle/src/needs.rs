//! Who an item waits for, and whether that is the person looking.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ActorKind;

/// Who must act for an item to go on, when it waits in its column: the reporter answers the
/// chat's questions, staff decide on a held station or approve a plan or spec, a tester decides
/// on stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WaitsOn {
    Reporter,
    Staff,
    Tester,
}

impl WaitsOn {
    pub fn as_str(self) -> &'static str {
        match self {
            WaitsOn::Reporter => "reporter",
            WaitsOn::Staff => "staff",
            WaitsOn::Tester => "tester",
        }
    }

    /// Whether an item that waits on `self` needs `reader`, who can see it: staff
    /// for what staff decide; a reporter for the reporter's answer; a tester for the test. Staff
    /// or a tester who filed the item are its reporter too (`filed_it`). Nothing needs an agent
    /// or the forge.
    pub fn needs(self, reader: ActorKind, filed_it: bool) -> bool {
        match (reader, self) {
            (ActorKind::Staff, WaitsOn::Staff)
            | (ActorKind::Reporter, WaitsOn::Reporter)
            | (ActorKind::Tester, WaitsOn::Tester) => true,
            (ActorKind::Staff | ActorKind::Tester, WaitsOn::Reporter) => filed_it,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every reader against every kind of wait, filed by them or not: the whole table.
    #[test]
    fn who_is_needed() {
        use ActorKind::*;
        let readers = [Reporter, Tester, Staff, Agent, Forge];
        let mut needed = Vec::new();
        for reader in readers {
            for on in [WaitsOn::Reporter, WaitsOn::Staff, WaitsOn::Tester] {
                for filed_it in [false, true] {
                    if on.needs(reader, filed_it) {
                        needed.push((reader.as_str(), on.as_str(), filed_it));
                    }
                }
            }
        }
        assert_eq!(
            needed,
            [
                ("reporter", "reporter", false),
                ("reporter", "reporter", true),
                ("tester", "reporter", true),
                ("tester", "tester", false),
                ("tester", "tester", true),
                ("staff", "reporter", true),
                ("staff", "staff", false),
                ("staff", "staff", true),
            ]
        );
    }
}
