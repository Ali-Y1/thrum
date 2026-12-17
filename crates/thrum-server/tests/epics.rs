//! Epics: an item of kind `epic` groups a project's items under one goal; it runs
//! no stations, its state and progress come from its members, and only staff see an internal
//! one (a space's epic, its reporters read: tests/spaces.rs).

mod common;

use common::{
    Org, PLAN_PASS, TRIAGE_PASS, TestApp, accepted, answer, artifact, file, kinds, lease, org,
    spawn, submit,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_lifecycle::{Outcome, Standing};
use thrum_protocol::{StationKind, Verdict};

const GOAL: &str = "## Goal\nThe API is fit for outside clients.\n\n## Done when\nERP reads it.";

/// File an epic in project `project` (main by default) as staff; its key.
async fn epic_in(app: &TestApp, p: &Org, title: &str, project: Option<&str>) -> String {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": title, "body": GOAL, "kind": "epic", "project": project }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["key"].as_str().unwrap().to_owned()
}

async fn epic(app: &TestApp, p: &Org, title: &str) -> String {
    epic_in(app, p, title, None).await
}

async fn join(app: &TestApp, token: &str, item: &str, epic: &str) -> (StatusCode, Value) {
    app.put(
        &format!("/items/{item}/epic"),
        token,
        json!({ "epic": epic }),
    )
    .await
}

async fn joined(app: &TestApp, p: &Org, item: &str, epic: &str) -> Value {
    let (status, body) = join(app, &p.staff, item, epic).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn details(body: &Value) -> Vec<String> {
    body["details"]
        .as_array()
        .unwrap_or_else(|| panic!("no details: {body}"))
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect()
}

fn keys(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|i| i["key"].as_str().unwrap().to_owned())
        .collect()
}

/// The data of `item`'s timeline entries of `kind`, in order.
fn entries(item: &Value, kind: &str) -> Vec<Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .map(|e| e["data"].clone())
        .collect()
}

/// File a task in project main as staff, once the org has more than one project.
async fn file_main(app: &TestApp, p: &Org, title: &str) -> String {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": title, "body": "b", "kind": "task", "project": "main" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["key"].as_str().unwrap().to_owned()
}

