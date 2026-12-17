//! Item embeddings: one vector per item, so related items are found by meaning
//! as well as by words.
//!
//! - **The text** is the item's title, its body, the summary of its latest *passing* spec,
//!   plan, close or triage artifact, and what people wrote in its conversation (the last
//!   [`CONVERSATION_CHARS`]; the stations' own messages are left out) ([`item_text!`]). A thin
//!   first report says what it is about once the reporter has answered. Epics and parts are not
//!   embedded.
//! - **The model** is any service that answers the OpenAI-compatible embeddings call, hosted
//!   or local: `THRUM_EMBEDDINGS_URL` and `THRUM_EMBEDDINGS_MODEL`, both set, or embeddings are
//!   off; `THRUM_EMBEDDINGS_KEY` (an org secret or the host's variable) is its bearer token.
//! - **When**: right after an item is filed ([`spawn`]) and every [`EVERY`] for up to
//!   [`BATCH`] items whose vector is missing or stale ([`refresh`]): another model, or another
//!   text (its md5). The call is made outside any transaction, within [`TIMEOUT`]; a failure
//!   is logged, pauses the refresh for [`PAUSE`] and never holds a job.
//! - **Health** ([`Health`]): an org whose call fails gets an `embeddings_failed` org event with
//!   the cause, and `embeddings_recovered` once a call succeeds again; staff read the state with
//!   [`status`] (`GET /orgs/{key}/embeddings`).
//! - **Search** is in [`crate::triage::related`]: an embedded item's related items are its nearest
//!   vectors within the job's own scope.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::error::AppResult;
use crate::{AppState, Config, vault};

/// The bearer token of the embedding service: an org secret, else the host's variable; a
/// local service needs none.
pub const KEY_NAME: &str = "THRUM_EMBEDDINGS_KEY";
pub const URL_NAME: &str = "THRUM_EMBEDDINGS_URL";
pub const MODEL_NAME: &str = "THRUM_EMBEDDINGS_MODEL";
pub const MIN_SIMILARITY_NAME: &str = "THRUM_EMBEDDINGS_MIN_SIMILARITY";
/// The cosine similarity below which a neighbour is not related. It depends on the model: on
/// 40 AC items marked by hand with `text-embedding-3-small`, related pairs scored 0.69 at the
/// median and unrelated candidates 0.60, and 0.70 balanced right and found best.
pub const DEFAULT_MIN_SIMILARITY: f64 = 0.70;
/// How often the board looks for items to embed.
pub const EVERY: Duration = Duration::from_secs(15);
/// The most items embedded in one call.
pub const BATCH: i64 = 32;
/// The longest an embedding call takes.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// How long the refresh waits after a failed call.
pub const PAUSE: Duration = Duration::from_secs(60);
/// How much of an item's text is sent: a long body's opening says what it is about.
const TEXT_CHARS: usize = 8_000;
/// How much of the conversation is embedded: the latest of what people wrote.
pub const CONVERSATION_CHARS: usize = 4_000;
/// The org event when an org's embedding call starts failing, and when it works again.
pub const FAILED_EVENT: &str = "embeddings_failed";
pub const RECOVERED_EVENT: &str = "embeddings_recovered";

/// Where the board embeds, when it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub url: String,
    pub model: String,
}

impl Settings {
    /// The settings, or `None` when embeddings are off.
    pub fn of(config: &Config) -> Option<Settings> {
        let url = config.var(URL_NAME)?.trim().to_owned();
        let model = config.var(MODEL_NAME)?.trim().to_owned();
        (!url.is_empty() && !model.is_empty()).then_some(Settings { url, model })
    }
}

/// The similarity floor of related items found by meaning.
pub fn min_similarity(config: &Config) -> f64 {
    config
        .var(MIN_SIMILARITY_NAME)
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|f| (-1.0..=1.0).contains(f))
        .unwrap_or(DEFAULT_MIN_SIMILARITY)
}

/// How embedding fares, shared by the clones of a board's state: when the refresh may call
/// again after a failure (unix seconds), and the orgs whose last call failed, since when and why.
#[derive(Debug, Clone, Default)]
pub struct Health(Arc<HealthInner>);

#[derive(Debug, Default)]
struct HealthInner {
    paused_until: AtomicI64,
    failing: Mutex<HashMap<Uuid, Failing>>,
}

