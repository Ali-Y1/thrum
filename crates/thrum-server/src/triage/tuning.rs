//! The sort learns from staff's corrections. A **tuning run** drafts the org's next
//! sort file with a text model, proves it by replaying the examples through Jev with the
//! current file and the draft, and keeps it as a **proposal** only when it scores higher.
//! Staff accept, edit or reject a proposal; nothing changes by itself.
//!
//! - It starts by itself once the org has [`TRIGGER`] `corrected` or `answered` examples newer
//!   than its last proposal, at most once a day ([`run_due`], from the background tick), or
//!   by hand (`POST /orgs/{key}/sort/tune`). The board runs it; no runner job.
//! - The draft may change only instructions, criteria and thresholds ([`structure_problems`]);
//!   a refused draft is retried once with every problem named, then the run fails.
//! - The replay asks each example only its own question: every `corrected` and `answered`
//!   example, and up to [`MAX_CONFIRMED`] `confirmed` ones, newest first, balanced across
//!   questions. The draft is kept when its agreement is higher and it breaks no more
//!   `confirmed` examples than the `corrected` ones it fixes ([`judge`]).
//! - Every run is an org event [`EVENT`] with its cost in micro-dollars.

use std::collections::{BTreeMap, HashSet};
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use sqlx::types::Json;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::AppState;
use crate::error::{AppError, AppResult};
use crate::triage::examples::{self, Source};
use crate::triage::sort::{self, Open, SortFile};
use crate::vault::{self, By};

/// OpenRouter's chat completions, where the tuner drafts.
pub const CHAT_API: &str = "https://openrouter.ai/api/v1/chat/completions";
pub const DEFAULT_TUNER_MODEL: &str = "anthropic/claude-sonnet-5.5";
/// New `corrected` or `answered` examples that start a run by themselves.
pub const TRIGGER: i64 = 10;
/// The most `confirmed` examples one replay asks.
pub const MAX_CONFIRMED: usize = 200;
/// The org event every run leaves.
pub const EVENT: &str = "sort_tuned";
/// How much of an item's text the tuner reads per example.
const ITEM_CHARS: usize = 2_000;
/// The longest the drafting call waits when the sort file does not say.
pub const DEFAULT_TUNER_TIMEOUT_SECONDS: u64 = 180;
/// What a sort file's `tuner_timeout_seconds` may be.
pub const TUNER_TIMEOUT_SECONDS: RangeInclusive<u64> = 10..=600;
/// Jev calls of a replay in flight at once.
const PARALLEL: usize = 8;

/// The orgs a tuning run is drafting for now: one at a time per org.
pub type Running = Arc<Mutex<HashSet<Uuid>>>;

struct Guard(Running, Uuid);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Ok(mut r) = self.0.lock() {
            r.remove(&self.1);
        }
    }
}

fn take(running: &Running, org_id: Uuid) -> Option<Guard> {
    let mut r = running.lock().ok()?;
    r.insert(org_id).then(|| Guard(Arc::clone(running), org_id))
}

// ---------------------------------------------------------------------------------------
// What a draft may change

/// Every way `draft` differs from `current` in what only staff choose: the models, whether
/// it tunes, the timeouts, the groups, labels and complexity levels and their tiers. Wording
/// and thresholds may change.
pub fn structure_problems(current: &SortFile, draft: &SortFile) -> Vec<String> {
    let mut p = Vec::new();
    if draft.model != current.model {
        p.push(format!(
            "model changed from {:?} to {:?}",
            current.model, draft.model
        ));
    }
    if draft.tuner_model != current.tuner_model {
        p.push("tuner_model changed".to_owned());
    }
    if draft.tuning != current.tuning {
        p.push("tuning changed".to_owned());
    }
    if draft.timeout_seconds != current.timeout_seconds {
        p.push("timeout_seconds changed".to_owned());
    }
    if draft.tuner_timeout_seconds != current.tuner_timeout_seconds {
        p.push("tuner_timeout_seconds changed".to_owned());
    }
    if draft.settle_after_hours != current.settle_after_hours {
        p.push("settle_after_hours changed".to_owned());
    }
    let names = |f: &SortFile| f.labels.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
    if names(current) != names(draft) {
        p.push(format!(
            "the label groups changed from {:?} to {:?}",
            names(current),
            names(draft)
        ));
    } else {
        for (c, d) in current.labels.iter().zip(&draft.labels) {
            let labels = |g: &sort::LabelGroup| {
                g.options
                    .iter()
                    .map(|o| o.label.clone())
                    .collect::<Vec<_>>()
            };
            if labels(c) != labels(d) {
                p.push(format!(
                    "the options of {:?} changed from {:?} to {:?}",
                    c.name,
                    labels(c),
                    labels(d)
                ));
            }
        }
    }
    match (&current.priority, &draft.priority) {
        (Some(_), None) => p.push("the priority question was removed".to_owned()),
        (None, Some(_)) => p.push("a priority question was added".to_owned()),
        _ => {}
    }
    match (&current.thinking, &draft.thinking) {
        (Some(_), None) => p.push("the thinking question was removed".to_owned()),
        (None, Some(_)) => p.push("a thinking question was added".to_owned()),
        (Some(c), Some(d)) => {
            let levels = |t: &sort::ThinkingQuestion| {
                t.complexity
                    .iter()
                    .map(|l| l.level.clone())
                    .collect::<Vec<_>>()
            };
            if levels(c) != levels(d) {
                p.push(format!(
                    "the complexity levels changed from {:?} to {:?}",
                    levels(c),
                    levels(d)
                ));
            } else {
                for (lc, ld) in c.complexity.iter().zip(&d.complexity) {
                    if lc.stations != ld.stations {
                        p.push(format!(
                            "the model and effort of the level {:?} changed",
                            lc.level
                        ));
                    }
                }
            }
        }
        (None, None) => {}
    }
    p
}

