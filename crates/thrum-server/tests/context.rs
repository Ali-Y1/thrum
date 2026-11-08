//! Root context: the org's and each project's, in every job, and the proposals
//! staff accept, edit or reject.

mod common;

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::routing::post;
use common::{TestApp, org, spawn_with};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::Job;

const KEY: &str = "context-test-key";

/// The stand-in proposer: records what it was asked, answers a draft.
#[derive(Clone, Default)]
struct Proposer {
    asked: Arc<Mutex<Vec<Value>>>,
}

async fn chat(State(p): State<Proposer>, Json(body): Json<Value>) -> Json<Value> {
    p.asked.lock().unwrap().push(body);
    let draft = json!({
        "body": "# SB\nAccounting for small shops.\n\n## Rulings\n- Service types have no special items (SB-1).",
        "reasons": [{ "change": "Added the service-type ruling", "reason": "SB-1 closed with it" }],
    });
    Json(json!({
        "choices": [{ "message": { "content": draft.to_string() } }],
        "usage": { "cost": 0.0021 },
    }))
}

async fn spawn_proposing(pool: PgPool) -> (TestApp, Proposer) {
    let proposer = Proposer::default();
    let stand = axum::Router::new()
        .route("/chat", post(chat))
        .with_state(proposer.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, stand).await.unwrap() });
    let app = spawn_with(pool, |c| {
        c.openrouter_chat_api = format!("{base}/chat");
        c.vars
            .insert("THRUM_OPENROUTER_KEY".to_owned(), KEY.to_owned());
    })
    .await;
    (app, proposer)
}

async fn triage_job(app: &TestApp, key: &str) -> Job {
    let payload: Value = sqlx::query_scalar(
        "SELECT j.payload FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.station = 'triage' ORDER BY j.created_at DESC LIMIT 1",
    )
    .bind(key)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    serde_json::from_value(payload).unwrap()
}

async fn file(app: &TestApp, token: &str, title: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            token,
            json!({ "title": title, "body": "", "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_keep_the_context_every_job_carries(pool: PgPool) {
    let (app, _) = spawn_proposing(pool).await;
    let p = org(&app).await;
    let (status, _) = app.get("/orgs/SB/context", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .put("/orgs/SB/context", &p.reporter, json!({ "body": "x" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Before anything is kept, a job carries none.
    let first = file(&app, &p.reporter, "Totals overflow").await;
    assert!(triage_job(&app, &first).await.context.is_none());

    let (status, saved) = app
        .put(
            "/orgs/SB/context",
            &p.staff,
            json!({ "body": "Accounting for small shops." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["version"], 1);
    let (_, view) = app.get("/orgs/SB/context", &p.staff).await;
    let project = view["projects"][0]["slug"].as_str().unwrap().to_owned();
    let (status, _) = app
        .put(
            &format!("/orgs/SB/projects/{project}/context"),
            &p.staff,
            json!({ "body": "Money is u64 micro-dollars." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, refused) = app
        .put(
            "/orgs/SB/context",
            &p.staff,
            json!({ "body": "x".repeat(thrum_protocol::CONTEXT_MAX_CHARS + 1) }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    let second = file(&app, &p.reporter, "Login is slow").await;
    let context = triage_job(&app, &second)
        .await
        .context
        .expect("the context");
    assert_eq!(context.org.as_deref(), Some("Accounting for small shops."));
    assert_eq!(
        context.project.as_deref(),
        Some("Money is u64 micro-dollars.")
    );

    // Cleared, the org's is gone; the project's stays.
    let (_, cleared) = app
        .put("/orgs/SB/context", &p.staff, json!({ "body": null }))
        .await;
    assert_eq!(
        (&cleared["version"], &cleared["body"]),
        (&json!(2), &Value::Null)
    );
    let third = file(&app, &p.reporter, "Print does nothing").await;
    let context = triage_job(&app, &third)
        .await
        .context
        .expect("the project's");
    assert!(context.org.is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_proposal_drafted_from_what_happened_is_staffs_to_accept(pool: PgPool) {
    let (app, proposer) = spawn_proposing(pool).await;
    let p = org(&app).await;
    app.put(
        "/orgs/SB/context",
        &p.staff,
        json!({ "body": "Accounting for small shops." }),
    )
    .await;
    // Nothing happened since: no draft, and the event says why.
    let due = thrum_server::board::context::due(&mut app.state.db.acquire().await.unwrap())
        .await
        .unwrap();
    assert!(due.is_empty());
    assert!(
        thrum_server::board::context::run(
            &app.state,
            org_id(&app).await,
            thrum_server::vault::By::Board
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(proposer.asked.lock().unwrap().is_empty());

    // Five items close: the org is due, and staff draft one now.
    for n in 0..5 {
        file(&app, &p.staff, &format!("Closed {n}")).await;
    }
    app.sql("UPDATE items SET state = 'close', outcome = 'done', updated_at = now() + interval '1 second'")
        .await;
    let due = thrum_server::board::context::due(&mut app.state.db.acquire().await.unwrap())
        .await
        .unwrap();
    assert!(due.is_empty(), "a run in the last day holds it: {due:?}");
    app.sql("DELETE FROM org_events WHERE kind = 'context_proposed'")
        .await;
    let due = thrum_server::board::context::due(&mut app.state.db.acquire().await.unwrap())
        .await
        .unwrap();
    assert_eq!(due, [org_id(&app).await]);
    let (status, _) = app
        .post("/orgs/SB/context/propose", &p.reporter, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .post("/orgs/SB/context/propose", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let proposals = loop {
        let (_, list) = app.get("/orgs/SB/context/proposals", &p.staff).await;
        if list.as_array().is_some_and(|l| !l.is_empty()) {
            break list;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let asked = proposer.asked.lock().unwrap()[0].clone();
    let material: Value =
        serde_json::from_str(asked["messages"][1]["content"].as_str().unwrap()).unwrap();
    assert_eq!(material["current"], "Accounting for small shops.");
    assert_eq!(material["closed_items"].as_array().unwrap().len(), 5);
    let proposal = &proposals[0];
    assert_eq!(proposal["status"], "proposed");
    assert_eq!(proposal["base_version"], 1);
    assert_eq!(proposal["cost_usd_micros"], 2100);
    assert!(proposal["body"].as_str().unwrap().contains("Service types"));
    let (_, view) = app.get("/orgs/SB/context", &p.staff).await;
    assert_eq!(view["open_proposals"], 1);

    // Accepted, edited: the edit is the org's next version.
    let id = proposal["id"].as_str().unwrap();
    let (status, decided) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/SB/context/proposals/{id}"),
            &p.staff,
            Some(json!({ "status": "accepted", "body": "Accounting for small shops. Edited." })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(
        (&decided["edited"], &decided["accepted_version"]),
        (&json!(true), &json!(2))
    );
    let (_, view) = app.get("/orgs/SB/context", &p.staff).await;
    assert_eq!(view["org"]["body"], "Accounting for small shops. Edited.");
    assert_eq!(view["open_proposals"], 0);
    // Decided once.
    let (status, _) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/SB/context/proposals/{id}"),
            &p.staff,
            Some(json!({ "status": "rejected" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

async fn org_id(app: &TestApp) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}
