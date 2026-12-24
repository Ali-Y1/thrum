//! Decisions: a station asks staff to choose; answering moves the item on.

mod common;

use common::{
    Leased, Org, PLAN_PASS, TRIAGE_PASS, TestApp, accepted, answer, artifact, file, kinds, lease,
    org, spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Artifact, ArtifactSchema, Decision, DecisionOption, StationKind, Verdict};

fn decision(id: &str, question: &str, labels: &[&str]) -> Decision {
    Decision {
        id: id.to_owned(),
        question: question.to_owned(),
        why: Some("The build cannot go on without it.".to_owned()),
        options: labels
            .iter()
            .enumerate()
            .map(|(i, l)| DecisionOption {
                label: (*l).to_owned(),
                effect: None,
                recommended: i == 0,
            })
            .collect(),
        other: true,
        answered: None,
    }
}

/// `artifact` with `decisions`, in `artifact/v3` (the only format that carries them).
fn asking(job: &Leased, verdict: Verdict, body: &str, decisions: Vec<Decision>) -> Artifact {
    let mut a = artifact(&job.job, verdict, body);
    a.schema = ArtifactSchema::V3;
    a.decisions = decisions;
    a
}

async fn pusher(app: &TestApp, p: &Org) -> String {
    let (status, r) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
}

/// AC-1 in Build, its build leased by a runner that may push.
async fn building(app: &TestApp, p: &Org) -> (String, Leased) {
    accepted(app, p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let runner = pusher(app, p).await;
    let build = lease(app, &runner).await.expect("the build");
    assert_eq!(build.job.station.kind, StationKind::Build);
    (runner, build)
}

const HANDOVER: &str = "## Handover\nTwo choices for staff.";

fn open_ids(item: &Value) -> Vec<String> {
    item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["status"] == "open")
        .map(|d| d["key"].as_str().unwrap().to_owned())
        .collect()
}

