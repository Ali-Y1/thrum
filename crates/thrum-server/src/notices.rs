//! Wake-ups. Migration 0002's triggers send PostgreSQL notifications; one listener per board
//! process fans them out in-process, so a long-poll (the app's conversation, the runner's
//! conversation, the runner's lease) answers as soon as something changes instead of on its
//! next poll.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sqlx::postgres::{PgListener, PgPoolOptions};
use tokio::sync::broadcast;
use tokio::time::Instant;
use uuid::Uuid;

use crate::AppState;

/// What changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// An item's timeline, conversation or jobs.
    Item(Uuid),
    /// A job is waiting for a runner in this org.
    Jobs(Uuid),
    /// Something on one of this org's items changed: a board refreshes.
    Org(Uuid),
    /// A chat's messages, turn or proposals changed.
    Chat(Uuid),
}

/// The longest a long-poll may wait, in seconds.
pub const MAX_WAIT_SECONDS: u64 = 30;

#[derive(Debug, Clone)]
pub struct Notices {
    sender: broadcast::Sender<Notice>,
    /// How many changes each org has seen since this process started: a board that
    /// saw an older count refreshes at once instead of waiting.
    versions: Arc<Mutex<HashMap<Uuid, u64>>>,
}

impl Default for Notices {
    fn default() -> Notices {
        Notices {
            sender: broadcast::channel(1024).0,
            versions: Arc::default(),
        }
    }
}

impl Notices {
    pub fn subscribe(&self) -> broadcast::Receiver<Notice> {
        self.sender.subscribe()
    }

    /// The org's change count.
    pub fn version(&self, org: Uuid) -> u64 {
        self.versions
            .lock()
            .map(|v| v.get(&org).copied().unwrap_or(0))
            .unwrap_or(0)
    }

    fn send(&self, notice: Notice) {
        if let Notice::Org(id) = notice {
            if let Ok(mut versions) = self.versions.lock() {
                *versions.entry(id).or_insert(0) += 1;
            }
        }
        // Nobody waiting is fine.
        let _ = self.sender.send(notice);
    }
}

/// Wait until a notice `wanted` accepts arrives, or `until`. True when woken, including when
/// notices were missed (the caller looks again either way).
pub async fn wait(
    rx: &mut broadcast::Receiver<Notice>,
    until: Instant,
    wanted: impl Fn(Notice) -> bool,
) -> bool {
    loop {
        match tokio::time::timeout_at(until, rx.recv()).await {
            Err(_) => return false,
            Ok(Ok(notice)) if wanted(notice) => return true,
            Ok(Ok(_)) => {}
            Ok(Err(broadcast::error::RecvError::Lagged(_))) => return true,
            Ok(Err(broadcast::error::RecvError::Closed)) => return false,
        }
    }
}

/// The deadline of a long-poll asked to wait `seconds`, capped at [`MAX_WAIT_SECONDS`].
pub fn deadline(seconds: Option<u64>) -> Instant {
    Instant::now() + Duration::from_secs(seconds.unwrap_or(0).min(MAX_WAIT_SECONDS))
}

fn parse(channel: &str, payload: &str) -> Option<Notice> {
    let id: Uuid = payload.parse().ok()?;
    match channel {
        "thrum_item" => Some(Notice::Item(id)),
        "thrum_jobs" => Some(Notice::Jobs(id)),
        "thrum_org" => Some(Notice::Org(id)),
        "thrum_chat" => Some(Notice::Chat(id)),
        _ => None,
    }
}

/// Start listening; returns once the first `LISTEN` is in place, so nothing committed after
/// this returns is missed. The listener has a connection of its own, outside the app's pool;
/// it reconnects when that drops, and ends when the app's pool is closed.
pub async fn listen(state: &AppState) -> anyhow::Result<tokio::task::JoinHandle<()>> {
    let first = connect(state).await?;
    let state = state.clone();
    Ok(tokio::spawn(async move {
        let mut listener = Some(first);
        loop {
            let Some(l) = listener.as_mut() else {
                tokio::select! {
                    _ = state.db.close_event() => return,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
                match connect(&state).await {
                    Ok(l) => listener = Some(l),
                    Err(e) => tracing::warn!(error = %e, "reconnecting the notifications failed"),
                }
                continue;
            };
            tokio::select! {
                _ = state.db.close_event() => return,
                received = l.recv() => match received {
                    Ok(n) => {
                        if let Some(notice) = parse(n.channel(), n.payload()) {
                            state.notices.send(notice);
                        }
                    }
                    Err(e) => {
                        listener = None;
                        tracing::warn!(error = %e, "notifications dropped; reconnecting");
                    }
                },
            }
        }
    }))
}

async fn connect(state: &AppState) -> anyhow::Result<PgListener> {
    let options = (*state.db.connect_options()).clone();
    let own = PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await?;
    let mut listener = PgListener::connect_with(&own).await?;
    listener
        .listen_all(["thrum_item", "thrum_jobs", "thrum_org", "thrum_chat"])
        .await?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads() {
        let id = Uuid::from_u128(7);
        assert_eq!(parse("thrum_item", &id.to_string()), Some(Notice::Item(id)));
        assert_eq!(parse("thrum_jobs", &id.to_string()), Some(Notice::Jobs(id)));
        assert_eq!(parse("thrum_org", &id.to_string()), Some(Notice::Org(id)));
        // The names of before the rename are no longer sent (migration 0052).
        assert_eq!(parse("cairn_item", &id.to_string()), None);
        assert_eq!(parse("thrum_chat", &id.to_string()), Some(Notice::Chat(id)));
        assert_eq!(parse("thrum_item", "nope"), None);
        assert_eq!(parse("other", &id.to_string()), None);
    }

    #[test]
    fn a_org_counts_its_changes() {
        let notices = Notices::default();
        let p = Uuid::from_u128(9);
        assert_eq!(notices.version(p), 0);
        notices.send(Notice::Org(p));
        notices.send(Notice::Item(p));
        notices.send(Notice::Org(p));
        assert_eq!(notices.version(p), 2);
        assert_eq!(notices.version(Uuid::from_u128(1)), 0);
    }

    #[tokio::test]
    async fn waiting_wakes_on_the_wanted_notice_or_times_out() {
        let notices = Notices::default();
        let mut rx = notices.subscribe();
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let sender = notices.clone();
        tokio::spawn(async move {
            sender.send(Notice::Item(b));
            sender.send(Notice::Item(a));
        });
        let until = Instant::now() + Duration::from_secs(5);
        assert!(wait(&mut rx, until, |n| n == Notice::Item(a)).await);

        let until = Instant::now() + Duration::from_millis(50);
        assert!(!wait(&mut rx, until, |n| n == Notice::Item(a)).await);
    }
}
