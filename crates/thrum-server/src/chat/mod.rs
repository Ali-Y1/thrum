//! The board chat: a person's own assistant in an org, in its own menu entry.
//!
//! - The **chat file** (`chat_definitions`, versioned like the sort file) holds every knob:
//!   who may chat, the models and their prices with a ceiling, Jev's complexity tiers, the
//!   actions each role may propose and the limits. An org without one has no chat.
//! - A person's **message** queues a **turn**. Jev picks the turn's tier outside the
//!   message's transaction ([`choose`]); a runner leases the turn ([`lease_turn`]) with a
//!   **chat token** that reads the board as the chat's owner (`auth::Session`) and whose only
//!   writes are the turn's heartbeat, proposals and reply (`auth::ChatTurnAuth`).
//! - A **proposal** is a write the owner confirms with their own session ([`confirm`]); it then
//!   runs with their access at that moment, through the functions the endpoints it mirrors use.
//! - [`expire`] (the background tick) retries a lost lease once, ends turns nobody took or
//!   answered with a `board` line, and expires undecided proposals.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json;
use sqlx::{Connection, PgConnection};
use thrum_protocol::ItemKind;
use uuid::Uuid;

use crate::board::actions as by_hand;
use crate::board::engine::NewItem;
use crate::board::marks::Priority;
use crate::db::{self, Access, ItemRow, OrgRow, Role, RunnerRow, SpaceRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::{AppState, triage::sort, vault};

/// Every action a chat may propose, in the order the file lists them by default.
pub const ACTION_KINDS: [&str; 6] = [
    "file_item",
    "say",
    "move",
    "priority",
    "labels",
    "follow_up",
];
/// The actions only staff may take by hand, so only staff's chat may propose.
pub const STAFF_ONLY: [&str; 3] = ["move", "priority", "labels"];
/// Claude Code's `--effort` values a tier may name.
pub const EFFORTS: [&str; 4] = ["low", "medium", "high", "max"];
/// The longest message, of a person or the assistant.
pub const MAX_BODY_CHARS: usize = 20_000;
/// The longest a chat's title is.
pub const MAX_TITLE_CHARS: usize = 200;
/// The longest title the assistant names a chat with (docs/api.md, the turn's `reply`).
pub const MAX_REPLY_TITLE_CHARS: usize = 80;
/// The most messages a chat's limit may allow (0 is no limit).
pub const MAX_MESSAGES_PER_CHAT: u64 = 10_000;
/// How much of the chat Jev reads besides the message.
const HISTORY_CHARS: usize = 6_000;
/// A lost lease is retried once: a turn is leased at most twice.
const MAX_LEASES: i32 = 2;
/// The Jev question's key.
const COMPLEXITY: &str = "complexity";
/// What Jev is asked when the file says nothing else.
pub const DEFAULT_JEV_INSTRUCTIONS: &str = "How much reasoning does the assistant need to answer \
the person's last message well? The assistant reads the board (items, their state, their \
conversations) with a command-line tool and may propose filing or changing items. Pick the \
simplest step of the scale that is enough.";
/// The line a lost turn ends with.
pub const DID_NOT_ANSWER: &str = "the assistant did not answer";

mod file;
pub use file::*;
mod actions;
pub use actions::*;
mod rows;
pub use rows::*;
mod limits;
pub use limits::*;
mod chats;
pub use chats::*;
mod ask;
pub use ask::*;
mod turns;
pub use turns::*;
mod proposals;
pub use proposals::*;
mod expiry;
pub use expiry::*;
#[cfg(test)]
mod tests;