/// An org's embedding calls fail: since when, and the last cause.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Failing {
    pub since: DateTime<Utc>,
    pub cause: String,
}

impl Health {
    /// Whether the refresh waits after a failure.
    pub fn paused(&self) -> bool {
        self.paused_until() > Utc::now().timestamp()
    }

    fn paused_until(&self) -> i64 {
        self.0.paused_until.load(Ordering::Relaxed)
    }

    fn pause(&self) {
        let until = Utc::now().timestamp() + i64::try_from(PAUSE.as_secs()).unwrap_or(60);
        self.0.paused_until.store(until, Ordering::Relaxed);
    }

    /// Let the refresh call again now.
    pub fn resume(&self) {
        self.0.paused_until.store(0, Ordering::Relaxed);
    }

    /// The failure of `org_id`'s calls, if its last one failed.
    pub fn failing(&self, org_id: Uuid) -> Option<Failing> {
        self.lock().get(&org_id).cloned()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Failing>> {
        // A poisoned map only holds what a panicking thread was writing: keep using it.
        self.0
            .failing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Record a failed call; true when the org was healthy before.
    fn failed(&self, org_id: Uuid, cause: &str) -> bool {
        let mut failing = self.lock();
        let started = !failing.contains_key(&org_id);
        let since = failing.get(&org_id).map_or_else(Utc::now, |f| f.since);
        failing.insert(
            org_id,
            Failing {
                since,
                cause: cause.to_owned(),
            },
        );
        started
    }

    /// Record a call that worked; true when the org was failing before.
    fn worked(&self, org_id: Uuid) -> bool {
        self.lock().remove(&org_id).is_some()
    }
}

/// The text embedded for each item, built once so the digest and what is sent agree: title,
/// body, the latest passing spec, plan, close or triage summary, and the last
/// [`CONVERSATION_CHARS`] of what people wrote in its conversation. Epics and parts have none.
macro_rules! item_text {
    () => {
        "SELECT i.id, i.org_id, \
                i.title || E'\\n\\n' || i.body || coalesce(E'\\n\\n' || s.summary, '') \
                    || coalesce(E'\\n\\n' || c.said, '') AS text \
         FROM items i \
         LEFT JOIN LATERAL ( \
             SELECT a.payload ->> 'summary' AS summary FROM artifacts a \
             WHERE a.item_id = i.id AND a.verdict = 'pass' \
               AND a.station IN ('spec', 'plan', 'close', 'triage') \
             ORDER BY CASE a.station WHEN 'spec' THEN 0 WHEN 'plan' THEN 1 WHEN 'close' THEN 2 ELSE 3 END, \
                      a.created_at DESC \
             LIMIT 1 \
         ) s ON true \
         LEFT JOIN LATERAL ( \
             SELECT right(string_agg(m.body, E'\\n\\n' ORDER BY m.id), 4000) AS said \
             FROM messages m WHERE m.item_id = i.id AND m.author_kind <> 'agent' \
         ) c ON true \
         WHERE i.parent_id IS NULL AND i.kind <> 'epic'"
    };
}

/// The items to embed: missing a vector of `$1`'s model or with another text, optionally only
/// `$2`, at most `$3`.
const STALE_SQL: &str = concat!(
    "WITH t AS (",
    item_text!(),
    " AND ($2::uuid IS NULL OR i.id = $2)) \
     SELECT t.id, t.org_id, t.text, md5(t.text) AS digest FROM t \
     LEFT JOIN item_embeddings e ON e.item_id = t.id \
     WHERE e.item_id IS NULL OR e.model <> $1 OR e.content_md5 <> md5(t.text) \
     ORDER BY t.id LIMIT $3"
);

/// An org's items and how many hold a current vector of `$2`'s model.
const COUNT_SQL: &str = concat!(
    "WITH t AS (",
    item_text!(),
    " AND i.org_id = $1) \
     SELECT count(*) AS total, \
            count(*) FILTER (WHERE e.model = $2 AND e.content_md5 = md5(t.text)) AS embedded \
     FROM t LEFT JOIN item_embeddings e ON e.item_id = t.id"
);

#[derive(sqlx::FromRow)]
struct Stale {
    id: Uuid,
    org_id: Uuid,
    text: String,
    digest: String,
}

/// Embed `item_id` now, beside its sort, so its first triage finds by meaning too.
pub fn spawn(state: &AppState, item_id: Uuid) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = embed_due(&state, Some(item_id)).await {
            tracing::warn!(%item_id, error = %e, "embedding an item failed");
        }
    });
}

