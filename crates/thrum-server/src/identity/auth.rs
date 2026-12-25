//! Who is calling: a person with a session, a runner with its token, or a job token.

use std::net::IpAddr;

use chrono::{DateTime, Duration, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::db::{JOB_COLUMNS, JobRow, RUNNER_COLUMNS, RunnerRow, UserRow};
use crate::error::{AppError, AppResult};
use crate::identity::secrets::{new_token, token_hash};
use crate::{AppState, Config};

/// A session's last use is written at most this often.
const TOUCH_SECONDS: i64 = 60;

/// How long a record of a sign-in or a security change is kept.
const EVENT_DAYS: i32 = 365;

/// The condition a session `s` meets while it lives: before its end, and used recently enough
/// for its kind: a browser's sign-in by minutes, a terminal's, an MCP client's or a phone's by
/// days. `$mins`, `$days` and `$phone_days` are the binds of the idle limits, bound in that order.
pub fn alive(mins: u8, days: u8, phone_days: u8) -> String {
    format!(
        "s.expires_at > now() AND s.last_seen_at > now() - CASE s.kind \
         WHEN 'sign_in' THEN make_interval(mins => ${mins}) \
         WHEN 'phone' THEN make_interval(days => ${phone_days}) \
         ELSE make_interval(days => ${days}) END"
    )
}

/// A session cookie needs HTTPS, unless the board says it runs on plain HTTP: only then may a
/// cookie go without `Secure`, and only a `Secure` one may have the `__Host-` prefix.
fn cookie_is_secure(config: &Config) -> bool {
    !config
        .public_url
        .as_deref()
        .is_some_and(|url| url.starts_with("http://"))
}

pub(crate) fn cookie_name(config: &Config) -> &'static str {
    if cookie_is_secure(config) {
        "__Host-thrum_session"
    } else {
        "thrum_session"
    }
}

/// The `Set-Cookie` value holding `token` for `max_age` seconds; an empty one ends it.
pub fn session_cookie(config: &Config, token: &str, max_age: i64) -> String {
    let secure = if cookie_is_secure(config) {
        "; Secure"
    } else {
        ""
    };
    format!(
        "{}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}",
        cookie_name(config)
    )
}

/// Where a request came from, for the sign-in throttle and an account's record.
#[derive(Debug, Clone, Default)]
pub struct Client {
    pub ip: Option<IpAddr>,
    pub user_agent: Option<String>,
}

impl Client {
    /// What the throttle counts: the address, or for IPv6 its /64, which one machine can hold
    /// entirely.
    pub fn throttle_address(&self) -> Option<String> {
        self.ip.map(|ip| match ip {
            IpAddr::V4(_) => ip.to_string(),
            IpAddr::V6(v6) => {
                let s = v6.segments();
                format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
            }
        })
    }
}

/// A signed-in person, or a chat turn acting as one.
///
/// A chat turn's token is accepted here as the chat's owner, narrowed twice: it reaches the
/// chat's org only ([`UserRow::chat_org`], which `db::access` checks), and it only reads: any
/// request other than `GET` is 403 before a handler runs. Its own writes go through
/// [`ChatTurnAuth`] instead.
pub struct Session(pub UserRow);

/// What a chat token may not do.
pub const CHAT_MAY_ONLY_PROPOSE: &str = "the chat may only propose";

#[derive(sqlx::FromRow)]
pub struct SessionIdentity {
    #[sqlx(flatten)]
    pub user: UserRow,
    pub session_id: Uuid,
    pub last_seen_at: DateTime<Utc>,
    pub kind: String,
    pub access_used: bool,
}

#[derive(sqlx::FromRow)]
pub struct ChatIdentity {
    #[sqlx(flatten)]
    pub user: UserRow,
    pub org_id: Uuid,
}

/// Whether `user` must set up a second factor before using the board.
pub async fn must_enrol(
    conn: &mut PgConnection,
    config: &Config,
    user: &UserRow,
) -> AppResult<bool> {
    if !config.require_staff_mfa {
        return Ok(false);
    }
    let staff: bool = user.is_admin
        || sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM memberships WHERE user_id = $1 AND role = 'staff')",
        )
        .bind(user.id)
        .fetch_one(&mut *conn)
        .await?;
    Ok(staff && !crate::identity::mfa::factors(conn, user.id).await?.any())
}

/// A leased chat turn, by the chat token its runner holds: the only caller of
/// `/runner/chat-turns/{id}/…`. Not locked; the handler locks the turn again.
pub struct ChatTurnAuth(pub crate::chat::TurnRow);