/// Every problem of a draft: its structure against `current`, then the file's own validation.
fn draft_problems(current: &SortFile, draft: &SortFile) -> Vec<String> {
    let mut p = structure_problems(current, draft);
    if let Err(more) = draft.validate() {
        p.extend(more);
    }
    p
}

// ---------------------------------------------------------------------------------------
// Examples as a run reads them

#[derive(Debug, Clone, sqlx::FromRow)]
struct ExampleRow {
    item: String,
    question: String,
    source: String,
    state: Json<Value>,
    answer: String,
    confidence: f64,
    probabilities: Json<BTreeMap<String, f64>>,
    truth: Json<Value>,
}

async fn load_examples(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<ExampleRow>> {
    Ok(sqlx::query_as(
        "SELECT i.key AS item, e.question, e.source, e.state, e.answer, e.confidence, \
           e.probabilities, e.truth \
         FROM sort_examples e JOIN items i ON i.id = e.item_id \
         WHERE e.org_id = $1 ORDER BY e.recorded_at DESC, i.key",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await?)
}

fn truth_text(e: &ExampleRow) -> Option<&str> {
    e.truth.0.as_str()
}

/// What the replay asks: every correction and answer with a truth it can compare, and up to
/// [`MAX_CONFIRMED`] confirmations, newest first, taken in turn from each question.
fn replay_set(all: &[ExampleRow]) -> Vec<&ExampleRow> {
    let mut out: Vec<&ExampleRow> = all
        .iter()
        .filter(|e| e.source != Source::Confirmed.as_str() && truth_text(e).is_some())
        .collect();
    let mut by_question: BTreeMap<&str, std::collections::VecDeque<&ExampleRow>> = BTreeMap::new();
    for e in all
        .iter()
        .filter(|e| e.source == Source::Confirmed.as_str() && truth_text(e).is_some())
    {
        by_question.entry(&e.question).or_default().push_back(e);
    }
    let mut taken = 0;
    while taken < MAX_CONFIRMED && by_question.values().any(|q| !q.is_empty()) {
        for q in by_question.values_mut() {
            if taken < MAX_CONFIRMED {
                if let Some(e) = q.pop_front() {
                    out.push(e);
                    taken += 1;
                }
            }
        }
    }
    out
}

fn head(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

fn tail(text: &str, n: usize) -> String {
    let count = text.chars().count();
    text.chars().skip(count.saturating_sub(n)).collect()
}

/// The state as the tuner reads it: each text cut to [`ITEM_CHARS`].
fn trimmed(state: &Value) -> Value {
    let mut s = state.clone();
    if let Some(o) = s.as_object_mut() {
        if let Some(b) = o.get("body").and_then(Value::as_str) {
            o.insert("body".to_owned(), json!(head(b, ITEM_CHARS)));
        }
        if let Some(c) = o.get("conversation").and_then(Value::as_str) {
            o.insert("conversation".to_owned(), json!(tail(c, ITEM_CHARS)));
        }
        if let Some(c) = o.get("contract") {
            let text = c.to_string();
            o.insert("contract".to_owned(), json!(head(&text, ITEM_CHARS)));
        }
    }
    s
}

// ---------------------------------------------------------------------------------------
// Drafting

const TUNER_PROMPT: &str = "You tune the sort file of a task board. A decision model reads \
each item and answers the file's questions: a label for each label group, a priority, and a \
complexity level. It has no prompt; it reads only each question's instructions, the criteria \
of its options, and the thresholds. Staff corrected some of its answers. Rewrite the file so \
the decision model would answer as staff did, without breaking the answers it already gets \
right (the confirmed counts say how many there are per question).\n\n\
You may change only: the instructions of each question, the criteria of each option and of \
each complexity level, each label group's threshold and the file's threshold (above 0, at \
most 1; a higher threshold sets fewer labels by itself and asks staff more often). Keep \
every other field exactly as it is: model, tuner_model, tuning, timeout_seconds, \
tuner_timeout_seconds, settle_after_hours, the groups and their order, \
the options and their order, the priority criteria keys, the complexity levels, their order \
and their stations. Answer with the whole file and one short paragraph of reason per change.";

/// The schema of the tuner's answer: a whole sort file and the reason for each change.
fn draft_schema() -> Value {
    let text = json!({ "type": "string" });
    let number = json!({ "type": "number" });
    json!({
        "type": "object",
        "required": ["file", "reasons"],
        "properties": {
            "file": {
                "type": "object",
                "required": ["model", "threshold", "labels"],
                "properties": {
                    "model": text, "tuner_model": text, "tuning": { "type": "boolean" },
                    "timeout_seconds": { "type": "integer" },
                    "tuner_timeout_seconds": { "type": "integer" },
                    "settle_after_hours": { "type": "integer" },
                    "threshold": number,
                    "labels": { "type": "array", "items": {
                        "type": "object", "required": ["name", "instructions", "options"],
                        "properties": {
                            "name": text, "instructions": text, "threshold": number,
                            "options": { "type": "array", "items": {
                                "type": "object", "required": ["label", "criteria"],
                                "properties": { "label": text, "criteria": text } } }
                        } } },
                    "priority": { "type": "object", "required": ["instructions", "criteria"],
                        "properties": { "instructions": text, "criteria": {
                            "type": "object",
                            "required": ["urgent", "high", "normal", "low"],
                            "properties": { "urgent": text, "high": text, "normal": text,
                                            "low": text } } } },
                    "thinking": { "type": "object", "required": ["instructions", "complexity"],
                        "properties": { "instructions": text, "complexity": {
                            "type": "array", "items": {
                                "type": "object", "required": ["level", "criteria"],
                                "properties": { "level": text, "criteria": text,
                                                "stations": { "type": "object" } } } } } }
                }
            },
            "reasons": { "type": "array", "items": {
                "type": "object", "required": ["change", "reason"],
                "properties": { "change": text, "reason": text } } }
        }
    })
}

/// One change of the draft and why the tuner made it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reason {
    pub change: String,
    pub reason: String,
}

#[derive(Debug, Deserialize)]
struct Drafted {
    file: Value,
    #[serde(default)]
    reasons: Vec<Reason>,
}

#[derive(Debug, Default, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<ChatChoice>,
    #[serde(default)]
    usage: ChatUsage,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ChatUsage {
    #[serde(default)]
    cost: Option<serde_json::Number>,
}

/// One call to the tuner: its answer's text and its cost. The error names the cause, never
/// the key.
async fn chat(
    state: &AppState,
    key: &str,
    model: &str,
    timeout: Duration,
    messages: &[Value],
) -> Result<(String, u64), String> {
    let response = state
        .http
        .post(&state.config.openrouter_chat_api)
        .bearer_auth(key)
        .timeout(timeout)
        .json(&json!({
            "model": model,
            "messages": messages,
            "response_format": { "type": "json_schema", "json_schema": {
                "name": "sort_file_draft", "strict": false, "schema": draft_schema() } },
            "usage": { "include": true },
        }))
        .send()
        .await
        .map_err(|e| {
            late(&e, timeout)
                .unwrap_or_else(|| format!("OpenRouter could not be reached: {}", e.without_url()))
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("OpenRouter answered {status} to the tuner"));
    }
    let body: ChatResponse = response.json().await.map_err(|e| {
        late(&e, timeout)
            .unwrap_or_else(|| format!("the tuner's answer is not one: {}", e.without_url()))
    })?;
    let cost = body
        .usage
        .cost
        .as_ref()
        .and_then(|n| sort::usd_micros(&n.to_string()))
        .unwrap_or(0);
    let text = body
        .choices
        .into_iter()
        .next()
        .and_then(|c| c.message.content)
        .ok_or_else(|| "the tuner answered no text".to_owned())?;
    Ok((text, cost))
}

/// The cause of a call that ran out of the sort file's `tuner_timeout_seconds`.
fn late(e: &reqwest::Error, timeout: Duration) -> Option<String> {
    e.is_timeout()
        .then(|| format!("the tuner did not answer within {} s", timeout.as_secs()))
}

/// What drafting ended with: a draft and its reasons, or the problems of the last attempt.
enum Draft {
    Ready(Box<SortFile>, Vec<Reason>),
    Refused(Vec<String>),
}

/// Draft the next file: two attempts, the second told every problem of the first.
async fn draft(
    state: &AppState,
    key: &str,
    current: &SortFile,
    input: &Value,
    cost: &mut u64,
) -> Result<Draft, String> {
    let model = current
        .tuner_model
        .clone()
        .unwrap_or_else(|| DEFAULT_TUNER_MODEL.to_owned());
    let mut messages = vec![
        json!({ "role": "system", "content": TUNER_PROMPT }),
        json!({ "role": "user", "content": input.to_string() }),
    ];
    let mut problems = Vec::new();
    for _ in 0..2 {
        let (text, spent) = chat(state, key, &model, current.tuner_timeout(), &messages).await?;
        *cost = cost.saturating_add(spent);
        problems = match serde_json::from_str::<Drafted>(&text) {
            Err(e) => vec![format!("the answer is not a draft: {e}")],
            Ok(d) => match serde_json::from_value::<SortFile>(d.file) {
                Err(e) => vec![format!("the file is not a sort file: {e}")],
                Ok(file) => {
                    let p = draft_problems(current, &file);
                    if p.is_empty() {
                        return Ok(Draft::Ready(Box::new(file), d.reasons));
                    }
                    p
                }
            },
        };
        messages.push(json!({ "role": "assistant", "content": text }));
        messages.push(json!({ "role": "user", "content": format!(
            "The draft was refused:\n- {}\nAnswer again with the whole file, changing only \
             instructions, criteria and thresholds.", problems.join("\n- ")) }));
    }
    Ok(Draft::Refused(problems))
}

// ---------------------------------------------------------------------------------------
// Replaying

/// One example's answers under the current file and the draft.
#[derive(Debug, Clone)]
pub struct Replayed {
    pub item: String,
    pub question: String,
    pub source: String,
    pub truth: String,
    /// The answer and whether the board would set it without asking.
    pub current: Option<(String, bool)>,
    pub draft: Option<(String, bool)>,
}

/// One file's score on some examples.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    /// Answers equal to the truth.
    pub agree: u32,
    /// Answers the board would set without asking.
    pub auto_set: u32,
    /// Agreement among those.
    pub auto_set_agree: u32,
}

impl Score {
    fn add(&mut self, answer: &Option<(String, bool)>, truth: &str) {
        if let Some((a, auto)) = answer {
            let right = a == truth;
            self.agree += u32::from(right);
            self.auto_set += u32::from(*auto);
            self.auto_set_agree += u32::from(*auto && right);
        }
    }
}

/// One question's scores, or every question's (`all`, last).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScoreRow {
    pub question: String,
    pub examples: u32,
    pub current: Score,
    pub draft: Score,
}

