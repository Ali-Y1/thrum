//! A phone signs in by scanning a code its person's browser shows, and stays signed in with a
//! short access token and a long refresh token that turns over on every use.
//!
//! The QR code carries a pairing: the board's address and a random secret. Holding the secret
//! only lets a phone start a device grant that names it; the pairing's person still
//! approves that grant with `Confirm`, and nobody else can. The grant then becomes a `phone`
//! session instead of a terminal's `device` one.

use chrono::{DateTime, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::Config;
use crate::error::{AppError, AppResult};
use crate::identity::auth::Client;
use crate::identity::secrets::{new_token, token_hash};

/// How long an access token is taken: a quarter of an hour, then the phone refreshes.
pub const ACCESS_SECONDS: i64 = 900;
/// How long a pairing waits for a phone; once one asks, it lives as long as that grant.
pub const PAIRING_SECONDS: i64 = 600;
/// Pairings one person may hold open at a time.
pub const PAIRINGS_PER_PERSON: i64 = 5;
/// How long after a rotation the refresh token it replaced still counts as a retry, while the
/// pair that rotation gave has not been used: a phone whose answer was lost asks again.
pub const RETRY_SECONDS: i64 = 30;

/// A phone session's pair: the access token every request carries, and the refresh token that
/// trades for the next pair. Only the phone ever sees either.
#[derive(Debug)]
pub struct PhoneTokens {
    pub token: String,
    pub refresh_token: String,
}

/// Starts a phone session for `user_id`, named as the phone called itself, and returns its pair.
/// `with_factor` says the sign-in proved a second factor on this phone just now.
pub async fn new_phone_session(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    name: &str,
    client: &Client,
    with_factor: bool,
) -> AppResult<PhoneTokens> {
    let tokens = PhoneTokens {
        token: new_token(),
        refresh_token: new_token(),
    };
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, ip, user_agent, kind, name, \
         refresh_hash, access_expires_at, refreshed_at, factor_at) \
         VALUES ($1, $2, now() + make_interval(days => $3), $4, $5, 'phone', $6, $7, \
         now() + make_interval(secs => $8), now(), CASE WHEN $9 THEN now() END)",
    )
    .bind(token_hash(&tokens.token))
    .bind(user_id)
    .bind(config.phone_max_days)
    .bind(client.ip.map(|ip| ip.to_string()))
    .bind(&client.user_agent)
    .bind(name)
    .bind(token_hash(&tokens.refresh_token))
    .bind(ACCESS_SECONDS as f64)
    .bind(with_factor)
    .execute(conn)
    .await?;
    Ok(tokens)
}

/// What a refresh token bought.
#[derive(Debug)]
pub enum Refreshed {
    /// The next pair, for the session's person.
    Turned(PhoneTokens, Uuid),
    /// A refresh token already turned in, presented again: someone holds a copy. The session
    /// ended, for the person it belonged to.
    Reused(Uuid),
    /// No live session knows this token.
    Unknown,
}

#[derive(sqlx::FromRow)]
struct Spent {
    session_id: Uuid,
    user_id: Uuid,
    /// The rotation that spent it is the latest, recently, and the pair it gave is unused.
    retry: bool,
}

/// Trades `presented` for the next pair, in `conn`'s transaction. The token turned in is kept as
/// spent; presenting it again ends the whole session, unless it is the one the latest rotation
/// replaced, within [`RETRY_SECONDS`], and the pair that rotation gave was never used: that is a
/// phone that never got the answer.
pub async fn refresh(
    conn: &mut PgConnection,
    config: &Config,
    presented: &str,
) -> AppResult<Refreshed> {
    let hash = token_hash(presented.trim());
    let sql = format!(
        "SELECT s.id, s.user_id FROM sessions s \
         WHERE s.refresh_hash = $1 AND s.kind = 'phone' AND {} FOR UPDATE",
        crate::identity::auth::alive(2, 3, 4)
    );
    let live: Option<(Uuid, Uuid)> = sqlx::query_as(&sql)
        .bind(&hash)
        .bind(config.session_idle_minutes)
        .bind(config.device_idle_days)
        .bind(config.phone_idle_days)
        .fetch_optional(&mut *conn)
        .await?;
    if let Some((session_id, user_id)) = live {
        let tokens = turn(conn, session_id).await?;
        return Ok(Refreshed::Turned(tokens, user_id));
    }
    let sql = format!(
        "SELECT s.id AS session_id, s.user_id, \
         coalesce(p.spent_at = s.refreshed_at \
             AND p.spent_at > now() - make_interval(secs => $5) \
             AND NOT s.access_used AND {}, false) AS retry \
         FROM spent_refresh_tokens p JOIN sessions s ON s.id = p.session_id \
         WHERE p.refresh_hash = $1 FOR UPDATE OF s",
        crate::identity::auth::alive(2, 3, 4)
    );
    let spent: Option<Spent> = sqlx::query_as(&sql)
        .bind(&hash)
        .bind(config.session_idle_minutes)
        .bind(config.device_idle_days)
        .bind(config.phone_idle_days)
        .bind(RETRY_SECONDS as f64)
        .fetch_optional(&mut *conn)
        .await?;
    match spent {
        Some(Spent {
            session_id,
            user_id,
            retry: true,
        }) => Ok(Refreshed::Turned(turn(conn, session_id).await?, user_id)),
        Some(Spent {
            session_id,
            user_id,
            retry: false,
        }) => {
            sqlx::query("DELETE FROM sessions WHERE id = $1")
                .bind(session_id)
                .execute(&mut *conn)
                .await?;
            Ok(Refreshed::Reused(user_id))
        }
        None => Ok(Refreshed::Unknown),
    }
}

