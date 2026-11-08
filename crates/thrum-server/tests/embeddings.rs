//! Item embeddings and related items found by meaning, against a stand-in embedding
//! service that answers the OpenAI-compatible call.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode as AxumStatus};
use axum::routing::post;
use common::{Leased, PLAN_PASS, TRIAGE_PASS, TestApp, artifact, lease, org, spawn_with, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::Job;
use thrum_protocol::Verdict;
use thrum_server::triage::embeddings;
use uuid::Uuid;

const KEY: &str = "embed-test-key";

/// One call: its authorization header and its body.
type Call = (Option<String>, Value);

/// The stand-in: a text about printing or downloading points one way, a text about logging in
/// the other, so meaning is known without a model. It records every call.
#[derive(Clone, Default)]
struct Model {
    calls: Arc<Mutex<Vec<Call>>>,
    failing: Arc<Mutex<bool>>,
}

impl Model {
    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }
}

fn vector_of(text: &str) -> Vec<f32> {
    let t = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    vec![
        if has(&["print", "pdf", "download"]) {
            1.0
        } else {
            0.0
        },
        if has(&["login", "slow"]) { 1.0 } else { 0.0 },
        0.05,
    ]
}

async fn answer(
    State(model): State<Model>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (AxumStatus, Json<Value>) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    model.calls.lock().unwrap().push((auth, body.clone()));
    if *model.failing.lock().unwrap() {
        return (AxumStatus::INTERNAL_SERVER_ERROR, Json(json!({})));
    }
    let data: Vec<Value> = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, t)| json!({ "index": i, "embedding": vector_of(t.as_str().unwrap()) }))
        .collect();
    (
        AxumStatus::OK,
        Json(json!({ "data": data, "model": body["model"] })),
    )
}

