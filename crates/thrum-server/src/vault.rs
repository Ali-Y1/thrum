//! Org secrets: values staff set in the board, sealed with AES-256-GCM under the
//! host's `THRUM_SECRETS_KEY`, never returned by an endpoint, and handed only to the jobs of
//! the station kinds each one names, as environment variables of that run.

use std::collections::BTreeMap;

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use thrum_lifecycle::StationKind;
use uuid::Uuid;

use crate::AppState;
use crate::board::engine::Holder;
use crate::error::{AppError, AppResult};

/// The variable on the board's host that holds the master key: 32 bytes, 64 hex digits.
pub const KEY_ENV: &str = "THRUM_SECRETS_KEY";

/// The key a rotation replaces: rows sealed with it still open until
/// [`rekey`] seals them again under [`KEY_ENV`].
pub const PREVIOUS_KEY_ENV: &str = "THRUM_SECRETS_KEY_PREVIOUS";

/// The longest value a secret takes.
pub const MAX_VALUE_BYTES: usize = 16 * 1024;

/// The master key. Its `Debug` names its id, never its bytes.
#[derive(Clone)]
pub struct SecretsKey {
    cipher: Aes256Gcm,
    id: String,
}

impl std::fmt::Debug for SecretsKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretsKey({})", self.id)
    }
}

impl SecretsKey {
    /// A key from 64 hex digits (`openssl rand -hex 32`).
    pub fn parse(hex_key: &str) -> anyhow::Result<SecretsKey> {
        let bytes = hex::decode(hex_key.trim()).map_err(|_| {
            anyhow::anyhow!("{KEY_ENV} is not hex; make one with `openssl rand -hex 32`")
        })?;
        anyhow::ensure!(
            bytes.len() == 32,
            "{KEY_ENV} is {} bytes; it takes 32 (64 hex digits)",
            bytes.len()
        );
        let id = hex::encode(Sha256::digest(&bytes))[..8].to_owned();
        let cipher = Aes256Gcm::new_from_slice(&bytes).expect("a 32-byte key");
        Ok(SecretsKey { cipher, id })
    }

    /// The first 8 hex digits of the key's SHA-256: which key sealed a value.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// `value` sealed for the row it belongs to: the nonce and the ciphertext.
    pub fn seal(&self, aad: &str, value: &str) -> (Vec<u8>, Vec<u8>) {
        let mut nonce = [0u8; 12];
        rand::fill(&mut nonce);
        let sealed = self
            .cipher
            .encrypt(
                &Nonce::from(nonce),
                Payload {
                    msg: value.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .expect("AES-GCM seals any value under the size limit");
        (nonce.to_vec(), sealed)
    }

    /// The value back, or `None` when it was sealed for another row or with another key.
    pub fn open(&self, aad: &str, nonce: &[u8], sealed: &[u8]) -> Option<String> {
        let nonce = Nonce::try_from(nonce).ok()?;
        let plain = self
            .cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: sealed,
                    aad: aad.as_bytes(),
                },
            )
            .ok()?;
        String::from_utf8(plain).ok()
    }
}

/// The board's keys: the one it seals with, and the one a rotation replaces.
#[derive(Debug, Clone, Copy, Default)]
pub struct Keys<'a> {
    pub current: Option<&'a SecretsKey>,
    pub previous: Option<&'a SecretsKey>,
}

impl<'a> Keys<'a> {
    pub fn of(config: &'a crate::Config) -> Keys<'a> {
        Keys {
            current: config.secrets_key.as_ref(),
            previous: config.secrets_key_previous.as_ref(),
        }
    }

    /// The key whose id is `key_id`, current or previous.
    pub fn by_id(&self, key_id: &str) -> Option<&'a SecretsKey> {
        [self.current, self.previous]
            .into_iter()
            .flatten()
            .find(|k| k.id() == key_id)
    }

    /// A row's value, opened with the key that sealed it.
    pub fn open(&self, key_id: &str, aad: &str, nonce: &[u8], sealed: &[u8]) -> Option<String> {
        self.by_id(key_id)?.open(aad, nonce, sealed)
    }
}

/// What a sealed value is bound to: its org, its project (or none) and its name. The label
/// keeps the name the tool had when secrets were first sealed: every stored value is
/// bound to it, so it never changes.
pub fn aad(org_id: Uuid, project_id: Option<Uuid>, name: &str) -> String {
    let project = project_id.map_or_else(|| "-".to_owned(), |p| p.to_string());
    format!("cairn-secret/v1\n{org_id}\n{project}\n{name}")
}

