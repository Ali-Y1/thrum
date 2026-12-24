//! Each reader's choice, per epic, whether its members stand in the board's columns or stay
//! grouped on its card: `ItemSummary.in_columns`, set with `PUT /me/epic-board`.

mod common;

use common::{Org, TestApp, file, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

/// File an epic as staff, for `space` (an id) or internal; its key.
async fn epic(app: &TestApp, p: &Org, title: &str, space: Option<&str>) -> String {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": title, "body": "The goal.", "kind": "epic", "space_id": space }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["key"].as_str().unwrap().to_owned()
}

/// `PUT /me/epic-board` with `body` sent as written, so the keys keep their order (a `json!`
/// object sorts them). The status, the raw answer and the answer parsed.
async fn choose(app: &TestApp, token: &str, body: &str) -> (StatusCode, String, Value) {
    let res = app
        .http
        .put(format!("{}/api/v1/me/epic-board", app.url))
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .unwrap();
    let status = res.status();
    let text = res.text().await.unwrap();
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, text, value)
}

fn details(body: &Value) -> Vec<String> {
    body["details"]
        .as_array()
        .unwrap_or_else(|| panic!("no details: {body}"))
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect()
}

/// `in_columns` of `key` in `GET /orgs/AC/items` as `token` reads it.
async fn listed(app: &TestApp, token: &str, key: &str) -> Value {
    let (status, list) = app.get("/orgs/AC/items", token).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let item = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == key)
        .unwrap_or_else(|| panic!("{key} not listed: {list}"));
    assert!(item.get("in_columns").is_some(), "always present: {item}");
    item["in_columns"].clone()
}

async fn stored(app: &TestApp) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM epic_board_views")
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

