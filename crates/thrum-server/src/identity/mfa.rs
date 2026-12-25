//! Second factors: passkeys, TOTP and recovery codes, and the ticket that carries a
//! correct password to the factor that completes it.

use chrono::Utc;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use sqlx::PgConnection;
use uuid::Uuid;
use webauthn_rs::prelude::{Passkey, PasskeyAuthentication, Url, Webauthn, WebauthnBuilder};

use crate::error::{AppError, AppResult};
use crate::identity::secrets::{new_token, token_hash};
use crate::vault::{Keys, SecretsKey};
use crate::{AppState, Config};

const STEP_SECONDS: i64 = 30;
const DIGITS: u32 = 6;
/// Steps either side of now a code is accepted for, for a slow phone or a slow typist.
const DRIFT_STEPS: i64 = 1;
const SEED_BYTES: usize = 20;
const RECOVERY_CODES: usize = 10;
const TICKET_MINUTES: i32 = 5;
/// How long a proven factor lets a session change factors without another.
pub const RECENT_FACTOR_MINUTES: i32 = 15;
/// How long a passkey registration may take.
pub const REGISTRATION_MINUTES: i32 = 5;
/// How long a TOTP seed waits for its first code.
const PENDING_TOTP_MINUTES: i32 = 15;

/// The code of `step`, by RFC 6238 and its RFC 4226 truncation.
pub fn totp_code(seed: &[u8], step: i64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(seed).expect("HMAC takes any key");
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[digest.len() - 1] & 0x0f);
    let bytes: [u8; 4] = digest[offset..offset + 4]
        .try_into()
        .expect("four bytes from a 20-byte digest");
    let number = u32::from_be_bytes(bytes) & 0x7fff_ffff;
    format!(
        "{:0width$}",
        number % 10u32.pow(DIGITS),
        width = DIGITS as usize
    )
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

/// The step `code` belongs to around `now`, checking every one so the answer takes the same
/// time wherever it matches.
fn step_of(seed: &[u8], code: &str, now: i64) -> Option<i64> {
    (now - DRIFT_STEPS..=now + DRIFT_STEPS)
        .filter(|step| same(&totp_code(seed, *step), code))
        .fold(None, |found, step| found.or(Some(step)))
}

fn current_step() -> i64 {
    Utc::now().timestamp() / STEP_SECONDS
}

/// Where a TOTP seed is sealed for: only this person's row can open it.
fn seed_aad(user_id: Uuid) -> String {
    format!("totp:{user_id}")
}

/// What an authenticator app scans.
pub fn otpauth_uri(email: &str, seed: &str) -> String {
    let mut url = Url::parse("otpauth://totp/").expect("a literal URL");
    url.set_path(&format!("/thrum:{email}"));
    url.query_pairs_mut()
        .append_pair("secret", seed)
        .append_pair("issuer", "thrum")
        .append_pair("algorithm", "SHA1")
        .append_pair("digits", &DIGITS.to_string())
        .append_pair("period", &STEP_SECONDS.to_string());
    url.to_string()
}

/// `text` as a QR code, one string of `0` and `1` per row, for the apps to draw: the seed in it
/// must never go to a service that renders QR codes.
pub fn qr_rows(text: &str) -> AppResult<Vec<String>> {
    let code = qrcode::QrCode::new(text).map_err(AppError::internal)?;
    let width = code.width();
    let cells: Vec<char> = code
        .to_colors()
        .into_iter()
        .map(|c| if c == qrcode::Color::Dark { '1' } else { '0' })
        .collect();
    Ok(cells
        .chunks(width)
        .map(|row| row.iter().collect())
        .collect())
}

/// Starts a TOTP enrolment, replacing one left unfinished; returns the seed, shown once, or
/// `None` when TOTP is on already, which this never overwrites.
pub async fn begin_totp(
    conn: &mut PgConnection,
    key: &SecretsKey,
    user_id: Uuid,
) -> AppResult<Option<String>> {
    let mut bytes = [0u8; SEED_BYTES];
    rand::fill(&mut bytes);
    let seed = BASE32_NOPAD.encode(&bytes);
    let (nonce, sealed) = key.seal(&seed_aad(user_id), &seed);
    let stored = sqlx::query(
        "INSERT INTO user_totp (user_id, ciphertext, nonce, key_id) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id) DO UPDATE SET ciphertext = $2, nonce = $3, key_id = $4, \
         last_step = 0, created_at = now() WHERE user_totp.confirmed_at IS NULL",
    )
    .bind(user_id)
    .bind(&sealed)
    .bind(&nonce)
    .bind(key.id())
    .execute(conn)
    .await?;
    Ok((stored.rows_affected() == 1).then_some(seed))
}

