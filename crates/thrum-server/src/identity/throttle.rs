//! Limits on guessing a password or a second factor.
//!
//! Counted in PostgreSQL, so a restart or a second process forgets nothing. A try is counted
//! before the password is checked, so parallel requests cannot share one allowance, and a
//! correct password clears the count. An account's key is the hash of the address that was
//! typed, known or not: an unknown address is throttled exactly like a real one, so a refusal
//! says nothing about who has an account.

use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::error::{AppError, AppResult};
use crate::identity::secrets::token_hash;

/// How a key may fail.
pub struct Limit {
    /// Failures before the first wait.
    pub free: i32,
    /// The longest wait, in seconds; waits double from [`FIRST_WAIT`].
    pub longest: i64,
    /// Consecutive failures that stop the key until `thrum unlock` (NIST SP 800-63B-4 section
    /// 3.2.2: at most 100).
    pub disabled_at: Option<i32>,
    /// A quiet time after which the count starts over, in seconds.
    pub forgotten_after: Option<i64>,
}

const FIRST_WAIT: i64 = 30;

pub const ACCOUNT: Limit = Limit {
    free: 5,
    longest: 3600,
    disabled_at: Some(100),
    forgotten_after: None,
};

/// An address may be an office behind one router: more room, a shorter wait, and it never
/// stops for good. It slows one machine trying many accounts.
pub const ADDRESS: Limit = Limit {
    free: 30,
    longest: 900,
    disabled_at: None,
    forgotten_after: Some(3600),
};

/// A phone naming a pairing: its secret is too long to guess, so a run of wrong ones
/// is a scan, and an address gets a few before it waits.
pub const PAIRING: Limit = Limit {
    free: 10,
    longest: 900,
    disabled_at: None,
    forgotten_after: Some(3600),
};

/// The key of the account someone typed.
pub fn account_key(email: &str) -> String {
    format!("account:{}", token_hash(&email.trim().to_lowercase()))
}

/// The key of a user's second factor; its codes are short, so it has its own count.
pub fn second_factor_key(user_id: uuid::Uuid) -> String {
    format!("factor:{user_id}")
}

pub fn address_key(address: &str) -> String {
    format!("address:{address}")
}

/// The key of an address naming pairings, apart from its sign-ins.
pub fn pairing_key(address: &str) -> String {
    format!("pairing:{address}")
}

/// How long to wait after `failures`, `None` while they are free.
fn wait(limit: &Limit, failures: i32) -> Option<i64> {
    let over = failures - limit.free;
    (over > 0).then(|| {
        1i64.checked_shl((over - 1).min(32) as u32)
            .and_then(|n| n.checked_mul(FIRST_WAIT))
            .map_or(limit.longest, |s| s.min(limit.longest))
    })
}

/// Counts one try on `key`, or refuses it while the key waits.
pub async fn reserve(db: &PgPool, key: &str, limit: &Limit) -> AppResult<()> {
    let mut tx = db.begin().await?;
    sqlx::query("INSERT INTO login_throttle (key) VALUES ($1) ON CONFLICT DO NOTHING")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    let (mut failures, blocked_until, disabled, quiet): (i32, Option<DateTime<Utc>>, bool, f64) =
        sqlx::query_as(
            "SELECT failures, blocked_until, disabled, \
             EXTRACT(EPOCH FROM now() - last_failure_at)::float8 \
             FROM login_throttle WHERE key = $1 FOR UPDATE",
        )
        .bind(key)
        .fetch_one(&mut *tx)
        .await?;
    if disabled {
        return Err(AppError::too_many_attempts(None));
    }
    if let Some(until) = blocked_until {
        let left = (until - Utc::now()).num_seconds();
        if left >= 0 {
            return Err(AppError::too_many_attempts(Some(left + 1)));
        }
    }
    if limit
        .forgotten_after
        .is_some_and(|after| quiet > after as f64)
    {
        failures = 0;
    }
    failures = failures.saturating_add(1);
    sqlx::query(
        "UPDATE login_throttle SET failures = $2, last_failure_at = now(), disabled = $3, \
         blocked_until = now() + make_interval(secs => $4) WHERE key = $1",
    )
    .bind(key)
    .bind(failures)
    .bind(limit.disabled_at.is_some_and(|at| failures >= at))
    .bind(wait(limit, failures).map(|s| s as f64))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// The try on `key` succeeded: its count starts over.
pub async fn clear(db: &PgPool, key: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM login_throttle WHERE key = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// A success takes back the one try it reserved on a shared key and leaves the rest, a wait
/// included: one good password among many guesses must not wipe an address's count.
pub async fn refund(db: &PgPool, key: &str) -> AppResult<()> {
    sqlx::query("UPDATE login_throttle SET failures = greatest(failures - 1, 0) WHERE key = $1")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_double_from_the_first_and_stop_at_the_longest() {
        let waits: Vec<_> = (1..=14).map(|n| wait(&ACCOUNT, n)).collect();
        assert_eq!(
            waits,
            [
                None,
                None,
                None,
                None,
                None,
                Some(30),
                Some(60),
                Some(120),
                Some(240),
                Some(480),
                Some(960),
                Some(1920),
                Some(3600),
                Some(3600),
            ]
        );
        assert_eq!(wait(&ACCOUNT, i32::MAX), Some(3600));
    }

    #[test]
    fn the_account_limit_keeps_to_the_standard() {
        assert!(ACCOUNT.disabled_at.is_some_and(|n| n <= 100));
    }

    #[test]
    fn an_address_is_the_same_account_however_it_was_typed() {
        assert_eq!(
            account_key(" Ana@Acme.Example "),
            account_key("ana@acme.example")
        );
    }
}
