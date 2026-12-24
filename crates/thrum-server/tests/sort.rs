//! the board sorts an item with Jev. Labels it is sure of are set, the others become
//! open decisions; the priority waits for triage; a held plan runs with the model the sort
//! chose; staff's marks are never changed; a failed sort holds nothing; reporters see none of
//! it. OpenRouter is a local stand-in that answers what the test sets.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode as AxumStatus};
use axum::routing::post;
use common::{TRIAGE_PASS, TestApp, answer, file, lease, org, spawn, spawn_with};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{ChosenBy, Effort, StationKind, Verdict};

const KEY: &str = "sk-or-test-key-never-shown";

/// A request the stand-in received: its `Authorization` header and its body.
type Asked = (Option<String>, Value);

/// The stand-in for OpenRouter: what it answers next, and every request it received.
#[derive(Clone, Default)]
struct Jev {
    answer: Arc<Mutex<(u16, Value)>>,
    asked: Arc<Mutex<Vec<Asked>>>,
    /// How long it takes to answer.
    delay: Arc<Mutex<Duration>>,
}

impl Jev {
    fn answers(&self, status: u16, body: Value) {
        *self.answer.lock().unwrap() = (status, body);
    }

    fn last(&self) -> Value {
        self.asked.lock().unwrap().last().cloned().unwrap().1
    }