/// An example the current file got right and the draft gets wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Regression {
    pub item: String,
    pub question: String,
    pub source: String,
    pub truth: String,
    pub draft: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judgement {
    pub scores: Vec<ScoreRow>,
    pub regressions: Vec<Regression>,
    /// `corrected` examples the current file gets wrong and the draft right.
    pub corrected_fixes: u32,
    pub confirmed_regressions: u32,
    pub keep: bool,
}

/// Score both files; keep the draft when its agreement is higher over all examples and it
/// breaks no more `confirmed` examples than the `corrected` ones it fixes.
pub fn judge(replayed: &[Replayed]) -> Judgement {
    let mut rows: BTreeMap<&str, ScoreRow> = BTreeMap::new();
    let mut all = ScoreRow {
        question: "all".to_owned(),
        examples: 0,
        current: Score::default(),
        draft: Score::default(),
    };
    let mut regressions = Vec::new();
    let (mut fixes, mut broken) = (0, 0);
    for r in replayed {
        let row = rows.entry(&r.question).or_insert_with(|| ScoreRow {
            question: r.question.clone(),
            examples: 0,
            current: Score::default(),
            draft: Score::default(),
        });
        for row in [row, &mut all] {
            row.examples += 1;
            row.current.add(&r.current, &r.truth);
            row.draft.add(&r.draft, &r.truth);
        }
        let right = |a: &Option<(String, bool)>| a.as_ref().is_some_and(|(a, _)| *a == r.truth);
        match (right(&r.current), right(&r.draft)) {
            (true, false) => {
                broken += u32::from(r.source == Source::Confirmed.as_str());
                regressions.push(Regression {
                    item: r.item.clone(),
                    question: r.question.clone(),
                    source: r.source.clone(),
                    truth: r.truth.clone(),
                    draft: r.draft.as_ref().map(|(a, _)| a.clone()),
                });
            }
            (false, true) => fixes += u32::from(r.source == Source::Corrected.as_str()),
            _ => {}
        }
    }
    let keep = all.draft.agree > all.current.agree && broken <= fixes;
    let mut scores: Vec<ScoreRow> = rows.into_values().collect();
    scores.push(all);
    Judgement {
        scores,
        regressions,
        corrected_fixes: fixes,
        confirmed_regressions: broken,
        keep,
    }
}