async fn add_project(app: &TestApp, p: &Org, slug: &str) {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/projects", p.key),
            &p.staff,
            json!({ "slug": slug, "name": slug }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn close(app: &TestApp, p: &Org, key: &str, reason: &str) -> Value {
    let (status, body) = app
        .post(
            &format!("/items/{key}/moves"),
            &p.staff,
            json!({ "to": "close", "reason": reason }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn filing_an_epic_starts_no_station_and_no_runner_leases_one(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let key = epic(&app, &p, "ERP integration").await;
    assert_eq!(key, "AC-2", "an epic takes the org's next number");

    let e = app.item(&key, &p.staff).await;
    assert_eq!(e["kind"], "epic");
    assert_eq!(e["state"], "open");
    assert_eq!(e["outcome"], Value::Null);
    assert_eq!(e["space"], Value::Null);
    assert_eq!(e["body"], GOAL);
    assert_eq!(e["jobs"], json!([]));
    assert_eq!(e["members"], json!([]));
    assert_eq!(e["column_stations"], json!([]));
    assert_eq!(e["thinking"], json!([]));
    assert_eq!(
        e["progress"],
        json!({ "total": 0, "closed_done": 0, "closed_wont_do": 0,
                "by_state": { "plan": 0, "spec": 0, "build": 0, "review": 0, "test": 0, "ship": 0 },
                "held": 0, "working": 0, "needs_you": 0 })
    );
    assert_eq!(e["needs_you"], false, "an epic waits for nobody itself");
    assert_eq!(
        e["moves"],
        json!([{ "to": "close", "requires": [], "ready": true, "reason": true }])
    );
    assert_eq!(kinds(&e), ["filed"]);
    assert_eq!(e["timeline"][0]["data"], json!({ "state": "open" }));
    let queued: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM jobs j JOIN items i ON i.id = j.item_id WHERE i.key = 'AC-2'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(queued, 0, "filing an epic queues nothing");

    // Nothing runs on it: no claim, no run, no thinking, no contract, no conversation.
    for (path, body) in [
        ("claim", json!({ "station": "plan" })),
        ("rerun", json!({ "station": "plan" })),
        ("messages", json!({ "body": "hello" })),
    ] {
        let (status, refused) = app
            .post(&format!("/items/{key}/{path}"), &p.staff, body)
            .await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{path}: {refused}"
        );
    }
    let (status, _) = app
        .put(
            &format!("/items/{key}/contract"),
            &p.staff,
            json!({ "directive": "d", "context": "c", "verification": "v" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = app
        .post(
            "/items/AC-1/blockers",
            &p.staff,
            json!({ "blocker": key, "until": "merged" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = app
        .post(
            &format!("/items/{key}/moves"),
            &p.staff,
            json!({ "to": "spec" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // A runner never leases an epic's job, even one that got there by hand.
    sqlx::query(
        "UPDATE jobs SET item_id = (SELECT id FROM items WHERE key = 'AC-2') \
         WHERE item_id = (SELECT id FROM items WHERE key = 'AC-1')",
    )
    .execute(&app.state.db)
    .await
    .unwrap();
    assert!(lease(&app, &p.runner).await.is_none());
    assert!(lease(&app, &p.builder).await.is_none());

    // Insights leave it out: one open item, in Plan; one filed this week.
    let (status, insights) = app.get("/orgs/AC/insights", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{insights}");
    let open: i64 = insights["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["items"].as_i64().unwrap())
        .sum();
    assert_eq!(open, 1);
    let filed: i64 = insights["weeks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["filed"].as_i64().unwrap())
        .sum();
    assert_eq!(filed, 1);

    // Staff only: a title, a body, a project and a space.
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.reporter,
            json!({ "title": "Mine", "body": "", "kind": "epic" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Acme's", "body": "", "kind": "epic", "space_id": p.acme,
                    "context": { "page": "/" } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(details(&body), ["an epic takes no context"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn every_broken_membership_rule_is_refused_at_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1 in Build, split into AC-1.1 and AC-1.2.
    accepted(&app, &p).await;
    add_project(&app, &p, "web").await;
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                "/orgs/AC/projects/main/repositories",
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [
                { "title": "API", "repository": "api", "tasks": "- [ ] api" },
                { "title": "Web", "repository": "web", "tasks": "- [ ] web" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let first = epic_in(&app, &p, "ERP integration", Some("main")).await; // AC-2
    let second = epic_in(&app, &p, "Phones", Some("main")).await; // AC-3
    let item = file_main(&app, &p, "Paginate the lists").await; // AC-4
    let (status, web_item) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Web header", "body": "b", "kind": "task", "project": "web" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{web_item}");
    let web_epic = epic_in(&app, &p, "Web polish", Some("web")).await; // AC-6

    // An epic in an epic, aimed at a bug of another project: three rules at once.
    let (status, body) = join(&app, &p.staff, &first, "AC-5").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "AC-2 cannot join AC-5");
    assert_eq!(
        details(&body),
        [
            "AC-5 is not an epic",
            "AC-2 is an epic: an epic does not belong to another",
            "AC-2 is in another project than AC-5: an epic's members are its project's",
        ]
    );
    // A part: its item joins instead.
    let (status, body) = join(&app, &p.staff, "AC-1.1", &first).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["AC-1.1 is a part of AC-1: AC-1 joins the epic instead"]
    );
    // Another project's epic.
    let (status, body) = join(&app, &p.staff, &item, &web_epic).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["AC-4 is in another project than AC-6: an epic's members are its project's"]
    );
    // A second epic: at most one, unless staff give a reason to move it.
    joined(&app, &p, &item, &first).await;
    let again = joined(&app, &p, &item, &first).await;
    assert_eq!(
        entries(&again, "epic_added").len(),
        1,
        "joining again records nothing"
    );
    let (status, body) = join(&app, &p.staff, &item, &second).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["AC-4 already belongs to AC-2: give a reason to move it, or take it out of AC-2 first"]
    );
    // Another org's epic: an admin sees both orgs, and the rule says so; staff of AC alone
    // never learn the other org's item exists.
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
    let (status, body) = join(&app, &app.admin, "AC-1", "XX-1").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(details(&body), ["AC-1 is in another org than XX-1"]);
    let (status, body) = join(&app, &p.staff, "AC-1", "XX-1").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "no item XX-1 in this org");
    assert_eq!(body["details"], json!([]));
    // Reporters and testers do not link.
    let (status, _) = join(&app, &p.reporter, "AC-1", &first).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn moving_between_epics_takes_a_reason_and_one_transaction(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Paginate").await; // AC-1
    let old = epic(&app, &p, "Old").await; // AC-2
    let new = epic(&app, &p, "New").await; // AC-3
    joined(&app, &p, "AC-1", &old).await;
    let (status, moved) = app
        .put(
            "/items/AC-1/epic",
            &p.staff,
            json!({ "epic": new, "reason": "It is the new goal's" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["epic"], json!({ "key": "AC-3", "title": "New" }));
    let member: Vec<String> = kinds(&moved)
        .into_iter()
        .filter(|k| k.starts_with("epic_"))
        .collect();
    assert_eq!(member, ["epic_added", "epic_removed", "epic_added"]);
    assert_eq!(
        entries(&moved, "epic_removed"),
        [json!({ "epic": "AC-2", "member": "AC-1", "reason": "It is the new goal's" })]
    );
    assert_eq!(
        entries(&app.item(&old, &p.staff).await, "epic_removed"),
        [json!({ "epic": "AC-2", "member": "AC-1", "reason": "It is the new goal's" })]
    );
    assert_eq!(
        entries(&app.item(&new, &p.staff).await, "epic_added"),
        [json!({ "epic": "AC-3", "member": "AC-1" })]
    );
    assert_eq!(app.item(&old, &p.staff).await["members"], json!([]));

    // A refused move leaves it where it was: the old epic keeps it.
    close(&app, &p, &old, "Dropped").await;
    let (status, body) = app
        .put(
            "/items/AC-1/epic",
            &p.staff,
            json!({ "epic": old, "reason": "Back" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["AC-2 is closed as won't do: reopen it first"]
    );
    assert_eq!(
        app.item("AC-1", &p.staff).await["epic"]["key"],
        json!("AC-3")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn progress_counts_members_per_state_and_lists_them_in_board_order(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1 accepted, waiting in Spec for approval.
    accepted(&app, &p).await;
    // AC-2 in Plan, its chat queued: working.
    file(&app, &p, &p.reporter, "Working one").await;
    // AC-3 in Plan, its triage needed a person without asking the reporter: held.
    file(&app, &p, &p.reporter, "Held one").await;
    let working = lease(&app, &p.runner).await.unwrap();
    assert_eq!(working.job.item.key.to_string(), "AC-2");
    let held = lease(&app, &p.runner).await.unwrap();
    assert_eq!(held.job.item.key.to_string(), "AC-3");
    let (status, body) = submit(
        &app,
        &held,
        &artifact(&held.job, Verdict::NeedsHuman, "## Handover\nStaff, look."),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // AC-4 closed as won't do; AC-5 shipped (set by hand: shipping takes a release).
    file(&app, &p, &p.staff, "Dropped one").await;
    close(&app, &p, "AC-4", "Duplicate").await;
    file(&app, &p, &p.staff, "Shipped one").await;
    app.sql(
        "UPDATE jobs SET status = 'cancelled' WHERE item_id = (SELECT id FROM items WHERE key = 'AC-5')",
    )
    .await;
    app.sql("UPDATE items SET state = 'close', outcome = 'done' WHERE key = 'AC-5'")
        .await;
    let e = epic(&app, &p, "ERP integration").await; // AC-6
    for k in ["AC-1", "AC-2", "AC-3", "AC-4", "AC-5"] {
        joined(&app, &p, k, &e).await;
    }
    let item = app.item(&e, &p.staff).await;
    assert_eq!(item["state"], "open");
    assert_eq!(
        item["progress"],
        json!({ "total": 5, "closed_done": 1, "closed_wont_do": 1,
                "by_state": { "plan": 2, "spec": 1, "build": 0, "review": 0, "test": 0, "ship": 0 },
                "held": 1, "working": 1, "needs_you": 2 })
    );
    // Board order: by column, then newest first.
    assert_eq!(
        keys(&item["members"]),
        ["AC-3", "AC-2", "AC-1", "AC-5", "AC-4"]
    );
    let held_row = &item["members"][0];
    assert_eq!(held_row["state"], "plan");
    assert_eq!(
        held_row["waiting"],
        json!({ "kind": "held", "station": "triage", "verdict": "needs_human", "on": "staff" })
    );
    assert_eq!(held_row["needs_you"], true);
    assert_eq!(held_row["working"], false);
    assert_eq!(held_row["parts"], 0);
    assert_eq!(held_row["waits"], json!([]));
    let working_row = &item["members"][1];
    assert_eq!(working_row["working"], true);
    assert_eq!(working_row["waiting"], Value::Null);
    assert_eq!(working_row["needs_you"], false);
    assert_eq!(working_row["jobs"][0]["station"], "triage");
    assert_eq!(working_row["jobs"][0]["status"], "leased");
    assert_eq!(
        item["members"][2]["waiting"],
        json!({ "kind": "approval", "station": "spec", "on": "staff" })
    );
    assert_eq!(item["members"][2]["needs_you"], true);
    assert_eq!(item["members"][3]["outcome"], "done");
    assert_eq!(item["members"][4]["outcome"], "wont_do");
    // The member's own card names its epic; the list shows the epic's progress.
    assert_eq!(
        app.item("AC-1", &p.staff).await["epic"],
        json!({ "key": "AC-6", "title": "ERP integration" })
    );
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    let card = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "AC-6")
        .unwrap();
    assert_eq!(card["progress"]["total"], 5);
    assert_eq!(card["epic"], Value::Null);
    let plain = list
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["key"] == "AC-1")
        .unwrap();
    assert_eq!(plain["progress"], Value::Null);

    // Every member closed: done, derived. Staff may still close it as won't do.
    for k in ["AC-1", "AC-2", "AC-3"] {
        close(&app, &p, k, "Out of scope").await;
    }
    let item = app.item(&e, &p.staff).await;
    assert_eq!(item["state"], "done");
    assert_eq!(item["progress"]["closed_wont_do"], 4);
    assert_eq!(
        item["moves"],
        json!([{ "to": "close", "requires": [], "ready": true, "reason": true }])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epic_closes_as_wont_do_by_hand_and_reopens_by_hand_or_by_itself(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "First").await; // AC-1
    let e = epic(&app, &p, "ERP integration").await; // AC-2
    joined(&app, &p, "AC-1", &e).await;

    // Closing takes a reason; reopening an open epic is refused; nothing else is a move.
    let (status, body) = app
        .post(
            &format!("/items/{e}/moves"),
            &p.staff,
            json!({ "to": "close" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["closing an epic as won't do needs a reason"]
    );
    let (status, body) = app
        .post(
            &format!("/items/{e}/moves"),
            &p.staff,
            json!({ "to": "open" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["the epic is open: only an epic closed as won't do is reopened"]
    );

    // Won't do, by hand: stored; its members keep their own life cycle.
    let closed = close(&app, &p, &e, "The client dropped it").await;
    assert_eq!(closed["state"], "wont_do");
    assert_eq!(
        entries(&closed, "epic_closed"),
        [json!({ "reason": "The client dropped it" })]
    );
    assert_eq!(
        closed["moves"],
        json!([{ "to": "open", "requires": [], "ready": true, "reason": false }])
    );
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "plan");
    let wont: Option<String> = sqlx::query_scalar("SELECT outcome FROM items WHERE key = 'AC-2'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(wont.as_deref(), Some("wont_do"));
    let (status, body) = app
        .post(
            &format!("/items/{e}/moves"),
            &p.staff,
            json!({ "to": "close", "reason": "again" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(details(&body), ["the epic is closed as won't do already"]);
    // Adding to it is refused: reopen it first.
    file(&app, &p, &p.staff, "Second").await; // AC-3
    let (status, body) = join(&app, &p.staff, "AC-3", &e).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["AC-2 is closed as won't do: reopen it first"]
    );

    // Reopened by hand, with or without a reason.
    let (status, reopened) = app
        .post(
            &format!("/items/{e}/moves"),
            &p.staff,
            json!({ "to": "open", "reason": "Back on" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    assert_eq!(reopened["state"], "open");
    assert_eq!(
        entries(&reopened, "epic_reopened"),
        [json!({ "reason": "Back on" })]
    );

    // Done once its member is closed; adding an open member reopens it by itself.
    close(&app, &p, "AC-1", "Duplicate").await;
    assert_eq!(app.item(&e, &p.staff).await["state"], "done");
    let after = joined(&app, &p, "AC-3", &e).await;
    assert_eq!(after["key"], "AC-3", "the member's detail answers");
    let item = app.item(&e, &p.staff).await;
    assert_eq!(item["state"], "open");
    let last = item["timeline"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["kind"], "epic_reopened");
    assert_eq!(last["data"], json!({ "because": "member_added" }));
    assert_eq!(last["actor"]["kind"], "system");

    // A member that reopens reopens a done epic by itself. Nothing leaves Close in a workflow, so the member is put back by hand and the board told it moved.
    close(&app, &p, "AC-3", "Duplicate").await;
    assert_eq!(app.item(&e, &p.staff).await["state"], "done");
    app.sql("UPDATE items SET state = 'build', outcome = NULL WHERE key = 'AC-3'")
        .await;
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM items WHERE key = 'AC-3'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let mut conn = app.state.db.acquire().await.unwrap();
    thrum_server::board::epics::member_moved(&mut conn, id, Standing::closed(Outcome::WontDo))
        .await
        .unwrap();
    drop(conn);
    let item = app.item(&e, &p.staff).await;
    assert_eq!(item["state"], "open");
    assert_eq!(
        entries(&item, "epic_reopened").last().unwrap(),
        &json!({ "because": "member_reopened" })
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn reporters_and_testers_never_see_an_epic(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await; // AC-1, Acme's
    let e = epic(&app, &p, "ERP integration").await; // AC-2
    joined(&app, &p, "AC-1", &e).await;

    for token in [&p.reporter, &p.tester] {
        let item = app.item("AC-1", token).await;
        assert_eq!(item["epic"], Value::Null);
        assert!(
            !kinds(&item).iter().any(|k| k.starts_with("epic_")),
            "{item}"
        );
        let (status, body) = app.get(&format!("/items/{e}"), token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["error"], "not_found");
        assert_eq!(body["message"], "item AC-2 not found");
        let (status, list) = app.get("/orgs/AC/items", token).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(keys(&list), ["AC-1"]);
        assert_eq!(list[0]["epic"], Value::Null);
        let (status, _) = app.get(&format!("/orgs/AC/items?epic={e}"), token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = app
            .post(
                &format!("/items/{e}/moves"),
                token,
                json!({ "to": "close", "reason": "mine" }),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // Staff see it all.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        item["epic"],
        json!({ "key": "AC-2", "title": "ERP integration" })
    );
    assert!(kinds(&item).contains(&"epic_added".to_owned()));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn membership_is_on_both_timelines_and_follows_project_moves(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    add_project(&app, &p, "web").await;
    file_main(&app, &p, "First").await; // AC-1
    file_main(&app, &p, "Second").await; // AC-2
    let e = epic_in(&app, &p, "ERP integration", Some("main")).await; // AC-3
    let member = joined(&app, &p, "AC-1", &e).await;
    joined(&app, &p, "AC-2", &e).await;
    let added = json!({ "epic": "AC-3", "member": "AC-1" });
    assert_eq!(entries(&member, "epic_added"), std::slice::from_ref(&added));
    let on_epic = app.item(&e, &p.staff).await;
    assert_eq!(
        entries(&on_epic, "epic_added"),
        [added, json!({ "epic": "AC-3", "member": "AC-2" })]
    );
    let entry = on_epic["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["kind"] == "epic_added")
        .unwrap();
    assert_eq!(entry["actor"]["kind"], "staff");
    assert_eq!(entry["actor"]["name"], "sam@board.example");

    // Out of it, with a reason.
    let leave = |key: &'static str, body: Value| {
        let app = &app;
        let staff = p.staff.clone();
        async move {
            app.call(
                Method::DELETE,
                &format!("/items/{key}/epic"),
                &staff,
                Some(body),
            )
            .await
        }
    };
    let (status, body) = leave("AC-1", json!({ "reason": " " })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, left) = leave("AC-1", json!({ "reason": "Not this client's" })).await;
    assert_eq!(status, StatusCode::OK, "{left}");
    assert_eq!(left["epic"], Value::Null);
    let removed = json!({ "epic": "AC-3", "member": "AC-1", "reason": "Not this client's" });
    assert_eq!(
        entries(&left, "epic_removed"),
        std::slice::from_ref(&removed)
    );
    assert_eq!(
        entries(&app.item(&e, &p.staff).await, "epic_removed"),
        [removed]
    );
    let (status, body) = leave("AC-1", json!({ "reason": "again" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "AC-1 belongs to no epic");

    // An epic with members stays in its project; a member that moves leaves it.
    let (status, body) = app
        .call(
            Method::PATCH,
            &format!("/items/{e}"),
            &p.staff,
            Some(json!({ "project": "web" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // Its chat is still queued; an item moves projects once nothing runs on it.
    app.sql(
        "UPDATE jobs SET status = 'cancelled' WHERE item_id = (SELECT id FROM items WHERE key = 'AC-2')",
    )
    .await;
    let (status, moved) = app
        .call(
            Method::PATCH,
            "/items/AC-2",
            &p.staff,
            Some(json!({ "project": "web" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!(moved["epic"], Value::Null);
    let removed = json!({ "epic": "AC-3", "member": "AC-2", "reason": "moved to project web" });
    assert_eq!(
        entries(&moved, "epic_removed"),
        std::slice::from_ref(&removed)
    );
    let on_epic = app.item(&e, &p.staff).await;
    assert_eq!(entries(&on_epic, "epic_removed").last().unwrap(), &removed);
    assert_eq!(on_epic["members"], json!([]));
    // Now empty, it moves.
    let (status, body) = app
        .call(
            Method::PATCH,
            &format!("/items/{e}"),
            &p.staff,
            Some(json!({ "project": "web" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["project"]["slug"], "web");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn items_are_listed_by_epic_or_in_none(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "First").await; // AC-1
    file(&app, &p, &p.staff, "Second").await; // AC-2
    file(&app, &p, &p.staff, "Third").await; // AC-3
    let e = epic(&app, &p, "ERP integration").await; // AC-4
    let other = epic(&app, &p, "Phones").await; // AC-5
    joined(&app, &p, "AC-1", &e).await;
    joined(&app, &p, "AC-3", &e).await;
    joined(&app, &p, "AC-2", &other).await;
    file(&app, &p, &p.staff, "Loose").await; // AC-6

    let (status, list) = app.get(&format!("/orgs/AC/items?epic={e}"), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(keys(&list), ["AC-3", "AC-1"]);
    let (status, list) = app.get("/orgs/AC/items?epic=none", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(keys(&list), ["AC-6"], "no epics, no members");
    let (status, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        keys(&list),
        ["AC-6", "AC-5", "AC-4", "AC-3", "AC-2", "AC-1"]
    );
    let (status, list) = app.get("/orgs/AC/items?state=plan", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        keys(&list),
        ["AC-6", "AC-3", "AC-2", "AC-1"],
        "an epic has no column"
    );
    let (status, body) = app.get("/orgs/AC/items?epic=AC-1", &p.staff).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "AC-1 is not an epic");
    let (status, _) = app.get("/orgs/AC/items?epic=AC-99", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_members_plan_job_carries_the_epic_and_its_siblings(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Sibling").await; // AC-1
    file(&app, &p, &p.staff, "Paginate the lists").await; // AC-2
    let e = epic(&app, &p, "ERP integration").await; // AC-3
    joined(&app, &p, "AC-1", &e).await;
    joined(&app, &p, "AC-2", &e).await;
    // The chats were queued before they joined; the plan is queued after.
    let triage = answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    assert_eq!(triage.job.item.key.to_string(), "AC-1");
    assert_eq!(triage.job.epic, None);
    let triage = answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    assert_eq!(triage.job.item.key.to_string(), "AC-2");
    let plan = lease(&app, &p.runner).await.unwrap();
    assert_eq!(plan.job.item.key.to_string(), "AC-1");
    let value = serde_json::to_value(&plan.job).unwrap();
    assert_eq!(value["schema"], "job/v3");
    assert_eq!(
        value["epic"],
        json!({ "key": "AC-3", "title": "ERP integration", "goal": GOAL,
                "members": [{ "key": "AC-2", "title": "Paginate the lists", "state": "plan" }] })
    );
    let (status, body) = submit(&app, &plan, &artifact(&plan.job, Verdict::Pass, PLAN_PASS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_parts_job_carries_its_items_epic(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await; // AC-1, waiting for its spec's approval
    let e = epic(&app, &p, "ERP integration").await; // AC-2
    // Acme's, like AC-1: a job of a space's item lists only that space's members.
    file(&app, &p, &p.reporter, "Sibling").await; // AC-3
    joined(&app, &p, "AC-1", &e).await;
    joined(&app, &p, "AC-3", &e).await;
    // The sibling's chat is taken, so the builds are all that wait.
    let chat = lease(&app, &p.runner).await.unwrap();
    assert_eq!(chat.job.item.key.to_string(), "AC-3");
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                "/orgs/AC/projects/main/repositories",
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/items/AC-1/parts",
            &p.staff,
            json!({ "parts": [
                { "title": "API", "repository": "api", "tasks": "- [ ] api" },
                { "title": "Web", "repository": "web", "tasks": "- [ ] web" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, r) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let build = lease(&app, r["token"].as_str().unwrap()).await.unwrap();
    assert_eq!(build.job.item.key.to_string(), "AC-1.1");
    let value = serde_json::to_value(&build.job).unwrap();
    assert_eq!(
        value["epic"],
        json!({ "key": "AC-2", "title": "ERP integration", "goal": GOAL,
                "members": [{ "key": "AC-3", "title": "Sibling", "state": "plan" }] })
    );
}
