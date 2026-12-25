//! The thrum runner: takes station jobs from the board, runs an agent on each,
//! and answers every job with exactly one artifact — a crash, a timeout or an unreadable
//! answer included, as verdict `error`.

pub mod agent;
pub mod attachments;
mod build;
mod chat;
mod ci;
pub mod client;
mod commands;
pub mod connections;
mod contract;
mod conversation;
mod doctor;
pub mod eval_review;
mod existing;
pub mod health;
pub mod mcp;
pub mod project;
pub mod prompt;
pub mod redact;
mod review;
mod routine;
mod rules;
mod run;
mod survey;
mod tasks;
mod tree;
mod upkeep;
mod verify;

pub use run::{
    FILE_LIMIT, Outcome, RunnerConfig, follow_features, report_start, run_forever, run_leased,
    run_once, upload_outputs,
};