/// Whether a TOTP enrolment waits for its first code.
pub async fn totp_pending(conn: &mut PgConnection, user_id: Uuid) -> AppResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM user_totp WHERE user_id = $1 AND confirmed_at IS NULL \
         AND created_at > now() - make_interval(mins => $2))",
    )
    .bind(user_id)
    .bind(PENDING_TOTP_MINUTES)
    .fetch_one(conn)
    .await?)
}

#[derive(sqlx::FromRow)]
struct TotpRow {
    ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    key_id: String,
}

/// Accepts `code` for `user_id`'s TOTP at most once. `confirmed` picks the factor in use, or
/// else the enrolment waiting for its first code.
async fn accept_totp(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    code: &str,
    confirmed: bool,
) -> AppResult<bool> {
    let row: Option<TotpRow> = sqlx::query_as(
        "SELECT ciphertext, nonce, key_id FROM user_totp WHERE user_id = $1 \
         AND (confirmed_at IS NOT NULL) = $2 \
         AND ($2 OR created_at > now() - make_interval(mins => $3))",
    )
    .bind(user_id)
    .bind(confirmed)
    .bind(PENDING_TOTP_MINUTES)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    let seed = Keys::of(config)
        .open(&row.key_id, &seed_aad(user_id), &row.nonce, &row.ciphertext)
        .and_then(|seed| BASE32_NOPAD.decode(seed.as_bytes()).ok());
    // A lost key must not stop the person reaching their recovery codes.
    let Some(seed) = seed else {
        tracing::error!(%user_id, "a TOTP seed cannot be opened");
        return Ok(false);
    };
    let Some(step) = step_of(&seed, code.trim(), current_step()) else {
        return Ok(false);
    };
    // A code seen once is dead, however many tabs race to use it.
    let fresh =
        sqlx::query("UPDATE user_totp SET last_step = $2 WHERE user_id = $1 AND last_step < $2")
            .bind(user_id)
            .bind(step)
            .execute(conn)
            .await?;
    Ok(fresh.rows_affected() == 1)
}

pub async fn check_totp(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    code: &str,
) -> AppResult<bool> {
    accept_totp(conn, config, user_id, code, true).await
}

/// The first code of an enrolment; when right, TOTP is on.
pub async fn confirm_totp(
    conn: &mut PgConnection,
    config: &Config,
    user_id: Uuid,
    code: &str,
) -> AppResult<bool> {
    if !accept_totp(conn, config, user_id, code, false).await? {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE user_totp SET confirmed_at = now() WHERE user_id = $1 AND confirmed_at IS NULL",
    )
    .bind(user_id)
    .execute(conn)
    .await?;
    Ok(true)
}

/// Fresh recovery codes in place of any left: 80 random bits each, shown once.
pub async fn new_recovery_codes(conn: &mut PgConnection, user_id: Uuid) -> AppResult<Vec<String>> {
    sqlx::query("DELETE FROM recovery_codes WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *conn)
        .await?;
    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let mut bytes = [0u8; 10];
        rand::fill(&mut bytes);
        let text = BASE32_NOPAD.encode(&bytes);
        let groups: Vec<&str> = text
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).expect("base32 is ASCII"))
            .collect();
        let code = groups.join("-");
        sqlx::query("INSERT INTO recovery_codes (user_id, code_hash) VALUES ($1, $2)")
            .bind(user_id)
            .bind(recovery_hash(&code))
            .execute(&mut *conn)
            .await?;
        codes.push(code);
    }
    Ok(codes)
}

/// The same code however it was typed.
fn recovery_hash(code: &str) -> String {
    let plain: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    token_hash(&plain)
}

/// Spends one recovery code; false when it is wrong or was used.
pub async fn use_recovery_code(
    conn: &mut PgConnection,
    user_id: Uuid,
    code: &str,
) -> AppResult<bool> {
    let spent = sqlx::query(
        "UPDATE recovery_codes SET used_at = now() \
         WHERE user_id = $1 AND code_hash = $2 AND used_at IS NULL",
    )
    .bind(user_id)
    .bind(recovery_hash(code))
    .execute(conn)
    .await?;
    Ok(spent.rows_affected() == 1)
}