/// `file`'s answer to one example's question, whether the board would set it by itself, and
/// what the call cost.
async fn ask_one(
    state: &AppState,
    key: &str,
    file: &SortFile,
    question: &str,
    item_state: &Value,
) -> Result<(Option<(String, bool)>, u64), String> {
    let questions = sort::questions(file, &Open::only(question));
    if questions.is_empty() {
        return Err(format!("the file asks no {question}"));
    }
    let response = sort::ask(state, key, file, item_state, &questions).await?;
    let cost = response.usd_micros();
    let answer = sort::read_answers(file, &response)
        .remove(question)
        .map(|a| {
            // Priority and complexity are set without asking; a label at its threshold.
            let auto = match question.strip_prefix(examples::LABEL_PREFIX) {
                Some(g) => {
                    let threshold = file
                        .group(g)
                        .and_then(|g| g.threshold)
                        .unwrap_or(file.threshold);
                    a.confidence >= threshold
                }
                None => true,
            };
            (a.answer, auto)
        });
    Ok((answer, cost))
}

/// Ask every example under both files, [`PARALLEL`] at a time. The first error ends it.
async fn replay(
    state: &AppState,
    key: &str,
    current: &SortFile,
    draft: &SortFile,
    set: &[&ExampleRow],
    cost: &mut u64,
) -> Result<Vec<Replayed>, String> {
    let gate = Arc::new(Semaphore::new(PARALLEL));
    let mut tasks = tokio::task::JoinSet::new();
    for (n, e) in set.iter().enumerate() {
        for (which, file) in [(0, current), (1, draft)] {
            let (state, key, file, gate) = (
                state.clone(),
                key.to_owned(),
                file.clone(),
                Arc::clone(&gate),
            );
            let (question, item_state) = (e.question.clone(), e.state.0.clone());
            tasks.spawn(async move {
                let _permit = gate.acquire_owned().await;
                let got = ask_one(&state, &key, &file, &question, &item_state).await;
                (n, which, got)
            });
        }
    }
    let mut answers: Vec<[Option<(String, bool)>; 2]> = vec![[None, None]; set.len()];
    let mut failed = None;
    while let Some(done) = tasks.join_next().await {
        let (n, which, got) = done.map_err(|e| format!("a replay call broke: {e}"))?;
        match got {
            Ok((answer, spent)) => {
                *cost = cost.saturating_add(spent);
                answers[n][which] = answer;
            }
            Err(cause) => {
                failed.get_or_insert(cause);
            }
        }
    }
    if let Some(cause) = failed {
        return Err(format!("the replay failed: {cause}"));
    }
    Ok(set
        .iter()
        .zip(answers)
        .map(|(e, [current, draft])| Replayed {
            item: e.item.clone(),
            question: e.question.clone(),
            source: e.source.clone(),
            truth: truth_text(e).unwrap_or_default().to_owned(),
            current,
            draft,
        })
        .collect())
}

