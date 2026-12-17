//! the sort learns from staff's corrections. Corrections, answered decisions and
//! confirmed marks become examples; a tuning run drafts a better sort file, replays the
//! examples through Jev with both files, and proposes the draft only when it scores higher;
//! staff accept (possibly edited) or reject it, and a proposal whose base changed is stale.
//! OpenRouter is a local stand-in: Jev answers by the question's wording, the tuner answers
//! what the test queues.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::routing::post;
use common::{TRIAGE_PASS, TestApp, answer, file, org, spawn_with};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{StationKind, Verdict};
use thrum_server::triage::tuning;
use thrum_server::vault::By;
use uuid::Uuid;

const KEY: &str = "sk-or-test-key-never-shown";
/// The word the tuner's good draft puts in the type group's instructions.
const TUNED: &str = "TUNED";

type Answerer = Arc<dyn Fn(&str, &Value, &Value) -> Value + Send + Sync>;

/// The stand-in for OpenRouter: Jev answers each question with `jev(key, question, state)`;
/// the tuner answers the queued texts in turn, and every chat request is kept.
#[derive(Clone)]
struct Stand {
    jev: Arc<Mutex<Answerer>>,
    drafts: Arc<Mutex<VecDeque<String>>>,
    chats: Arc<Mutex<Vec<Value>>>,
    decisions: Arc<Mutex<usize>>,
}

impl Stand {
    fn jev(&self, f: impl Fn(&str, &Value, &Value) -> Value + Send + Sync + 'static) {
        *self.jev.lock().unwrap() = Arc::new(f);
    }

    fn draft(&self, text: String) {
        self.drafts.lock().unwrap().push_back(text);
    }
}

async fn decide(State(s): State<Stand>, Json(body): Json<Value>) -> Json<Value> {
    *s.decisions.lock().unwrap() += 1;
    let f = s.jev.lock().unwrap().clone();
    let mut answers = serde_json::Map::new();
    for (key, q) in body["questions"].as_object().unwrap() {
        answers.insert(key.clone(), f(key, q, &body["state"]));
    }
    Json(json!({ "answers": answers, "usage": { "input_tokens": 100, "cost": 0.0001 } }))
}

async fn chat(State(s): State<Stand>, Json(body): Json<Value>) -> Json<Value> {
    s.chats.lock().unwrap().push(body);
    let text = s.drafts.lock().unwrap().pop_front().unwrap_or_default();
    Json(json!({
        "choices": [{ "message": { "role": "assistant", "content": text } }],
        "usage": { "prompt_tokens": 9000, "completion_tokens": 3000, "cost": 0.05 }
    }))
}

fn choice(choice: &str, confidence: f64) -> Value {
    json!({ "type": "choice", "choice": choice, "confidence": confidence,
            "probabilities": { choice: confidence } })
}

/// Jev as most tests want it: sure of `error`, `mod-billing`, `normal` and `simple`.
fn plain(key: &str, _q: &Value, _state: &Value) -> Value {
    match key {
        "label-type" => choice("error", 0.95),
        "label-module" => choice("mod-billing", 0.95),
        "priority" => choice("normal", 0.9),
        _ => json!({ "type": "score", "score": 1.0, "confidence": 0.9,
                     "probabilities": { "1": 0.9, "2": 0.1 } }),
    }
}

