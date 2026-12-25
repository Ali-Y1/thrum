//! The SQL behind the HTTP handlers, one file per `http` module.

// A query takes one argument per bind.
#![allow(clippy::too_many_arguments)]

pub mod auth;
pub mod chat;
pub mod context;
pub mod device;
pub mod forge;
pub mod github;
pub mod handoff;
pub mod items;
pub mod mfa;
pub mod orgs;
pub mod pairing;
pub mod projects;
pub mod routines;
pub mod runner;
pub mod secrets;
pub mod sort;
pub mod stations;