/// Embed up to [`BATCH`] items whose vector is missing or stale. The number embedded.
pub async fn refresh(state: &AppState) -> anyhow::Result<usize> {
    embed_due(state, None).await
}

async fn embed_due(state: &AppState, only: Option<Uuid>) -> anyhow::Result<usize> {
    let Some(settings) = Settings::of(&state.config) else {
        return Ok(0);
    };
    if only.is_none() && state.embeddings.paused() {
        return Ok(0);
    }
    let stale: Vec<Stale> = sqlx::query_as(STALE_SQL)
        .bind(&settings.model)
        .bind(only)
        .bind(BATCH)
        .fetch_all(&state.db)
        .await?;
    // One call per org: each may hold its own key.
    let mut by_org: BTreeMap<Uuid, Vec<Stale>> = BTreeMap::new();
    for s in stale {
        by_org.entry(s.org_id).or_default().push(s);
    }
    let mut done = 0;
    for (org_id, items) in by_org {
        let inputs: Vec<String> = items.iter().map(|s| clip(&s.text)).collect();
        let vectors = call(state, &settings, org_id, &inputs).await?;
        let mut tx = state.db.begin().await?;
        for (item, vector) in items.iter().zip(&vectors) {
            // An item deleted meanwhile is skipped, never an error.
            sqlx::query(
                "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
                 SELECT id, org_id, $2, $3, $4::vector FROM items WHERE id = $1 \
                 ON CONFLICT (item_id) DO UPDATE SET org_id = EXCLUDED.org_id, \
                     model = EXCLUDED.model, content_md5 = EXCLUDED.content_md5, \
                     embedding = EXCLUDED.embedding, embedded_at = now()",
            )
            .bind(item.id)
            .bind(&settings.model)
            .bind(&item.digest)
            .bind(literal(vector))
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        done += items.len();
    }
    Ok(done + embed_sections(state, &settings, only).await?)
}

/// Embed `inputs` for `org_id` with its key, keeping [`Health`]: a failure pauses the refresh
/// and, the first time, is an `embeddings_failed` event; the first success after it is an
/// `embeddings_recovered` one.
async fn call(
    state: &AppState,
    settings: &Settings,
    org_id: Uuid,
    inputs: &[String],
) -> anyhow::Result<Vec<Vec<f32>>> {
    let key = vault::board_value(state, org_id, KEY_NAME).await;
    match embed(state, settings, key.as_deref(), inputs).await {
        Ok(v) => {
            if state.embeddings.worked(org_id) {
                let mut conn = state.db.acquire().await?;
                noted(&mut conn, org_id, RECOVERED_EVENT, json!({})).await;
            }
            Ok(v)
        }
        Err(cause) => {
            state.embeddings.pause();
            if state.embeddings.failed(org_id, &cause) {
                let mut conn = state.db.acquire().await?;
                noted(&mut conn, org_id, FAILED_EVENT, json!({ "cause": cause })).await;
            }
            anyhow::bail!("{cause}")
        }
    }
}

/// The most plans and specs whose sections are embedded in one refresh.
pub const SECTION_BATCH: i64 = 8;

/// The latest passing plan and spec of each item (not an epic, not a part), optionally only
/// `$2`'s, whose sections hold no vector of `$1`'s model, at most `$3`. An artifact never
/// changes, so another model is the only staleness.
const SECTIONS_STALE_SQL: &str = "\
SELECT a.id, a.item_id, a.org_id, a.station, i.title, \
       coalesce(a.payload ->> 'body', '') AS body, coalesce(a.payload ->> 'summary', '') AS summary \
FROM artifacts a JOIN items i ON i.id = a.item_id \
WHERE a.verdict = 'pass' AND a.station IN ('plan', 'spec') \
  AND i.parent_id IS NULL AND i.kind <> 'epic' AND ($2::uuid IS NULL OR a.item_id = $2) \
  AND NOT EXISTS (SELECT 1 FROM artifacts b WHERE b.item_id = a.item_id AND b.station = a.station \
                  AND b.verdict = 'pass' AND b.created_at > a.created_at) \
  AND NOT EXISTS (SELECT 1 FROM artifact_chunks c WHERE c.artifact_id = a.id AND c.model = $1) \
ORDER BY a.created_at DESC LIMIT $3";

#[derive(sqlx::FromRow)]
struct StaleArtifact {
    id: Uuid,
    item_id: Uuid,
    org_id: Uuid,
    station: String,
    title: String,
    body: String,
    summary: String,
}

/// One section to embed: its label (`spec · Design`), the text sent, and the opening a job shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Section {
    pub label: String,
    pub input: String,
    pub excerpt: String,
}

