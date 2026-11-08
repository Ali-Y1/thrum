//! What the assistant may propose.

use super::*;

/// A write the assistant proposes (docs/api.md `ChatAction`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatAction {
    FileItem {
        /// A project's slug.
        project: String,
        item_kind: ItemKind,
        title: String,
        #[serde(default)]
        body: String,
    },
    Say {
        item: String,
        body: String,
    },
    Move {
        item: String,
        to: String,
    },
    Priority {
        item: String,
        priority: Priority,
    },
    Labels {
        item: String,
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
    },
    FollowUp {
        item: String,
        title: String,
        #[serde(default)]
        body: String,
    },
}

impl ChatAction {
    pub fn kind(&self) -> &'static str {
        match self {
            ChatAction::FileItem { .. } => "file_item",
            ChatAction::Say { .. } => "say",
            ChatAction::Move { .. } => "move",
            ChatAction::Priority { .. } => "priority",
            ChatAction::Labels { .. } => "labels",
            ChatAction::FollowUp { .. } => "follow_up",
        }
    }

    /// The item it acts on; `None` for filing.
    pub fn item(&self) -> Option<&str> {
        match self {
            ChatAction::FileItem { .. } => None,
            ChatAction::Say { item, .. }
            | ChatAction::Move { item, .. }
            | ChatAction::Priority { item, .. }
            | ChatAction::Labels { item, .. }
            | ChatAction::FollowUp { item, .. } => Some(item),
        }
    }

    /// What is wrong with its text, every problem at once.
    pub(super) fn shape(&self) -> Vec<String> {
        let mut p = Vec::new();
        let long = |t: &str| t.chars().count() > MAX_BODY_CHARS;
        match self {
            ChatAction::FileItem { title, body, .. } | ChatAction::FollowUp { title, body, .. } => {
                if title.trim().is_empty() {
                    p.push("the title is blank".to_owned());
                }
                if title.chars().count() > 300 {
                    p.push("the title is longer than 300 characters".to_owned());
                }
                if long(body) {
                    p.push(format!(
                        "the body is longer than {MAX_BODY_CHARS} characters"
                    ));
                }
            }
            ChatAction::Say { body, .. } => {
                if body.trim().is_empty() {
                    p.push("the message is blank".to_owned());
                }
                if long(body) {
                    p.push(format!(
                        "the message is longer than {MAX_BODY_CHARS} characters"
                    ));
                }
            }
            ChatAction::Labels { add, remove, .. } => {
                if add.is_empty() && remove.is_empty() {
                    p.push("the change adds and removes no label".to_owned());
                }
            }
            ChatAction::Move { to, .. } => {
                if to.trim().is_empty() {
                    p.push("the column is blank".to_owned());
                }
            }
            ChatAction::Priority { .. } => {}
        }
        p
    }
}
