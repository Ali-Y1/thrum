//! staff set an item's priority and labels; the board lists urgent first, filters by
//! label and priority, and a runner takes the most urgent job first. Reporters and testers
//! read neither.

mod common;

use common::{TestApp, file, kinds, lease, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

fn keys(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap().to_owned())
        .collect()
}

fn entries(item: &Value, kind: &str) -> Vec<Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .map(|e| e["data"].clone())
        .collect()
}

async fn prioritize(app: &TestApp, token: &str, key: &str, body: Value) -> (StatusCode, Value) {
    app.put(&format!("/items/{key}/priority"), token, body)
        .await
}

async fn label(app: &TestApp, token: &str, key: &str, body: Value) -> (StatusCode, Value) {
    app.post(&format!("/items/{key}/labels"), token, body).await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_set_a_priority_and_the_board_lists_urgent_first(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for title in ["First", "Second", "Third"] {
        file(&app, &p, &p.staff, title).await; // SB-1, SB-2, SB-3
    }
    assert_eq!(app.item("SB-1", &p.staff).await["priority"], "normal");

    let (status, item) = prioritize(
        &app,
        &p.staff,
        "SB-1",
        json!({ "priority": "urgent", "reason": "money posted wrong" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["priority"], "urgent");
    assert_eq!(
        entries(&item, "priority"),
        [json!({ "from": "normal", "to": "urgent", "reason": "money posted wrong" })]
    );
    // The same priority again records nothing.
    let (_, again) = prioritize(&app, &p.staff, "SB-1", json!({ "priority": "urgent" })).await;
    assert_eq!(entries(&again, "priority").len(), 1);
    prioritize(&app, &p.staff, "SB-3", json!({ "priority": "low" })).await;

    // Urgent first, then newest first within a priority.
    let (_, list) = app.get("/orgs/SB/items", &p.staff).await;
    assert_eq!(keys(&list), ["SB-1", "SB-2", "SB-3"]);
    let (_, low) = app.get("/orgs/SB/items?priority=low", &p.staff).await;
    assert_eq!(keys(&low), ["SB-3"]);

    // Refused: an unknown priority, an unknown field, a reporter.
    let (status, _) = prioritize(&app, &p.staff, "SB-2", json!({ "priority": "p1" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = prioritize(
        &app,
        &p.staff,
        "SB-2",
        json!({ "priority": "high", "why": "x" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_takes_the_most_urgent_job_first(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for title in ["Old", "Middle", "New"] {
        file(&app, &p, &p.staff, title).await; // each queues its triage
    }
    prioritize(&app, &p.staff, "SB-3", json!({ "priority": "urgent" })).await;
    prioritize(&app, &p.staff, "SB-1", json!({ "priority": "low" })).await;
    let mut order = Vec::new();
    while let Some(leased) = lease(&app, &p.runner).await {
        order.push(leased.job.item.key.to_string());
    }
    assert_eq!(order, ["SB-3", "SB-2", "SB-1"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_add_and_remove_labels_and_filter_by_one(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Refund tax").await; // SB-1
    file(&app, &p, &p.staff, "Report title").await; // SB-2

    let (status, item) = label(
        &app,
        &p.staff,
        "SB-1",
        json!({ "add": [" Money", "refunds", "money"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["labels"], json!(["money", "refunds"]));
    let (_, item) = label(
        &app,
        &p.staff,
        "SB-1",
        json!({ "add": ["client-blocked"], "remove": ["refunds"] }),
    )
    .await;
    assert_eq!(item["labels"], json!(["client-blocked", "money"]));
    assert_eq!(
        entries(&item, "labels"),
        [
            json!({ "added": ["money", "refunds"], "removed": [] }),
            json!({ "added": ["client-blocked"], "removed": ["refunds"] }),
        ]
    );
    // Nothing changed, nothing recorded.
    let (_, same) = label(&app, &p.staff, "SB-1", json!({ "add": ["money"] })).await;
    assert_eq!(entries(&same, "labels").len(), 2);

    // The board's cards carry them, and filter by one.
    let (_, list) = app.get("/orgs/SB/items", &p.staff).await;
    assert_eq!(list[1]["labels"], json!(["client-blocked", "money"]));
    let (_, money) = app.get("/orgs/SB/items?label=Money", &p.staff).await;
    assert_eq!(keys(&money), ["SB-1"]);

    // Every bad label named at once.
    let (status, body) = label(&app, &p.staff, "SB-2", json!({ "add": ["two words", ""] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!([
            "\"two words\": a label is letters, digits, '-', '_', ':' and '.'",
            "a label is empty",
        ])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_file_with_marks_and_reporters_read_none(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "For Acme", "body": "b", "kind": "bug", "space_id": p.acme,
                    "priority": "high", "labels": ["money"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["priority"], "high");
    assert_eq!(item["labels"], json!(["money"]));

    // Acme's reporter sees the item, not staff's marks or their events.
    let seen = app.item("SB-1", &p.reporter).await;
    assert_eq!(seen["priority"], Value::Null);
    assert_eq!(seen["labels"], json!([]));
    let k = kinds(&seen);
    assert!(
        !k.contains(&"priority".to_owned()) && !k.contains(&"labels".to_owned()),
        "{seen}"
    );
    let (_, list) = app.get("/orgs/SB/items", &p.reporter).await;
    assert_eq!(list[0]["priority"], Value::Null);

    // A reporter neither files with marks nor sets them.
    let (status, _) = app
        .post(
            "/orgs/SB/items",
            &p.reporter,
            json!({ "title": "Mine", "body": "b", "kind": "bug", "priority": "urgent" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = prioritize(&app, &p.reporter, "SB-1", json!({ "priority": "urgent" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = label(&app, &p.reporter, "SB-1", json!({ "add": ["x"] })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