// ---------------------------------------------------------------------------------------
// A run

/// How a run ended, as its org event says.
#[derive(Debug, Clone, Serialize)]
pub struct Tuned {
    /// `proposed`, `no_better` or `failed`.
    pub outcome: &'static str,
    pub proposal_id: Option<Uuid>,
    pub base_version: Option<i32>,
    pub cost_usd_micros: u64,
    /// Examples the tuner read and the replay asked.
    pub examples: usize,
    pub replayed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub scores: Vec<ScoreRow>,
    pub regressions: usize,
    pub corrected_fixes: u32,
    pub confirmed_regressions: u32,
}

impl Tuned {
    fn new(base_version: Option<i32>) -> Tuned {
        Tuned {
            outcome: "failed",
            proposal_id: None,
            base_version,
            cost_usd_micros: 0,
            examples: 0,
            replayed: 0,
            cause: None,
            problems: Vec::new(),
            scores: Vec::new(),
            regressions: 0,
            corrected_fixes: 0,
            confirmed_regressions: 0,
        }
    }
}

/// Tune `org_id`'s sort file now. 409 when the org has no sort file, has tuning off, or a run
/// of it is already going; otherwise every end is an org event and comes back.
pub async fn run(state: &AppState, org_id: Uuid, by: By) -> AppResult<Tuned> {
    let Some(_guard) = take(&state.tuning, org_id) else {
        return Err(AppError::conflict("a tuning run of this org is going"));
    };
    let mut conn = state.db.acquire().await?;
    let Some((version, current)) = sort::file(&mut conn, org_id).await? else {
        return Err(AppError::conflict("the org has no sort file to tune"));
    };
    if current.tuning == Some(false) {
        return Err(AppError::conflict(
            "the org's sort file says \"tuning\": false",
        ));
    }
    let all = load_examples(&mut conn, org_id).await?;
    drop(conn);
    let mut tuned = Tuned::new(Some(version));
    let outcome = attempt(state, org_id, version, &current, &all, &mut tuned).await;
    if let Err(cause) = outcome {
        tuned.outcome = "failed";
        tuned.cause = Some(cause);
    }
    let mut tx = state.db.begin().await?;
    vault::org_event(&mut tx, org_id, EVENT, by, json!(tuned)).await?;
    tx.commit().await?;
    if tuned.outcome == "failed" {
        tracing::warn!(%org_id, cause = ?tuned.cause, "a sort tuning run failed");
    }
    Ok(tuned)
}