/// Gives `session_id` its next pair: the refresh token in hand is spent, the access token in
/// hand stops, and a refresh counts as use for the idle limit.
async fn turn(conn: &mut PgConnection, session_id: Uuid) -> AppResult<PhoneTokens> {
    let tokens = PhoneTokens {
        token: new_token(),
        refresh_token: new_token(),
    };
    sqlx::query(
        "INSERT INTO spent_refresh_tokens (refresh_hash, session_id) \
         SELECT refresh_hash, id FROM sessions WHERE id = $1 AND refresh_hash IS NOT NULL",
    )
    .bind(session_id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE sessions SET token_hash = $2, refresh_hash = $3, \
         access_expires_at = now() + make_interval(secs => $4), refreshed_at = now(), \
         access_used = false, last_seen_at = now() WHERE id = $1",
    )
    .bind(session_id)
    .bind(token_hash(&tokens.token))
    .bind(token_hash(&tokens.refresh_token))
    .bind(ACCESS_SECONDS as f64)
    .execute(&mut *conn)
    .await?;
    Ok(tokens)
}

/// A pairing just made: its id, which names it on its person's page, and its secret, which only
/// the QR code carries.
#[derive(Debug)]
pub struct NewPairing {
    pub id: Uuid,
    pub secret: String,
    pub expires_at: DateTime<Utc>,
}

/// Makes a pairing for `user_id`, refused while they hold [`PAIRINGS_PER_PERSON`] open ones.
pub async fn new_pairing(conn: &mut PgConnection, user_id: Uuid) -> AppResult<NewPairing> {
    // Their row, so two pages opened at once count each other.
    sqlx::query("SELECT 1 FROM users WHERE id = $1 FOR UPDATE")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM device_pairings WHERE user_id = $1 AND expires_at > now() \
         AND decision IS NULL",
    )
    .bind(user_id)
    .fetch_one(&mut *conn)
    .await?;
    if open >= PAIRINGS_PER_PERSON {
        return Err(AppError::too_many_attempts(Some(PAIRING_SECONDS)));
    }
    let secret = new_token();
    let (id, expires_at): (Uuid, DateTime<Utc>) = sqlx::query_as(
        "INSERT INTO device_pairings (secret_hash, user_id, expires_at) \
         VALUES ($1, $2, now() + make_interval(secs => $3)) RETURNING id, expires_at",
    )
    .bind(token_hash(&secret))
    .bind(user_id)
    .bind(PAIRING_SECONDS as f64)
    .fetch_one(&mut *conn)
    .await?;
    Ok(NewPairing {
        id,
        secret,
        expires_at,
    })
}

/// What the QR code says: the board to talk to and the pairing to name. Plain JSON, not a link:
/// a camera app opens nothing and no proxy logs it as an address.
pub fn payload(board: &str, secret: &str) -> String {
    serde_json::json!({ "thrum": "pair", "board": board, "pairing": secret }).to_string()
}

/// Takes the open pairing whose secret is `secret` for a phone's grant, in `conn`'s transaction:
/// it is used from now on, and lives as long as the grant. `None` for one unknown, expired or
/// already used.
pub async fn take_pairing(
    conn: &mut PgConnection,
    secret: &str,
    grant_seconds: i64,
) -> AppResult<Option<Uuid>> {
    let taken: Option<Uuid> = sqlx::query_scalar(
        "UPDATE device_pairings SET asked_at = now(), \
         expires_at = now() + make_interval(secs => $2) \
         WHERE secret_hash = $1 AND expires_at > now() AND asked_at IS NULL RETURNING id",
    )
    .bind(token_hash(secret.trim()))
    .bind(grant_seconds as f64)
    .fetch_optional(conn)
    .await?;
    Ok(taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_qr_code_names_the_board_and_the_pairing_and_is_no_link() {
        let text = payload("https://board.example", "abc123");
        let read: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            read,
            serde_json::json!({ "thrum": "pair", "board": "https://board.example",
                                "pairing": "abc123" })
        );
        assert!(!text.starts_with("http"));
    }
}
