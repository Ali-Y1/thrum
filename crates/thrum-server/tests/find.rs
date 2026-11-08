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
        ("Refund posts tax", "Outbound refund 100% wrong", "bug"), // SB-1
        ("Export tickets", "Add the routing column", "feature"),   // SB-2
        ("Receipt voucher", "Difference not closed on refund", "bug"), // SB-3
        ("Bank report", "Opening balance_missing", "task"),        // SB-4
    ] {
        let (status, item) = app
            .post(
                "/orgs/SB/items",
                &p.staff,
                json!({ "title": title, "body": body, "kind": kind }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
    }
    for (key, priority) in [("SB-1", "urgent"), ("SB-3", "high"), ("SB-4", "low")] {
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
        ("SB-1", json!(["error", "mod-refund"])),
        ("SB-3", json!(["error", "mod-voucher"])),
        ("SB-2", json!(["feature", "mod-export"])),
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
            let (status, body) = app.get(&format!("/orgs/SB/items{query}"), &token).await;
            assert_eq!(status, StatusCode::OK, "{query}: {body}");
            keys(&body)
        }
    };

    // Search: every word, in the key, title or body, any case; `%` and `_` are literal.
    assert_eq!(list("?q=REFUND").await, ["SB-1", "SB-3"]);
    assert_eq!(list("?q=refund%20tax").await, ["SB-1"]);
    assert_eq!(list("?q=sb-2").await, ["SB-2"]);
    assert_eq!(list("?q=100%25").await, ["SB-1"]);
    assert_eq!(list("?q=balance_missing").await, ["SB-4"]);
    assert_eq!(list("?q=ce_n").await, Vec::<String>::new());
    // Several priorities, kinds; labels all held.
    assert_eq!(list("?priority=urgent,high").await, ["SB-1", "SB-3"]);
    assert_eq!(list("?kind=bug,task").await, ["SB-1", "SB-3", "SB-4"]);
    assert_eq!(list("?label=error").await, ["SB-1", "SB-3"]);
    assert_eq!(list("?label=error,mod-voucher").await, ["SB-3"]);
    assert_eq!(list("?label=error&q=voucher&kind=bug").await, ["SB-3"]);
    // Sorts.
    assert_eq!(list("").await, ["SB-1", "SB-3", "SB-2", "SB-4"]);
    assert_eq!(
        list("?sort=priority").await,
        ["SB-1", "SB-3", "SB-2", "SB-4"]
    );
    assert_eq!(list("?sort=newest").await, ["SB-4", "SB-3", "SB-2", "SB-1"]);
    assert_eq!(list("?sort=oldest").await, ["SB-1", "SB-2", "SB-3", "SB-4"]);
    assert_eq!(list("?sort=key").await, ["SB-1", "SB-2", "SB-3", "SB-4"]);
    app.post(
        "/items/SB-2/labels",
        &p.staff,
        json!({ "add": ["touched"] }),
    )
    .await;
    assert_eq!(list("?sort=updated").await[0], "SB-2");

    // Every refused value at once.
    let (status, body) = app
        .get(
            "/orgs/SB/items?priority=hot,low&kind=story&sort=size",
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
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": title, "body": "b", "kind": "bug", "space_id": p.acme }),
        )
        .await;
    }
    app.put(
        "/items/SB-1/priority",
        &p.staff,
        json!({ "priority": "urgent" }),
    )
    .await;

    // Newest first for them: the order never gives a priority away.
    let (_, all) = app.get("/orgs/SB/items", &p.reporter).await;
    assert_eq!(keys(&all), ["SB-2", "SB-1"]);
    let (_, found) = app.get("/orgs/SB/items?q=refund", &p.reporter).await;
    assert_eq!(keys(&found), ["SB-1"]);
    for query in ["?priority=urgent", "?label=money", "?sort=priority"] {
        let (status, _) = app
            .get(&format!("/orgs/SB/items{query}"), &p.reporter)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{query}");
    }
}