/// What protects an account.
#[derive(Debug, sqlx::FromRow)]
pub struct Factors {
    pub totp: bool,
    pub passkeys: i64,
    pub recovery_codes: i64,
}

impl Factors {
    pub fn any(&self) -> bool {
        self.totp || self.passkeys > 0
    }

    /// The ways to answer a ticket, strongest first.
    pub fn methods(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.passkeys > 0 {
            out.push("passkey");
        }
        if self.totp {
            out.push("totp");
        }
        if self.recovery_codes > 0 {
            out.push("recovery_code");
        }
        out
    }
}

pub async fn factors(conn: &mut PgConnection, user_id: Uuid) -> AppResult<Factors> {
    Ok(sqlx::query_as(
        "SELECT \
         EXISTS (SELECT 1 FROM user_totp WHERE user_id = $1 AND confirmed_at IS NOT NULL) AS totp, \
         (SELECT count(*) FROM passkeys WHERE user_id = $1) AS passkeys, \
         (SELECT count(*) FROM recovery_codes WHERE user_id = $1 AND used_at IS NULL) \
         AS recovery_codes",
    )
    .bind(user_id)
    .fetch_one(conn)
    .await?)
}

/// A ticket's holder knows the password and has five minutes to finish. `phone` names the
/// phone session the native app asked for.
pub async fn new_ticket(
    conn: &mut PgConnection,
    user_id: Uuid,
    cookie: bool,
    phone: Option<&str>,
) -> AppResult<String> {
    let ticket = new_token();
    sqlx::query(
        "INSERT INTO mfa_tickets (ticket_hash, user_id, cookie, expires_at, phone) \
         VALUES ($1, $2, $3, now() + make_interval(mins => $4), $5)",
    )
    .bind(token_hash(&ticket))
    .bind(user_id)
    .bind(cookie)
    .bind(TICKET_MINUTES)
    .bind(phone)
    .execute(conn)
    .await?;
    Ok(ticket)
}

#[derive(sqlx::FromRow)]
pub struct Ticket {
    pub user_id: Uuid,
    pub cookie: bool,
    pub passkey_state: Option<serde_json::Value>,
    pub phone: Option<String>,
}

pub async fn ticket(conn: &mut PgConnection, ticket: &str) -> AppResult<Ticket> {
    let found: Option<Ticket> = sqlx::query_as(
        "SELECT user_id, cookie, passkey_state, phone FROM mfa_tickets \
         WHERE ticket_hash = $1 AND expires_at > now()",
    )
    .bind(token_hash(ticket))
    .fetch_optional(conn)
    .await?;
    found.ok_or_else(|| AppError {
        message: "that sign-in took too long; start again".to_owned(),
        ..AppError::unauthenticated()
    })
}

/// Holds the challenge a passkey must answer, on its ticket: the server's copy is what stops
/// an answer being replayed.
pub async fn hold_challenge(
    conn: &mut PgConnection,
    ticket: &str,
    state: &PasskeyAuthentication,
) -> AppResult<()> {
    sqlx::query("UPDATE mfa_tickets SET passkey_state = $2 WHERE ticket_hash = $1")
        .bind(token_hash(ticket))
        .bind(serde_json::to_value(state).map_err(AppError::internal)?)
        .execute(conn)
        .await?;
    Ok(())
}

/// Spends a ticket; false when a racing request already did.
pub async fn spend_ticket(conn: &mut PgConnection, ticket: &str) -> AppResult<bool> {
    let spent = sqlx::query("DELETE FROM mfa_tickets WHERE ticket_hash = $1")
        .bind(token_hash(ticket))
        .execute(conn)
        .await?;
    Ok(spent.rows_affected() == 1)
}

/// The relying party: the board's public address, which every passkey is bound to.
pub fn webauthn(config: &Config) -> AppResult<Webauthn> {
    let unavailable =
        || AppError::conflict("passkeys need THRUM_PUBLIC_URL to be set on the board's host");
    let origin = config
        .public_url
        .as_deref()
        .and_then(|url| Url::parse(url).ok())
        .ok_or_else(unavailable)?;
    let host = origin.host_str().ok_or_else(unavailable)?.to_owned();
    WebauthnBuilder::new(&host, &origin)
        .and_then(|builder| builder.rp_name("thrum").build())
        .map_err(AppError::internal)
}