/// The run's work: draft, replay, judge, propose. `Err` is a failure's cause.
async fn attempt(
    state: &AppState,
    org_id: Uuid,
    version: i32,
    current: &SortFile,
    all: &[ExampleRow],
    tuned: &mut Tuned,
) -> Result<(), String> {
    let learn: Vec<&ExampleRow> = all
        .iter()
        .filter(|e| e.source != Source::Confirmed.as_str())
        .collect();
    tuned.examples = learn.len();
    if learn.is_empty() {
        return Err("no corrected or answered examples to learn from".to_owned());
    }
    let Some(key) = vault::board_value(state, org_id, sort::KEY_NAME).await else {
        return Err(format!(
            "the board holds no {}: set it as an org secret or on the board's host",
            sort::KEY_NAME
        ));
    };
    let mut confirmed: BTreeMap<&str, u32> = BTreeMap::new();
    for e in all
        .iter()
        .filter(|e| e.source == Source::Confirmed.as_str())
    {
        *confirmed.entry(&e.question).or_default() += 1;
    }
    let input = json!({
        "current_file": current,
        "examples": learn.iter().map(|e| json!({
            "item": e.item, "question": e.question, "source": e.source,
            "state": trimmed(&e.state.0), "answer": e.answer, "confidence": e.confidence,
            "probabilities": e.probabilities.0, "truth": e.truth.0,
        })).collect::<Vec<_>>(),
        "confirmed_counts": confirmed,
    });
    let (draft, reasons) =
        match self::draft(state, &key, current, &input, &mut tuned.cost_usd_micros).await? {
            Draft::Ready(f, r) => (*f, r),
            Draft::Refused(problems) => {
                tuned.problems = problems;
                return Err("the tuner's draft was refused twice".to_owned());
            }
        };
    let set = replay_set(all);
    tuned.replayed = set.len();
    let replayed = replay(
        state,
        &key,
        current,
        &draft,
        &set,
        &mut tuned.cost_usd_micros,
    )
    .await?;
    let j = judge(&replayed);
    tuned.scores = j.scores.clone();
    tuned.regressions = j.regressions.len();
    tuned.corrected_fixes = j.corrected_fixes;
    tuned.confirmed_regressions = j.confirmed_regressions;
    if !j.keep {
        tuned.outcome = "no_better";
        return Ok(());
    }
    let id = Uuid::new_v4();
    let mut conn = state.db.acquire().await.map_err(|e| e.to_string())?;
    sqlx::query(
        "INSERT INTO sort_proposals (id, org_id, base_version, draft, scores, regressions, \
           reasons, examples, cost_usd_micros) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(id)
    .bind(org_id)
    .bind(version)
    .bind(Json(&draft))
    .bind(Json(&j.scores))
    .bind(Json(&j.regressions))
    .bind(Json(&reasons))
    .bind(i32::try_from(set.len()).unwrap_or(i32::MAX))
    .bind(i64::try_from(tuned.cost_usd_micros).unwrap_or(i64::MAX))
    .execute(&mut *conn)
    .await
    .map_err(|e| e.to_string())?;
    tuned.outcome = "proposed";
    tuned.proposal_id = Some(id);
    Ok(())
}

/// The orgs due a run by themselves: a sort file that tunes, [`TRIGGER`] corrections or
/// answers newer than the last proposal, and no run in the last day.
pub async fn due(conn: &mut PgConnection) -> AppResult<Vec<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT o.id FROM orgs o \
         CROSS JOIN LATERAL (SELECT body FROM sort_definitions d WHERE d.org_id = o.id \
                             ORDER BY version DESC LIMIT 1) f \
         WHERE f.body IS NOT NULL AND f.body -> 'tuning' IS DISTINCT FROM 'false'::jsonb \
           AND NOT EXISTS (SELECT 1 FROM org_events v WHERE v.org_id = o.id AND v.kind = $1 \
                           AND v.created_at > now() - interval '1 day') \
           AND (SELECT count(*) FROM sort_examples e WHERE e.org_id = o.id \
                  AND e.source IN ('corrected', 'answered') \
                  AND e.recorded_at > coalesce((SELECT max(created_at) FROM sort_proposals p \
                                                WHERE p.org_id = o.id), '-infinity')) >= $2",
    )
    .bind(EVENT)
    .bind(TRIGGER)
    .fetch_all(conn)
    .await?)
}

