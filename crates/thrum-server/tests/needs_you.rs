//! "Needs you" depends on who is looking: an item says who it waits on
//! (`waiting.on`) and whether that is the reader (`needs_you`); an epic counts the members that
//! wait for the reader among those the reader sees.

mod common;

use common::{Org, TestApp, accepted, artifact, file, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::Verdict;

/// The chat's next run on `key` ends needing a person: with questions it waits for the
/// reporter, without them a station holds it for staff.
async fn triage_needs_human(app: &TestApp, p: &Org, key: &str, questions: bool) {
    let leased = lease(app, &p.runner).await.expect("a triage job");
    assert_eq!(leased.job.item.key.to_string(), key);
    let body = if questions {
        "## Questions\n1. Which statement?"
    } else {
        "## Handover\nStaff, look."
    };
    let (status, answered) = submit(
        app,
        &leased,
        &artifact(&leased.job, Verdict::NeedsHuman, body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
}

/// `(waiting.on, needs_you)` of `key` for each reader, in the order given.
async fn seen_by(app: &TestApp, key: &str, readers: &[&str]) -> Vec<(Value, Value)> {
    let mut out = Vec::new();
    for token in readers {
        let item = app.item(key, token).await;
        out.push((item["waiting"]["on"].clone(), item["needs_you"].clone()));
    }
    out
}

fn yes(on: &str) -> (Value, Value) {
    (json!(on), json!(true))
}

fn no(on: &str) -> (Value, Value) {
    (json!(on), json!(false))
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_reporters_answer_needs_the_reporter_not_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    triage_needs_human(&app, &p, "AC-1", true).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "reporter", "on": "reporter" })
    );
    // Staff did not file it, and a tester only answers what they filed.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.reporter, &p.tester, &p.staff]).await,
        [yes("reporter"), no("reporter"), no("reporter")]
    );
    // Another space never learns of it.
    let (status, _) = app.get("/items/AC-1", &p.other_reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_tester_who_filed_the_item_is_its_reporter(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.tester, "Tom found it").await;
    triage_needs_human(&app, &p, "AC-1", true).await;
    // The space's reporter may answer too; staff did not file it.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.tester, &p.reporter, &p.staff]).await,
        [yes("reporter"), yes("reporter"), no("reporter")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_held_station_needs_staff_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    triage_needs_human(&app, &p, "AC-1", false).await;
    assert_eq!(
        app.item("AC-1", &p.reporter).await["waiting"],
        json!({ "kind": "held", "station": "triage", "verdict": "needs_human", "on": "staff" })
    );
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.staff, &p.reporter, &p.tester]).await,
        [yes("staff"), no("staff"), no("staff")]
    );
    // The list says the same as the item, per reader.
    for (token, needs) in [(&p.staff, true), (&p.reporter, false)] {
        let (status, list) = app.get("/orgs/AC/items", token).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list[0]["key"], "AC-1");
        assert_eq!(list[0]["needs_you"], needs);
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_approval_needs_staff_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1 waits in Spec for its approval.
    accepted(&app, &p).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "approval", "station": "spec", "on": "staff" })
    );
    // Its reporter filed it, but an approval is staff's.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.staff, &p.reporter, &p.tester]).await,
        [yes("staff"), no("staff"), no("staff")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_test_needs_a_tester_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    // Straight to Test with nothing running: it waits for a tester.
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    app.sql("UPDATE items SET state = 'test' WHERE key = 'AC-1'")
        .await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "tester", "on": "tester" })
    );
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.tester, &p.reporter, &p.staff]).await,
        [yes("tester"), no("tester"), no("tester")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epic_counts_what_waits_for_its_reader_among_what_they_see(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Asks the reporter").await; // AC-1, Acme
    file(&app, &p, &p.reporter, "Held for staff").await; // AC-2, Acme
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Staff's own, held", "body": "b", "kind": "task" }),
        )
        .await; // AC-3, internal
    assert_eq!(status, StatusCode::OK, "{body}");
    triage_needs_human(&app, &p, "AC-1", true).await;
    triage_needs_human(&app, &p, "AC-2", false).await;
    triage_needs_human(&app, &p, "AC-3", false).await;
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Goal", "body": "The goal.", "kind": "epic", "space_id": p.acme }),
        )
        .await; // AC-4, Acme
    assert_eq!(status, StatusCode::OK, "{body}");
    for member in ["AC-1", "AC-2", "AC-3"] {
        let (status, body) = app
            .put(
                &format!("/items/{member}/epic"),
                &p.staff,
                json!({ "epic": "AC-4" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let needs = |epic: &Value| -> Vec<(String, bool)> {
        epic["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["key"].as_str().unwrap().to_owned(),
                    m["needs_you"].as_bool().unwrap(),
                )
            })
            .collect()
    };

    // Staff: the two held members, not the reporter's answer.
    let staff = app.item("AC-4", &p.staff).await;
    assert_eq!(staff["needs_you"], false, "an epic waits for nobody itself");
    assert_eq!(staff["progress"]["needs_you"], 2);
    assert_eq!(
        needs(&staff),
        [
            ("AC-3".to_owned(), true),
            ("AC-2".to_owned(), true),
            ("AC-1".to_owned(), false)
        ]
    );
    assert_eq!(staff["members"][2]["waiting"]["on"], "reporter");

    // The reporter: their answer only; the internal held member is neither listed nor
    // counted.
    let reporter = app.item("AC-4", &p.reporter).await;
    assert_eq!(reporter["progress"]["needs_you"], 1);
    assert_eq!(reporter["progress"]["total"], 2);
    assert_eq!(
        needs(&reporter),
        [("AC-2".to_owned(), false), ("AC-1".to_owned(), true)]
    );
    assert_eq!(reporter["members"][0]["waiting"]["on"], "staff");

    // The tester: nothing is theirs.
    let tester = app.item("AC-4", &p.tester).await;
    assert_eq!(tester["progress"]["needs_you"], 0);
    assert_eq!(
        needs(&tester),
        [("AC-2".to_owned(), false), ("AC-1".to_owned(), false)]
    );
}
