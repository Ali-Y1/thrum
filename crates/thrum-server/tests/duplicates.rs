//! Duplicates: every report is an item, and triage decides. A triage that rules an
//! item a duplicate of an open original closes it with a link, copies its evidence to the
//! original and keeps its reporter posted; an original closed as done makes it a possible
//! regression instead, one closed as won't do points the reporter at that ruling, and a match
//! outside the item's space is a decision for staff, never shown to the reporter.

mod common;

use common::{
    Leased, Org, PLAN_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, lease, org, spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{ArtifactSchema, StationKind, Verdict};

const ORIGINAL: &str = "Totals outside the box on the statement";
const REPORT: &str = "Statement totals outside the box";
const REASON: &str =
    "## Reason\nThe same problem as the related item; the reporter confirmed it.\n";

/// The bodies of `key`'s conversation as `token` reads it, in order.
async fn said(app: &TestApp, token: &str, key: &str) -> Vec<Value> {
    let (status, body) = app.get(&format!("/items/{key}/messages"), token).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["messages"].as_array().unwrap().clone()
}

fn last_said(messages: &[Value]) -> String {
    messages.last().unwrap()["body"]
        .as_str()
        .unwrap()
        .to_owned()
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

async fn upload(app: &TestApp, token: &str, name: &str) -> Value {
    let (status, file) = app
        .post_raw(
            &format!("/orgs/AC/files?name={name}&media_type=image/png"),
            &[("authorization", format!("Bearer {token}"))],
            b"\x89PNG totals".to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{file}");
    file
}

/// AC-1, `ORIGINAL`, filed by Acme's reporter: triage passes and the plan waits for approval
/// in Plan, open.
async fn open_original(app: &TestApp, p: &Org) {
    file(app, p, &p.reporter, ORIGINAL).await;
    answer(
        app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
}

/// The next report, `REPORT`, by `token`, with a screenshot; its triage job, leased.
/// Give items vectors by hand, as if embedded: `(key, "[x,y,z]")`.
async fn embed(app: &TestApp, vectors: &[(&str, &str)]) {
    for (key, vector) in vectors {
        app.sql(&format!(
            "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
             SELECT id, org_id, 'test', 'x', '{vector}' FROM items WHERE key = '{key}'"
        ))
        .await;
    }
}

async fn report(app: &TestApp, p: &Org, token: &str) -> Leased {
    let shot = upload(app, token, "phone.png").await;
    let (status, item) = app
        .post(
            "/orgs/AC/items",
            token,
            json!({ "title": REPORT, "body": "On my phone the closing total is cut off.",
                    "kind": "bug", "context": { "page": "/reports/statement" },
                    "files": [shot] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let leased = lease(app, &p.runner).await.expect("a triage job");
    assert_eq!(leased.job.station.kind, StationKind::Triage);
    assert_eq!(
        leased.job.item.key.to_string(),
        item["key"].as_str().unwrap()
    );
    leased
}

/// The triage's answer: `verdict` naming `original` as what it duplicates (`artifact/v3`).
async fn rule(
    app: &TestApp,
    leased: &Leased,
    verdict: Verdict,
    body: &str,
    original: &str,
) -> (StatusCode, Value) {
    let mut a = artifact(&leased.job, verdict, body);
    a.schema = ArtifactSchema::V3;
    a.duplicate_of = Some(original.parse().unwrap());
    submit(app, leased, &a).await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_duplicate_of_an_open_item_closes_and_follows_it(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    open_original(&app, &p).await;
    let leased = report(&app, &p, &p.reporter).await;
    let related: Vec<String> = leased
        .job
        .related
        .iter()
        .map(|r| r.key.to_string())
        .collect();
    assert_eq!(related, ["AC-1"]);

    let (status, body) = rule(&app, &leased, Verdict::Fail, REASON, "AC-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // The pair is the golden set's surest mark.
    let marked: Vec<(String, String)> = sqlx::query_as(
        "SELECT verdict, source FROM related_marks m JOIN items i ON i.id = m.item_id \
         JOIN items r ON r.id = m.related_id WHERE i.key = 'AC-2' AND r.key = 'AC-1'",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(marked, [("related".to_owned(), "duplicate".to_owned())]);

    // AC-2 is closed as won't do, a duplicate of AC-1; no close station runs on it.
    let item = app.item("AC-2", &p.reporter).await;
    assert_eq!(item["state"], "close");
    assert_eq!(item["outcome"], "wont_do");
    assert_eq!(
        item["duplicate_of"],
        json!({ "key": "AC-1", "title": ORIGINAL, "state": "plan", "outcome": null,
                "released_version": null })
    );
    let data = json!({ "item": "AC-2", "original": "AC-1", "by": "triage" });
    assert_eq!(entries(&item, "duplicate"), std::slice::from_ref(&data));
    let moved = entries(&item, "moved");
    assert_eq!(moved.last().unwrap()["duplicate_of"], "AC-1");
    assert_eq!(moved.last().unwrap()["outcome"], "wont_do");
    assert!(lease(&app, &p.runner).await.is_none(), "no close station");
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-2").await),
        format!(
            "Closed as a duplicate of AC-1: {ORIGINAL}. It is tracked there, and its updates \
             will be posted here."
        )
    );

    // AC-1 was also reported by Ana, and holds her evidence, in her name.
    let original = app.item("AC-1", &p.reporter).await;
    let also = original["duplicates"].as_array().unwrap();
    assert_eq!(also.len(), 1);
    assert_eq!(also[0]["key"], "AC-2");
    assert_eq!(also[0]["title"], REPORT);
    assert_eq!(also[0]["reporter"], "ana@acme.example");
    assert_eq!(also[0]["space"], "Acme");
    assert_eq!(entries(&original, "duplicate"), [data]);
    let messages = said(&app, &p.reporter, "AC-1").await;
    let note = messages.last().unwrap();
    assert_eq!(note["from"], "reporter");
    assert_eq!(note["name"], "ana@acme.example");
    assert_eq!(
        note["body"],
        format!(
            "Also reported as AC-2: {REPORT}\n\nOn my phone the closing total is cut off.\n\n\
             Context:\n- page: /reports/statement\n\nTriage: triage said fail."
        )
    );
    assert_eq!(note["files"][0]["name"], "phone.png");

    // Its reporter hears where AC-1 goes, in AC-2's conversation.
    app.sql("UPDATE items SET state = 'test' WHERE key = 'AC-1'")
        .await;
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-2").await),
        format!(
            "AC-1 ({ORIGINAL}), which this report duplicates, is fixed and waits for its release."
        )
    );
    app.sql("UPDATE items SET released_version = 'v1.5.0' WHERE key = 'AC-1'")
        .await;
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "close" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-2").await),
        format!("AC-1 ({ORIGINAL}), which this report duplicates, was released in v1.5.0.")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_duplicate_of_an_item_closed_as_done_is_a_possible_regression(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, ORIGINAL).await;
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    app.sql(
        "UPDATE items SET state = 'close', outcome = 'done', released_version = 'v1.5.0' \
         WHERE key = 'AC-1'",
    )
    .await;
    let leased = report(&app, &p, &p.reporter).await;
    assert_eq!(leased.job.related[0].key.to_string(), "AC-1");

    // The station said fail; the board still never closes it.
    let (status, body) = rule(&app, &leased, Verdict::Fail, REASON, "AC-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["duplicate_of"], Value::Null);
    assert_eq!(item["follows_up"]["key"], "AC-1");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "triage", "verdict": "fail", "on": "staff" })
    );
    let data = json!({ "origin": "AC-1", "follow_up": "AC-2", "released_version": "v1.5.0",
                       "possible_regression": true });
    assert_eq!(entries(&item, "follow_up"), std::slice::from_ref(&data));
    let original = app.item("AC-1", &p.reporter).await;
    assert_eq!(original["duplicates"], json!([]));
    assert_eq!(original["follow_ups"][0]["key"], "AC-2");
    assert_eq!(entries(&original, "follow_up"), [data]);
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-1").await),
        format!("AC-2 reports what may be a regression of this after release v1.5.0: {REPORT}")
    );

    // Staff ruling it a duplicate by hand meets the same rule.
    let (status, body) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.staff,
            json!({ "of": "AC-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "plan");
    assert_eq!(body["duplicate_of"], Value::Null);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_duplicate_of_a_wont_do_points_at_the_ruling_or_waits_for_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, ORIGINAL).await;
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    let (status, body) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "The box clips long totals on purpose." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    answer(
        &app,
        &p.runner,
        StationKind::Close,
        Verdict::Pass,
        "## Reason\nThe box clips long totals on purpose.\n",
    )
    .await;
    app.sql(
        "UPDATE artifacts SET payload = jsonb_set(payload, '{summary}', \
         '\"The box clips long totals on purpose.\"') WHERE station = 'close'",
    )
    .await;

    // The reporter accepts the ruling: closed, pointing at it.
    let leased = report(&app, &p, &p.reporter).await;
    let (status, body) = rule(&app, &leased, Verdict::Fail, REASON, "AC-1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.reporter).await;
    assert_eq!(item["state"], "close");
    assert_eq!(item["duplicate_of"]["outcome"], "wont_do");
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-2").await),
        format!(
            "AC-1 ({ORIGINAL}) was ruled on before and will not be done: The box clips long \
             totals on purpose. This report is closed as its duplicate; any change to that \
             ruling will be posted here."
        )
    );

    // Another reporter disagrees: the triage holds it for staff, a suspected duplicate.
    let leased = report(&app, &p, &p.tester).await;
    let (status, body) = rule(
        &app,
        &leased,
        Verdict::NeedsHuman,
        "## Handover\nThe reporter says clipping hides the amount they need.\n",
        "AC-1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-3", &p.staff).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["duplicate_of"], Value::Null);
    assert_eq!(
        entries(&item, "duplicate_suspected"),
        [json!({ "item": "AC-3", "original": "AC-1" })]
    );
    assert_eq!(item["waiting"]["on"], "staff");
    // Staff's alone.
    let seen = app.item("AC-3", &p.tester).await;
    assert!(entries(&seen, "duplicate_suspected").is_empty());

    // Staff rule on it: closed like AC-2.
    let (status, body) = app
        .put(
            "/items/AC-3/duplicate-of",
            &p.staff,
            json!({ "of": "AC-2" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // AC-2 is itself a duplicate: AC-1 stands for it.
    assert_eq!(body["duplicate_of"]["key"], "AC-1");
    assert_eq!(
        entries(&body, "duplicate"),
        [json!({ "item": "AC-3", "original": "AC-1", "by": "staff" })]
    );
    let original = app.item("AC-1", &p.staff).await;
    let keys: Vec<&str> = original["duplicates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["AC-2", "AC-3"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_match_outside_the_space_is_a_decision_for_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1, internal: staff track it.
    file(&app, &p, &p.staff, ORIGINAL).await;
    app.sql("UPDATE jobs SET status = 'cancelled'").await;

    // The station never sees it: it is not the reporter's space's.
    let leased = report(&app, &p, &p.reporter).await;
    assert!(leased.job.related.is_empty(), "{:?}", leased.job.related);
    // The two say the same by meaning: the board's search across spaces finds it.
    embed(&app, &[("AC-1", "[1,0,0.1]"), ("AC-2", "[1,0,0.12]")]).await;
    // Nor may it name it.
    let (status, body) = rule(&app, &leased, Verdict::Fail, REASON, "AC-1").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string()
            .contains("AC-1 is not one of the job's related items"),
        "{body}"
    );

    // Its triage asks for something blocking; the board adds its question about AC-1.
    let mut a = artifact(
        &leased.job,
        Verdict::NeedsHuman,
        "## Handover\nWhich statement layout is current?\n",
    );
    a.schema = ArtifactSchema::V3;
    a.decisions = vec![thrum_protocol::Decision {
        id: "layout".to_owned(),
        question: "Which layout is current?".to_owned(),
        why: None,
        options: vec![thrum_protocol::DecisionOption {
            label: "The 2025 one".to_owned(),
            effect: None,
            recommended: false,
        }],
        other: true,
        answered: None,
    }];
    let (status, body) = submit(&app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    let decisions = item["decisions"].as_array().unwrap();
    let asked: Vec<(&str, bool)> = decisions
        .iter()
        .map(|d| (d["key"].as_str().unwrap(), d["blocking"].as_bool().unwrap()))
        .collect();
    assert_eq!(
        asked,
        [("duplicate-of-ac-1", false), ("layout", true)],
        "{decisions:?}"
    );
    let board = decisions
        .iter()
        .find(|d| d["key"] == "duplicate-of-ac-1")
        .unwrap();
    assert_eq!(
        board["question"],
        format!("AC-2 may duplicate AC-1 (internal): {ORIGINAL}. Is it the same problem?")
    );
    let board_id = board["id"].as_str().unwrap().to_owned();
    let layout_id = decisions.iter().find(|d| d["key"] == "layout").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The reporter sees none of it.
    let seen = app.item("AC-2", &p.reporter).await;
    assert_eq!(seen["decisions"], json!([]));
    assert!(!seen.to_string().contains(ORIGINAL));

    // The station's own blocking decision reruns it, though the board's is still open.
    let (status, body) = app
        .post(
            &format!("/items/AC-2/decisions/{layout_id}/answer"),
            &p.staff,
            json!({ "other": "The 2026 one." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let rerun = lease(&app, &p.runner).await.expect("the triage again");
    assert_eq!(rerun.job.station.kind, StationKind::Triage);
    assert!(
        rerun
            .job
            .feedback
            .as_deref()
            .unwrap()
            .contains("The 2026 one.")
    );
    // A new run drops the board's question; its next answer asks it again.
    let mut again = artifact(&rerun.job, Verdict::Pass, TRIAGE_PASS);
    again.schema = ArtifactSchema::V3;
    let (status, body) = submit(&app, &rerun, &again).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    let open: Vec<&Value> = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["status"] == "open")
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0]["key"], "duplicate-of-ac-1");
    assert_ne!(open[0]["id"], board_id);
    let board_id = open[0]["id"].as_str().unwrap().to_owned();

    // No lesson from the board's question; "Same problem" closes AC-2 as AC-1's duplicate.
    let path = format!("/items/AC-2/decisions/{board_id}/answer");
    let (status, body) = app
        .post(&path, &p.staff, json!({ "choice": 0, "lesson": true }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = app.post(&path, &p.staff, json!({ "choice": 0 })).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-2", &p.reporter).await;
    assert_eq!(item["state"], "close");
    assert_eq!(item["outcome"], "wont_do");
    // The reporter learns it is tracked, never what tracks it.
    assert_eq!(
        item["duplicate_of"],
        json!({ "key": null, "title": null, "state": "plan", "outcome": null,
                "released_version": null })
    );
    assert!(entries(&item, "duplicate").is_empty());
    assert!(!item.to_string().contains(ORIGINAL));
    let messages = said(&app, &p.reporter, "AC-2").await;
    assert_eq!(
        last_said(&messages),
        "Closed as a duplicate of a problem our team already tracks. Its updates will be \
         posted here."
    );
    assert!(!messages.iter().any(|m| m.to_string().contains("AC-1")));
    // Staff see the link and the evidence on AC-1.
    let staff = app.item("AC-2", &p.staff).await;
    assert_eq!(staff["duplicate_of"]["key"], "AC-1");
    assert_eq!(
        entries(&staff, "duplicate"),
        [json!({ "item": "AC-2", "original": "AC-1", "by": "staff" })]
    );
    let original = app.item("AC-1", &p.staff).await;
    assert_eq!(original["duplicates"][0]["space"], "Acme");
    assert!(last_said(&said(&app, &p.staff, "AC-1").await).starts_with("Also reported as AC-2"));

    // AC-1 closing reaches AC-2's reporter without its key.
    let (status, body) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "Not ours to fix." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        last_said(&said(&app, &p.reporter, "AC-2").await),
        "The problem this report duplicates was closed and will not be done."
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_rule_duplicates_across_spaces_without_crossing_evidence(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    open_original(&app, &p).await; // AC-1, Acme's
    file(&app, &p, &p.other_reporter, REPORT).await; // AC-2, Globex's
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .await;

    // Reporters never rule; every broken rule at once.
    let (status, _) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.other_reporter,
            json!({ "of": "AC-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.staff,
            json!({ "of": "AC-2" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!(["AC-2 cannot duplicate itself"]),
        "{body}"
    );
    let (status, body) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.staff,
            json!({ "of": "AC-99" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let before = said(&app, &p.staff, "AC-1").await.len();
    let (status, body) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.staff,
            json!({ "of": "AC-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "close");
    // Acme's conversation holds nothing of Globex's report; staff see the link.
    assert_eq!(said(&app, &p.staff, "AC-1").await.len(), before);
    assert_eq!(
        app.item("AC-1", &p.staff).await["duplicates"][0]["space"],
        "Globex"
    );
    assert_eq!(app.item("AC-1", &p.reporter).await["duplicates"], json!([]));
    assert_eq!(
        app.item("AC-2", &p.other_reporter).await["duplicate_of"]["key"],
        Value::Null
    );
    // A closed item is ruled on no more.
    let (status, body) = app
        .put(
            "/items/AC-2/duplicate-of",
            &p.staff,
            json!({ "of": "AC-1" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"], json!(["AC-2 is closed already"]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_unlike_item_outside_the_space_is_no_question(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, ORIGINAL).await;
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    let leased = report(&app, &p, &p.reporter).await;
    // Below the floor of 0.85: staff are not asked.
    embed(&app, &[("AC-1", "[1,0,0]"), ("AC-2", "[1,1,0]")]).await;
    let mut a = artifact(&leased.job, Verdict::Pass, TRIAGE_PASS);
    a.schema = ArtifactSchema::V3;
    let (status, body) = submit(&app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["decisions"], json!([]), "{item}");
}