/// A runner, by its enrolment token.
pub struct RunnerAuth(pub RunnerRow);

/// What every refused sign-in says, whatever the reason.
pub fn refused() -> AppError {
    AppError {
        message: "wrong email or password".to_owned(),
        ..AppError::unauthenticated()
    }
}

/// Holds `user`'s row until the transaction ends, and refuses if the account changed since its
/// password was checked. Whatever changes a password or adds a factor holds the same row and ends
/// sessions, so a sign-in in flight either finishes first and is ended, or is refused here.
pub async fn hold_account(conn: &mut PgConnection, user: &UserRow) -> AppResult<()> {
    let now: Option<(Option<String>, bool)> = sqlx::query_as(
        "SELECT password_hash, disabled_at IS NOT NULL FROM users WHERE id = $1 FOR UPDATE",
    )
    .bind(user.id)
    .fetch_optional(conn)
    .await?;
    match now {
        Some((hash, false)) if hash == user.password_hash => Ok(()),
        _ => Err(refused()),
    }
}

/// Starts a session for `user_id` and returns its token, which only the caller ever sees.
pub async fn new_session(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    client: &Client,
    with_factor: bool,
) -> AppResult<String> {
    let token = new_token();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, ip, user_agent, factor_at) \
         VALUES ($1, $2, now() + make_interval(hours => $3), $4, $5, \
         CASE WHEN $6 THEN now() END)",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(config.session_max_hours)
    .bind(client.ip.map(|ip| ip.to_string()))
    .bind(&client.user_agent)
    .bind(with_factor)
    .execute(conn)
    .await?;
    Ok(token)
}

/// Starts a terminal's device session for `user_id`, named and placed as the grant that asked for
/// it, and returns its token.
pub async fn new_device_session(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    name: &str,
    client: &Client,
) -> AppResult<String> {
    let token = new_token();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, ip, user_agent, kind, name) \
         VALUES ($1, $2, now() + make_interval(days => $3), $4, $5, 'device', $6)",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(config.device_max_days)
    .bind(client.ip.map(|ip| ip.to_string()))
    .bind(&client.user_agent)
    .bind(name)
    .execute(conn)
    .await?;
    Ok(token)
}

/// Starts an MCP client's session for `user_id`, named after the client its person approved,
/// and returns its token. It lives as a device session does, and only `/mcp` takes it.
pub async fn new_mcp_session(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    name: &str,
    client: &Client,
) -> AppResult<String> {
    let token = new_token();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, ip, user_agent, kind, name) \
         VALUES ($1, $2, now() + make_interval(days => $3), $4, $5, 'mcp', $6)",
    )
    .bind(token_hash(&token))
    .bind(user_id)
    .bind(config.device_max_days)
    .bind(client.ip.map(|ip| ip.to_string()))
    .bind(&client.user_agent)
    .bind(name)
    .execute(conn)
    .await?;
    Ok(token)
}

/// A session's new token, for a caller that just changed what protects the account: in the
/// cookie if it came by cookie, else in the answer, with a phone session's new refresh token.
pub struct Rotated {
    pub token: Option<String>,
    pub cookie: Option<String>,
    pub refresh_token: Option<String>,
}

/// Gives the session `user` is on a new token. The owner's response to a suspected theft is to
/// change something, and that must not leave a copy of this very token working.
pub async fn rotate_session(
    conn: &mut PgConnection,
    config: &Config,
    user: &UserRow,
) -> AppResult<Rotated> {
    let token = new_token();
    // A phone's refresh token is the stronger copy: it goes too, and is not kept as spent, so
    // the old one is simply dead rather than a retry within the grace.
    let refresh = new_token();
    let kind: Option<String> = sqlx::query_scalar(
        "UPDATE sessions SET token_hash = $2, \
         refresh_hash = CASE WHEN kind = 'phone' THEN $3 END, \
         access_expires_at = CASE WHEN kind = 'phone' \
             THEN now() + make_interval(secs => $4) END, \
         refreshed_at = CASE WHEN kind = 'phone' THEN now() END, \
         access_used = false \
         WHERE id = $1 RETURNING kind",
    )
    .bind(user.session_id)
    .bind(token_hash(&token))
    .bind(token_hash(&refresh))
    .bind(crate::identity::phone::ACCESS_SECONDS as f64)
    .fetch_optional(conn)
    .await?;
    if user.session_in_cookie {
        let max_age = i64::from(config.session_max_hours) * 3600;
        return Ok(Rotated {
            token: None,
            cookie: Some(session_cookie(config, &token, max_age)),
            refresh_token: None,
        });
    }
    Ok(Rotated {
        token: Some(token),
        cookie: None,
        refresh_token: (kind.as_deref() == Some("phone")).then_some(refresh),
    })
}