    fn calls(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    fn takes(&self, delay: Duration) {
        *self.delay.lock().unwrap() = delay;
    }
}

async fn decide(
    State(jev): State<Jev>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> (AxumStatus, Json<Value>) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    jev.asked.lock().unwrap().push((auth, body));
    let delay = *jev.delay.lock().unwrap();
    tokio::time::sleep(delay).await;
    let (status, answer) = jev.answer.lock().unwrap().clone();
    (AxumStatus::from_u16(status).unwrap(), Json(answer))
}

async fn stand_in() -> (String, Jev) {
    let jev = Jev::default();
    let app = axum::Router::new()
        .route("/decisions", post(decide))
        .with_state(jev.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/decisions", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, jev)
}

async fn spawn_sorted(pool: PgPool, key: bool) -> (TestApp, Jev) {
    let (url, jev) = stand_in().await;
    let app = spawn_with(pool, |c| {
        c.openrouter_api = url;
        if key {
            c.vars
                .insert("THRUM_OPENROUTER_KEY".to_owned(), KEY.to_owned());
        }
    })
    .await;
    (app, jev)
}

fn ac_file() -> Value {
    serde_json::from_str(include_str!("../../../docs/examples/sort-example.json")).unwrap()
}

fn choice(choice: &str, confidence: f64, probabilities: Value) -> Value {
    json!({ "type": "choice", "choice": choice, "confidence": confidence,
            "probabilities": probabilities })
}

fn answers(answers: Value) -> Value {
    json!({ "id": "gen-1", "model": "typesafe/jev-1.13", "answers": answers,
            "usage": { "input_tokens": 1500, "output_tokens": 70, "cost": 0.00015 } })
}

fn entries(item: &Value, kind: &str) -> Vec<Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .cloned()
        .collect()
}

fn sorts(item: &Value) -> Vec<Value> {
    entries(item, "artifact")
        .into_iter()
        .filter(|e| e["data"]["station"] == "sort")
        .collect()
}

/// The filing's sort runs in the background: wait for its artifact.
async fn sorted_once(app: &TestApp, token: &str, key: &str) -> Value {
    for _ in 0..100 {
        let item = app.item(key, token).await;
        if !sorts(&item).is_empty() {
            // Read again: an item read is several queries outside one transaction, so the read
            // that first saw the sort's artifact may have read its labels before the sort committed.
            return app.item(key, token).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{key} was never sorted");
}

async fn run_sort(app: &TestApp, token: &str, key: &str) -> (StatusCode, Value) {
    app.post(&format!("/items/{key}/sort"), token, json!({}))
        .await
}

fn labels(item: &Value) -> Vec<String> {
    item["labels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_sort_sets_what_it_is_sure_of_and_asks_the_rest(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;

    // The file: staff only, every problem named at once.
    let (status, _) = app.get("/orgs/AC/sort", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, none) = app.get("/orgs/AC/sort", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{none}");
    assert_eq!(
        none,
        json!({ "version": null, "file": null, "created_at": null, "created_by": null,
                "key": true, "open_proposals": 0 })
    );
    let (status, bad) = app
        .put(
            "/orgs/AC/sort",
            &p.staff,
            json!({ "model": "", "labels": [{ "name": "type", "instructions": "x",
                    "options": [{ "label": "error", "criteria": "x" }] }] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(
        bad["details"],
        json!(["model is blank", "labels[0]: 1 options; between 2 and 24"])
    );
    let (status, _) = app.put("/orgs/AC/sort", &p.reporter, ac_file()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, saved) = app.put("/orgs/AC/sort", &p.staff, ac_file()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["file"]["labels"][1]["name"], "module");
    assert_eq!(saved["created_by"], "sam@board.example");

    // Filed: sure of the type, unsure of the module. No priority before triage.
    jev.answers(
        200,
        answers(json!({
            "label-type": choice("error", 0.95, json!({ "error": 0.95, "feature": 0.05 })),
            "label-module": choice("mod-billing", 0.62,
                json!({ "mod-billing": 0.6, "mod-payments": 0.3, "none": 0.1 })),
            "complexity": { "type": "score", "score": 2.1, "confidence": 0.8,
                "probabilities": { "0": 0.0, "1": 0.1, "2": 0.7, "3": 0.2 } },
        })),
    );
    file(&app, &p, &p.staff, "Invoice totals are wrong").await;
    let item = sorted_once(&app, &p.staff, "AC-1").await;
    let asked = jev.last();
    assert_eq!(asked["model"], "typesafe/jev-1.13");
    let mut questions: Vec<&String> = asked["questions"].as_object().unwrap().keys().collect();
    questions.sort();
    assert_eq!(questions, ["complexity", "label-module", "label-type"]);
    assert_eq!(asked["questions"]["label-type"]["type"], "choice");
    assert_eq!(asked["questions"]["complexity"]["type"], "score");
    assert_eq!(
        asked["questions"]["complexity"]["criteria"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(asked["state"]["title"], "Invoice totals are wrong");
    assert_eq!(
        jev.asked.lock().unwrap()[0].0.as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );

    assert_eq!(labels(&item), ["error"]);
    assert_eq!(item["priority"], "normal");
    let label_events = entries(&item, "labels");
    assert_eq!(label_events.len(), 1);
    assert_eq!(label_events[0]["actor"]["kind"], "system");
    assert_eq!(
        label_events[0]["data"],
        json!({ "added": ["error"], "removed": [], "by": "sort", "group": "type",
                "confidence": 0.95 })
    );
    // The unsure module: an open decision with the two likeliest labels.
    let decisions = item["decisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 1, "{decisions:?}");
    let d = &decisions[0];
    assert_eq!(
        (
            &d["key"],
            &d["station"],
            &d["status"],
            &d["blocking"],
            &d["other"]
        ),
        (
            &json!("module"),
            &json!("sort"),
            &json!("open"),
            &json!(false),
            &json!(true)
        )
    );
    assert_eq!(
        d["options"],
        json!([
            { "label": "mod-billing", "effect": "60% likely", "recommended": true },
            { "label": "mod-payments", "effect": "30% likely", "recommended": false },
        ])
    );
    // The complexity set the reasoning stations.
    let plan = item["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["station"] == "plan")
        .unwrap()
        .clone();
    assert_eq!(
        (&plan["model"], &plan["effort"], &plan["chosen_by"]),
        (&json!("opus"), &json!("high"), &json!("sort"))
    );
    // The sort's artifact: the board's, with its answers and what it cost.
    let art = &sorts(&item)[0]["data"];
    assert_eq!(art["verdict"], "pass");
    assert_eq!(art["cost_usd_micros"], 150);
    let (status, artifact) = app
        .get(
            &format!("/artifacts/{}", art["artifact_id"].as_str().unwrap()),
            &p.staff,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{artifact}");
    assert_eq!(artifact["runner"]["kind"], "board");
    assert_eq!(artifact["station"]["kind"], "sort");
    assert_eq!(artifact["station"]["version"], "sort-1");
    assert_eq!(artifact["model"]["name"], "typesafe/jev-1.13");
    assert_eq!(artifact["cost"]["tokens_in"], 1500);
    assert!(
        artifact["body"]
            .as_str()
            .unwrap()
            .contains("| type | error | 0.95 | error 0.95, feature 0.05 |"),
        "{}",
        artifact["body"]
    );
    assert!(!artifact.to_string().contains(KEY));

    // Reporters see none of it.
    let (status, _) = app
        .get(
            &format!("/artifacts/{}", art["artifact_id"].as_str().unwrap()),
            &p.reporter,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Staff answer the module with the second option: it is theirs now.
    let id = d["id"].as_str().unwrap();
    let (status, answered) = app
        .post(
            &format!("/items/AC-1/decisions/{id}/answer"),
            &p.staff,
            json!({ "choice": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(labels(&item), ["error", "mod-payments"]);
    let by_staff = entries(&item, "labels").pop().unwrap();
    assert_eq!(by_staff["actor"]["kind"], "staff");
    assert_eq!(by_staff["data"]["group"], "module");

    // A later sort is sure of another type: it replaces its own label, asks nothing of the
    // module staff chose, and the earlier decision stays answered.
    jev.answers(
        200,
        answers(json!({
            "label-type": choice("feature", 0.97, json!({ "feature": 0.97, "error": 0.03 })),
            "complexity": { "type": "score", "score": 2.0, "confidence": 0.9,
                "probabilities": { "2": 0.9, "3": 0.1 } },
        })),
    );
    let (status, run) = run_sort(&app, &p.staff, "AC-1").await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["artifact"]["verdict"], "pass");
    let questions = jev.last()["questions"].clone();
    assert!(questions.get("label-module").is_none(), "{questions}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(labels(&item), ["feature", "mod-payments"]);
    assert_eq!(
        entries(&item, "labels").pop().unwrap()["data"],
        json!({ "added": ["feature"], "removed": ["error"], "by": "sort", "group": "type",
                "confidence": 0.97 })
    );
    // The same complexity again: no thinking event.
    let sort_thinking: Vec<Value> = entries(&item, "thinking")
        .into_iter()
        .filter(|e| e["data"]["by"] == "sort")
        .collect();
    assert_eq!(sort_thinking.len(), 4, "plan, spec, build and review once");
    assert_eq!(item["decisions"][0]["status"], "answered");

    // A label staff set by hand pins its group too.
    app.post(
        "/items/AC-1/labels",
        &p.staff,
        json!({ "add": ["research"], "remove": ["feature"] }),
    )
    .await;
    run_sort(&app, &p.staff, "AC-1").await;
    let questions = jev.last()["questions"].clone();
    assert!(questions.get("label-type").is_none(), "{questions}");

    // The reporter's view of the item: no sort, no decision, no marks.
    let mine = app.item("AC-1", &p.staff).await;
    assert!(!sorts(&mine).is_empty());
    file(&app, &p, &p.reporter, "Their own").await; // AC-2, sorted in the background
    let theirs = sorted_once(&app, &p.staff, "AC-2").await;
    assert!(!sorts(&theirs).is_empty());
    let as_reporter = app.item("AC-2", &p.reporter).await;
    assert!(sorts(&as_reporter).is_empty(), "{as_reporter}");
    assert!(
        as_reporter["timeline"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["data"]["by"] != "sort" && e["data"]["station"] != "sort"),
        "{as_reporter}"
    );
    assert!(
        as_reporter["stations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["station"] != "sort")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_plan_waits_for_the_sort_and_the_priority_comes_after_triage(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;
    app.put("/orgs/AC/sort", &p.staff, ac_file()).await;
    let sure = |priority: &str| {
        answers(json!({
            "label-type": choice("error", 0.95, json!({ "error": 0.95 })),
            "label-module": choice("mod-billing", 0.9, json!({ "mod-billing": 0.9 })),
            "priority": choice(priority, 0.9, json!({ priority: 0.9 })),
            "complexity": { "type": "score", "score": 3.0, "confidence": 0.9,
                "probabilities": { "3": 0.9, "2": 0.1 } },
        }))
    };
    jev.answers(200, sure("urgent"));
    file(&app, &p, &p.reporter, "Refund posts twice").await;
    let item = sorted_once(&app, &p.staff, "AC-1").await;
    assert!(jev.last()["questions"].get("priority").is_none());
    assert_eq!(item["priority"], "normal");

    // Triage passes: the plan is queued, and waits for the sort.
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    assert!(lease(&app, &p.runner).await.is_none(), "held for its sort");
    jev.answers(200, sure("high"));
    let calls = jev.calls();
    assert_eq!(
        thrum_server::triage::sort::run_pending(&app.state)
            .await
            .unwrap(),
        1
    );
    assert_eq!(jev.calls(), calls + 1);
    assert!(jev.last()["questions"].get("priority").is_some());
    let plan = lease(&app, &p.runner).await.expect("the plan, let go");
    assert_eq!(plan.job.station.kind, StationKind::Plan);
    assert_eq!(
        (
            plan.job.station.model.as_deref(),
            plan.job.station.effort,
            plan.job.station.chosen_by
        ),
        (Some("opus"), Some(Effort::Xhigh), Some(ChosenBy::Sort))
    );
    // A job carries no sort artifact to read.
    let item = app.item("AC-1", &p.staff).await;
    for s in sorts(&item) {
        let id: uuid::Uuid = s["data"]["artifact_id"].as_str().unwrap().parse().unwrap();
        assert!(!plan.job.readable_artifacts.contains(&id));
    }
    assert_eq!(item["priority"], "high");
    let set = entries(&item, "priority").pop().unwrap();
    assert_eq!(set["actor"]["kind"], "system");
    assert_eq!(
        set["data"],
        json!({ "from": "normal", "to": "high", "by": "sort", "confidence": 0.9 })
    );

    // Staff correct it, and staff choose the build's thinking: no sort changes either.
    app.put(
        "/items/AC-1/priority",
        &p.staff,
        json!({ "priority": "low" }),
    )
    .await;
    let (status, thought) = app
        .put(
            "/items/AC-1/thinking",
            &p.staff,
            json!({ "station": "build", "model": "sonnet" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{thought}");
    jev.answers(200, sure("urgent"));
    run_sort(&app, &p.staff, "AC-1").await;
    let asked = jev.last()["questions"].clone();
    assert!(asked.get("priority").is_none(), "{asked}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["priority"], "low");
    let build = item["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["station"] == "build")
        .unwrap()
        .clone();
    assert_eq!(
        (&build["model"], &build["chosen_by"]),
        (&json!("sonnet"), &json!("staff"))
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_sort_holds_nothing(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, false).await;
    let p = org(&app).await;
    app.put("/orgs/AC/sort", &p.staff, ac_file()).await;

    // No key: an error artifact naming the cause; nothing changes, nothing is asked.
    file(&app, &p, &p.staff, "Report is slow").await;
    let item = sorted_once(&app, &p.staff, "AC-1").await;
    let s = &sorts(&item)[0]["data"];
    assert_eq!(s["verdict"], "error");
    assert!(
        s["summary"]
            .as_str()
            .unwrap()
            .contains("the board holds no THRUM_OPENROUTER_KEY"),
        "{s}"
    );
    assert_eq!(jev.calls(), 0);
    assert!(labels(&item).is_empty());
    // The triage runs; the error never holds the item.
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    // The plan waits for its sort, which fails again, and goes with the step's own.
    assert!(lease(&app, &p.runner).await.is_none());
    assert_eq!(
        thrum_server::triage::sort::run_pending(&app.state)
            .await
            .unwrap(),
        1
    );
    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(plan.job.station.chosen_by, Some(ChosenBy::Step));
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(sorts(&item).len(), 2);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_refusal_is_named_and_the_key_never_is(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;
    app.put("/orgs/AC/sort", &p.staff, ac_file()).await;
    jev.answers(502, json!({ "error": "upstream" }));
    file(&app, &p, &p.staff, "Report is slow").await;
    sorted_once(&app, &p.staff, "AC-1").await;
    jev.answers(502, json!({ "error": "upstream", "key": KEY }));
    let id = thrum_server::triage::sort::run(&app.state, item_id(&app, "AC-1").await)
        .await
        .unwrap()
        .unwrap();
    let (status, artifact) = app.get(&format!("/artifacts/{id}"), &p.staff).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(artifact["verdict"], "error");
    assert_eq!(
        artifact["body"],
        "## Error\n\nOpenRouter answered 502 Bad Gateway\n"
    );
    assert!(!artifact.to_string().contains(KEY));
    let item = app.item("AC-1", &p.staff).await;
    assert!(labels(&item).is_empty());
    assert!(!item.to_string().contains(KEY));
}

/// the sort file says how long a sort waits for Jev, and a held station waits that
/// and 10 s more.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_sort_file_says_how_long_a_sort_waits(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;
    let mut f = ac_file();
    f["timeout_seconds"] = json!(1);
    let (status, saved) = app.put("/orgs/AC/sort", &p.staff, f.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["file"]["timeout_seconds"], 1);
    let mut bad = f.clone();
    bad["timeout_seconds"] = json!(61);
    bad["tuner_timeout_seconds"] = json!(9);
    let (status, refused) = app.put("/orgs/AC/sort", &p.staff, bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        refused["details"],
        json!([
            "timeout_seconds 61 is not between 1 and 60",
            "tuner_timeout_seconds 9 is not between 10 and 600"
        ])
    );

    // Jev takes longer than the file allows: an error naming the file's time; nothing changes.
    jev.answers(
        200,
        answers(json!({ "label-type": choice("error", 0.95, json!({ "error": 0.95 })) })),
    );
    jev.takes(Duration::from_millis(1_500));
    file(&app, &p, &p.staff, "Report is slow").await;
    let item = sorted_once(&app, &p.staff, "AC-1").await;
    let s = &sorts(&item)[0]["data"];
    assert_eq!(s["verdict"], "error");
    assert!(
        s["summary"]
            .as_str()
            .unwrap()
            .contains("OpenRouter did not answer within 1 s"),
        "{s}"
    );
    assert!(labels(&item).is_empty());

    // The plan waits for its sort the file's timeout and 10 s more.
    jev.takes(Duration::ZERO);
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let held: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM sort_hold_until - created_at)::float8 FROM jobs \
         WHERE station = 'plan'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert!((10.5..11.5).contains(&held), "held {held} s");
    assert!(lease(&app, &p.runner).await.is_none(), "held for its sort");
}

async fn item_id(app: &TestApp, key: &str) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM items WHERE key = $1")
        .bind(key)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_org_without_a_sort_file_is_never_sorted(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Plain").await;
    let (status, refused) = run_sort(&app, &p.staff, "AC-1").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (status, _) = run_sort(&app, &p.reporter, "AC-1").await;
    assert_ne!(status, StatusCode::OK);
    // Nothing waits: triage, then the plan leases at once.
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let plan = lease(&app, &p.runner).await.expect("the plan, not held");
    assert_eq!(plan.job.station.chosen_by, Some(ChosenBy::Step));
    let item = app.item("AC-1", &p.staff).await;
    assert!(sorts(&item).is_empty());

    // A file removed with null: no longer sorted.
    app.put("/orgs/AC/sort", &p.staff, ac_file()).await;
    let (status, removed) = app.put("/orgs/AC/sort", &p.staff, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{removed}");
    assert_eq!(
        (&removed["version"], &removed["file"]),
        (&json!(2), &Value::Null)
    );
    let (status, _) = run_sort(&app, &p.staff, "AC-1").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

/// The examples of the item `key`: (question, source, truth).
async fn examples_of(app: &TestApp, key: &str) -> Vec<(String, String, Value)> {
    sqlx::query_as(
        "SELECT e.question, e.source, e.truth FROM sort_examples e \
         JOIN items i ON i.id = e.item_id WHERE i.key = $1 ORDER BY e.question",
    )
    .bind(key)
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

/// A label decision nobody answered within the sort file's `settle_after_hours` takes
/// its likeliest option, answered by the board: the label is the board's (a later sort may
/// change it), no example is kept, and staff's count of decisions to answer leaves it out.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_unanswered_label_decision_settles_itself(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;
    let mut file_body = ac_file();
    file_body["settle_after_hours"] = json!(721);
    let (status, bad) = app.put("/orgs/AC/sort", &p.staff, file_body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    assert_eq!(
        bad["details"],
        json!(["settle_after_hours 721 is more than 720 (0 never settles)"])
    );
    file_body["settle_after_hours"] = json!(2);
    // Jev's stand-in may be slow under a loaded test run: wait for it as long as a file may.
    file_body["timeout_seconds"] = json!(60);
    let (status, saved) = app.put("/orgs/AC/sort", &p.staff, file_body).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["file"]["settle_after_hours"], 2);

    let unsure = answers(json!({
        "label-type": choice("error", 0.95, json!({ "error": 0.95, "feature": 0.05 })),
        "label-module": choice("mod-billing", 0.62,
            json!({ "mod-billing": 0.6, "mod-payments": 0.3, "none": 0.1 })),
    }));
    jev.answers(200, unsure.clone());
    file(&app, &p, &p.staff, "Invoice totals are wrong").await;
    sorted_once(&app, &p.staff, "AC-1").await;
    // Read again: the item read that saw the sort may have counted before it was committed.
    let item = app.item("AC-1", &p.staff).await;
    let d = item["decisions"][0].clone();
    assert_eq!(
        (&d["key"], &d["status"]),
        (&json!("module"), &json!("open")),
        "{item}"
    );
    let asked: chrono::DateTime<chrono::Utc> = d["asked_at"].as_str().unwrap().parse().unwrap();
    let settles: chrono::DateTime<chrono::Utc> = d["settles_at"].as_str().unwrap().parse().unwrap();
    assert_eq!(settles - asked, chrono::Duration::hours(2));
    assert_eq!(
        item["decisions_open"], 0,
        "the board settles it: not staff's to answer"
    );
    let (_, listed) = app.get("/orgs/AC/decisions", &p.staff).await;
    assert_eq!(listed[0]["settles_at"], d["settles_at"]);

    // Not due yet: nothing happens.
    assert_eq!(
        thrum_server::board::decisions::settle_due(&app.state)
            .await
            .unwrap(),
        0
    );
    app.sql("UPDATE decisions SET created_at = now() - interval '3 hours' WHERE station = 'sort'")
        .await;
    assert_eq!(
        thrum_server::board::decisions::settle_due(&app.state)
            .await
            .unwrap(),
        1
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(labels(&item), ["error", "mod-billing"]);
    let d = &item["decisions"][0];
    assert_eq!(d["status"], "answered");
    assert_eq!(d["settles_at"], Value::Null);
    assert_eq!(d["answer"]["choice"], 0);
    assert_eq!(d["answer"]["settled"], true);
    assert_eq!(d["answer"]["by"]["name"], Value::Null);
    let answered = entries(&item, "decision_answered");
    assert_eq!(answered.len(), 1);
    assert_eq!(answered[0]["actor"]["kind"], "system");
    assert_eq!(answered[0]["data"]["settled"], true);
    assert_eq!(answered[0]["data"]["answer"], "mod-billing");
    let set = entries(&item, "labels");
    assert_eq!(set.last().unwrap()["actor"]["kind"], "system");
    assert_eq!(
        set.last().unwrap()["data"],
        json!({ "added": ["mod-billing"], "removed": [], "by": "settled", "group": "module" })
    );
    // No example: the sort was unsure, and nobody said otherwise.
    assert_eq!(examples_of(&app, "AC-1").await, []);
    // Staff correcting it later is a correction, as of any label the board set.
    let (status, body) = app
        .post(
            "/items/AC-1/labels",
            &p.staff,
            json!({ "add": ["mod-payments"], "remove": ["mod-billing"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let kept = examples_of(&app, "AC-1").await;
    assert_eq!(
        kept,
        [(
            "label:module".to_owned(),
            "corrected".to_owned(),
            json!("mod-payments")
        )]
    );

    // A settled label stays open to a later sort: it is not pinned.
    jev.answers(200, unsure);
    file(&app, &p, &p.staff, "Refund totals are wrong").await;
    sorted_once(&app, &p.staff, "AC-2").await;
    app.sql("UPDATE decisions SET created_at = now() - interval '3 hours' WHERE status = 'open'")
        .await;
    assert_eq!(
        thrum_server::board::decisions::settle_due(&app.state)
            .await
            .unwrap(),
        1
    );
    jev.answers(
        200,
        answers(json!({
            "label-type": choice("error", 0.95, json!({ "error": 0.95, "feature": 0.05 })),
            "label-module": choice("mod-payments", 0.97, json!({ "mod-payments": 0.97 })),
        })),
    );
    let (status, body) = run_sort(&app, &p.staff, "AC-2").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(labels(&item), ["error", "mod-payments"]);
    assert_eq!(examples_of(&app, "AC-2").await, []);
}

/// `settle_after_hours: 0` never settles.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_sort_file_may_never_settle(pool: PgPool) {
    let (app, jev) = spawn_sorted(pool, true).await;
    let p = org(&app).await;
    let mut file_body = ac_file();
    file_body["settle_after_hours"] = json!(0);
    file_body["timeout_seconds"] = json!(60);
    let (status, saved) = app.put("/orgs/AC/sort", &p.staff, file_body).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    jev.answers(
        200,
        answers(json!({
            "label-module": choice("mod-billing", 0.62,
                json!({ "mod-billing": 0.6, "mod-payments": 0.3 })),
        })),
    );
    file(&app, &p, &p.staff, "Invoice totals are wrong").await;
    sorted_once(&app, &p.staff, "AC-1").await;
    // Read again: the item read that saw the sort may have counted before it was committed.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["decisions"][0]["key"], "module", "{item}");
    assert_eq!(item["decisions"][0]["settles_at"], Value::Null);
    assert_eq!(item["decisions_open"], 1);
    app.sql("UPDATE decisions SET created_at = now() - interval '30 days'")
        .await;
    assert_eq!(
        thrum_server::board::decisions::settle_due(&app.state)
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        app.item("AC-1", &p.staff).await["decisions"][0]["status"],
        "open"
    );
}
