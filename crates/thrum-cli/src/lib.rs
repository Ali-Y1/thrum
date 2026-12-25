//! `thrumctl`: the board from a terminal or a Claude Code session (the thrum plugin).
//!
//! People read the board, talk on an item, approve, send back and move. Staff also take a
//! station's job into their own session (`claim`): the job, its token, the earlier
//! artifacts and the conversation's files land in a folder with the prompt a runner's agent
//! would get, and `submit` answers the job with exactly one artifact, as a runner does.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thrum_protocol::{
    Artifact, Cost, Decision, Effort, Inputs, Job, Link, LinkKind, PartAsk, PartPlan, RunnerKind,
    RunnerRef, StationKind, StationRef, Thinking, Verdict,
};
use thrum_runner::agent::AgentSpec;
use thrum_runner::client::{Board, Leased, SecretEnv, Submitted};
use thrum_runner::connections::Connections;
use thrum_runner::{Outcome, RunnerConfig, attachments, prompt};
use uuid::Uuid;

mod reading;
pub use reading::*;
mod staff;
pub use staff::*;
mod config;
pub use config::*;
mod api;
pub use api::*;
mod sign_in;
pub use sign_in::*;
mod board;
pub use board::*;
mod items;
pub use items::*;
mod sort;
pub use sort::*;
mod chat;
pub use chat::*;
mod epics;
pub use epics::*;
mod show;
pub use show::*;
mod knowledge;
pub use knowledge::*;
mod decisions;
pub use decisions::*;
mod claim;
pub use claim::*;
mod moves;
pub use moves::*;
mod stations;
pub use stations::*;
mod secrets;
pub use secrets::*;
mod github;
pub use github::*;
mod routines;
pub use routines::*;
mod connections;
pub use connections::*;
mod feature_map;
pub use feature_map::*;
mod features;
pub use features::*;
mod review_findings;
pub use review_findings::*;
#[cfg(test)]
mod private_file_tests;
#[cfg(test)]
mod tests;