fn id_of(item: &Value, key: &str) -> String {
    item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == key)
        .unwrap_or_else(|| panic!("no decision {key}: {item}"))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn answer_it(app: &TestApp, token: &str, id: &str, body: Value) -> (StatusCode, Value) {
    app.post(&format!("/items/AC-1/decisions/{id}/answer"), token, body)
        .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_held_build_runs_again_once_its_last_decision_is_answered(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (runner, build) = building(&app, &p).await;
    let asked = asking(
        &build,
        Verdict::NeedsHuman,
        HANDOVER,
        vec![
            decision(
                "adr-number",
                "ADR-0037 is taken: which number?",
                &["ADR-0040", "ADR-0037"],
            ),
            decision(
                "migration",
                "Run the migration on stage first?",
                &["Yes", "No"],
            ),
        ],
    );
    let (status, body) = submit(&app, &build, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "held");
    assert_eq!(item["decisions_open"], 2);
    assert_eq!(open_ids(&item), ["migration", "adr-number"], "newest first");
    let first = &item["decisions"][1];
    assert_eq!(first["station"], "build");
    assert_eq!(first["blocking"], true);
    assert_eq!(first["other"], true);
    assert_eq!(first["artifact_id"], json!(asked.id));
    assert_eq!(first["why"], "The build cannot go on without it.");
    assert_eq!(
        first["options"],
        json!([
            { "label": "ADR-0040", "effect": null, "recommended": true },
            { "label": "ADR-0037", "effect": null, "recommended": false },
        ])
    );
    assert_eq!(first["answer"], Value::Null);
    let timeline = kinds(&item);
    assert_eq!(
        timeline.iter().filter(|k| *k == "decision_asked").count(),
        2
    );
    let asked_entry = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "decision_asked")
        .unwrap();
    assert_eq!(
        asked_entry["data"],
        json!({ "key": "adr-number", "question": "ADR-0037 is taken: which number?",
                "blocking": true, "station": "build" })
    );

    // Malformed answers are refused, and nothing changes.
    let adr = id_of(&item, "adr-number");
    let migration = id_of(&item, "migration");
    for body in [
        json!({}),
        json!({ "choice": 0, "other": "both" }),
        json!({ "choice": 2 }),
        json!({ "choice": -1 }),
        json!({ "other": "  " }),
    ] {
        let (status, refused) = answer_it(&app, &p.staff, &adr, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {refused}"
        );
    }

    // The first answer reruns nothing: one decision is still open.
    let (status, item) = answer_it(
        &app,
        &p.staff,
        &adr,
        json!({ "choice": 0, "note": "0037 went to the export." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["decisions_open"], 1);
    assert_eq!(item["jobs"], json!([]));
    let answered = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "adr-number")
        .unwrap();
    assert_eq!(answered["status"], "answered");
    assert_eq!(answered["answer"]["choice"], 0);
    assert_eq!(answered["answer"]["other"], Value::Null);
    assert_eq!(answered["answer"]["note"], "0037 went to the export.");
    assert_eq!(answered["answer"]["by"]["name"], "sam@board.example");
    let entry = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "decision_answered")
        .unwrap();
    assert_eq!(
        entry["data"],
        json!({ "key": "adr-number", "question": "ADR-0037 is taken: which number?",
                "answer": "ADR-0040", "by": { "name": "sam@board.example" } })
    );
    let (status, _) = answer_it(&app, &p.staff, &adr, json!({ "choice": 1 })).await;
    assert_eq!(status, StatusCode::CONFLICT, "answered already");

    // The second answer runs the build again with both answers as its feedback.
    let (status, item) = answer_it(
        &app,
        &p.staff,
        &migration,
        json!({ "other": "Only on a copy of stage" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["decisions_open"], 0);
    assert_eq!(item["jobs"][0]["station"], "build");
    assert!(kinds(&item).contains(&"sent_back".to_owned()));
    let again = lease(&app, &runner).await.expect("the build again");
    assert_eq!(
        again.job.feedback.as_deref(),
        Some(
            "Decisions:\n- ADR-0037 is taken: which number? → ADR-0040 (0037 went to the \
             export.)\n- Run the migration on stage first? → Only on a copy of stage"
        )
    );
    // The job carries what staff decided, oldest answer first.
    let made = serde_json::to_value(&again.job.decisions).unwrap();
    assert_eq!(
        made,
        json!([
            { "station": "build", "question": "ADR-0037 is taken: which number?",
              "answer": "ADR-0040", "note": "0037 went to the export." },
            { "station": "build", "question": "Run the migration on stage first?",
              "answer": "Only on a copy of stage" },
        ])
    );

    // Answered decisions are history; the org lists them newest answer first.
    let (_, open) = app.get("/orgs/AC/decisions", &p.staff).await;
    assert_eq!(open, json!([]));
    let (status, history) = app
        .get("/orgs/AC/decisions?status=answered", &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK, "{history}");
    let keys: Vec<&str> = history
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["migration", "adr-number"]);
    assert_eq!(
        history[0]["item"],
        json!({ "key": "AC-1", "title": "Totals outside the box", "state": "build" })
    );
    assert_eq!(history[0]["answer"]["other"], "Only on a copy of stage");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_open_decision_on_a_passing_plan_waits_for_its_answer_before_approval(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let plan = lease(&app, &p.runner).await.expect("the plan");
    let asked = asking(
        &plan,
        Verdict::Pass,
        PLAN_PASS,
        vec![decision(
            "header-scope",
            "Fix the PDF header too?",
            &["Yes, both", "Screen only"],
        )],
    );
    let (status, body) = submit(&app, &plan, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "approval");
    assert_eq!(item["decisions"][0]["blocking"], false);

    let (status, refused) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .starts_with("answer the open decisions first"),
        "{refused}"
    );

    // Answering an open decision runs nothing; then the plan is approved.
    let id = id_of(&item, "header-scope");
    let (status, item) = answer_it(&app, &p.staff, &id, json!({ "choice": 1 })).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["jobs"], json!([]));
    assert!(!kinds(&item).contains(&"sent_back".to_owned()));
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // The spec reads what staff decided on the plan.
    let spec = lease(&app, &p.runner).await.expect("the spec");
    assert_eq!(spec.job.station.kind, StationKind::Spec);
    assert_eq!(spec.job.decisions.len(), 1);
    assert_eq!(spec.job.decisions[0].station, StationKind::Plan);
    assert_eq!(spec.job.decisions[0].answer, "Screen only");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn reporters_and_testers_never_see_or_answer_decisions(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let plan = lease(&app, &p.runner).await.expect("the plan");
    let asked = asking(
        &plan,
        Verdict::NeedsHuman,
        HANDOVER,
        vec![decision("scope", "Fix the PDF header too?", &["Yes", "No"])],
    );
    submit(&app, &plan, &asked).await;
    let id = id_of(&app.item("AC-1", &p.staff).await, "scope");

    for token in [&p.reporter, &p.tester] {
        let item = app.item("AC-1", token).await;
        assert_eq!(item["decisions"], json!([]));
        assert_eq!(item["decisions_open"], 0);
        assert!(
            !kinds(&item).iter().any(|k| k.starts_with("decision_")),
            "{item}"
        );
        let (_, listed) = app.get("/orgs/AC/items", token).await;
        assert_eq!(listed[0]["decisions_open"], 0);
        let (status, artifact) = app.get(&format!("/artifacts/{}", asked.id), token).await;
        assert_eq!(status, StatusCode::OK);
        assert!(artifact.get("decisions").is_none(), "{artifact}");
        let (status, _) = app.get("/orgs/AC/decisions", token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = answer_it(&app, token, &id, json!({ "choice": 0 })).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // Another space's reporter does not even find the item.
    let (status, _) = answer_it(&app, &p.other_reporter, &id, json!({ "choice": 0 })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Staff read the artifact whole, and the decision is still open.
    let (_, artifact) = app.get(&format!("/artifacts/{}", asked.id), &p.staff).await;
    assert_eq!(artifact["decisions"][0]["id"], "scope");
    assert_eq!(app.item("AC-1", &p.staff).await["decisions_open"], 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_answer_may_propose_a_lesson(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, build) = building(&app, &p).await;
    let asked = asking(
        &build,
        Verdict::NeedsHuman,
        HANDOVER,
        vec![decision(
            "adr-number",
            "ADR-0037 is taken: which number?",
            &["Take the next free one.", "Confirm 0037"],
        )],
    );
    submit(&app, &build, &asked).await;
    let id = id_of(&app.item("AC-1", &p.staff).await, "adr-number");
    let (status, item) = answer_it(
        &app,
        &p.staff,
        &id,
        json!({ "choice": 0, "note": "Check open pull requests too.", "lesson": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert!(kinds(&item).contains(&"lesson_proposed".to_owned()));
    let (_, proposed) = app.get("/orgs/AC/lessons?status=proposed", &p.staff).await;
    assert_eq!(proposed.as_array().unwrap().len(), 1, "{proposed}");
    assert_eq!(proposed[0]["station"], "build");
    assert_eq!(
        proposed[0]["text"],
        "When asked \"ADR-0037 is taken: which number?\", choose: Take the next free one. \
         Check open pull requests too."
    );
    assert_eq!(proposed[0]["item_key"], "AC-1");
    assert_eq!(proposed[0]["artifact_id"], json!(asked.id));
    let lesson: Option<uuid::Uuid> =
        sqlx::query_scalar("SELECT lesson_id FROM decisions WHERE key = 'adr-number'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(lesson.map(|l| json!(l)), Some(proposed[0]["id"].clone()));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_new_run_of_the_station_drops_its_open_decisions(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (_, build) = building(&app, &p).await;
    let asked = asking(
        &build,
        Verdict::NeedsHuman,
        HANDOVER,
        vec![
            decision("one", "First?", &["a", "b"]),
            decision("two", "Second?", &["a", "b"]),
        ],
    );
    submit(&app, &build, &asked).await;
    let item = app.item("AC-1", &p.staff).await;
    let one = id_of(&item, "one");
    answer_it(&app, &p.staff, &one, json!({ "choice": 1 })).await;

    // Staff send the build back by hand: the decision still open is moot.
    let (status, item) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "build", "feedback": "Start over." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["decisions_open"], 0);
    let statuses: Vec<(&str, &str)> = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["key"].as_str().unwrap(), d["status"].as_str().unwrap()))
        .collect();
    assert_eq!(statuses, [("two", "dropped"), ("one", "answered")]);
    let (_, dropped) = app.get("/orgs/AC/decisions?status=dropped", &p.staff).await;
    assert_eq!(dropped.as_array().unwrap().len(), 1);
    assert_eq!(dropped[0]["key"], "two");
    let two = id_of(&item, "two");
    let (status, _) = answer_it(&app, &p.staff, &two, json!({ "choice": 0 })).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a dropped decision is not answered"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_org_lists_its_decisions_by_status_newest_first(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1 and AC-2 each ask at their plan; AC-2's is newer.
    for title in ["First item", "Second item"] {
        file(&app, &p, &p.reporter, title).await;
        answer(
            &app,
            &p.runner,
            StationKind::Triage,
            Verdict::Pass,
            TRIAGE_PASS,
        )
        .await;
        let plan = lease(&app, &p.runner).await.expect("the plan");
        let asked = asking(
            &plan,
            Verdict::NeedsHuman,
            HANDOVER,
            vec![decision(
                "scope",
                &format!("Scope of {title}?"),
                &["a", "b"],
            )],
        );
        let (status, body) = submit(&app, &plan, &asked).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, open) = app.get("/orgs/AC/decisions?status=open", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{open}");
    let items: Vec<&str> = open
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["item"]["key"].as_str().unwrap())
        .collect();
    assert_eq!(items, ["AC-2", "AC-1"]);
    assert_eq!(open[0]["question"], "Scope of Second item?");
    assert_eq!(open[0]["station"], "plan");
    assert_eq!(open[0]["item"]["state"], "plan");
    let (_, answered) = app
        .get("/orgs/AC/decisions?status=answered", &p.staff)
        .await;
    assert_eq!(answered, json!([]));
    let (status, _) = app.get("/orgs/AC/decisions?status=banana", &p.staff).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (_, summaries) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(summaries[0]["decisions_open"], 1);
}