/// The sections of a plan or spec of the item titled `title`: each non-empty level-two
/// section, or the summary when the body has none.
pub(crate) fn sections(station: &str, title: &str, body: &str, summary: &str) -> Vec<Section> {
    let mut found: Vec<(String, String)> = thrum_protocol::body_sections(body)
        .into_iter()
        .filter_map(|heading| {
            thrum_protocol::section_text(body, heading)
                .filter(|t| !t.trim().is_empty())
                .map(|t| (format!("{station} · {heading}"), t))
        })
        .collect();
    if found.is_empty() && !summary.trim().is_empty() {
        found.push((format!("{station} · Summary"), summary.trim().to_owned()));
    }
    found
        .into_iter()
        .map(|(label, text)| Section {
            input: clip(&format!("{title}\n{label}\n\n{text}")),
            excerpt: text
                .trim()
                .chars()
                .take(thrum_protocol::EXCERPT_MAX_CHARS)
                .collect(),
            label,
        })
        .collect()
}

/// Embed the sections of up to [`SECTION_BATCH`] plans and specs, replacing their item's
/// earlier plan's or spec's. The number of sections embedded.
async fn embed_sections(
    state: &AppState,
    settings: &Settings,
    only: Option<Uuid>,
) -> anyhow::Result<usize> {
    let stale: Vec<StaleArtifact> = sqlx::query_as(SECTIONS_STALE_SQL)
        .bind(&settings.model)
        .bind(only)
        .bind(SECTION_BATCH)
        .fetch_all(&state.db)
        .await?;
    let mut by_org: BTreeMap<Uuid, Vec<(StaleArtifact, Vec<Section>)>> = BTreeMap::new();
    for a in stale {
        let found = sections(&a.station, &a.title, &a.body, &a.summary);
        if !found.is_empty() {
            by_org.entry(a.org_id).or_default().push((a, found));
        }
    }
    let mut done = 0;
    for (org_id, artifacts) in by_org {
        let inputs: Vec<String> = artifacts
            .iter()
            .flat_map(|(_, found)| found.iter().map(|s| s.input.clone()))
            .collect();
        let mut vectors = call(state, settings, org_id, &inputs).await?.into_iter();
        let mut tx = state.db.begin().await?;
        for (a, found) in &artifacts {
            // A newer plan or spec replaces its predecessor's sections.
            sqlx::query(
                "DELETE FROM artifact_chunks c USING artifacts a \
                 WHERE c.artifact_id = a.id AND a.item_id = $1 AND a.station = $2 AND a.id <> $3",
            )
            .bind(a.item_id)
            .bind(&a.station)
            .bind(a.id)
            .execute(&mut *tx)
            .await?;
            for (section, vector) in found.iter().zip(vectors.by_ref()) {
                sqlx::query(
                    "INSERT INTO artifact_chunks \
                         (artifact_id, section, item_id, org_id, model, excerpt, embedding) \
                     SELECT $1, $2, $3, org_id, $4, $5, $6::vector FROM items WHERE id = $3 \
                     ON CONFLICT (artifact_id, section) DO UPDATE SET model = EXCLUDED.model, \
                         excerpt = EXCLUDED.excerpt, embedding = EXCLUDED.embedding, \
                         embedded_at = now()",
                )
                .bind(a.id)
                .bind(&section.label)
                .bind(a.item_id)
                .bind(&settings.model)
                .bind(&section.excerpt)
                .bind(literal(&vector))
                .execute(&mut *tx)
                .await?;
                done += 1;
            }
        }
        tx.commit().await?;
    }
    Ok(done)
}

/// Record an org event about embedding; a failure to record is logged, never in the way.
async fn noted(conn: &mut PgConnection, org_id: Uuid, kind: &str, data: serde_json::Value) {
    if let Err(e) = vault::org_event(conn, org_id, kind, vault::By::Board, data).await {
        tracing::warn!(%org_id, kind, error = %e.message, "recording an embedding event failed");
    }
}

