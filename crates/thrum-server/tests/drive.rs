//! An item driven from a person's own session. No runner takes its jobs while the
//! drive holds; the driver claims them, answers the decisions they asked in their session, and
//! their work renews the drive; a release or a lapse hands the item back to the runners.

mod common;

use common::{
    Leased, Org, PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, kinds, lease,
    org, spawn, submit,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    After, Answered, Artifact, ArtifactSchema, Decision, DecisionOption, Job, PartPlan, RunnerKind,
    RunnerRef, StationKind, Verdict,
};
use uuid::Uuid;

/// Staff file an item driven from their session.
async fn file_driven(app: &TestApp, p: &Org, title: &str) -> Value {
    let (status, item) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": title, "body": "It is broken.", "kind": "bug", "drive": true }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item
}

/// Staff take `station`'s job on `key` into their session.
async fn claim(app: &TestApp, p: &Org, key: &str, station: &str) -> Leased {
    let (status, claimed) = app
        .post(
            &format!("/items/{key}/claim"),
            &p.staff,
            json!({ "station": station }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    Leased {
        job: serde_json::from_value::<Job>(claimed["job"].clone()).unwrap(),
        token: claimed["job_token"].as_str().unwrap().to_owned(),
    }
}

/// An artifact of the staff member's own session answering `job`.
fn from_session(job: &Job, verdict: Verdict, body: &str) -> Artifact {
    let mut a = artifact(job, verdict, body);
    a.schema = ArtifactSchema::V3;
    a.runner = RunnerRef {
        kind: RunnerKind::Session,
        id: "sam@board.example".to_owned(),
        run_url: None,
        fresh: false,
    };
    a.model = None;
    a
}

fn gates_question(answer: Option<&str>) -> Decision {
    Decision {
        id: "gates".to_owned(),
        question: "What does accepting the plan approve?".to_owned(),
        why: None,
        options: vec![
            DecisionOption {
                label: "Plan and spec".to_owned(),
                effect: None,
                recommended: true,
            },
            DecisionOption {
                label: "The plan alone".to_owned(),
                effect: None,
                recommended: false,
            },
        ],
        other: false,
        answered: answer.map(|a| Answered {
            answer: a.to_owned(),
            note: None,
        }),
    }
}

#[sqlx::test]
async fn an_item_filed_driven_is_its_drivers_alone(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let item = file_driven(&app, &p, "Totals outside the box").await;
    assert_eq!(item["driven"]["by"], "sam@board.example", "{item}");
    assert!(kinds(&item).contains(&"drive_started".to_owned()), "{item}");

    // Its triage waits for the session: no runner takes it.
    assert!(lease(&app, &p.runner).await.is_none());
    assert!(lease(&app, &p.builder).await.is_none());

    let triage = claim(&app, &p, "AC-1", "triage").await;
    let (status, body) = submit(
        &app,
        &triage,
        &from_session(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The plan queued, and stays the session's too.
    assert!(lease(&app, &p.runner).await.is_none());
    let plan = claim(&app, &p, "AC-1", "plan").await;
    assert_eq!(plan.job.station.kind, StationKind::Plan);

    // Reporters never see who drives it.
    let (status, seen) = app.get("/items/AC-1", &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an internal item: {seen}");
}

#[sqlx::test]
async fn a_release_hands_the_queued_jobs_to_the_runners(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    let (status, item) = app.post("/items/AC-1/drive", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["driven"]["by"], "sam@board.example");
    assert!(lease(&app, &p.runner).await.is_none());

    // The reporter sees nothing of it.
    let reporters = app.item("AC-1", &p.reporter).await;
    assert!(reporters["driven"].is_null(), "{reporters}");

    let (status, item) = app
        .call(Method::DELETE, "/items/AC-1/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert!(item["driven"].is_null(), "{item}");
    assert!(
        kinds(&item).contains(&"drive_released".to_owned()),
        "{item}"
    );
    let leased = lease(&app, &p.runner)
        .await
        .expect("the triage, for a runner");
    assert_eq!(leased.job.station.kind, StationKind::Triage);

    // Nothing to release any more.
    let (status, body) = app
        .call(Method::DELETE, "/items/AC-1/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

/// A job's status, who claimed it, and its attempts.
async fn job_row(app: &TestApp, id: Uuid) -> (String, Option<Uuid>, i32) {
    sqlx::query_as("SELECT status, claimed_by, attempts FROM jobs WHERE id = $1")
        .bind(id)
        .fetch_one(&app.state.db)
        .await
        .unwrap()
}

/// The data of the item's last timeline entry of `kind`.
fn last_entry<'a>(item: &'a Value, kind: &str) -> &'a Value {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["kind"] == kind)
        .unwrap_or_else(|| panic!("no {kind} on the timeline: {item}"))
}

/// Kim, a second staff member of the org, signed in.
async fn second_staff(app: &TestApp, p: &Org) -> String {
    let (status, _) = app
        .post(
            &format!("/orgs/{}/members", p.key),
            &app.admin,
            json!({ "email": "kim@board.example", "name": "kim@board.example",
                    "password": "long-enough-password-123", "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    app.login("kim@board.example", "long-enough-password-123")
        .await
}

#[sqlx::test]
async fn a_release_gives_the_drivers_claims_back_to_the_runners(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file_driven(&app, &p, "Totals outside the box").await;
    let triage = claim(&app, &p, "AC-1", "triage").await;
    let (status, body) = submit(
        &app,
        &triage,
        &from_session(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The session took the plan as it started planning, then the person stopped.
    let plan = claim(&app, &p, "AC-1", "plan").await;
    assert_eq!(job_row(&app, plan.job.id).await.0, "leased");
    let (status, item) = app
        .call(Method::DELETE, "/items/AC-1/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        last_entry(&item, "drive_released")["data"]["given_back"],
        json!(["plan"]),
        "{item}"
    );
    let requeued = last_entry(&item, "job_requeued");
    assert_eq!(requeued["data"]["given_back"], true, "{item}");
    assert_eq!(requeued["data"]["station"], "plan", "{item}");

    // Queued again, unclaimed, and the claim's attempt is not counted.
    assert_eq!(
        job_row(&app, plan.job.id).await,
        ("queued".to_owned(), None, 0)
    );
    // The session's answer no longer counts; a runner takes the same job.
    let (status, body) = submit(
        &app,
        &plan,
        &from_session(&plan.job, Verdict::Pass, PLAN_PASS),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::OK,
        "a given-back claim answers nothing: {body}"
    );
    let leased = lease(&app, &p.runner)
        .await
        .expect("the plan, for a runner");
    assert_eq!(leased.job.id, plan.job.id);
}

#[sqlx::test]
async fn a_release_leaves_a_runners_lease_and_another_persons_claim(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let kim = second_staff(&app, &p).await;

    // A runner took AC-1's triage before Sam drove it: it keeps it through the release.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let runners = lease(&app, &p.runner).await.expect("the triage");
    let (status, _) = app.post("/items/AC-1/drive", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, item) = app
        .call(Method::DELETE, "/items/AC-1/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        last_entry(&item, "drive_released")["data"]["given_back"],
        json!([]),
        "{item}"
    );
    assert_eq!(job_row(&app, runners.job.id).await.0, "leased");

    // Kim claimed AC-2's triage while Sam drives it: Sam's release leaves Kim's claim.
    file_driven(&app, &p, "Dates in the wrong zone").await;
    let (status, claimed) = app
        .post("/items/AC-2/claim", &kim, json!({ "station": "triage" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    let kims: Uuid = serde_json::from_value(claimed["job"]["id"].clone()).unwrap();
    let (status, item) = app
        .call(Method::DELETE, "/items/AC-2/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let (state, by, _) = job_row(&app, kims).await;
    assert_eq!(state, "leased");
    assert!(by.is_some(), "still Kim's");
}

#[sqlx::test]
async fn a_release_gives_back_the_claims_on_its_parts(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for name in ["api", "web"] {
        let (status, body) = app
            .post(
                &format!("/orgs/{}/projects/main/repositories", p.key),
                &p.staff,
                json!({ "name": name, "url": format!("https://github.com/example/{name}") }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    file(&app, &p, &p.reporter, "Profit in the client's currency").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    let spec = lease(&app, &p.runner).await.expect("the spec");
    let mut written = artifact(&spec.job, Verdict::Pass, SPEC_PASS);
    let part = |title: &str, repository: &str, after: Vec<After>| PartPlan {
        title: title.to_owned(),
        repository: repository.to_owned(),
        tasks: format!("- [ ] {title}"),
        after,
        thinking: None,
    };
    written.parts = vec![
        part("calc-core profit", "api", Vec::new()),
        part("invoice table", "web", vec![After::merged(1)]),
    ];
    let (status, body) = submit(&app, &spec, &written).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // Sam drives AC-1 and takes its first part's build into the session.
    let (status, _) = app.post("/items/AC-1/drive", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let build = claim(&app, &p, "AC-1.1", "build").await;
    let (status, item) = app
        .call(Method::DELETE, "/items/AC-1/drive", &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        last_entry(&item, "drive_released")["data"]["given_back"],
        json!(["build"]),
        "{item}"
    );
    assert_eq!(job_row(&app, build.job.id).await.0, "queued");
    let part = app.item("AC-1.1", &p.staff).await;
    assert_eq!(
        last_entry(&part, "job_requeued")["data"]["given_back"],
        true,
        "the part's own timeline: {part}"
    );
}

#[sqlx::test]
async fn only_staff_drive_and_one_person_at_a_time(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    let (status, body) = app.post("/items/AC-1/drive", &p.reporter, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.reporter,
            json!({ "title": "Mine", "kind": "bug", "drive": true }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let (status, _) = app
        .post(
            &format!("/orgs/{}/members", p.key),
            &app.admin,
            json!({ "email": "kim@board.example", "name": "kim@board.example",
                    "password": "long-enough-password-123", "role": "staff" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let kim = app
        .login("kim@board.example", "long-enough-password-123")
        .await;

    let (status, _) = app.post("/items/AC-1/drive", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = app.post("/items/AC-1/drive", &kim, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("sam@board.example's session drives AC-1"),
        "{body}"
    );
    // Driving it again renews it, with one start on the timeline.
    let (status, item) = app.post("/items/AC-1/drive", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let starts = kinds(&item)
        .iter()
        .filter(|k| *k == "drive_started")
        .count();
    assert_eq!(starts, 1, "{item}");
    // Any staff member may hand it back.
    let (status, body) = app
        .call(Method::DELETE, "/items/AC-1/drive", &kim, None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // An epic runs no stations.
    let (status, body) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            &p.staff,
            json!({ "title": "Goal", "body": "Why.", "kind": "epic", "drive": true }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[sqlx::test]
async fn a_lapsed_drive_ends_and_the_runners_continue(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file_driven(&app, &p, "Totals outside the box").await;
    assert!(lease(&app, &p.runner).await.is_none());

    // Work renews it: a claim holds it hours from now.
    app.sql("UPDATE item_drives SET until = now() + interval '1 minute'")
        .await;
    let triage = claim(&app, &p, "AC-1", "triage").await;
    let renewed: bool =
        sqlx::query_scalar("SELECT until > now() + interval '3 hours' FROM item_drives")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert!(renewed);
    let (status, body) = submit(
        &app,
        &triage,
        &from_session(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Left alone past its time, it lapses on the next tick.
    app.sql(
        "UPDATE item_drives SET since = now() - interval '5 hours', \
         until = now() - interval '1 second'",
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert!(
        item["driven"].is_null(),
        "a lapsed drive holds nothing: {item}"
    );
    thrum_server::tick(&app.state).await.unwrap();
    let item = app.item("AC-1", &p.staff).await;
    assert!(kinds(&item).contains(&"drive_lapsed".to_owned()), "{item}");
    let leased = lease(&app, &p.runner)
        .await
        .expect("the plan, for a runner");
    assert_eq!(leased.job.station.kind, StationKind::Plan);
}

#[sqlx::test]
async fn decisions_answered_in_the_session_are_kept_answered(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file_driven(&app, &p, "Totals outside the box").await;
    let triage = claim(&app, &p, "AC-1", "triage").await;
    let (status, body) = submit(
        &app,
        &triage,
        &from_session(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let plan = claim(&app, &p, "AC-1", "plan").await;
    let mut answered = from_session(&plan.job, Verdict::Pass, PLAN_PASS);
    answered.decisions = vec![gates_question(Some("Plan and spec"))];
    let (status, body) = submit(&app, &plan, &answered).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["decisions_open"], 0, "{item}");
    let entry = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "decision_answered")
        .unwrap_or_else(|| panic!("no answer on the timeline: {item}"));
    assert_eq!(entry["data"]["answer"], "Plan and spec");
    assert_eq!(entry["data"]["in_session"], true);
    assert_eq!(entry["actor"]["name"], "sam@board.example");

    // Nothing open holds the approval, and the spec reads the answer as made.
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let spec = claim(&app, &p, "AC-1", "spec").await;
    assert_eq!(spec.job.decisions.len(), 1, "{:?}", spec.job.decisions);
    assert_eq!(spec.job.decisions[0].answer, "Plan and spec");
    assert_eq!(spec.job.decisions[0].station, StationKind::Plan);
}

#[sqlx::test]
async fn a_runner_never_answers_a_decision(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let leased = lease(&app, &p.runner).await.expect("the triage");
    let (status, body) = submit(
        &app,
        &leased,
        &artifact(&leased.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let plan = lease(&app, &p.runner).await.expect("the plan");

    // A runner claiming to be a session is still the runner's job.
    let mut forged = from_session(&plan.job, Verdict::Pass, PLAN_PASS);
    forged.decisions = vec![gates_question(Some("Plan and spec"))];
    let (status, body) = submit(&app, &plan, &forged).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string().contains("this job is a runner's"),
        "{body}"
    );

    // And as itself, it may not answer at all.
    let mut device = artifact(&plan.job, Verdict::Pass, PLAN_PASS);
    device.schema = ArtifactSchema::V3;
    device.decisions = vec![gates_question(Some("Plan and spec"))];
    let (status, body) = submit(&app, &plan, &device).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body.to_string().contains("only a person's session answers"),
        "{body}"
    );
}
