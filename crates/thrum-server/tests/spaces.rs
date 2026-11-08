//! Epics in a space and moving an item between spaces: a space's reporters and
//! testers read its epic over the members they see; a space epic holds its space's items and
//! internal ones; staff set or clear any item's space, a part following its item.

mod common;

use common::{
    Org, PLAN_PASS, TRIAGE_PASS, TestApp, accepted, answer, file, kinds, lease, org, spawn, submit,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{StationKind, Verdict};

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

async fn join(app: &TestApp, token: &str, item: &str, epic: &str) -> (StatusCode, Value) {
    app.put(
        &format!("/items/{item}/epic"),
        token,
        json!({ "epic": epic }),
    )
    .await
}

async fn joined(app: &TestApp, p: &Org, item: &str, epic: &str) {
    let (status, body) = join(app, &p.staff, item, epic).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn set_space(app: &TestApp, token: &str, item: &str, body: Value) -> (StatusCode, Value) {
    app.put(&format!("/items/{item}/space"), token, body).await
}

async fn spaced(app: &TestApp, p: &Org, item: &str, space: Option<&str>) -> Value {
    let (status, body) = set_space(app, &p.staff, item, json!({ "space_id": space })).await;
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

fn member_keys(item: &Value) -> Vec<String> {
    keys(&item["members"])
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

/// A task filed by staff: internal unless given a space later.
async fn internal(app: &TestApp, p: &Org, title: &str) -> String {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": title, "body": "b", "kind": "task" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["key"].as_str().unwrap().to_owned()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_space_epic_shows_its_reporters_only_their_members_and_their_progress(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's one").await; // SB-1, Acme
    internal(&app, &p, "Staff's one").await; // SB-2, internal
    file(&app, &p, &p.other_reporter, "Globex's one").await; // SB-3, Globex
    let e = epic(&app, &p, "For discussion", Some(&p.acme)).await; // SB-4
    joined(&app, &p, "SB-1", &e).await;
    joined(&app, &p, "SB-2", &e).await;
    // Another space's item is refused (ruling 2).
    let (status, body) = join(&app, &p.staff, "SB-3", &e).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "SB-3 cannot join SB-4");
    assert_eq!(
        details(&body),
        [
            "SB-3 is in another space than SB-4: an epic in a space holds that space's items and \
          internal ones"
        ]
    );

    // Staff see every member and the whole progress.
    let all = app.item(&e, &p.staff).await;
    assert_eq!(all["space"]["name"], "Acme");
    assert_eq!(member_keys(&all), ["SB-2", "SB-1"]);
    assert_eq!(all["progress"]["total"], 2);
    assert_eq!(all["progress"]["by_state"]["plan"], 2);

    for token in [&p.reporter, &p.tester] {
        let seen = app.item(&e, token).await;
        assert_eq!(seen["kind"], "epic");
        assert_eq!(seen["space"]["name"], "Acme");
        assert_eq!(member_keys(&seen), ["SB-1"], "{seen}");
        assert_eq!(
            seen["progress"],
            json!({ "total": 1, "closed_done": 0, "closed_wont_do": 0,
                    "by_state": { "plan": 1, "spec": 0, "build": 0, "review": 0, "test": 0, "ship": 0 },
                    "held": 0, "working": 1, "needs_you": 0 })
        );
        assert_eq!(seen["moves"], json!([]), "read only");
        // Their timeline names only the member they see.
        assert_eq!(
            entries(&seen, "epic_added"),
            [json!({ "epic": "SB-4", "member": "SB-1" })]
        );
        // The epic is in their list, and their member carries it.
        let (status, list) = app.get("/orgs/SB/items", token).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(keys(&list), ["SB-4", "SB-1"]);
        assert_eq!(list[0]["progress"]["total"], 1);
        assert_eq!(
            list[1]["epic"],
            json!({ "key": "SB-4", "title": "For discussion" })
        );
        let member = app.item("SB-1", token).await;
        assert_eq!(
            member["epic"],
            json!({ "key": "SB-4", "title": "For discussion" })
        );
        assert_eq!(
            entries(&member, "epic_added"),
            [json!({ "epic": "SB-4", "member": "SB-1" })]
        );
    }

    // The state is theirs too: their member closed, the epic is done for them and open for
    // staff, whose internal member is still in Plan.
    let (status, body) = app
        .post(
            "/items/SB-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "duplicate" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item(&e, &p.reporter).await["state"], "done");
    assert_eq!(app.item(&e, &p.staff).await["state"], "open");

    // Another space's reporter never sees it.
    let (status, body) = app.get(&format!("/items/{e}"), &p.other_reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, list) = app.get("/orgs/SB/items", &p.other_reporter).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(keys(&list), ["SB-3"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_internal_epic_stays_hidden_and_its_members_carry_no_epic(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's one").await; // SB-1
    let e = epic(&app, &p, "Staff's goal", None).await; // SB-2
    joined(&app, &p, "SB-1", &e).await;
    for token in [&p.reporter, &p.tester] {
        let (status, body) = app.get(&format!("/items/{e}"), token).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(body["message"], "item SB-2 not found");
        let member = app.item("SB-1", token).await;
        assert_eq!(member["epic"], Value::Null);
        assert!(
            !kinds(&member).iter().any(|k| k.starts_with("epic_")),
            "{member}"
        );
        let (status, list) = app.get("/orgs/SB/items", token).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(keys(&list), ["SB-1"]);
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reporter_reads_a_space_epic_and_changes_nothing_on_it(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's one").await; // SB-1
    file(&app, &p, &p.reporter, "Acme's two").await; // SB-2
    let e = epic(&app, &p, "For discussion", Some(&p.acme)).await; // SB-3
    joined(&app, &p, "SB-1", &e).await;
    for token in [&p.reporter, &p.tester] {
        for (to, reason) in [("close", json!("mine")), ("open", Value::Null)] {
            let (status, body) = app
                .post(
                    &format!("/items/{e}/moves"),
                    token,
                    json!({ "to": to, "reason": reason }),
                )
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{to}: {body}");
        }
        let (status, body) = join(&app, token, "SB-2", &e).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = app
            .call(
                Method::DELETE,
                "/items/SB-1/epic",
                token,
                Some(json!({ "reason": "not mine" })),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = app
            .post(
                &format!("/items/{e}/messages"),
                token,
                json!({ "body": "hi" }),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let (status, body) = set_space(&app, token, &e, json!({ "space_id": null })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, _) = app.get(&format!("/orgs/SB/items?epic={e}"), token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // Nothing changed, and the member is still theirs to talk on.
    let after = app.item(&e, &p.staff).await;
    assert_eq!(after["state"], "open");
    assert_eq!(member_keys(&after), ["SB-1"]);
    let (status, body) = app
        .post(
            "/items/SB-1/messages",
            &p.reporter,
            json!({ "body": "Still broken." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_set_and_clear_an_items_space_on_its_timeline(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let key = internal(&app, &p, "Filed internal").await; // SB-1
    let (status, _) = app.get("/items/SB-1", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, item) = set_space(
        &app,
        &p.staff,
        &key,
        json!({ "space_id": p.acme, "reason": "Acme reported it by mail" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["space"]["name"], "Acme");
    assert_eq!(
        entries(&item, "space"),
        [json!({ "from": null, "to": "Acme", "reason": "Acme reported it by mail" })]
    );
    // Acme's reporter sees it now, without the change of space.
    let seen = app.item(&key, &p.reporter).await;
    assert!(!kinds(&seen).contains(&"space".to_owned()), "{seen}");
    // The same space again records nothing.
    let again = spaced(&app, &p, &key, Some(&p.acme)).await;
    assert_eq!(entries(&again, "space").len(), 1);
    // To another space, then internal: the old space loses it.
    let moved = spaced(&app, &p, &key, Some(&p.globex)).await;
    assert_eq!(
        entries(&moved, "space")[1],
        json!({ "from": "Acme", "to": "Globex" })
    );
    let (status, _) = app.get("/items/SB-1", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(app.item(&key, &p.other_reporter).await["key"], "SB-1");
    let back = spaced(&app, &p, &key, None).await;
    assert_eq!(back["space"], Value::Null);
    assert_eq!(
        entries(&back, "space")[2],
        json!({ "from": "Globex", "to": null })
    );

    // Refused: no space_id, an unknown space, the old field.
    let (status, body) = set_space(&app, &p.staff, &key, json!({ "reason": "why" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        "name the space: `space_id`, or null to make the item internal"
    );
    let (status, body) = set_space(
        &app,
        &p.staff,
        &key,
        json!({ "space_id": "00000000-0000-0000-0000-000000000001" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "no such space in this org");
    let (status, _) = set_space(&app, &p.staff, &key, json!({ "client_id": p.acme })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Staff only: a reporter who sees the item is refused, one who does not finds nothing.
    spaced(&app, &p, &key, Some(&p.acme)).await;
    let (status, body) = set_space(&app, &p.reporter, &key, json!({ "space_id": null })).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) =
        set_space(&app, &p.other_reporter, &key, json!({ "space_id": null })).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_part_follows_its_items_space(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await; // SB-1, Acme's, waiting in Spec
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                "/orgs/SB/projects/main/repositories",
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = app
        .post(
            "/items/SB-1/parts",
            &p.staff,
            json!({ "parts": [
                { "title": "API", "repository": "api", "tasks": "- [ ] api" },
                { "title": "Web", "repository": "web", "tasks": "- [ ] web" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item("SB-1.1", &p.staff).await["space"]["name"], "Acme");

    let (status, body) = set_space(&app, &p.staff, "SB-1.1", json!({ "space_id": null })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        ["SB-1.1 is a part of SB-1: a part is in its item's space; set SB-1's"]
    );
    spaced(&app, &p, "SB-1", Some(&p.globex)).await;
    for part in ["SB-1.1", "SB-1.2"] {
        assert_eq!(app.item(part, &p.staff).await["space"]["name"], "Globex");
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epics_space_and_its_members_spaces_keep_to_each_other(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's").await; // SB-1
    file(&app, &p, &p.other_reporter, "Globex's").await; // SB-2
    internal(&app, &p, "Staff's").await; // SB-3
    let e = epic(&app, &p, "Mixed", None).await; // SB-4
    for m in ["SB-1", "SB-2", "SB-3"] {
        joined(&app, &p, m, &e).await;
    }
    // Giving the epic a space names every member of another one.
    let (status, body) = set_space(&app, &p.staff, &e, json!({ "space_id": p.acme })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "SB-4 cannot move to space Acme");
    assert_eq!(
        details(&body),
        [
            "SB-2 is in another space: SB-4 may hold only its own space's items and internal ones; \
          take SB-2 out first"
        ]
    );
    let (status, body) = app
        .call(
            Method::DELETE,
            "/items/SB-2/epic",
            &p.staff,
            Some(json!({ "reason": "Globex's own goal" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let epic_now = spaced(&app, &p, &e, Some(&p.acme)).await;
    assert_eq!(epic_now["space"]["name"], "Acme");
    assert_eq!(
        entries(&epic_now, "space"),
        [json!({ "from": null, "to": "Acme" })]
    );

    // A member moves to the epic's space or to internal, never to another space.
    let (status, body) = set_space(&app, &p.staff, "SB-3", json!({ "space_id": p.globex })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        details(&body),
        [
            "SB-3 belongs to SB-4, an epic in another space: take it out of SB-4 first, or make it \
          internal"
        ]
    );
    spaced(&app, &p, "SB-3", Some(&p.acme)).await;
    spaced(&app, &p, "SB-1", None).await;
    // Making the epic internal is always allowed, whatever its members.
    let back = spaced(&app, &p, &e, None).await;
    assert_eq!(back["space"], Value::Null);
    // An internal epic holds any space's item again.
    joined(&app, &p, "SB-2", &e).await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_space_items_job_carries_only_its_spaces_members(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Acme's").await; // SB-1
    file(&app, &p, &p.staff, "Staff's").await; // SB-2, internal
    let e = epic(&app, &p, "For discussion", None).await; // SB-3
    joined(&app, &p, "SB-1", &e).await;
    joined(&app, &p, "SB-2", &e).await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    // Acme's item does not learn of the internal one.
    let plan = lease(&app, &p.runner).await.unwrap();
    assert_eq!(plan.job.item.key.to_string(), "SB-1");
    let value = serde_json::to_value(&plan.job).unwrap();
    assert_eq!(value["epic"]["key"], "SB-3");
    let carried = plan.job.epic.as_ref().unwrap();
    assert!(carried.members.is_empty(), "{value}");
    let (status, body) = submit(
        &app,
        &plan,
        &common::artifact(&plan.job, Verdict::Pass, PLAN_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The internal item sees every other member.
    let plan = lease(&app, &p.runner).await.unwrap();
    assert_eq!(plan.job.item.key.to_string(), "SB-2");
    let value = serde_json::to_value(&plan.job).unwrap();
    assert_eq!(
        value["epic"]["members"],
        json!([{ "key": "SB-1", "title": "Acme's", "state": "plan" }])
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epic_is_filed_in_a_space_of_its_org_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, body) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "Nowhere", "body": "", "kind": "epic",
                    "space_id": "00000000-0000-0000-0000-000000000001" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "no such space in this org");
    let key = epic(&app, &p, "Acme's goal", Some(&p.acme)).await;
    let e = app.item(&key, &p.staff).await;
    assert_eq!(e["space"]["name"], "Acme");
    assert_eq!(kinds(&e), ["filed"]);
}