async fn spawn_tuned(pool: PgPool) -> (TestApp, Stand) {
    let stand = Stand {
        jev: Arc::new(Mutex::new(Arc::new(plain))),
        drafts: Arc::default(),
        chats: Arc::default(),
        decisions: Arc::default(),
    };
    let app = axum::Router::new()
        .route("/decisions", post(decide))
        .route("/chat", post(chat))
        .with_state(stand.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let app = spawn_with(pool, |c| {
        c.openrouter_api = format!("{base}/decisions");
        c.openrouter_chat_api = format!("{base}/chat");
        c.vars
            .insert("THRUM_OPENROUTER_KEY".to_owned(), KEY.to_owned());
    })
    .await;
    (app, stand)
}

fn sb_file() -> Value {
    serde_json::from_str(include_str!("../../../docs/examples/sort-example.json")).unwrap()
}

async fn sorted(app: &TestApp, token: &str, key: &str, n: usize) -> Value {
    for _ in 0..100 {
        let item = app.item(key, token).await;
        let sorts = item["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "artifact" && e["data"]["station"] == "sort")
            .count();
        if sorts >= n {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{key} was never sorted");
}

/// The examples of the item `key`: question → (source, answer, truth).
async fn examples(app: &TestApp, key: &str) -> Vec<(String, String, String, Value)> {
    sqlx::query_as(
        "SELECT e.question, e.source, e.answer, e.truth FROM sort_examples e \
         JOIN items i ON i.id = e.item_id WHERE i.key = $1 ORDER BY e.question",
    )
    .bind(key)
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

/// Close `key` as done: from Ship, as staff.
async fn close_done(app: &TestApp, token: &str, key: &str) {
    app.sql(&format!(
        "UPDATE items SET state = 'ship' WHERE key = '{key}'"
    ))
    .await;
    let (status, moved) = app
        .post(
            &format!("/items/{key}/moves"),
            token,
            json!({ "to": "close" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(app.item(key, token).await["outcome"], "done");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn corrections_answers_and_confirmations_become_examples(pool: PgPool) {
    let (app, stand) = spawn_tuned(pool).await;
    let p = org(&app).await;
    app.put("/orgs/SB/sort", &p.staff, sb_file()).await;
    // Unsure of the module: a decision.
    stand.jev(|key, q, state| match key {
        "label-module" => json!({ "type": "choice", "choice": "mod-billing", "confidence": 0.6,
            "probabilities": { "mod-billing": 0.6, "mod-payments": 0.3 } }),
        _ => plain(key, q, state),
    });
    file(&app, &p, &p.staff, "Invoice totals are wrong").await;
    let item = sorted(&app, &p.staff, "SB-1", 1).await;

    // The sort's artifact keeps what Jev was given and answered.
    let art = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["data"]["station"] == "sort")
        .unwrap()["data"]["artifact_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, artifact) = app.get(&format!("/artifacts/{art}"), &p.staff).await;
    assert_eq!(artifact["files"][0]["name"], "state.json", "{artifact}");
    let sent: Value = sqlx::query_scalar("SELECT sort_state FROM artifacts WHERE id = $1")
        .bind(Uuid::parse_str(&art).unwrap())
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(sent["sort_version"], 1);
    assert_eq!(sent["state"]["title"], "Invoice totals are wrong");
    assert_eq!(
        sent["answers"]["label:type"],
        json!({ "answer": "error", "confidence": 0.95, "probabilities": { "error": 0.95,
                "feature": 0.0, "research": 0.0, "suggestion": 0.0 } })
    );
    assert_eq!(sent["answers"]["complexity"]["answer"], "simple");
    assert!(
        examples(&app, "SB-1").await.is_empty(),
        "nothing corrected yet"
    );

    // Staff correct the type: an example. The group stays pinned.
    app.post(
        "/items/SB-1/labels",
        &p.staff,
        json!({ "add": ["feature"], "remove": ["error"] }),
    )
    .await;
    // A label outside every group corrects nothing.
    app.post("/items/SB-1/labels", &p.staff, json!({ "add": ["gdpr"] }))
        .await;
    // Staff answer the module decision: an example. Asking for a lesson is refused, and says why.
    let d = item["decisions"][0]["id"].as_str().unwrap().to_owned();
    let (status, refused) = app
        .post(
            &format!("/items/SB-1/decisions/{d}/answer"),
            &p.staff,
            json!({ "choice": 1, "lesson": true }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("kept as an example"),
        "{refused}"
    );
    let (status, _) = app
        .post(
            &format!("/items/SB-1/decisions/{d}/answer"),
            &p.staff,
            json!({ "choice": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Staff choose the plan's thinking of the trivial tier: the truth is that level.
    let (status, t) = app
        .put(
            "/items/SB-1/thinking",
            &p.staff,
            json!({ "station": "plan", "model": "haiku", "effort": "low" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{t}");
    assert_eq!(
        examples(&app, "SB-1").await,
        vec![
            (
                "complexity".to_owned(),
                "corrected".to_owned(),
                "simple".to_owned(),
                json!("trivial")
            ),
            (
                "label:module".to_owned(),
                "answered".to_owned(),
                "mod-billing".to_owned(),
                json!("mod-payments")
            ),
            (
                "label:type".to_owned(),
                "corrected".to_owned(),
                "error".to_owned(),
                json!("feature")
            ),
        ]
    );
    // A choice of no tier keeps the raw model and effort; the latest example wins.
    app.put(
        "/items/SB-1/thinking",
        &p.staff,
        json!({ "station": "build", "model": "gpt-x" }),
    )
    .await;
    assert_eq!(
        examples(&app, "SB-1").await[0].3,
        json!({ "station": "build", "model": "gpt-x", "effort": null })
    );

    // The priority: the sort sets it after triage; staff correct it.
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    stand.jev(|key, q, state| match key {
        "priority" => choice("urgent", 0.9),
        _ => plain(key, q, state),
    });
    thrum_server::triage::sort::run_pending(&app.state)
        .await
        .unwrap();
    assert_eq!(app.item("SB-1", &p.staff).await["priority"], "urgent");
    let (status, _) = app
        .put(
            "/items/SB-1/priority",
            &p.staff,
            json!({ "priority": "low" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let priority = examples(&app, "SB-1")
        .await
        .into_iter()
        .find(|e| e.0 == "priority")
        .unwrap();
    assert_eq!(
        priority,
        (
            "priority".to_owned(),
            "corrected".to_owned(),
            "urgent".to_owned(),
            json!("low")
        )
    );

    // Pinning still holds: the next sort asks neither the type nor the priority.
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&asked);
    stand.jev(move |key, q, state| {
        seen.lock().unwrap().push(key.to_owned());
        plain(key, q, state)
    });
    let (status, _) = app.post("/items/SB-1/sort", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let asked = asked.lock().unwrap().clone();
    assert!(!asked.contains(&"label-type".to_owned()), "{asked:?}");
    assert!(!asked.contains(&"priority".to_owned()), "{asked:?}");
    assert!(!asked.contains(&"label-module".to_owned()), "{asked:?}");
    assert_eq!(app.item("SB-1", &p.staff).await["priority"], "low");

    // An item closed as done holding the sort's marks confirms them; a confirmation never
    // replaces a correction.
    stand.jev(plain);
    file(&app, &p, &p.staff, "Statement header").await;
    sorted(&app, &p.staff, "SB-2", 1).await;
    close_done(&app, &p.staff, "SB-2").await;
    assert_eq!(
        examples(&app, "SB-2").await,
        vec![
            (
                "complexity".to_owned(),
                "confirmed".to_owned(),
                "simple".to_owned(),
                json!("simple")
            ),
            (
                "label:module".to_owned(),
                "confirmed".to_owned(),
                "mod-billing".to_owned(),
                json!("mod-billing")
            ),
            (
                "label:type".to_owned(),
                "confirmed".to_owned(),
                "error".to_owned(),
                json!("error")
            ),
        ]
    );
    close_done(&app, &p.staff, "SB-1").await;
    let after: Vec<String> = examples(&app, "SB-1")
        .await
        .into_iter()
        .map(|e| e.1)
        .collect();
    // Build and review still hold the sort's choice: the complexity correction stays.
    assert_eq!(after, ["corrected", "answered", "corrected", "corrected"]);
}

/// File `n` items and keep an example of `source` for each: Jev answered `error`, the truth is
/// `truth`.
async fn seed(app: &TestApp, p: &common::Org, first: usize, n: usize, source: &str, truth: &str) {
    for i in first..first + n {
        file(app, p, &p.staff, &format!("{source} {i}")).await;
    }
    // Each filing's sort runs in the background: wait for them all.
    for _ in 0..200 {
        let unsorted: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM items i WHERE NOT EXISTS (SELECT 1 FROM artifacts a \
             WHERE a.item_id = i.id AND a.station = 'sort')",
        )
        .fetch_one(&app.state.db)
        .await
        .unwrap();
        if unsorted == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    app.sql(&format!(
        "INSERT INTO sort_examples (org_id, item_id, question, source, state, sort_version, \
           answer, confidence, probabilities, truth) \
         SELECT i.org_id, i.id, 'label:type', '{source}', \
           jsonb_build_object('title', i.title, 'body', ''), 1, 'error', 0.9, \
           '{{\"error\": 0.9}}', '\"{truth}\"' \
         FROM items i WHERE i.title LIKE '{source} %' \
         ON CONFLICT (item_id, question) DO NOTHING"
    ))
    .await;
}

/// The SB file with the type group's instructions marked [`TUNED`] and `edit` applied.
fn tuned_file(edit: impl FnOnce(&mut Value)) -> Value {
    let mut f = sb_file();
    f["labels"][0]["instructions"] = json!(format!("{TUNED}: what kind of work is it?"));
    edit(&mut f);
    f
}

fn draft_text(file: Value) -> String {
    json!({ "file": file, "reasons": [
        { "change": "type instructions", "reason": "Requests read as errors." } ] })
    .to_string()
}

/// Jev under the tuned wording answers `feature` for items titled `corrected …`, and
/// `tuned_confirmed` for the others; under the current wording `error` for all.
fn jev_with(tuned_confirmed: &'static str) -> impl Fn(&str, &Value, &Value) -> Value {
    move |key, q, state| {
        let tuned = q["instructions"].as_str().unwrap_or("").contains(TUNED);
        let title = state["title"].as_str().unwrap_or("");
        match key {
            "label-type" if tuned && title.starts_with("corrected") => choice("feature", 0.9),
            "label-type" if tuned => choice(tuned_confirmed, 0.9),
            _ => plain(key, q, state),
        }
    }
}

async fn due(app: &TestApp) -> Vec<Uuid> {
    let mut conn = app.state.db.acquire().await.unwrap();
    tuning::due(&mut conn).await.unwrap()
}

async fn org_id(app: &TestApp) -> Uuid {
    sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_better_draft_is_proposed_and_staff_accept_it_edited(pool: PgPool) {
    let (app, stand) = spawn_tuned(pool).await;
    let p = org(&app).await;
    app.put("/orgs/SB/sort", &p.staff, sb_file()).await;
    let id = org_id(&app).await;
    seed(&app, &p, 1, 9, "corrected", "feature").await;
    seed(&app, &p, 1, 5, "confirmed", "error").await;

    // Nine corrections are not enough to start a run by itself; ten are.
    assert!(due(&app).await.is_empty());
    seed(&app, &p, 10, 1, "corrected", "feature").await;
    assert_eq!(due(&app).await, [id]);

    // The tuner's first draft renames a group and changes a tier: refused with every problem,
    // asked again; the second only rewords.
    stand.jev(jev_with("error"));
    stand.draft(draft_text(tuned_file(|f| {
        f["labels"][0]["name"] = json!("kind");
        f["thinking"]["complexity"][0]["stations"]["plan"]["model"] = json!("opus");
    })));
    stand.draft(draft_text(tuned_file(|f| {
        f["labels"][0]["threshold"] = json!(0.8)
    })));
    let calls = *stand.decisions.lock().unwrap();
    let tuned = tuning::run(&app.state, id, By::Board).await.unwrap();
    assert_eq!(tuned.outcome, "proposed", "{tuned:?}");
    assert_eq!((tuned.examples, tuned.replayed), (10, 15));
    assert_eq!(
        *stand.decisions.lock().unwrap() - calls,
        30,
        "both files, one question each"
    );
    // Two drafting calls at $0.05 and thirty Jev calls at $0.0001.
    assert_eq!(tuned.cost_usd_micros, 2 * 50_000 + 30 * 100);
    assert_eq!(
        (tuned.corrected_fixes, tuned.confirmed_regressions),
        (10, 0)
    );
    let chats = stand.chats.lock().unwrap().clone();
    assert_eq!(chats.len(), 2);
    assert_eq!(chats[0]["model"], "anthropic/claude-sonnet-5.5");
    assert_eq!(chats[0]["response_format"]["type"], "json_schema");
    let input: Value =
        serde_json::from_str(chats[0]["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(input["examples"].as_array().unwrap().len(), 10);
    assert_eq!(input["confirmed_counts"], json!({ "label:type": 5 }));
    let retry = chats[1]["messages"][3]["content"].as_str().unwrap();
    assert!(
        retry.contains(
            "the label groups changed from [\"type\", \"module\"] to [\"kind\", \"module\"]"
        ) && retry.contains("the model and effort of the level \"trivial\" changed"),
        "{retry}"
    );
    assert!(!serde_json::to_string(&chats).unwrap().contains(KEY));

    // The run is an org event with its cost; a day passes before another starts by itself.
    let event: Value = sqlx::query_scalar(
        "SELECT data FROM org_events WHERE kind = 'sort_tuned' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(event["outcome"], "proposed");
    assert_eq!(event["cost_usd_micros"], 103_000);
    seed(&app, &p, 11, 10, "corrected", "feature").await;
    assert!(due(&app).await.is_empty(), "one a day");
    app.sql("UPDATE org_events SET created_at = now() - interval '25 hours'")
        .await;
    assert_eq!(due(&app).await, [id]);

    // Staff read it: the scores, the base to compare with, and the sort needs them.
    let (status, list) = app.get("/orgs/SB/sort/proposals", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let proposal = &list[0];
    assert_eq!(proposal["status"], "proposed");
    assert_eq!(proposal["base_version"], 1);
    assert_eq!(
        proposal["base"]["labels"][0]["instructions"],
        sb_file()["labels"][0]["instructions"]
    );
    assert_eq!(proposal["draft"]["labels"][0]["threshold"], 0.8);
    assert_eq!(
        proposal["scores"],
        json!([
            { "question": "label:type", "examples": 15,
              "current": { "agree": 5, "auto_set": 15, "auto_set_agree": 5 },
              "draft": { "agree": 15, "auto_set": 15, "auto_set_agree": 15 } },
            { "question": "all", "examples": 15,
              "current": { "agree": 5, "auto_set": 15, "auto_set_agree": 5 },
              "draft": { "agree": 15, "auto_set": 15, "auto_set_agree": 15 } },
        ])
    );
    assert_eq!(proposal["regressions"], json!([]));
    assert_eq!(proposal["reasons"][0]["change"], "type instructions");
    let (_, sort) = app.get("/orgs/SB/sort", &p.staff).await;
    assert_eq!(sort["open_proposals"], 1);
    let (status, _) = app.get("/orgs/SB/sort/proposals", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Staff accept it edited: a bad edit is refused with its problems, a good one saved as
    // version 2 by them.
    let pid = proposal["id"].as_str().unwrap();
    let path = format!("/orgs/SB/sort/proposals/{pid}");
    let (status, bad) = app
        .call(
            reqwest::Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "status": "accepted", "file": tuned_file(|f| f["threshold"] = json!(2.0)) })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(
        bad["details"],
        json!(["threshold 2 is not above 0 and at most 1"])
    );
    let edited = tuned_file(|f| f["threshold"] = json!(0.9));
    let (status, accepted) = app
        .call(
            reqwest::Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "status": "accepted", "note": "Fine", "file": edited })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(
        (
            &accepted["status"],
            &accepted["edited"],
            &accepted["accepted_version"],
            &accepted["note"],
            &accepted["decided_by"]
        ),
        (
            &json!("accepted"),
            &json!(true),
            &json!(2),
            &json!("Fine"),
            &json!("sam@board.example")
        )
    );
    let (_, sort) = app.get("/orgs/SB/sort", &p.staff).await;
    assert_eq!(sort["version"], 2);
    assert_eq!(sort["file"]["threshold"], 0.9);
    assert_eq!(sort["created_by"], "sam@board.example");
    assert_eq!(sort["open_proposals"], 0);
    // Decided once.
    let (status, _) = app
        .call(
            reqwest::Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "status": "rejected" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_draft_that_is_not_better_or_refused_is_not_proposed_and_a_stale_one_is_refused(
    pool: PgPool,
) {
    let (app, stand) = spawn_tuned(pool).await;
    let p = org(&app).await;
    app.put("/orgs/SB/sort", &p.staff, sb_file()).await;
    let id = org_id(&app).await;
    seed(&app, &p, 1, 2, "corrected", "feature").await;
    seed(&app, &p, 1, 6, "confirmed", "error").await;

    // The draft fixes two corrections and breaks six confirmations: no better.
    stand.jev(jev_with("feature"));
    stand.draft(draft_text(tuned_file(|_| {})));
    let tuned = tuning::run(&app.state, id, By::Board).await.unwrap();
    assert_eq!(tuned.outcome, "no_better", "{tuned:?}");
    assert_eq!((tuned.corrected_fixes, tuned.confirmed_regressions), (2, 6));
    assert_eq!(tuned.regressions, 6);
    let (_, list) = app.get("/orgs/SB/sort/proposals", &p.staff).await;
    assert_eq!(list, json!([]));

    // A draft refused twice: the run fails, naming every problem.
    stand.draft("not json".to_owned());
    stand.draft(draft_text(tuned_file(|f| {
        f["model"] = json!("other/model")
    })));
    let tuned = tuning::run(&app.state, id, By::Board).await.unwrap();
    assert_eq!(tuned.outcome, "failed");
    assert_eq!(
        tuned.problems,
        ["model changed from \"typesafe/jev-1.13\" to \"other/model\""]
    );
    assert_eq!(tuned.cost_usd_micros, 100_000);

    // A better one is proposed; the sort file changes meanwhile; accepting it is 409.
    stand.jev(jev_with("error"));
    stand.draft(draft_text(tuned_file(|_| {})));
    let tuned = tuning::run(&app.state, id, By::Board).await.unwrap();
    assert_eq!(tuned.outcome, "proposed", "{tuned:?}");
    let pid = tuned.proposal_id.unwrap();
    let mut changed = sb_file();
    changed["threshold"] = json!(0.8);
    app.put("/orgs/SB/sort", &p.staff, changed).await;
    let (status, stale) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/SB/sort/proposals/{pid}"),
            &p.staff,
            Some(json!({ "status": "accepted" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{stale}");
    let (_, list) = app.get("/orgs/SB/sort/proposals", &p.staff).await;
    assert_eq!(list[0]["status"], "stale");
    let (_, sort) = app.get("/orgs/SB/sort", &p.staff).await;
    assert_eq!(sort["version"], 2);

    // Three runs, three org events, each with its cost.
    let costs: Vec<i64> = sqlx::query_scalar(
        "SELECT (data ->> 'cost_usd_micros')::bigint FROM org_events WHERE kind = 'sort_tuned' \
         ORDER BY id",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(costs.len(), 3);
    assert!(costs.iter().all(|c| *c > 0), "{costs:?}");

    // By hand: 202, and the run ends as an event. A file that says "tuning": false is never
    // tuned.
    stand.draft(draft_text(tuned_file(|_| {})));
    let (status, started) = app.post("/orgs/SB/sort/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    for _ in 0..100 {
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM org_events WHERE kind = 'sort_tuned'")
                .fetch_one(&app.state.db)
                .await
                .unwrap();
        if n == 4 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let by: String = sqlx::query_scalar(
        "SELECT actor_kind FROM org_events WHERE kind = 'sort_tuned' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(by, "staff");
    let (status, _) = app.post("/orgs/SB/sort/tune", &p.reporter, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut off = sb_file();
    off["tuning"] = json!(false);
    app.put("/orgs/SB/sort", &p.staff, off).await;
    let (status, refused) = app.post("/orgs/SB/sort/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    seed(&app, &p, 3, 10, "corrected", "feature").await;
    app.sql("UPDATE org_events SET created_at = now() - interval '25 hours'")
        .await;
    assert!(due(&app).await.is_empty(), "tuning is off");
}