/// Ends every session of `user_id` but `keep`, any sign-in still waiting for its second factor,
/// any passkey being registered, any pairing a phone could still use, and any terminal's grant
/// or MCP client's code approved but not yet collected; answers how many sessions ended.
pub async fn end_sessions(
    conn: &mut PgConnection,
    user_id: Uuid,
    keep: Option<Uuid>,
) -> AppResult<u64> {
    for table in [
        "mfa_tickets",
        "passkey_registrations",
        "device_grants",
        "device_pairings",
        "oauth_requests",
    ] {
        sqlx::query(&format!("DELETE FROM {table} WHERE user_id = $1"))
            .bind(user_id)
            .execute(&mut *conn)
            .await?;
    }
    let ended = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND id IS DISTINCT FROM $2")
        .bind(user_id)
        .bind(keep)
        .execute(conn)
        .await?;
    Ok(ended.rows_affected())
}

/// Gives back every job `user_id` holds in `org_id`, or in every org: its token dies and the
/// job queues again. For someone who may no longer do that work.
pub async fn release_claims(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    org_id: Option<Uuid>,
) -> AppResult<()> {
    let sql = format!(
        "SELECT {JOB_COLUMNS} FROM jobs WHERE claimed_by = $1 AND status = 'leased' \
         AND ($2::uuid IS NULL OR org_id = $2) FOR UPDATE"
    );
    let held: Vec<JobRow> = sqlx::query_as(&sql)
        .bind(user_id)
        .bind(org_id)
        .fetch_all(&mut *conn)
        .await?;
    for job in &held {
        crate::board::engine::lease_lost(conn, job, config.max_attempts).await?;
    }
    Ok(())
}

/// Takes `user_id` off the board: no sign-in, no session, no org, no job.
pub async fn disable_user(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
) -> AppResult<()> {
    sqlx::query("UPDATE users SET disabled_at = now(), is_admin = false WHERE id = $1")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM memberships WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    release_claims(conn, config, user_id, None).await?;
    end_sessions(conn, user_id, None).await?;
    record(conn, user_id, "account_disabled", &Client::default()).await
}