/// How embedding stands for one org, for staff (`GET /orgs/{key}/embeddings`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    /// Whether the board embeds at all (`THRUM_EMBEDDINGS_URL` and `_MODEL` set).
    pub on: bool,
    pub model: Option<String>,
    pub min_similarity: f64,
    /// The org's items that are embedded (not epics, not parts).
    pub items: u64,
    /// Those with a vector of the current model and text.
    pub embedded: u64,
    /// The refresh waits after a failure until this moment.
    pub paused_until: Option<DateTime<Utc>>,
    /// Set while the org's calls fail.
    pub failing: Option<Failing>,
}

/// How embedding stands for `org_id`.
pub async fn status(state: &AppState, conn: &mut PgConnection, org_id: Uuid) -> AppResult<Status> {
    let settings = Settings::of(&state.config);
    let model = settings.as_ref().map_or("", |s| s.model.as_str());
    let (items, embedded): (i64, i64) = sqlx::query_as(COUNT_SQL)
        .bind(org_id)
        .bind(model)
        .fetch_one(&mut *conn)
        .await?;
    // The org's own floor once it accepted a tuning.
    let floor = crate::triage::related::tuned(conn, org_id, min_similarity(&state.config))
        .await?
        .min_similarity;
    let paused_until = state.embeddings.paused().then(|| {
        DateTime::from_timestamp(state.embeddings.paused_until(), 0).unwrap_or_else(Utc::now)
    });
    Ok(Status {
        on: settings.is_some(),
        model: settings.map(|s| s.model),
        min_similarity: floor,
        items: u64::try_from(items).unwrap_or(0),
        embedded: u64::try_from(embedded).unwrap_or(0),
        paused_until,
        failing: state.embeddings.failing(org_id),
    })
}

/// At most [`TEXT_CHARS`] characters of `text`.
fn clip(text: &str) -> String {
    text.chars().take(TEXT_CHARS).collect()
}

/// pgvector's text form of `vector`: `[0.1,0.2]`.
pub fn literal(vector: &[f32]) -> String {
    let parts: Vec<String> = vector.iter().map(f32::to_string).collect();
    format!("[{}]", parts.join(","))
}

#[derive(Deserialize)]
struct Answer {
    data: Vec<Datum>,
}

#[derive(Deserialize)]
struct Datum {
    index: usize,
    embedding: Vec<f32>,
}

/// A search's text embedded for `org_id` by the board's model, outside any transaction: the
/// model and the vector, or `None` when embeddings are off or the call fails (the search then
/// goes by words). One call per query. Its cost is not counted anywhere, like the items' own
/// embedding calls (a few thousandths of a cent).
pub async fn query_vector(
    state: &AppState,
    org_id: Uuid,
    text: &str,
) -> Option<(String, Vec<f32>)> {
    let settings = Settings::of(&state.config)?;
    let key = vault::board_value(state, org_id, KEY_NAME).await;
    let vector = embed(state, &settings, key.as_deref(), &[text.to_owned()])
        .await
        .ok()?
        .pop()?;
    Some((settings.model, vector))
}