#[derive(sqlx::FromRow)]
pub struct PasskeyRow {
    pub id: Uuid,
    pub passkey: sqlx::types::Json<Passkey>,
}

pub async fn passkeys_of(conn: &mut PgConnection, user_id: Uuid) -> AppResult<Vec<PasskeyRow>> {
    Ok(
        sqlx::query_as("SELECT id, passkey FROM passkeys WHERE user_id = $1 ORDER BY created_at")
            .bind(user_id)
            .fetch_all(conn)
            .await?,
    )
}

/// Seals every TOTP seed under the current key, for `thrum rekey-secrets`; answers how many
/// were sealed again and how many are under a key the board no longer has.
pub async fn rekey(conn: &mut PgConnection, keys: Keys<'_>) -> AppResult<(usize, usize)> {
    let Some(current) = keys.current else {
        return Ok((0, 0));
    };
    let rows: Vec<(Uuid, Vec<u8>, Vec<u8>, String)> = sqlx::query_as(
        "SELECT user_id, ciphertext, nonce, key_id FROM user_totp WHERE key_id <> $1 FOR UPDATE",
    )
    .bind(current.id())
    .fetch_all(&mut *conn)
    .await?;
    let (mut sealed_again, mut unreadable) = (0, 0);
    for (user_id, ciphertext, nonce, key_id) in rows {
        let aad = seed_aad(user_id);
        let Some(seed) = keys.open(&key_id, &aad, &nonce, &ciphertext) else {
            unreadable += 1;
            continue;
        };
        let (nonce, sealed) = current.seal(&aad, &seed);
        sqlx::query(
            "UPDATE user_totp SET ciphertext = $2, nonce = $3, key_id = $4 WHERE user_id = $1",
        )
        .bind(user_id)
        .bind(&sealed)
        .bind(&nonce)
        .bind(current.id())
        .execute(&mut *conn)
        .await?;
        sealed_again += 1;
    }
    Ok((sealed_again, unreadable))
}

/// Removes what has expired from the sign-in tables.
pub async fn sweep(state: &AppState) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM mfa_tickets WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query("DELETE FROM passkey_registrations WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 6238 appendix B, SHA-1, cut to six digits.
    #[test]
    fn the_rfc_vectors() {
        let seed = b"12345678901234567890";
        for (time, expected) in [
            (59, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
        ] {
            assert_eq!(totp_code(seed, time / STEP_SECONDS), expected, "{time}");
        }
    }

    #[test]
    fn a_code_works_one_step_either_way_and_no_further() {
        let seed = b"12345678901234567890";
        let now = 1_000_000;
        let code = |step| totp_code(seed, step);
        assert_eq!(step_of(seed, &code(now), now), Some(now));
        assert_eq!(step_of(seed, &code(now - 1), now), Some(now - 1));
        assert_eq!(step_of(seed, &code(now + 1), now), Some(now + 1));
        assert_eq!(step_of(seed, &code(now - 2), now), None);
        assert_eq!(step_of(seed, &code(now + 2), now), None);
        assert_eq!(step_of(seed, "", now), None);
    }

    #[test]
    fn the_uri_names_the_board_and_the_person() {
        let uri = otpauth_uri("ana@acme.example", "ABC");
        assert!(
            uri.starts_with("otpauth://totp/thrum:ana@acme.example?"),
            "{uri}"
        );
        assert!(uri.contains("secret=ABC&issuer=thrum&"), "{uri}");
    }

    #[test]
    fn a_qr_code_is_square_rows_of_bits() {
        let rows = qr_rows("otpauth://totp/thrum:a@b?secret=ABC").unwrap();
        assert!(rows.iter().all(|r| r.len() == rows.len()));
        assert!(rows.iter().all(|r| r.chars().all(|c| c == '0' || c == '1')));
    }

    #[test]
    fn a_recovery_code_is_one_code_however_it_is_typed() {
        assert_eq!(recovery_hash("abcd-efgh"), recovery_hash(" ABCD EFGH "));
        assert_ne!(recovery_hash("ABCD-EFGH"), recovery_hash("ABCD-EFGI"));
    }
}
