//! Signing in, orgs, members and who sees which items.

mod common;

use common::{file, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn sign_in_me_and_out(pool: PgPool) {
    let app = spawn(pool).await;
    let (status, body) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": "admin@example.com", "password": "nope" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unauthenticated");

    let token = app.login("ADMIN@example.com", "admin-password").await;
    let (status, me) = app.get("/me", &token).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me["user"]["is_admin"], true);

    let (status, _) = app.post("/auth/logout", &token, json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app.get("/me", &token).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = app.get("/me", "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn orgs_need_an_admin_a_good_key_and_a_valid_workflow(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;

    let (status, _) = app
        .post(
            "/orgs",
            &p.staff,
            json!({ "key": "XY", "name": "Not mine" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, body) = app
        .post("/orgs", &app.admin, json!({ "key": "x", "name": "Bad" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, body) = app
        .post("/orgs", &app.admin, json!({ "key": "AC", "name": "Again" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // A workflow where an agent accepts and nobody files is refused, with every reason.
    let mut workflow = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    workflow["intake"]["filed_by"] = json!([]);
    let approve = workflow["moves"]
        .as_array()
        .unwrap()
        .iter()
        .position(|t| t["from"] == "plan" && t["to"] == "spec")
        .unwrap();
    workflow["moves"][approve]["moved_by"] = json!(["agent", "staff"]);
    let (status, body) = app
        .put("/orgs/AC/workflow", &p.staff, workflow.clone())
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let details: Vec<&str> = body["details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
    assert_eq!(
        details,
        [
            "intake: nobody may file an item",
            "plan → spec: an agent never moves an item; people and the forge do"
        ]
    );
    let (status, standard) = app.get("/workflows/standard", &p.reporter).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        standard,
        serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap()
    );
    let (status, _) = app.put("/orgs/AC/workflow", &p.reporter, workflow).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, detail) = app.get("/orgs/AC", &p.reporter).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["role"], "reporter");
    assert_eq!(
        detail["spent_this_month_usd_micros"],
        serde_json::Value::Null
    );
    assert_eq!(detail["workflow"]["schema"], "workflow/v2");
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(detail["spent_this_month_usd_micros"], 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn members_need_the_right_space(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let add = |body| app.post("/orgs/AC/members", &p.staff, body);

    let (status, _) = add(json!({ "email": "x@acme.example", "name": "X", "password": "long-enough-password-123", "role": "reporter" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = add(json!({ "email": "x@acme.example", "name": "X", "password": "long-enough-password-123", "role": "staff", "space_id": p.acme })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = add(json!({ "email": "x@acme.example", "name": "X", "password": "short", "role": "reporter", "space_id": p.acme })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // The old name of the field is refused, naming the new one.
    let (status, refused) = add(json!({ "email": "x@acme.example", "name": "X", "password": "long-enough-password-123", "role": "tester", "client_id": p.acme })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        refused["message"].as_str().unwrap().contains("space_id"),
        "{refused}"
    );
    let (status, m) = add(json!({ "email": "X@acme.example", "name": "X", "password": "long-enough-password-123", "role": "tester", "space_id": p.acme })).await;
    assert_eq!(status, StatusCode::OK, "{m}");
    assert_eq!(m["user"]["email"], "x@acme.example");
    assert_eq!(m["space"]["name"], "Acme");

    let (status, _) = app.get("/orgs/AC/members", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, members) = app.get("/orgs/AC/members", &p.staff).await;
    assert_eq!(members.as_array().unwrap().len(), 5);

    let (_, orgs) = app.get("/orgs", &p.reporter).await;
    assert_eq!(orgs.as_array().unwrap().len(), 1);
    let (status, _) = app.get("/orgs/ZZ", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn filing_and_who_sees_what(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;

    let item = file(&app, &p, &p.reporter, "Totals outside the box").await;
    assert_eq!(item["key"], "AC-1");
    assert_eq!(item["state"], "plan");
    assert_eq!(item["space"]["name"], "Acme");
    assert_eq!(item["reporter"]["name"], "ana@acme.example");
    assert_eq!(item["context"]["page"], "/reports");
    assert_eq!(common::kinds(&item), ["filed", "job_queued"]);
    assert_eq!(item["timeline"][1]["data"]["station"], "triage");
    // A reporter may make no move from plan in the standard workflow.
    assert_eq!(item["moves"], json!([]));

    let other = file(&app, &p, &p.other_reporter, "Globex thing").await;
    assert_eq!(other["key"], "AC-2");

    // Staff file without a space: an internal item.
    let (status, internal) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Internal", "kind": "task" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{internal}");
    assert_eq!(internal["key"], "AC-3");
    assert_eq!(internal["space"], Value::Null);
    assert_eq!(
        internal["project"],
        json!({ "slug": "main", "name": "Sample books" })
    );
    // Or for a space they name.
    let (status, staff_item) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Staff", "kind": "task", "space_id": p.globex }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{staff_item}");
    assert_eq!(staff_item["key"], "AC-4");
    let moves: Vec<&str> = staff_item["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["to"].as_str().unwrap())
        .collect();
    assert_eq!(moves, ["spec", "close", "review", "ship"]);
    // `client_id`, the field's old name, is refused rather than filing an internal item.
    let (status, refused) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Old app", "kind": "task", "client_id": p.globex }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("space_id"),
        "{refused}"
    );

    // Reporters and testers see their own space only; staff see all.
    let (status, _) = app.get("/items/AC-2", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app.get("/items/AC-1", &p.tester).await;
    assert_eq!(status, StatusCode::OK);
    // An internal item reaches no reporter or tester.
    for token in [&p.reporter, &p.tester, &p.other_reporter] {
        let (status, _) = app.get("/items/AC-3", token).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (_, list) = app.get("/orgs/AC/items", &p.reporter).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(list.as_array().unwrap().len(), 4);
    let (_, list) = app
        .get(&format!("/orgs/AC/items?space_id={}", p.globex), &p.staff)
        .await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let (_, list) = app.get("/orgs/AC/items?state=spec", &p.staff).await;
    assert_eq!(list.as_array().unwrap().len(), 0);
    // A reporter cannot widen the filter to another space.
    let (_, list) = app
        .get(
            &format!("/orgs/AC/items?space_id={}", p.globex),
            &p.reporter,
        )
        .await;
    assert_eq!(list.as_array().unwrap().len(), 1);

    let (status, _) = app.get("/items/XX-1", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app.get("/items/garbage", &p.staff).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn moves_follow_the_workflow(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;

    let (status, body) = app
        .post("/items/AC-1/moves", &p.reporter, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "close" }))
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "closing needs a reason: {body}"
    );

    // Staff run the plan by hand, past the chat; the plan starts in the same column.
    let (status, item) = app
        .post("/items/AC-1/rerun", &p.staff, json!({ "station": "plan" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "plan");
    let tail: Vec<String> = common::kinds(&item).into_iter().skip(2).collect();
    assert_eq!(tail, ["sent_back", "job_queued"]);
    assert_eq!(item["timeline"][3]["data"]["station"], "plan");
    assert_eq!(item["timeline"][2]["actor"]["name"], "sam@board.example");
    // The chat's run is moot once staff ran the plan; the plan's is open.
    let open: Vec<&str> = item["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["station"].as_str().unwrap())
        .collect();
    assert_eq!(open, ["plan"]);

    // Approving the plan waits for one that passed.
    let approve = item["moves"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["to"] == "spec")
        .unwrap();
    assert_eq!(approve["requires"], json!(["plan"]));
    assert_eq!(approve["ready"], false);
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(
        body["message"],
        "plan → spec waits for a passed plan artifact"
    );

    // The conversation: anyone on the item writes; blank is refused.
    let (status, message) = app
        .post(
            "/items/AC-1/messages",
            &p.reporter,
            json!({ "body": " Thanks! " }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    assert_eq!(message["from"], "reporter");
    assert_eq!(message["name"], "ana@acme.example");
    assert_eq!(message["body"], "Thanks!");
    let (status, _) = app
        .post("/items/AC-1/messages", &p.reporter, json!({ "body": "  " }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, listed) = app.get("/items/AC-1/messages", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["messages"].as_array().unwrap().len(), 1);
    assert_eq!(listed["assistant"]["status"], "idle");
    let after = message["id"].as_i64().unwrap();
    let (_, listed) = app
        .get(&format!("/items/AC-1/messages?after={after}"), &p.staff)
        .await;
    assert_eq!(listed["messages"], json!([]));
    let (status, _) = app.get("/items/AC-1/messages", &p.other_reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let contract = json!({ "directive": "D", "context": "C", "verification": "V" });
    let (status, _) = app
        .put("/items/AC-1/contract", &p.reporter, contract.clone())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, item) = app
        .put("/items/AC-1/contract", &p.staff, contract.clone())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(item["contract"], contract);
}