/// Start the runs that are due, in the background.
pub async fn run_due(state: &AppState) -> anyhow::Result<()> {
    let mut conn = state.db.acquire().await?;
    let orgs = due(&mut conn)
        .await
        .map_err(|e| anyhow::anyhow!("{}: {}", e.code, e.message))?;
    drop(conn);
    for org_id in orgs {
        if state.tuning.lock().is_ok_and(|r| r.contains(&org_id)) {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = run(&state, org_id, By::Board).await {
                tracing::warn!(%org_id, error = %e.message, "a sort tuning run did not start");
            }
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Proposals

#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Proposal {
    pub id: Uuid,
    pub status: String,
    pub base_version: i32,
    /// The file it was drafted from, to compare with.
    pub base: Option<Json<Value>>,
    pub draft: Json<Value>,
    pub scores: Json<Value>,
    pub regressions: Json<Value>,
    pub reasons: Json<Value>,
    pub examples: i32,
    pub cost_usd_micros: i64,
    pub created_at: DateTime<Utc>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub note: Option<String>,
    pub edited: bool,
    pub accepted_version: Option<i32>,
}

const PROPOSAL_SELECT: &str = "SELECT p.id, p.status, p.base_version, d.body AS base, p.draft, \
     p.scores, p.regressions, p.reasons, p.examples, p.cost_usd_micros, p.created_at, \
     u.name AS decided_by, p.decided_at, p.note, p.edited, p.accepted_version \
     FROM sort_proposals p \
     LEFT JOIN sort_definitions d ON d.org_id = p.org_id AND d.version = p.base_version \
     LEFT JOIN users u ON u.id = p.decided_by";

/// The org's proposals, newest first.
pub async fn proposals(conn: &mut PgConnection, org_id: Uuid) -> AppResult<Vec<Proposal>> {
    let sql = format!("{PROPOSAL_SELECT} WHERE p.org_id = $1 ORDER BY p.created_at DESC LIMIT 50");
    Ok(sqlx::query_as(&sql).bind(org_id).fetch_all(conn).await?)
}

pub async fn proposal(conn: &mut PgConnection, org_id: Uuid, id: Uuid) -> AppResult<Proposal> {
    let sql = format!("{PROPOSAL_SELECT} WHERE p.org_id = $1 AND p.id = $2");
    sqlx::query_as(&sql)
        .bind(org_id)
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| AppError::not_found(format!("no sort proposal {id}")))
}

/// The open proposals of the org: each waits for staff.
pub async fn open_count(conn: &mut PgConnection, org_id: Uuid) -> AppResult<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM sort_proposals WHERE org_id = $1 AND status = 'proposed'",
    )
    .bind(org_id)
    .fetch_one(conn)
    .await?)
}

