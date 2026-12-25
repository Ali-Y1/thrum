//! Saved views: named filter sets over the one board, shown as tabs above it. A
//! person's own views, and staff's shared ones; `GET/POST /orgs/{key}/views`,
//! `PATCH/DELETE /orgs/{key}/views/{id}`.

mod common;

use common::{TestApp, file, org, spawn};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

fn details(body: &Value) -> Vec<String> {
    body["details"]
        .as_array()
        .unwrap_or_else(|| panic!("no details: {body}"))
        .iter()
        .map(|d| d.as_str().unwrap().to_owned())
        .collect()
}

async fn save(app: &TestApp, token: &str, body: Value) -> Value {
    let (status, view) = app.post("/orgs/AC/views", token, body).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    view
}

/// The names of the views `token` reads, in the order listed.
async fn names(app: &TestApp, token: &str) -> Vec<String> {
    let (status, list) = app.get("/orgs/AC/views", token).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array()
        .unwrap()
        .iter()
        .map(|v| v["name"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_person_keeps_views_of_their_own_and_staff_share_some(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    assert_eq!(names(&app, &p.staff).await, Vec::<String>::new());

    let acme = save(
        &app,
        &p.staff,
        json!({ "name": "  Acme  ", "filter": { "space": p.acme, "needs": "you" } }),
    )
    .await;
    assert_eq!(acme["name"], "Acme", "trimmed");
    assert_eq!(acme["filter"], json!({ "needs": "you", "space": p.acme }));
    assert_eq!(
        (&acme["shared"], &acme["position"]),
        (&json!(false), &json!(0))
    );
    let bugs = save(
        &app,
        &p.staff,
        json!({ "name": "Bugs", "filter": { "kind": "bug", "project": "all", "space": "all" } }),
    )
    .await;
    assert_eq!(bugs["position"], 1, "at the end of the strip");
    save(
        &app,
        &p.staff,
        json!({ "name": "Triage", "filter": { "state": "plan", "view": "list" }, "shared": true }),
    )
    .await;
    save(
        &app,
        &p.reporter,
        json!({ "name": "Mine", "filter": { "needs": "you" } }),
    )
    .await;

    // Shared first, then the reader's own; nobody reads another person's.
    assert_eq!(names(&app, &p.staff).await, ["Triage", "Acme", "Bugs"]);
    assert_eq!(
        names(&app, &p.reporter).await,
        ["Mine"],
        "shared views are staff's"
    );
    assert_eq!(names(&app, &p.tester).await, Vec::<String>::new());

    // One name per strip: the reader's own, and the org's shared ones.
    let (status, _) = app
        .post(
            "/orgs/AC/views",
            &p.staff,
            json!({ "name": "acme", "filter": {} }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    save(
        &app,
        &p.staff,
        json!({ "name": "Acme", "filter": {}, "shared": true }),
    )
    .await;
    save(&app, &p.tester, json!({ "name": "Mine", "filter": {} })).await;

    // Reporters and testers neither share nor choose a space.
    let (status, _) = app
        .post(
            "/orgs/AC/views",
            &p.reporter,
            json!({ "name": "Ours", "filter": {}, "shared": true }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = app
        .post(
            "/orgs/AC/views",
            &p.reporter,
            json!({ "name": "Ours", "filter": { "space": p.acme } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        details(&refused),
        ["filter.space: only staff choose a space"]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_view_is_refused_with_every_problem_at_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let long = "x".repeat(501);
    let (status, refused) = app
        .post(
            "/orgs/AC/views",
            &p.staff,
            json!({ "name": " ", "filter": {
                "colour": "red", "kind": "", "label": long, "project": "gym",
                "space": "not-an-id", "view": "grid", "q": "erp"
            } }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        details(&refused),
        [
            "name: a view needs a name",
            "filter.colour: not a filter of the board",
            "filter.kind: empty; leave the key out instead",
            "filter.label: at most 500 characters",
            "filter.project: gym is no project of this org",
            "filter.space: not-an-id is no space of this org",
            "filter.view: board or list",
        ]
    );
    let (status, _) = app
        .post(
            "/orgs/AC/views",
            &p.staff,
            json!({ "name": "Typo", "filter": {}, "colour": "red" }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "unknown fields too"
    );
    assert_eq!(names(&app, &p.staff).await, Vec::<String>::new());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_view_is_renamed_refiltered_shared_moved_and_removed(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let a = save(&app, &p.staff, json!({ "name": "A", "filter": {} })).await;
    save(&app, &p.staff, json!({ "name": "B", "filter": {} })).await;
    let id = a["id"].as_str().unwrap();
    let path = format!("/orgs/AC/views/{id}");

    let (status, changed) = app
        .call(
            Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "name": "Acme bugs", "filter": { "kind": "bug", "space": p.acme } })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["name"], "Acme bugs");
    assert_eq!(changed["filter"], json!({ "kind": "bug", "space": p.acme }));

    let (_, moved) = app
        .call(
            Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "position": 5 })),
        )
        .await;
    assert_eq!(moved["position"], 5);
    assert_eq!(names(&app, &p.staff).await, ["B", "Acme bugs"]);

    // Shared, it leaves the person's strip for the org's.
    let (_, shared) = app
        .call(
            Method::PATCH,
            &path,
            &p.staff,
            Some(json!({ "shared": true })),
        )
        .await;
    assert_eq!(
        (&shared["shared"], &shared["position"]),
        (&json!(true), &json!(0))
    );
    assert_eq!(names(&app, &p.staff).await, ["Acme bugs", "B"]);

    // Nobody else changes a person's view; a shared one is staff's. Both read as missing.
    let (status, _) = app
        .call(
            Method::PATCH,
            &path,
            &p.reporter,
            Some(json!({ "name": "Mine" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app.call(Method::DELETE, &path, &p.tester, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let mine = save(&app, &p.reporter, json!({ "name": "Mine", "filter": {} })).await;
    let mine_path = format!("/orgs/AC/views/{}", mine["id"].as_str().unwrap());
    let (status, _) = app
        .call(
            Method::PATCH,
            &mine_path,
            &p.staff,
            Some(json!({ "name": "Taken" })),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "staff do not edit a person's own view"
    );
    let (status, _) = app
        .call(
            Method::PATCH,
            &mine_path,
            &p.reporter,
            Some(json!({ "shared": true })),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = app
        .call(
            Method::PATCH,
            &mine_path,
            &p.reporter,
            Some(json!({ "name": "", "position": -1 })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        details(&refused),
        ["name: a view needs a name", "position: 0 or more"]
    );

    let (status, _) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(names(&app, &p.staff).await, ["B"]);
    let (status, _) = app.call(Method::DELETE, &path, &p.staff, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn views_follow_a_renamed_project_and_forget_a_removed_space_or_project(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app
        .post(
            "/orgs/AC/projects",
            &p.staff,
            json!({ "slug": "gym", "name": "Gym" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, space) = app
        .post("/orgs/AC/spaces", &p.staff, json!({ "name": "Initech" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let initech = space["id"].as_str().unwrap();
    save(
        &app,
        &p.staff,
        json!({ "name": "Gym", "filter": { "project": "gym", "space": initech } }),
    )
    .await;

    let (status, _) = app
        .call(
            Method::PATCH,
            "/orgs/AC/projects/gym",
            &p.staff,
            Some(json!({ "slug": "web-app" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let filter = |list: Value| list[0]["filter"].clone();
    let (_, list) = app.get("/orgs/AC/views", &p.staff).await;
    assert_eq!(
        filter(list),
        json!({ "project": "web-app", "space": initech })
    );

    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/orgs/AC/spaces/{initech}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(Method::DELETE, "/orgs/AC/projects/web-app", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, list) = app.get("/orgs/AC/views", &p.staff).await;
    assert_eq!(filter(list), json!({ "project": "all", "space": "all" }));
}

/// The board's space choice includes "Internal": staff list the items in no space with
/// `space_id=internal`, and a view may keep it.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_list_the_internal_items(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let internal = file(&app, &p, &p.staff, "Rust style ratchet").await;
    let acme = file(&app, &p, &p.reporter, "Refund rounding").await;
    let keys = |list: Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|i| i["key"].as_str().unwrap().to_owned())
            .collect()
    };
    let (status, list) = app.get("/orgs/AC/items?space_id=internal", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(keys(list), [internal["key"].as_str().unwrap()]);
    let (_, list) = app
        .get(&format!("/orgs/AC/items?space_id={}", p.acme), &p.staff)
        .await;
    assert_eq!(keys(list), [acme["key"].as_str().unwrap()]);
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(keys(list).len(), 2);

    // A reporter's list is their space's, whatever the query says.
    let (status, list) = app
        .get("/orgs/AC/items?space_id=internal", &p.reporter)
        .await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(keys(list), [acme["key"].as_str().unwrap()]);

    let (status, refused) = app
        .get("/orgs/AC/items?space_id=nowhere&kind=bugs", &p.staff)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        details(&refused),
        [
            "space_id \"nowhere\" is not a space id or internal",
            "kind \"bugs\" is not bug, feature, task or epic",
        ]
    );

    save(
        &app,
        &p.staff,
        json!({ "name": "Internal", "filter": { "space": "internal" } }),
    )
    .await;
}