/// A second staff member of AC; their token.
async fn other_staff(app: &TestApp, p: &Org) -> String {
    let (status, m) = app
        .post(
            &format!("/orgs/{}/members", p.key),
            &app.admin,
            json!({ "email": "zoe@board.example", "name": "Zoe", "password": "long-enough-password-123",
                    "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{m}");
    app.login("zoe@board.example", "long-enough-password-123")
        .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epic_stands_in_the_columns_until_its_reader_groups_it(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Paginate").await; // AC-1
    let e = epic(&app, &p, "ERP integration", None).await; // AC-2
    let zoe = other_staff(&app, &p).await;

    // Nobody chose: in the columns. Not an epic: null, in the list and in the detail.
    assert_eq!(app.item(&e, &p.staff).await["in_columns"], true);
    assert_eq!(listed(&app, &p.staff, &e).await, true);
    assert_eq!(listed(&app, &p.staff, "AC-1").await, Value::Null);
    let task = app.item("AC-1", &p.staff).await;
    assert_eq!(task.get("in_columns"), Some(&Value::Null), "{task}");

    // Grouped by one reader: theirs alone.
    let timeline = app.item(&e, &p.staff).await["timeline"].clone();
    let (status, text, body) =
        choose(&app, &p.staff, r#"{ "in_columns": { "AC-2": false } }"#).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body, json!({ "in_columns": { "AC-2": false } }));
    assert_eq!(app.item(&e, &p.staff).await["in_columns"], false);
    assert_eq!(listed(&app, &p.staff, &e).await, false);
    assert_eq!(app.item(&e, &zoe).await["in_columns"], true);
    assert_eq!(listed(&app, &zoe, &e).await, true);
    assert_eq!(app.item(&e, &app.admin).await["in_columns"], true);

    // Back in the columns: the same row, changed; no timeline entry either way.
    let (status, text, body) =
        choose(&app, &p.staff, r#"{ "in_columns": { "AC-2": true } }"#).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body, json!({ "in_columns": { "AC-2": true } }));
    assert_eq!(app.item(&e, &p.staff).await["in_columns"], true);
    assert_eq!(stored(&app).await, 1);
    assert_eq!(app.item(&e, &p.staff).await["timeline"], timeline);

    // A key sent twice keeps its first place and its last value, as a JSON object reads.
    let third = epic(&app, &p, "Reports", None).await; // AC-3
    let (status, text, _) = choose(
        &app,
        &zoe,
        r#"{ "in_columns": { "AC-3": false, "AC-2": false, "AC-3": true } }"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text, r#"{"in_columns":{"AC-3":true,"AC-2":false}}"#);
    assert_eq!(app.item(&third, &zoe).await["in_columns"], true);
    assert_eq!(app.item(&e, &zoe).await["in_columns"], false);
    assert_eq!(app.item(&e, &p.staff).await["in_columns"], true);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn every_key_that_names_no_epic_you_read_is_listed_and_nothing_is_stored(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's").await; // AC-1, Acme
    let internal = epic(&app, &p, "Internal", None).await; // AC-2
    let acme = epic(&app, &p, "Acme's epic", Some(&p.acme)).await; // AC-3
    let (status, body) = app
        .post("/orgs", &app.admin, json!({ "key": "XX", "name": "Other" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/orgs/XX/items",
            &app.admin,
            json!({ "title": "Theirs", "body": "", "kind": "epic" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Staff: a missing item, one that is no epic, another org's epic, a key of no org; the
    // good keys among them change nothing.
    let (status, text, body) = choose(
        &app,
        &p.staff,
        r#"{ "in_columns": { "AC-9": false, "AC-2": false, "AC-1": false, "XX-1": false,
                             "AC-3": false, "junk": false } }"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(
        details(&body),
        [
            "AC-9: no epic you can read",
            "AC-1: no epic you can read",
            "XX-1: no epic you can read",
            "junk: no epic you can read",
        ]
    );
    assert_eq!(stored(&app).await, 0);

    // A reporter: the internal epic is hidden, in the same words; their space's epic passes.
    let (status, text, body) = choose(
        &app,
        &p.reporter,
        &format!(r#"{{ "in_columns": {{ "{acme}": false, "{internal}": false }} }}"#),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(details(&body), ["AC-2: no epic you can read"]);
    // Another space's reporter reads neither.
    let (status, text, body) = choose(
        &app,
        &p.other_reporter,
        r#"{ "in_columns": { "AC-3": false } }"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(details(&body), ["AC-3: no epic you can read"]);
    assert_eq!(stored(&app).await, 0);
    assert_eq!(app.item(&acme, &p.reporter).await["in_columns"], true);
    assert_eq!(app.item(&acme, &p.staff).await["in_columns"], true);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reporter_who_reads_a_space_epic_chooses_for_themself(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's").await; // AC-1, Acme
    let e = epic(&app, &p, "Acme's epic", Some(&p.acme)).await; // AC-2
    let (status, body) = app
        .put("/items/AC-1/epic", &p.staff, json!({ "epic": e }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    assert_eq!(app.item(&e, &p.reporter).await["in_columns"], true);
    let (status, text, body) =
        choose(&app, &p.reporter, r#"{ "in_columns": { "AC-2": false } }"#).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(body, json!({ "in_columns": { "AC-2": false } }));
    assert_eq!(app.item(&e, &p.reporter).await["in_columns"], false);
    assert_eq!(listed(&app, &p.reporter, &e).await, false);
    assert_eq!(listed(&app, &p.reporter, "AC-1").await, Value::Null);
    assert_eq!(app.item(&e, &p.tester).await["in_columns"], true);
    assert_eq!(app.item(&e, &p.staff).await["in_columns"], true);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn none_or_more_than_two_hundred_keys_are_refused(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    epic(&app, &p, "One", None).await; // AC-1

    let (status, text, body) = choose(&app, &p.staff, r#"{ "in_columns": {} }"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(body["message"], "name 1 to 200 epics, not 0");
    assert_eq!(body["details"], json!([]));

    let keys: Vec<String> = (1..=201).map(|n| format!(r#""AC-{n}": false"#)).collect();
    let (status, text, body) = choose(
        &app,
        &p.staff,
        &format!(r#"{{ "in_columns": {{ {} }} }}"#, keys.join(", ")),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(body["message"], "name 1 to 200 epics, not 201");
    assert_eq!(body["details"], json!([]));
    assert_eq!(stored(&app).await, 0);

    // Unknown fields are refused too.
    let (status, text, _) = choose(
        &app,
        &p.staff,
        r#"{ "in_columns": { "AC-1": false }, "epic": "AC-1" }"#,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
    assert_eq!(stored(&app).await, 0);
}

/// Each reader flattens the whole board or not, for themself only; not flat until
/// they choose, and the choice per epic stays as it was.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reader_flattens_the_whole_board_for_themself(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let ac1 = epic(&app, &p, "ERP", None).await;
    let (status, _, _) = choose(
        &app,
        &p.staff,
        &format!(r#"{{"in_columns":{{"{ac1}":false}}}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    for token in [&p.staff, &p.reporter] {
        let (status, view) = app.get("/me/board", token).await;
        assert_eq!((status, view), (StatusCode::OK, json!({ "flat": false })));
    }
    let (status, set) = app
        .call(
            reqwest::Method::PUT,
            "/me/board",
            &p.staff,
            Some(json!({ "flat": true })),
        )
        .await;
    assert_eq!((status, set), (StatusCode::OK, json!({ "flat": true })));
    let (_, view) = app.get("/me/board", &p.staff).await;
    assert_eq!(view, json!({ "flat": true }));
    let (_, view) = app.get("/me/board", &p.reporter).await;
    assert_eq!(
        view,
        json!({ "flat": false }),
        "nobody else's board changes"
    );
    assert_eq!(
        listed(&app, &p.staff, &ac1).await,
        json!(false),
        "the epic's choice stays"
    );

    // Any other field, or none, is refused and changes nothing.
    for body in [json!({ "flat": false, "lane": true }), json!({})] {
        let (status, _) = app
            .call(reqwest::Method::PUT, "/me/board", &p.staff, Some(body))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    let (_, view) = app.get("/me/board", &p.staff).await;
    assert_eq!(view, json!({ "flat": true }));
    let (status, set) = app
        .call(
            reqwest::Method::PUT,
            "/me/board",
            &p.staff,
            Some(json!({ "flat": false })),
        )
        .await;
    assert_eq!((status, set), (StatusCode::OK, json!({ "flat": false })));
}