/// Ask the embedding service for one vector per input, in order. The error names the cause,
/// never the key.
pub(crate) async fn embed(
    state: &AppState,
    settings: &Settings,
    key: Option<&str>,
    inputs: &[String],
) -> Result<Vec<Vec<f32>>, String> {
    let mut call = state
        .http
        .post(&settings.url)
        .json(&json!({ "model": settings.model, "input": inputs }));
    if let Some(key) = key {
        call = call.bearer_auth(key);
    }
    let response = tokio::time::timeout(TIMEOUT, call.send())
        .await
        .map_err(|_| {
            format!(
                "the embedding service did not answer within {} s",
                TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| {
            format!(
                "the embedding service could not be reached: {}",
                e.without_url()
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("the embedding service answered {status}"));
    }
    let body = tokio::time::timeout(TIMEOUT, response.bytes())
        .await
        .map_err(|_| {
            format!(
                "the embedding service did not answer within {} s",
                TIMEOUT.as_secs()
            )
        })?
        .map_err(|e| {
            format!(
                "the embedding service's answer broke off: {}",
                e.without_url()
            )
        })?;
    let answer: Answer = serde_json::from_slice(&body)
        .map_err(|e| format!("the embedding service's answer is not one: {e}"))?;
    vectors(answer, inputs.len())
}

/// The answer's vectors in input order, or why they cannot be used.
fn vectors(answer: Answer, expected: usize) -> Result<Vec<Vec<f32>>, String> {
    let mut data = answer.data;
    if data.len() != expected {
        return Err(format!(
            "the embedding service answered {} vectors for {expected} texts",
            data.len()
        ));
    }
    data.sort_by_key(|d| d.index);
    if data.iter().enumerate().any(|(i, d)| d.index != i) {
        return Err("the embedding service's answer skips or repeats an index".to_owned());
    }
    let dims = data.first().map_or(0, |d| d.embedding.len());
    if dims == 0 || data.iter().any(|d| d.embedding.len() != dims) {
        return Err("the embedding service's vectors are empty or of different sizes".to_owned());
    }
    if data
        .iter()
        .flat_map(|d| &d.embedding)
        .any(|x| !x.is_finite())
    {
        return Err("the embedding service's vectors hold a value that is not a number".to_owned());
    }
    Ok(data.into_iter().map(|d| d.embedding).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(data: &[(usize, &[f32])]) -> Answer {
        Answer {
            data: data
                .iter()
                .map(|(index, v)| Datum {
                    index: *index,
                    embedding: v.to_vec(),
                })
                .collect(),
        }
    }

    #[test]
    fn vectors_come_back_in_input_order() {
        let got = vectors(answer(&[(1, &[0.0, 1.0]), (0, &[1.0, 0.0])]), 2).unwrap();
        assert_eq!(got, vec![vec![1.0, 0.0], vec![0.0, 1.0]]);
    }

    #[test]
    fn unusable_answers_are_refused() {
        let cases: [(Answer, usize, &str); 5] = [
            (answer(&[(0, &[1.0])]), 2, "answered 1 vectors for 2 texts"),
            (
                answer(&[(0, &[1.0]), (0, &[1.0])]),
                2,
                "skips or repeats an index",
            ),
            (answer(&[(0, &[])]), 1, "empty or of different sizes"),
            (
                answer(&[(0, &[1.0]), (1, &[1.0, 2.0])]),
                2,
                "empty or of different sizes",
            ),
            (answer(&[(0, &[f32::NAN])]), 1, "not a number"),
        ];
        for (a, n, cause) in cases {
            let err = vectors(a, n).unwrap_err();
            assert!(err.contains(cause), "{err}");
        }
    }

    #[test]
    fn a_vector_in_pgvector_text_form() {
        assert_eq!(literal(&[0.5, -1.0, 0.000_01]), "[0.5,-1,0.00001]");
    }

    #[test]
    fn the_conversation_is_cut_where_the_constant_says() {
        let cut = format!("{CONVERSATION_CHARS}) AS said");
        assert!(STALE_SQL.contains(&cut) && COUNT_SQL.contains(&cut));
    }

    #[test]
    fn a_spec_is_embedded_by_its_sections() {
        let body = "## Why\nTotals overflow.\n\n## Requirements\n\n## Design\nSize the box \
                    from the widest total.\n";
        let found = sections("spec", "Totals overflow", body, "Size the box.");
        let labels: Vec<&str> = found.iter().map(|s| s.label.as_str()).collect();
        // An empty section is left out.
        assert_eq!(labels, ["spec · Why", "spec · Design"]);
        assert_eq!(
            found[1].input,
            "Totals overflow\nspec · Design\n\nSize the box from the widest total."
        );
        assert_eq!(found[1].excerpt, "Size the box from the widest total.");
        // Without sections, the summary stands for the body.
        let summary = sections("plan", "T", "No headings.", "Grow the header box.");
        assert_eq!(summary[0].label, "plan · Summary");
        assert!(sections("plan", "T", "", "").is_empty());
        let long = "x".repeat(thrum_protocol::EXCERPT_MAX_CHARS + 50);
        let cut = sections("plan", "T", &format!("## Approach\n{long}"), "");
        assert_eq!(
            cut[0].excerpt.chars().count(),
            thrum_protocol::EXCERPT_MAX_CHARS
        );
    }

    #[test]
    fn text_is_clipped_by_characters() {
        let long = "é".repeat(TEXT_CHARS + 10);
        assert_eq!(clip(&long).chars().count(), TEXT_CHARS);
    }
}
