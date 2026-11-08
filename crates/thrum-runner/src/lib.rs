//! The thrum runner: takes station jobs from the board, runs an agent on each,
//! and answers every job with exactly one artifact — a crash, a timeout or an unreadable
//! answer included, as verdict `error`.

pub mod agent;
pub mod attachments;
mod build;
mod chat;
pub mod client;
pub mod connections;
mod conversation;
mod existing;
pub mod legacy_env;
pub mod mcp;
pub mod prompt;
pub mod redact;
mod review;
mod routine;
mod run;
mod tasks;

pub use run::{Outcome, RunnerConfig, run_forever, run_once};