async fn stand_in() -> (String, Model) {
    let model = Model::default();
    let app = axum::Router::new()
        .route("/v1/embeddings", post(answer))
        .with_state(model.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/embeddings", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, model)
}

async fn spawn_embedded(pool: PgPool) -> (TestApp, Model) {
    let (url, model) = stand_in().await;
    let app = spawn_with(pool, |c| {
        c.vars.insert(embeddings::URL_NAME.to_owned(), url);
        c.vars
            .insert(embeddings::MODEL_NAME.to_owned(), "stand-in-en".to_owned());
        c.vars
            .insert(embeddings::KEY_NAME.to_owned(), KEY.to_owned());
    })
    .await;
    (app, model)
}

async fn file_as(app: &TestApp, token: &str, title: &str, body: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            token,
            json!({ "title": title, "body": body, "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

/// Embed until nothing is left (the filing spawns may still be running).
async fn embed_all(app: &TestApp) {
    for _ in 0..10 {
        if embeddings::refresh(&app.state).await.unwrap() == 0 {
            return;
        }
    }
    panic!("items kept going stale");
}

async fn embedded(app: &TestApp) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT i.key, e.model FROM item_embeddings e JOIN items i ON i.id = e.item_id \
         ORDER BY i.number",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

/// The queued job of `station` on `key`, as stored and as a runner leases it.
async fn queued_and_leased(app: &TestApp, runner: &str, key: &str, station: &str) -> (Job, Job) {
    let (id, payload): (Uuid, Value) = sqlx::query_as(
        "SELECT j.id, j.payload FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.station = $2 AND j.status = 'queued'",
    )
    .bind(key)
    .bind(station)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let (status, body) = app
        .post("/runner/lease", runner, json!({ "job_id": id }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        serde_json::from_value(payload).unwrap(),
        serde_json::from_value(body["job"].clone()).unwrap(),
    )
}

fn keys(job: &Job) -> Vec<String> {
    job.related.iter().map(|r| r.key.to_string()).collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn related_by_meaning_stay_in_the_reporters_space(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let print = file_as(
        &app,
        &p.reporter,
        "Print does nothing",
        "Pressing the print button opens no window.",
    )
    .await;
    // Globex says the same; Acme's reporter must never learn of it.
    file_as(
        &app,
        &p.other_reporter,
        "PDF export fails",
        "Export to PDF breaks.",
    )
    .await;
    file_as(&app, &p.reporter, "Login is slow", "Ten seconds to log in.").await;
    // Not one word in common with the first, the same problem.
    let download = file_as(
        &app,
        &p.reporter,
        "Cannot download the PDF",
        "Saving it as a file never starts.",
    )
    .await;
    embed_all(&app).await;
    assert_eq!(embedded(&app).await.len(), 4);
    let calls = model.calls();
    assert!(!calls.is_empty());
    let bearer = format!("Bearer {KEY}");
    assert!(calls.iter().all(|(auth, body)| {
        auth.as_deref() == Some(bearer.as_str()) && body["model"] == "stand-in-en"
    }));

    let (queued, leased) = queued_and_leased(&app, &p.runner, &download, "triage").await;
    assert!(
        queued.related.is_empty(),
        "by words alone nothing is like it: {:?}",
        keys(&queued)
    );
    assert_eq!(
        keys(&leased),
        [print.as_str()],
        "by meaning: Acme's own print problem, not Globex's PDF one, not the slow login"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_item_is_embedded_again_when_its_text_or_the_model_changes(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let key = file_as(&app, &p.staff, "Print does nothing", "No window opens.").await;
    embed_all(&app).await;
    assert_eq!(
        embeddings::refresh(&app.state).await.unwrap(),
        0,
        "up to date"
    );
    let before = model.calls().len();

    sqlx::query("UPDATE items SET body = 'No window opens, on every invoice.' WHERE key = $1")
        .bind(&key)
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        embeddings::refresh(&app.state).await.unwrap(),
        1,
        "new text"
    );
    let sent = model.calls()[before].1["input"][0]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(sent.contains("on every invoice"), "{sent}");

    sqlx::query("UPDATE item_embeddings SET model = 'an-older-model'")
        .execute(&app.state.db)
        .await
        .unwrap();
    assert_eq!(
        embeddings::refresh(&app.state).await.unwrap(),
        1,
        "another model"
    );
    assert_eq!(embedded(&app).await, [(key, "stand-in-en".to_owned())]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failing_service_pauses_the_refresh_and_holds_no_job(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    *model.failing.lock().unwrap() = true;
    let p = org(&app).await;
    let key = file_as(&app, &p.reporter, "Print does nothing", "No window opens.").await;
    // The spawn at filing may have failed already and paused it; clear that.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    app.state.embeddings.resume();
    let err = embeddings::refresh(&app.state).await.unwrap_err();
    assert_eq!(
        err.to_string(),
        "the embedding service answered 500 Internal Server Error"
    );
    let calls = model.calls().len();
    assert_eq!(
        embeddings::refresh(&app.state).await.unwrap(),
        0,
        "paused after a failure"
    );
    assert_eq!(model.calls().len(), calls, "no call while paused");
    // The triage is leased all the same, with what words find.
    let leased = lease(&app, &p.runner)
        .await
        .expect("the triage waits for no vector");
    assert_eq!(leased.job.item.key.to_string(), key);
    assert!(embedded(&app).await.is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_settings_nothing_is_embedded(pool: PgPool) {
    let (url, model) = stand_in().await;
    // A URL without a model is off too.
    let app = spawn_with(pool, |c| {
        c.vars.insert(embeddings::URL_NAME.to_owned(), url);
    })
    .await;
    let p = org(&app).await;
    file_as(&app, &p.reporter, "Print does nothing", "No window opens.").await;
    assert_eq!(embeddings::refresh(&app.state).await.unwrap(), 0);
    assert!(embedded(&app).await.is_empty());
    assert!(model.calls().is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn only_vectors_of_the_same_model_are_compared(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let print = file_as(&app, &p.reporter, "Print does nothing", "No window opens.").await;
    let download = file_as(
        &app,
        &p.reporter,
        "Cannot download the PDF",
        "Saving it as a file never starts.",
    )
    .await;
    embed_all(&app).await;
    // The first was embedded by another model, in another size: it is not compared.
    sqlx::query(
        "UPDATE item_embeddings SET model = 'other', embedding = '[1,0]' \
         WHERE item_id = (SELECT id FROM items WHERE key = $1)",
    )
    .bind(&print)
    .execute(&app.state.db)
    .await
    .unwrap();
    let (_, leased) = queued_and_leased(&app, &p.runner, &download, "triage").await;
    assert!(leased.related.is_empty(), "{:?}", keys(&leased));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn once_embedded_shared_words_no_longer_make_items_related(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let login = file_as(
        &app,
        &p.reporter,
        "Login is slow",
        "Slow on the invoice screen of the customer.",
    )
    .await;
    // Three words in common with the first, another problem.
    let print = file_as(
        &app,
        &p.reporter,
        "Print does nothing",
        "Nothing happens on the invoice screen of the customer.",
    )
    .await;
    embed_all(&app).await;
    let (queued, leased) = queued_and_leased(&app, &p.runner, &print, "triage").await;
    assert_eq!(
        keys(&queued),
        [login.as_str()],
        "by words, before the vector"
    );
    assert!(
        leased.related.is_empty(),
        "by meaning nothing is like it: {:?}",
        keys(&leased)
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn what_the_reporter_answers_makes_a_thin_report_findable(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let print = file_as(
        &app,
        &p.reporter,
        "Print does nothing",
        "Pressing the button opens no window.",
    )
    .await;
    let thin = file_as(&app, &p.reporter, "Invoice broken", "It does not work.").await;
    embed_all(&app).await;
    // Before the answer the thin report is like nothing.
    let (status, _) = app
        .post(
            &format!("/items/{thin}/messages"),
            &p.reporter,
            json!({ "body": "When I press print on the invoice nothing opens." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        embeddings::refresh(&app.state).await.unwrap(),
        1,
        "the answer changed its text"
    );
    let (_, leased) = queued_and_leased(&app, &p.runner, &thin, "triage").await;
    assert_eq!(keys(&leased), [print.as_str()]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_see_how_embedding_stands(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    file_as(&app, &p.staff, "Print does nothing", "No window opens.").await;
    file_as(&app, &p.reporter, "Login is slow", "Ten seconds.").await;
    embed_all(&app).await;

    let (status, _) = app.get("/orgs/SB/embeddings", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, view) = app.get("/orgs/SB/embeddings", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["on"], true);
    assert_eq!(view["model"], "stand-in-en");
    assert_eq!(view["min_similarity"], 0.7);
    assert_eq!(
        (view["items"].as_u64(), view["embedded"].as_u64()),
        (Some(2), Some(2))
    );
    assert!(view["failing"].is_null() && view["paused_until"].is_null());

    // The service fails twice: one event, the cause shown, the refresh paused.
    *model.failing.lock().unwrap() = true;
    file_as(&app, &p.staff, "Cannot download the PDF", "No file.").await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    for _ in 0..2 {
        app.state.embeddings.resume();
        assert!(embeddings::refresh(&app.state).await.is_err());
    }
    let (_, view) = app.get("/orgs/SB/embeddings", &p.staff).await;
    assert_eq!(
        (view["items"].as_u64(), view["embedded"].as_u64()),
        (Some(3), Some(2))
    );
    assert_eq!(
        view["failing"]["cause"],
        "the embedding service answered 500 Internal Server Error"
    );
    assert!(view["paused_until"].is_string());
    let kinds = |events: &Value| -> Vec<String> {
        events
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap().to_owned())
            .filter(|k| k.starts_with("embeddings_"))
            .collect()
    };
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    assert_eq!(kinds(&events), ["embeddings_failed"]);

    // It works again: recovered once, nothing failing.
    *model.failing.lock().unwrap() = false;
    app.state.embeddings.resume();
    assert_eq!(embeddings::refresh(&app.state).await.unwrap(), 1);
    let (_, view) = app.get("/orgs/SB/embeddings", &p.staff).await;
    assert!(view["failing"].is_null());
    assert_eq!(view["embedded"].as_u64(), Some(3));
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    assert_eq!(
        kinds(&events),
        ["embeddings_recovered", "embeddings_failed"]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_plan_finds_earlier_work_through_its_plans_sections(pool: PgPool) {
    let (app, _model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    // An item whose own words are about nothing in particular, planned as a print fix.
    let earlier = file_as(&app, &p.staff, "Totals overflow", "On the statement.").await;
    let triage = lease_station(&app, &p.runner, &earlier, "triage").await;
    pass(&app, &triage, TRIAGE_PASS).await;
    let plan = lease_station(&app, &p.runner, &earlier, "plan").await;
    pass(
        &app,
        &plan,
        &PLAN_PASS.replace("Grow the header box.", "Fix the print dialog's layout."),
    )
    .await;

    let print = file_as(&app, &p.staff, "Print does nothing", "No window opens.").await;
    embed_all(&app).await;
    let sections: Vec<(String, String)> =
        sqlx::query_as("SELECT section, excerpt FROM artifact_chunks ORDER BY section")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert!(
        sections.contains(&(
            "plan · Approach".to_owned(),
            "Fix the print dialog's layout.".to_owned()
        )),
        "{sections:?}"
    );

    // Its triage sees nothing: the item itself is unlike, and a triage reads no sections.
    let triage = lease_station(&app, &p.runner, &print, "triage").await;
    assert!(triage.job.related.is_empty(), "{:?}", keys(&triage.job));
    pass(&app, &triage, TRIAGE_PASS).await;
    // Its plan finds the earlier one through that plan's approach, and reads it.
    let plan = lease_station(&app, &p.runner, &print, "plan").await;
    assert_eq!(keys(&plan.job), [earlier.as_str()]);
    let excerpt = plan.job.related[0]
        .excerpt
        .as_ref()
        .expect("the matching section");
    assert_eq!(excerpt.section, "plan · Approach");
    assert_eq!(excerpt.text, "Fix the print dialog's layout.");
}

/// Lease the queued job of `station` on `key`.
async fn lease_station(app: &TestApp, runner: &str, key: &str, station: &str) -> Leased {
    let id: Uuid = sqlx::query_scalar(
        "SELECT j.id FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.station = $2 AND j.status = 'queued'",
    )
    .bind(key)
    .bind(station)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    let (status, body) = app
        .post("/runner/lease", runner, json!({ "job_id": id }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Leased {
        job: serde_json::from_value(body["job"].clone()).unwrap(),
        token: body["job_token"].as_str().unwrap().to_owned(),
    }
}

async fn pass(app: &TestApp, leased: &Leased, body: &str) {
    let (status, answer) = submit(app, leased, &artifact(&leased.job, Verdict::Pass, body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_searches_by_the_meaning_of_its_own_words(pool: PgPool) {
    let (app, model) = spawn_embedded(pool).await;
    let p = org(&app).await;
    let print = file_as(&app, &p.reporter, "Print does nothing", "No window opens.").await;
    file_as(&app, &p.reporter, "Login is slow", "Ten seconds.").await;
    embed_all(&app).await;
    let triage = lease_station(&app, &p.runner, &print, "triage").await;
    let calls = model.calls().len();
    // Words of its own, none in common with the item: found by meaning.
    let response = app
        .http
        .get(format!(
            "{}/api/v1/runner/jobs/{}/search?q=cannot%20download%20the%20PDF",
            app.url, triage.job.id
        ))
        .bearer_auth(&triage.token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let found: Value = response.json().await.unwrap();
    // The job's own item is outside its scope: nothing else is like the query.
    assert_eq!(found, json!([]));
    assert_eq!(model.calls().len(), calls + 1, "the query was embedded");
    let other = file_as(
        &app,
        &p.reporter,
        "Export fails",
        "The PDF never downloads.",
    )
    .await;
    embed_all(&app).await;
    let response = app
        .http
        .get(format!(
            "{}/api/v1/runner/jobs/{}/search?q=cannot%20print",
            app.url, triage.job.id
        ))
        .bearer_auth(&triage.token)
        .send()
        .await
        .unwrap();
    let found: Value = response.json().await.unwrap();
    assert_eq!(found[0]["item"]["key"], other);
    assert!(found[0]["similarity"].as_f64().unwrap() > 0.99);
}
