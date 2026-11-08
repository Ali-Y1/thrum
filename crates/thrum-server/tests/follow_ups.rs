//! Follow-ups: a problem found once an item shipped is a new bug that points at it.
//! Whoever sees the item and may file reports one while it is in Ship or once it closed as
//! done; the follow-up takes its project, its space and its epic, both conversations and
//! timelines say so, and its jobs carry what the origin shipped as.

mod common;

use common::{Org, TestApp, file, lease, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{LinkKind, Outcome, State};

/// Put `key` where a follow-up may be filed, or not: `ship`, `done` (closed by release
/// v1.5.0, with its release link), `wont_do`, or a column. Its queued stations are dropped.
async fn stand(app: &TestApp, key: &str, at: &str) {
    app.sql(&format!(
        "UPDATE jobs SET status = 'cancelled' WHERE item_id = (SELECT id FROM items WHERE key = '{key}')"
    ))
    .await;
    let set = match at {
        "done" => "state = 'close', outcome = 'done', released_version = 'v1.5.0'".to_owned(),
        "wont_do" => "state = 'close', outcome = 'wont_do'".to_owned(),
        column => format!("state = '{column}'"),
    };
    app.sql(&format!("UPDATE items SET {set} WHERE key = '{key}'"))
        .await;
    if at == "done" {
        app.sql(&format!(
            "INSERT INTO item_links (item_id, kind, url, title) \
             SELECT id, 'release', 'https://github.com/example/app/releases/tag/v1.5.0', 'v1.5.0' \
             FROM items WHERE key = '{key}'"
        ))
        .await;
        app.sql(&format!(
            "INSERT INTO item_links (item_id, kind, url) \
             SELECT id, 'pull_request', 'https://github.com/example/app/pull/41' \
             FROM items WHERE key = '{key}'"
        ))
        .await;
    }
}

async fn follow_up(app: &TestApp, token: &str, origin: &str, body: Value) -> (StatusCode, Value) {
    app.post(&format!("/items/{origin}/follow-ups"), token, body)
        .await
}

fn report() -> Value {
    json!({ "title": "Problem after release: Totals outside the box",
            "body": "The closing total is cut off on my phone." })
}

async fn filed(app: &TestApp, token: &str, origin: &str) -> Value {
    let (status, body) = follow_up(app, token, origin, report()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// The bodies of `key`'s conversation, in order.
async fn said(app: &TestApp, p: &Org, key: &str) -> Vec<String> {
    let (status, body) = app.get(&format!("/items/{key}/messages"), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["body"].as_str().unwrap().to_owned())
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

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reporter_reports_a_problem_with_a_released_item(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await; // SB-1
    stand(&app, "SB-1", "done").await;
    let origin = app.item("SB-1", &p.reporter).await;
    assert_eq!(origin["can_follow_up"], true);
    assert_eq!(origin["follow_ups"], json!([]));
    assert_eq!(origin["follows_up"], Value::Null);

    let item = filed(&app, &p.reporter, "SB-1").await;
    assert_eq!(item["key"], "SB-2");
    assert_eq!(item["kind"], "bug");
    assert_eq!(item["state"], "plan");
    assert_eq!(item["space"]["name"], "Acme");
    assert_eq!(item["project"]["slug"], "main");
    assert_eq!(item["reporter"]["name"], "ana@acme.example");
    assert_eq!(
        item["follows_up"],
        json!({ "key": "SB-1", "title": "Totals outside the box", "state": "close",
                "outcome": "done", "released_version": "v1.5.0" })
    );
    // A follow-up in Plan is not followed up itself.
    assert_eq!(item["can_follow_up"], false);
    let data = json!({ "origin": "SB-1", "follow_up": "SB-2", "released_version": "v1.5.0" });
    assert_eq!(entries(&item, "follow_up"), std::slice::from_ref(&data));

    let origin = app.item("SB-1", &p.reporter).await;
    assert_eq!(
        origin["follow_ups"],
        json!([{ "key": "SB-2", "title": "Problem after release: Totals outside the box",
                 "state": "plan", "outcome": null, "released_version": null }])
    );
    assert_eq!(entries(&origin, "follow_up"), [data]);
    // Both conversations say so, in the reporter's name.
    assert_eq!(
        said(&app, &p, "SB-1").await.last().unwrap(),
        "SB-2 reports a problem with this after release v1.5.0: Problem after release: Totals \
         outside the box"
    );
    assert_eq!(
        said(&app, &p, "SB-2").await,
        ["Follow-up of SB-1: Totals outside the box (released in v1.5.0)"]
    );

    // Intake runs, and its job carries what SB-1 shipped as.
    let triage = lease(&app, &p.runner).await.unwrap();
    assert_eq!(triage.job.item.key.to_string(), "SB-2");
    let origin = triage.job.follows_up.expect("the job follows SB-1 up");
    assert_eq!(origin.key.to_string(), "SB-1");
    assert_eq!(origin.title, "Totals outside the box");
    assert_eq!(origin.state, State::Close);
    assert_eq!(origin.outcome, Some(Outcome::Done));
    assert_eq!(origin.released_version.as_deref(), Some("v1.5.0"));
    let links: Vec<(LinkKind, String)> = origin
        .links
        .iter()
        .map(|l| (l.kind, l.url.to_string()))
        .collect();
    assert_eq!(
        links,
        [
            (
                LinkKind::PullRequest,
                "https://github.com/example/app/pull/41".to_owned()
            ),
            (
                LinkKind::Release,
                "https://github.com/example/app/releases/tag/v1.5.0".to_owned()
            ),
        ]
    );
    assert_eq!(origin.spec_summary, None);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn only_an_item_in_ship_or_closed_as_done_is_followed_up(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for (n, at) in ["ship", "done", "plan", "test", "wont_do"]
        .iter()
        .enumerate()
    {
        file(&app, &p, &p.reporter, &format!("Item {n}")).await;
        stand(&app, &format!("SB-{}", n + 1), at).await;
    }
    // In Ship, before a release: the line says it shipped.
    filed(&app, &p.tester, "SB-1").await; // SB-6
    assert_eq!(
        said(&app, &p, "SB-1").await.last().unwrap(),
        "SB-6 reports a problem with this since it shipped: Problem after release: Totals \
         outside the box"
    );
    assert_eq!(said(&app, &p, "SB-6").await, ["Follow-up of SB-1: Item 0"]);
    filed(&app, &p.staff, "SB-2").await; // SB-7
    for (key, detail) in [
        (
            "SB-3",
            "SB-3 is in plan: a problem is reported this way once an item is in Ship or closed \
             as done; until then, say what is wrong in its conversation",
        ),
        (
            "SB-4",
            "SB-4 is in test: a problem is reported this way once an item is in Ship or closed \
             as done; until then, say what is wrong in its conversation",
        ),
        (
            "SB-5",
            "SB-5 was closed as won't do: nothing of it shipped; file a new item instead",
        ),
    ] {
        assert_eq!(app.item(key, &p.reporter).await["can_follow_up"], false);
        let (status, body) = follow_up(&app, &p.reporter, key, report()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {body}");
        assert_eq!(body["details"], json!([detail]), "{key}");
    }
    // An epic is never an origin.
    let (status, epic) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "Phones", "body": "Goal.", "kind": "epic" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{epic}");
    assert_eq!(epic["can_follow_up"], false);
    let (status, body) = follow_up(&app, &p.staff, epic["key"].as_str().unwrap(), report()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!(["SB-8 is an epic: report the problem on the member it is about"])
    );
    // A title is required, and nothing else is read.
    let (status, _) = follow_up(&app, &p.reporter, "SB-1", json!({ "title": " " })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = follow_up(
        &app,
        &p.reporter,
        "SB-1",
        json!({ "title": "t", "kind": "feature" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // Nothing was filed by the refusals.
    let origin = app.item("SB-1", &p.staff).await;
    assert_eq!(origin["follow_ups"].as_array().unwrap().len(), 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn another_space_never_learns_of_an_item_or_its_follow_ups(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's item").await; // SB-1
    stand(&app, "SB-1", "ship").await;
    let (status, body) = follow_up(&app, &p.other_reporter, "SB-1", report()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = follow_up(&app, &p.other_reporter, "SB-99", report()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Staff's follow-up of an internal item is internal; of Acme's item, Acme's.
    let (status, internal) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "Internal", "body": "b", "kind": "task" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{internal}");
    stand(&app, "SB-2", "done").await;
    let staffs = filed(&app, &p.staff, "SB-2").await; // SB-3
    assert_eq!(staffs["space"], Value::Null);
    let acmes = filed(&app, &p.staff, "SB-1").await; // SB-4
    assert_eq!(acmes["space"]["name"], "Acme");
    // Acme's reporter reads SB-4 and its link to SB-1; never SB-3.
    let (status, _) = app.get("/items/SB-3", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let seen = app.item("SB-4", &p.reporter).await;
    assert_eq!(seen["follows_up"]["key"], "SB-1");

    // Staff move the follow-up to Globex: Acme no longer sees it from SB-1, Globex never sees
    // SB-1 from it, and its jobs no longer carry SB-1.
    let (status, body) = app
        .put(
            "/items/SB-4/space",
            &p.staff,
            json!({ "space_id": p.globex, "reason": "Globex's after all" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let origin = app.item("SB-1", &p.reporter).await;
    assert_eq!(origin["follow_ups"], json!([]));
    assert!(entries(&origin, "follow_up").is_empty(), "{origin}");
    let moved = app.item("SB-4", &p.other_reporter).await;
    assert_eq!(moved["follows_up"], Value::Null);
    assert!(entries(&moved, "follow_up").is_empty(), "{moved}");
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    let (status, body) = app
        .post(
            "/items/SB-4/rerun",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let triage = lease(&app, &p.runner).await.unwrap();
    assert_eq!(triage.job.item.key.to_string(), "SB-4");
    assert_eq!(triage.job.follows_up, None);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_follow_up_takes_its_origins_project_and_joins_its_epic(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, body) = app
        .post(
            "/orgs/SB/projects",
            &p.staff,
            json!({ "slug": "gym", "name": "Gym app" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "Gym bookings", "body": "b", "kind": "task", "project": "gym",
                    "space_id": p.acme }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "Bookings", "body": "Goal.", "kind": "epic", "project": "gym" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .put("/items/SB-1/epic", &p.staff, json!({ "epic": "SB-2" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    stand(&app, "SB-1", "done").await;
    assert_eq!(app.item("SB-2", &p.staff).await["state"], "done");

    // The reporter names no project: the follow-up is gym's, and the done epic reopens.
    let item = filed(&app, &p.reporter, "SB-1").await; // SB-3
    assert_eq!(item["project"]["slug"], "gym");
    // An internal epic: its key is staff's to read.
    assert_eq!(item["epic"], Value::Null);
    assert_eq!(app.item("SB-3", &p.staff).await["epic"]["key"], "SB-2");
    let epic = app.item("SB-2", &p.staff).await;
    assert_eq!(epic["state"], "open");
    assert_eq!(
        entries(&epic, "epic_added").last().unwrap(),
        &json!({ "epic": "SB-2", "member": "SB-3" })
    );
    assert_eq!(
        entries(&epic, "epic_reopened"),
        [json!({ "because": "member_added" })]
    );
    let triage = lease(&app, &p.runner).await.unwrap();
    assert_eq!(triage.job.item.key.to_string(), "SB-3");
    assert_eq!(
        triage.job.epic.map(|e| e.key.to_string()).as_deref(),
        Some("SB-2")
    );

    // An epic closed as won't do is not joined.
    let (status, body) = app
        .post(
            "/items/SB-2/moves",
            &p.staff,
            json!({ "to": "close", "reason": "Dropped" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    filed(&app, &p.reporter, "SB-1").await; // SB-4
    let item = app.item("SB-4", &p.staff).await;
    assert_eq!(item["epic"], Value::Null);
    assert_eq!(item["project"]["slug"], "gym");
}
