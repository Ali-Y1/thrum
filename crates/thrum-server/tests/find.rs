//! the board's list searches the key, title and body, filters by several priorities,
//! labels and kinds at once, and sorts five ways. Priority and labels stay staff's.

mod common;

use common::{org, spawn};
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

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_search_filter_and_sort_the_list(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for (title, body, kind) in [
        ("Refund posts tax", "Outbound refund 100% wrong", "bug"), // AC-1
        ("Export tickets", "Add the routing column", "feature"),   // AC-2
        ("Receipt voucher", "Difference not closed on refund", "bug"), // AC-3
        ("Bank report", "Opening balance_missing", "task"),        // AC-4
    ] {
        let (status, item) = app
            .post(
                "/orgs/AC/items",
                &p.staff,
                json!({ "title": title, "body": body, "kind": kind }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
    }
    for (key, priority) in [("AC-1", "urgent"), ("AC-3", "high"), ("AC-4", "low")] {
        let (status, _) = app
            .put(
                &format!("/items/{key}/priority"),
                &p.staff,
                json!({ "priority": priority }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
    }
    for (key, labels) in [
        ("AC-1", json!(["error", "mod-payments"])),
        ("AC-3", json!(["error", "mod-orders"])),
        ("AC-2", json!(["feature", "mod-export"])),
    ] {
        app.post(
            &format!("/items/{key}/labels"),
            &p.staff,
            json!({ "add": labels }),
        )
        .await;
    }
    let list = |query: &'static str| {
        let app = &app;
        let token = p.staff.clone();
        async move {
            let (status, body) = app.get(&format!("/orgs/AC/items{query}"), &token).await;
            assert_eq!(status, StatusCode::OK, "{query}: {body}");
            keys(&body)
        }
    };

    // Search: every word, in the key, title or body, any case; `%` and `_` are literal.
    assert_eq!(list("?q=REFUND").await, ["AC-1", "AC-3"]);
    assert_eq!(list("?q=refund%20tax").await, ["AC-1"]);
    assert_eq!(list("?q=ac-2").await, ["AC-2"]);
    assert_eq!(list("?q=100%25").await, ["AC-1"]);
    assert_eq!(list("?q=balance_missing").await, ["AC-4"]);
    assert_eq!(list("?q=ce_n").await, Vec::<String>::new());
    // Several priorities, kinds; labels all held.
    assert_eq!(list("?priority=urgent,high").await, ["AC-1", "AC-3"]);
    assert_eq!(list("?kind=bug,task").await, ["AC-1", "AC-3", "AC-4"]);
    assert_eq!(list("?label=error").await, ["AC-1", "AC-3"]);
    assert_eq!(list("?label=error,mod-orders").await, ["AC-3"]);
    assert_eq!(list("?label=error&q=voucher&kind=bug").await, ["AC-3"]);
    // Sorts.
    assert_eq!(list("").await, ["AC-1", "AC-3", "AC-2", "AC-4"]);
    assert_eq!(
        list("?sort=priority").await,
        ["AC-1", "AC-3", "AC-2", "AC-4"]
    );
    assert_eq!(list("?sort=newest").await, ["AC-4", "AC-3", "AC-2", "AC-1"]);
    assert_eq!(list("?sort=oldest").await, ["AC-1", "AC-2", "AC-3", "AC-4"]);
    assert_eq!(list("?sort=key").await, ["AC-1", "AC-2", "AC-3", "AC-4"]);
    app.post(
        "/items/AC-2/labels",
        &p.staff,
        json!({ "add": ["touched"] }),
    )
    .await;
    assert_eq!(list("?sort=updated").await[0], "AC-2");

    // Every refused value at once.
    let (status, body) = app
        .get(
            "/orgs/AC/items?priority=hot,low&kind=story&sort=size",
            &p.staff,
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!([
            "priority \"hot\" is not urgent, high, normal or low",
            "kind \"story\" is not bug, feature, task or epic",
            "sort \"size\" is not priority, newest, oldest, updated or key",
        ])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn reporters_search_but_never_by_staffs_marks(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for title in ["Refund tax", "Bank report"] {
        app.post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": title, "body": "b", "kind": "bug", "space_id": p.acme }),
        )
        .await;
    }
    app.put(
        "/items/AC-1/priority",
        &p.staff,
        json!({ "priority": "urgent" }),
    )
    .await;

    // Newest first for them: the order never gives a priority away.
    let (_, all) = app.get("/orgs/AC/items", &p.reporter).await;
    assert_eq!(keys(&all), ["AC-2", "AC-1"]);
    let (_, found) = app.get("/orgs/AC/items?q=refund", &p.reporter).await;
    assert_eq!(keys(&found), ["AC-1"]);
    for query in ["?priority=urgent", "?label=money", "?sort=priority"] {
        let (status, _) = app
            .get(&format!("/orgs/AC/items{query}"), &p.reporter)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{query}");
    }
}