/// Staff decide a proposal. Accepting saves the draft, or `file` (staff's edit, validated like
/// any sort file), as the org's next version by `by`; a proposal whose base is no longer the
/// org's file is stale, 409.
pub async fn decide(
    conn: &mut PgConnection,
    org_id: Uuid,
    id: Uuid,
    accept: bool,
    note: Option<&str>,
    file: Option<SortFile>,
    by: Uuid,
) -> AppResult<()> {
    let row: Option<(String, i32, Json<SortFile>)> = sqlx::query_as(
        "SELECT status, base_version, draft FROM sort_proposals \
         WHERE org_id = $1 AND id = $2 FOR UPDATE",
    )
    .bind(org_id)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((status, base, Json(draft))) = row else {
        return Err(AppError::not_found(format!("no sort proposal {id}")));
    };
    // Saving a sort file marks the open proposals stale ([`sort::save`]); the base is checked
    // as well.
    let latest = sort::latest(conn, org_id).await?.map(|s| s.version);
    if status == "stale" || (status == "proposed" && latest != Some(base)) {
        return Err(AppError::conflict(
            "the sort file changed since this proposal was drafted: it is stale",
        ));
    }
    if status != "proposed" {
        return Err(AppError::conflict(format!(
            "the proposal is {status}; only a proposed one is decided"
        )));
    }
    if file.is_some() && !accept {
        return Err(AppError::invalid(
            "a file goes with accepting, not rejecting",
            Vec::new(),
        ));
    }
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if !accept {
        sqlx::query(
            "UPDATE sort_proposals SET status = 'rejected', decided_by = $2, decided_at = now(), \
             note = $3 WHERE id = $1",
        )
        .bind(id)
        .bind(by)
        .bind(note)
        .execute(&mut *conn)
        .await?;
        return Ok(());
    }
    let edited = file.as_ref().is_some_and(|f| *f != draft);
    let chosen = file.unwrap_or(draft);
    // Saving marks open proposals stale; this one is decided right after.
    sort::save(conn, org_id, Some(&chosen), by).await?;
    let version = sort::latest(conn, org_id).await?.map(|s| s.version);
    sqlx::query(
        "UPDATE sort_proposals SET status = 'accepted', decided_by = $2, decided_at = now(), \
         note = $3, edited = $4, accepted_version = $5 WHERE id = $1",
    )
    .bind(id)
    .bind(by)
    .bind(note)
    .bind(edited)
    .bind(version)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ac() -> SortFile {
        serde_json::from_str(include_str!("../../../../docs/examples/sort-example.json")).unwrap()
    }

    #[test]
    fn a_draft_may_change_wording_and_thresholds_only() {
        let current = ac();
        let mut ok = current.clone();
        ok.threshold = 0.9;
        ok.labels[0].threshold = Some(0.8);
        ok.labels[0].instructions = "Say what kind of work it is.".to_owned();
        ok.labels[1].options[0].criteria = "Invoices.".to_owned();
        ok.priority.as_mut().unwrap().instructions = "How soon?".to_owned();
        ok.thinking.as_mut().unwrap().complexity[0].criteria = "Tiny.".to_owned();
        assert_eq!(draft_problems(&current, &ok), Vec::<String>::new());

        let mut bad = current.clone();
        bad.model = "typesafe/jev-2".to_owned();
        bad.tuner_model = Some("openai/gpt".to_owned());
        bad.timeout_seconds = Some(30);
        bad.tuner_timeout_seconds = Some(60);
        bad.settle_after_hours = Some(0);
        bad.labels[1].options.pop();
        bad.labels[0].options[0].label = "bug".to_owned();
        bad.priority = None;
        let t = bad.thinking.as_mut().unwrap();
        t.complexity[1].stations.clear();
        bad.threshold = 1.5;
        assert_eq!(
            draft_problems(&current, &bad),
            vec![
                "model changed from \"typesafe/jev-1.13\" to \"typesafe/jev-2\"".to_owned(),
                "tuner_model changed".to_owned(),
                "timeout_seconds changed".to_owned(),
                "tuner_timeout_seconds changed".to_owned(),
                "settle_after_hours changed".to_owned(),
                "the options of \"type\" changed from [\"error\", \"feature\", \"suggestion\", \
                 \"research\"] to [\"bug\", \"feature\", \"suggestion\", \"research\"]"
                    .to_owned(),
                "the options of \"module\" changed from [\"mod-billing\", \"mod-payments\", \
                 \"mod-orders\", \"mod-reports\", \"mod-accounts\", \"mod-api\", \"mod-setup\", \
                 \"mod-security\", \"mod-import\", \"mod-integrations\", \"mod-export\", \"none\"] to \
                 [\"mod-billing\", \"mod-payments\", \"mod-orders\", \"mod-reports\", \
                 \"mod-accounts\", \"mod-api\", \"mod-setup\", \"mod-security\", \"mod-import\", \
                 \"mod-integrations\", \"mod-export\"]"
                    .to_owned(),
                "the priority question was removed".to_owned(),
                "the model and effort of the level \"simple\" changed".to_owned(),
                "threshold 1.5 is not above 0 and at most 1".to_owned(),
            ]
        );
    }

    fn replayed(source: &str, truth: &str, current: &str, draft: &str) -> Replayed {
        Replayed {
            item: "AC-1".to_owned(),
            question: "label:type".to_owned(),
            source: source.to_owned(),
            truth: truth.to_owned(),
            current: Some((current.to_owned(), true)),
            draft: Some((draft.to_owned(), false)),
        }
    }

    #[test]
    fn a_draft_is_kept_when_it_agrees_more_and_breaks_no_more_than_it_fixes() {
        // Fixes two corrections, breaks one confirmation: kept.
        let kept = judge(&[
            replayed("corrected", "feature", "error", "feature"),
            replayed("corrected", "feature", "error", "feature"),
            replayed("confirmed", "error", "error", "feature"),
            replayed("confirmed", "error", "error", "error"),
        ]);
        assert!(kept.keep);
        assert_eq!((kept.corrected_fixes, kept.confirmed_regressions), (2, 1));
        let all = kept.scores.last().unwrap();
        assert_eq!(all.question, "all");
        assert_eq!(all.examples, 4);
        assert_eq!(
            all.current,
            Score {
                agree: 2,
                auto_set: 4,
                auto_set_agree: 2
            }
        );
        assert_eq!(
            all.draft,
            Score {
                agree: 3,
                auto_set: 0,
                auto_set_agree: 0
            }
        );
        assert_eq!(kept.regressions.len(), 1);
        assert_eq!(kept.regressions[0].draft.as_deref(), Some("feature"));

        // Higher agreement, but two confirmations broken for one fix: not better.
        let worse = judge(&[
            replayed("corrected", "feature", "error", "feature"),
            replayed("answered", "feature", "error", "feature"),
            replayed("answered", "feature", "error", "feature"),
            replayed("confirmed", "error", "error", "feature"),
            replayed("confirmed", "error", "error", "feature"),
        ]);
        assert!(!worse.keep);
        // Equal agreement is not better either.
        let equal = judge(&[
            replayed("corrected", "feature", "error", "feature"),
            replayed("corrected", "error", "error", "feature"),
        ]);
        assert!(!equal.keep);
    }

    fn example(source: &str, question: &str, n: i64) -> ExampleRow {
        ExampleRow {
            item: format!("AC-{n}"),
            question: question.to_owned(),
            source: source.to_owned(),
            state: Json(json!({})),
            answer: "x".to_owned(),
            confidence: 0.5,
            probabilities: Json(BTreeMap::new()),
            truth: Json(json!("x")),
        }
    }

    #[test]
    fn the_replay_takes_every_correction_and_balanced_confirmations() {
        let mut all = vec![example("corrected", "priority", 0)];
        let mut raw = example("corrected", "complexity", 1);
        raw.truth = Json(json!({ "station": "build", "model": "opus" }));
        all.push(raw);
        for n in 0..300 {
            all.push(example("confirmed", "label:type", 10 + n));
        }
        for n in 0..20 {
            all.push(example("confirmed", "priority", 400 + n));
        }
        let set = replay_set(&all);
        // The raw thinking truth is left out.
        assert_eq!(set.len(), 1 + MAX_CONFIRMED);
        let priority = set
            .iter()
            .filter(|e| e.source == "confirmed" && e.question == "priority")
            .count();
        assert_eq!(priority, 20);
        // Newest first within a question.
        let first = set.iter().find(|e| e.question == "label:type").unwrap();
        assert_eq!(first.item, "AC-10");
    }
}