/// Whether org `org_id`'s word is enough to sign `user_id` in: only for someone with no other
/// way in, and who belongs to no other org. A product vouches for its own reporters, and for
/// nobody else's.
pub async fn may_sign_in_by_code(
    conn: &mut PgConnection,
    user_id: Uuid,
    org_id: Uuid,
) -> AppResult<bool> {
    let allowed: bool = sqlx::query_scalar(
        "SELECT u.password_hash IS NULL AND NOT u.is_admin AND u.disabled_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = u.id \
                         AND (m.role = 'staff' OR m.org_id <> $2)) \
         AND NOT EXISTS (SELECT 1 FROM passkeys p WHERE p.user_id = u.id) \
         AND NOT EXISTS (SELECT 1 FROM user_totp t WHERE t.user_id = u.id \
                         AND t.confirmed_at IS NOT NULL) \
         FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .bind(org_id)
    .fetch_one(conn)
    .await?;
    Ok(allowed)
}

/// Adds to an account's record. Secrets never reach it: only what happened, when, and from
/// where.
pub async fn record(
    conn: &mut PgConnection,
    user_id: Uuid,
    kind: &str,
    client: &Client,
) -> AppResult<()> {
    sqlx::query("INSERT INTO auth_events (user_id, kind, ip, user_agent) VALUES ($1, $2, $3, $4)")
        .bind(user_id)
        .bind(kind)
        .bind(client.ip.map(|ip| ip.to_string()))
        .bind(&client.user_agent)
        .execute(conn)
        .await?;
    tracing::info!(%user_id, kind, "account event");
    Ok(())
}

/// Removes what has expired: sessions, login codes, stale throttle counts, old records. The
/// checks do not depend on this; it keeps the tables small and sessions out of a dump.
pub async fn sweep(state: &AppState) -> anyhow::Result<()> {
    sqlx::query(&format!(
        "DELETE FROM sessions s WHERE NOT ({})",
        alive(1, 2, 3)
    ))
    .bind(state.config.session_idle_minutes)
    .bind(state.config.device_idle_days)
    .bind(state.config.phone_idle_days)
    .execute(&state.db)
    .await?;
    sqlx::query("DELETE FROM device_grants WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query("DELETE FROM device_pairings WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query("DELETE FROM oauth_requests WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query(
        "DELETE FROM oauth_apps WHERE used_at IS NULL AND created_at < now() - interval '1 day'",
    )
    .execute(&state.db)
    .await?;
    sqlx::query("DELETE FROM login_codes WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query(
        "DELETE FROM login_throttle WHERE NOT disabled \
         AND last_failure_at < now() - interval '30 days'",
    )
    .execute(&state.db)
    .await?;
    sqlx::query("DELETE FROM auth_events WHERE at < now() - make_interval(days => $1)")
        .bind(EVENT_DAYS)
        .execute(&state.db)
        .await?;
    Ok(())
}

/// The live session a token belongs to, if any.
pub async fn session_by_token(
    conn: &mut PgConnection,
    config: &Config,
    hash: &str,
) -> AppResult<Option<SessionIdentity>> {
    let sql = format!(
        "SELECT u.id, u.email, u.name, u.password_hash, u.is_admin, \
         s.id AS session_id, s.last_seen_at, s.kind, s.access_used \
         FROM sessions s JOIN users u ON u.id = s.user_id \
         WHERE s.token_hash = $1 AND {} \
         AND (s.access_expires_at IS NULL OR s.access_expires_at > now())",
        alive(2, 3, 4)
    );
    Ok(sqlx::query_as(&sql)
        .bind(hash)
        .bind(config.session_idle_minutes)
        .bind(config.device_idle_days)
        .bind(config.phone_idle_days)
        .fetch_optional(conn)
        .await?)
}

/// Whether a session last used at `last_seen_at` is due for a new mark.
pub fn touch_due(last_seen_at: DateTime<Utc>) -> bool {
    Utc::now() - last_seen_at > Duration::seconds(TOUCH_SECONDS)
}

/// Marks a phone session's access token as having reached its phone: from now on an earlier
/// refresh token is a copy, never a retry.
pub async fn mark_access_used(conn: &mut PgConnection, hash: &str) -> AppResult<()> {
    sqlx::query("UPDATE sessions SET access_used = true WHERE token_hash = $1")
        .bind(hash)
        .execute(conn)
        .await?;
    Ok(())
}

/// Marks a session as used now.
pub async fn touch_session(conn: &mut PgConnection, hash: &str) -> AppResult<()> {
    sqlx::query("UPDATE sessions SET last_seen_at = now() WHERE token_hash = $1")
        .bind(hash)
        .execute(conn)
        .await?;
    Ok(())
}

/// The owner of the leased chat turn a token belongs to, if any.
pub async fn chat_by_token(conn: &mut PgConnection, hash: &str) -> AppResult<Option<ChatIdentity>> {
    Ok(sqlx::query_as(
        "SELECT u.id, u.email, u.name, u.password_hash, u.is_admin, t.org_id \
         FROM chat_turns t JOIN chats c ON c.id = t.chat_id JOIN users u ON u.id = c.user_id \
         WHERE t.token_hash = $1 AND t.status = 'leased' AND t.lease_expires_at > now()",
    )
    .bind(hash)
    .fetch_optional(conn)
    .await?)
}

/// The runner an enrolment token belongs to, if any.
pub async fn runner_by_token(conn: &mut PgConnection, token: &str) -> AppResult<Option<RunnerRow>> {
    let sql = format!("SELECT {RUNNER_COLUMNS} FROM runners WHERE token_hash = $1");
    Ok(sqlx::query_as(&sql)
        .bind(token_hash(token))
        .fetch_optional(conn)
        .await?)
}

/// The leased job `job_id` whose token is `token`; locked for the transaction.
pub async fn leased_job_by_token(
    conn: &mut PgConnection,
    job_id: Uuid,
    token: &str,
) -> AppResult<Option<JobRow>> {
    let sql = format!(
        "SELECT {JOB_COLUMNS} FROM jobs WHERE id = $1 AND token_hash = $2 AND status = 'leased' FOR UPDATE"
    );
    Ok(sqlx::query_as(&sql)
        .bind(job_id)
        .bind(token_hash(token))
        .fetch_optional(conn)
        .await?)
}

/// Ends the session a token belongs to, and answers whose it was.
pub async fn end_session_by_token(conn: &mut PgConnection, token: &str) -> AppResult<Option<Uuid>> {
    Ok(
        sqlx::query_scalar("DELETE FROM sessions WHERE token_hash = $1 RETURNING user_id")
            .bind(token_hash(token))
            .fetch_optional(conn)
            .await?,
    )
}