/// Names the board reads itself (a GitHub token): never delivered to a station.
pub fn is_board_own(name: &str) -> bool {
    name.starts_with(thrum_protocol::env::PREFIX)
}

/// Variables a run's process needs as the runner set them; a secret may not replace one.
const RESERVED: [&str; 10] = [
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "PWD", "TMPDIR", "TERM", "LANG", "IFS",
];

/// Every problem with a secret's name, scope and value, at once (an empty list: none).
/// `connections`: a connection may name it.
pub fn problems(
    name: &str,
    stations: &[StationKind],
    sessions: bool,
    connections: bool,
    value: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    let well_formed = (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
    if !well_formed {
        out.push(
            "a name is an environment variable: capitals, digits and _, starting with a capital, \
             at most 64"
                .to_owned(),
        );
    }
    if RESERVED.contains(&name) || name.starts_with("LD_") || name.starts_with("DYLD_") {
        out.push(format!(
            "{name} is the run's own variable; choose another name"
        ));
    }
    if is_board_own(name) && (!stations.is_empty() || sessions || connections) {
        out.push(format!(
            "{name} is the board's own (THRUM_…): it is never delivered to a station, a session or a connection"
        ));
    }
    if !is_board_own(name) && stations.is_empty() && !connections {
        out.push(
            "name the station kinds whose jobs receive it, or mark it for connections".to_owned(),
        );
    }
    if let Some(value) = value {
        if value.is_empty() {
            out.push("a secret needs a value".to_owned());
        }
        if value.len() > MAX_VALUE_BYTES {
            out.push(format!("a value is at most {MAX_VALUE_BYTES} bytes"));
        }
        if value.contains('\0') {
            out.push("a value holds no NUL byte".to_owned());
        }
    }
    out
}

/// The key, or the 409 every secrets endpoint answers without one.
pub fn require_key(state: &AppState) -> AppResult<&SecretsKey> {
    state.config.secrets_key.as_ref().ok_or_else(|| {
        AppError::conflict(format!(
            "the board keeps no secrets: {KEY_ENV} is not set on its host"
        ))
    })
}

/// Who caused an org event: staff by id, or the board itself.
#[derive(Debug, Clone, Copy)]
pub enum By {
    Staff(Uuid),
    Board,
}

/// Record what happened to an org's settings. `data` names secrets, never holds a value.
pub async fn org_event(
    conn: &mut PgConnection,
    org_id: Uuid,
    kind: &str,
    by: By,
    data: Value,
) -> AppResult<()> {
    let (actor_kind, user_id) = match by {
        By::Staff(id) => ("staff", Some(id)),
        By::Board => ("system", None),
    };
    sqlx::query(
        "INSERT INTO org_events (org_id, kind, actor_kind, actor_user_id, data) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(org_id)
    .bind(kind)
    .bind(actor_kind)
    .bind(user_id)
    .bind(data)
    .execute(conn)
    .await?;
    Ok(())
}

/// Environment variables for one run. Serialized as a plain object; its `Debug` lists the
/// names only, so a logged lease never shows a value.
#[derive(Clone, Default, Serialize)]
#[serde(transparent)]
pub struct Env(pub BTreeMap<String, String>);

impl Env {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// A sealed value as stored: its ciphertext, its nonce and the id of the key that sealed it.
type SealedValue = (Vec<u8>, Vec<u8>, String);

#[derive(sqlx::FromRow)]
struct Sealed {
    name: String,
    project_id: Option<Uuid>,
    ciphertext: Vec<u8>,
    nonce: Vec<u8>,
    key_id: String,
    stations: Vec<String>,
    sessions: bool,
}

/// The secrets job `job_id` receives, now that `holder` leased it: those of its org, or of
/// its item's project (which wins over the org's of the same name), that name the job's
/// station kind; for a person's session, only those staff let sessions have. Each delivery,
/// and each secret held back because the key is missing or changed, is an org event.
pub async fn deliver(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    job_id: Uuid,
    holder: Holder,
) -> AppResult<Env> {
    let (org_id, project_id, item_key, station): (Uuid, Uuid, String, String) = sqlx::query_as(
        "SELECT j.org_id, i.project_id, i.key, j.station FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE j.id = $1",
    )
    .bind(job_id)
    .fetch_one(&mut *conn)
    .await?;
    let person = matches!(holder, Holder::Person(_));
    let (env, withheld) = open_for(conn, keys, org_id, project_id, &station, person).await?;
    let (by, to) = match holder {
        Holder::Runner(id) => (By::Board, json!({ "runner": runner_name(conn, id).await? })),
        Holder::Person(id) => (By::Staff(id), json!({ "session": id })),
    };
    let about = json!({ "job_id": job_id, "item": item_key, "station": station, "to": to });
    record(conn, keys, org_id, by, about, &env, &withheld).await?;
    Ok(Env(env))
}

/// The secrets a feature map's survey of project `project_id` receives: the ones
/// granted to the verify station, whose browser and sign-in it uses, as [`deliver`] gives a
/// verify job; each delivery an org event naming the survey.
pub async fn deliver_survey(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    project_id: Uuid,
    survey_id: Uuid,
    runner_id: Uuid,
) -> AppResult<Env> {
    let station = StationKind::Verify.as_str();
    let (env, withheld) = open_for(conn, keys, org_id, project_id, station, false).await?;
    let about = json!({
        "survey_id": survey_id, "station": station,
        "to": { "runner": runner_name(conn, runner_id).await? },
    });
    record(conn, keys, org_id, By::Board, about, &env, &withheld).await?;
    Ok(Env(env))
}

/// The secrets granted to verify of org `org_id` and its project, for a board task that reaches
/// stage as verify does (an upkeep); `about` names it in the delivery's event.
pub async fn deliver_task(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    project_id: Uuid,
    mut about: Value,
    runner_id: Uuid,
) -> AppResult<Env> {
    let station = StationKind::Verify.as_str();
    let (env, withheld) = open_for(conn, keys, org_id, project_id, station, false).await?;
    about["station"] = json!(station);
    about["to"] = json!({ "runner": runner_name(conn, runner_id).await? });
    record(conn, keys, org_id, By::Board, about, &env, &withheld).await?;
    Ok(Env(env))
}

async fn runner_name(conn: &mut PgConnection, id: Uuid) -> AppResult<String> {
    Ok(sqlx::query_scalar("SELECT name FROM runners WHERE id = $1")
        .bind(id)
        .fetch_one(conn)
        .await?)
}

/// The values of the secrets of org `org_id` or its project `project_id` (the project's wins)
/// that name `station`, a person's session's only when staff let sessions have them; and the
/// names that did not open.
async fn open_for(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    project_id: Uuid,
    station: &str,
    person: bool,
) -> AppResult<(BTreeMap<String, String>, Vec<String>)> {
    let rows: Vec<Sealed> = sqlx::query_as(
        "SELECT name, project_id, ciphertext, nonce, key_id, stations, sessions FROM secrets \
         WHERE org_id = $1 AND (project_id IS NULL OR project_id = $2) \
         ORDER BY name, project_id NULLS LAST",
    )
    .bind(org_id)
    .bind(project_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut env = BTreeMap::new();
    let mut withheld = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        // The project's row comes first; it shadows the org's of that name, scope and all.
        if !seen.insert(row.name.clone()) {
            continue;
        }
        if is_board_own(&row.name)
            || !row.stations.iter().any(|s| s == station)
            || (person && !row.sessions)
        {
            continue;
        }
        let opened = keys.open(
            &row.key_id,
            &aad(org_id, row.project_id, &row.name),
            &row.nonce,
            &row.ciphertext,
        );
        match opened {
            Some(value) => {
                env.insert(row.name, value);
            }
            None => withheld.push(row.name),
        }
    }
    Ok((env, withheld))
}

/// The org events of one delivery: what was delivered, and what was held back.
async fn record(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    by: By,
    about: Value,
    env: &BTreeMap<String, String>,
    withheld: &[String],
) -> AppResult<()> {
    if !env.is_empty() {
        let names: Vec<&String> = env.keys().collect();
        let mut data = about.clone();
        data["names"] = json!(names);
        org_event(conn, org_id, "secrets_delivered", by, data).await?;
    }
    if !withheld.is_empty() {
        tracing::warn!(
            ?about,
            ?withheld,
            "secrets held back: the board's key is missing or changed"
        );
        let reason = if keys.current.is_none() {
            format!("{KEY_ENV} is not set on the board's host")
        } else {
            "sealed with another key, or for another row".to_owned()
        };
        let mut data = about;
        data["names"] = json!(withheld);
        data["reason"] = json!(reason);
        org_event(conn, org_id, "secrets_withheld", by, data).await?;
    }
    Ok(())
}

/// The values of the secrets `names` that connections may name: of org `org_id`, or
/// of its project `project_id` (which wins over the org's of the same name), and only those
/// staff marked for connections. The values that opened, and the names that did not (missing,
/// not marked, or under a key the board does not have). For a person's session (`person`), only
/// those staff let sessions have too.
pub async fn open_names(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    project_id: Option<Uuid>,
    names: &[String],
    person: bool,
) -> AppResult<(Env, Vec<String>)> {
    if names.is_empty() {
        return Ok((Env::default(), Vec::new()));
    }
    let rows: Vec<Sealed> = sqlx::query_as(
        "SELECT name, project_id, ciphertext, nonce, key_id, stations, sessions FROM secrets \
         WHERE org_id = $1 AND (project_id IS NULL OR project_id = $2) AND connections \
           AND name = ANY($3) \
         ORDER BY name, project_id NULLS LAST",
    )
    .bind(org_id)
    .bind(project_id)
    .bind(names)
    .fetch_all(&mut *conn)
    .await?;
    let mut env = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    for row in rows {
        // The project's row comes first; it shadows the org's of that name.
        if !seen.insert(row.name.clone()) || is_board_own(&row.name) || (person && !row.sessions) {
            continue;
        }
        if let Some(value) = keys.open(
            &row.key_id,
            &aad(org_id, row.project_id, &row.name),
            &row.nonce,
            &row.ciphertext,
        ) {
            env.insert(row.name, value);
        }
    }
    let missing: Vec<String> = names
        .iter()
        .filter(|n| !env.contains_key(*n))
        .cloned()
        .collect();
    Ok((Env(env), missing))
}

/// A value the board itself reads for org `org_id` (a GitHub token): the org's secret of
/// that name when the key opens it, else the host's environment variable.
pub async fn board_value(state: &AppState, org_id: Uuid, name: &str) -> Option<String> {
    let keys = Keys::of(&state.config);
    if keys.current.is_some() {
        let row: Result<Option<SealedValue>, _> = sqlx::query_as(
            "SELECT ciphertext, nonce, key_id FROM secrets \
             WHERE org_id = $1 AND project_id IS NULL AND name = $2",
        )
        .bind(org_id)
        .bind(name)
        .fetch_optional(&state.db)
        .await;
        match row {
            Ok(Some((sealed, nonce, key_id))) if keys.by_id(&key_id).is_some() => {
                if let Some(value) = keys.open(&key_id, &aad(org_id, None, name), &nonce, &sealed) {
                    return Some(value);
                }
                tracing::warn!(%org_id, name, "an org secret does not open; using the host's");
            }
            Ok(Some(_)) => {
                tracing::warn!(%org_id, name, "an org secret was sealed with another key; using the host's");
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(%org_id, name, error = %e, "reading an org secret failed"),
        }
    }
    state.config.var(name)
}

/// What [`rekey`] did to an org's secrets, by `NAME` or `project/NAME`.
#[derive(Debug, Default, Serialize)]
pub struct Rekeyed {
    /// Sealed again under the current key.
    pub rekeyed: Vec<String>,
    /// Already under the current key: left as they are.
    pub skipped: usize,
    /// Sealed with a key the board no longer has: left as they are, to be set again.
    pub unreadable: Vec<String>,
}

/// Seal every secret of org `org_id` that is not under the current key again under it, in
/// the caller's transaction: rows already under it are skipped, rows under a key the board
/// does not have are named and left. Recorded as one org event, names only.
pub async fn rekey(
    conn: &mut PgConnection,
    keys: Keys<'_>,
    org_id: Uuid,
    by: By,
) -> AppResult<Rekeyed> {
    let current = keys.current.ok_or_else(|| {
        AppError::conflict(format!(
            "the board keeps no secrets: {KEY_ENV} is not set on its host"
        ))
    })?;
    #[derive(sqlx::FromRow)]
    struct Row {
        id: Uuid,
        name: String,
        project_id: Option<Uuid>,
        project: Option<String>,
        ciphertext: Vec<u8>,
        nonce: Vec<u8>,
        key_id: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT s.id, s.name, s.project_id, p.slug AS project, s.ciphertext, s.nonce, s.key_id \
         FROM secrets s LEFT JOIN projects p ON p.id = s.project_id \
         WHERE s.org_id = $1 ORDER BY s.name, p.slug NULLS FIRST FOR UPDATE OF s",
    )
    .bind(org_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Rekeyed::default();
    let mut from = std::collections::BTreeSet::new();
    for row in rows {
        let label = match &row.project {
            Some(p) => format!("{p}/{}", row.name),
            None => row.name.clone(),
        };
        if row.key_id == current.id() {
            out.skipped += 1;
            continue;
        }
        let here = aad(org_id, row.project_id, &row.name);
        let Some(value) = keys.open(&row.key_id, &here, &row.nonce, &row.ciphertext) else {
            out.unreadable.push(label);
            continue;
        };
        let (nonce, sealed) = current.seal(&here, &value);
        sqlx::query("UPDATE secrets SET ciphertext = $2, nonce = $3, key_id = $4 WHERE id = $1")
            .bind(row.id)
            .bind(&sealed)
            .bind(&nonce)
            .bind(current.id())
            .execute(&mut *conn)
            .await?;
        from.insert(row.key_id);
        out.rekeyed.push(label);
    }
    org_event(
        conn,
        org_id,
        "secrets_rekeyed",
        by,
        json!({ "from": from, "to": current.id(), "names": out.rekeyed,
                "skipped": out.skipped, "unreadable": out.unreadable }),
    )
    .await?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    #[test]
    fn seals_and_opens_only_for_its_row() {
        let key = SecretsKey::parse(KEY).unwrap();
        let org = Uuid::new_v4();
        let here = aad(org, None, "STAGE_TOKEN");
        let (nonce, sealed) = key.seal(&here, "s3cret");
        assert!(!sealed.windows(6).any(|w| w == b"s3cret"));
        assert_eq!(key.open(&here, &nonce, &sealed).as_deref(), Some("s3cret"));
        assert_eq!(key.open(&aad(org, None, "OTHER"), &nonce, &sealed), None);
        assert_eq!(
            key.open(
                &aad(org, Some(Uuid::new_v4()), "STAGE_TOKEN"),
                &nonce,
                &sealed
            ),
            None
        );
        let other = SecretsKey::parse(&KEY.replace("1f", "ff")).unwrap();
        assert_ne!(other.id(), key.id());
        assert_eq!(other.open(&here, &nonce, &sealed), None);
        let (again, _) = key.seal(&here, "s3cret");
        assert_ne!(again, nonce, "a fresh nonce per seal");
    }

    #[test]
    fn a_key_is_32_hex_bytes_and_never_printed() {
        assert!(SecretsKey::parse("abc").is_err());
        assert!(SecretsKey::parse(&KEY[..62]).is_err());
        let key = SecretsKey::parse(KEY).unwrap();
        assert_eq!(format!("{key:?}"), format!("SecretsKey({})", key.id()));
        let env = Env(BTreeMap::from([("A".to_owned(), "value".to_owned())]));
        assert_eq!(format!("{env:?}"), "{\"A\"}");
    }

    #[test]
    fn names_scopes_and_values() {
        use StationKind::{Build, Verify};
        assert!(problems("STAGE_TOKEN", &[Verify], false, false, Some("v")).is_empty());
        assert!(problems("GRAFANA_TOKEN", &[], false, true, Some("v")).is_empty());
        assert!(problems("THRUM_GITHUB_TOKEN", &[], false, false, Some("v")).is_empty());
        assert_eq!(
            problems("stage", &[], false, false, Some("")),
            vec![
                "a name is an environment variable: capitals, digits and _, starting with a \
                 capital, at most 64",
                "name the station kinds whose jobs receive it, or mark it for connections",
                "a secret needs a value",
            ]
        );
        assert_eq!(
            problems("THRUM_GITHUB_TOKEN", &[Build], true, false, None),
            vec![
                "THRUM_GITHUB_TOKEN is the board's own (THRUM_…): it is never delivered to a \
                 station, a session or a connection"
            ]
        );
        assert_eq!(
            problems("THRUM_X", &[], false, true, None),
            vec![
                "THRUM_X is the board's own (THRUM_…): it is never delivered to a \
                 station, a session or a connection"
            ]
        );
        assert_eq!(
            problems("PATH", &[Build], false, false, Some("a\0b")),
            vec![
                "PATH is the run's own variable; choose another name",
                "a value holds no NUL byte",
            ]
        );
        assert_eq!(
            problems("LD_PRELOAD", &[Build], false, false, None).len(),
            1
        );
    }
}
