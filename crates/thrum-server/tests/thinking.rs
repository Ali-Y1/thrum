//! Each station sets the next one's thinking: a passing artifact's `next` is kept
//! for the next station of the chain, the workflow step caps it, staff override it uncapped,
//! and reruns keep it.

mod common;

use common::{Org, PLAN_PASS, TRIAGE_PASS, TestApp, artifact, file, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, ChosenBy, Effort, Job, JobSchema, StationKind, Thinking, Verdict,
};

/// Plan at most sonnet/medium, spec at most opus/high.
async fn ceilings(app: &TestApp, p: &Org) {
    let mut w = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    w["stations"]["plan"][1]["model"] = json!("sonnet");
    w["stations"]["plan"][1]["effort"] = json!("medium");
    w["stations"]["spec"][0]["model"] = json!("opus");
    w["stations"]["spec"][0]["effort"] = json!("high");
    let (status, body) = app.put("/orgs/SB/workflow", &p.staff, w).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn think(model: Option<&str>, effort: Option<Effort>) -> Thinking {
    Thinking {
        model: model.map(str::to_owned),
        effort,
    }
}

/// Lease the next job, which must be `station`'s, and pass it with `next`.
async fn pass(
    app: &TestApp,
    p: &Org,
    station: StationKind,
    body: &str,
    next: Option<Thinking>,
) -> Job {
    let leased = lease(app, &p.runner).await.expect("a job");
    assert_eq!(leased.job.station.kind, station);
    let mut a = artifact(&leased.job, Verdict::Pass, body);
    a.schema = ArtifactSchema::V3;
    a.next = next;
    let (status, answered) = submit(app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    leased.job
}

fn chosen(job: &Job) -> (Option<&str>, Option<Effort>, Option<ChosenBy>, bool) {
    let s = &job.station;
    (s.model.as_deref(), s.effort, s.chosen_by, s.capped)
}

fn thinking_of<'a>(item: &'a Value, station: &str) -> &'a Value {
    item["thinking"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["station"] == station)
        .unwrap_or_else(|| panic!("no {station} in {item}"))
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn each_station_sets_the_next_ones_thinking_under_its_ceiling(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    ceilings(&app, &p).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    // Triage asks opus/max of the plan; the plan step allows sonnet/medium.
    let triage = pass(
        &app,
        &p,
        StationKind::Triage,
        TRIAGE_PASS,
        Some(think(Some("opus"), Some(Effort::Max))),
    )
    .await;
    assert_eq!(triage.schema, JobSchema::V3);
    assert_eq!(chosen(&triage), (None, None, Some(ChosenBy::Step), false));
    let plan = pass(
        &app,
        &p,
        StationKind::Plan,
        PLAN_PASS,
        Some(think(Some("claude-haiku-4-5"), Some(Effort::Low))),
    )
    .await;
    assert_eq!(
        chosen(&plan),
        (
            Some("sonnet"),
            Some(Effort::Medium),
            Some(ChosenBy::Artifact),
            true
        )
    );
    let item = app.item("SB-1", &p.staff).await;
    let asked: Vec<&Value> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "thinking")
        .collect();
    assert_eq!(
        (
            asked[0]["data"]["station"].clone(),
            asked[0]["data"]["by"].clone()
        ),
        (json!("plan"), json!("artifact"))
    );

    // The plan asked a light spec: a lower ask applies as asked.
    let (status, moved) = app
        .post("/items/SB-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    let spec = lease(&app, &p.runner).await.expect("the spec");
    assert_eq!(
        chosen(&spec.job),
        (
            Some("claude-haiku-4-5"),
            Some(Effort::Low),
            Some(ChosenBy::Artifact),
            false
        )
    );
    let item = app.item("SB-1", &p.staff).await;
    assert_eq!(
        thinking_of(&item, "spec")["ask"],
        json!({ "model": "claude-haiku-4-5", "effort": "low" })
    );
    assert_eq!(thinking_of(&item, "plan")["capped"], true);

    // Staff override the spec, above its ceiling: not capped.
    let (status, _) = app
        .put(
            "/items/SB-1/thinking",
            &p.reporter,
            json!({ "station": "spec", "model": "opus" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = app
        .put(
            "/items/SB-1/thinking",
            &p.staff,
            json!({ "station": "spec", "model": " " }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, item) = app
        .put(
            "/items/SB-1/thinking",
            &p.staff,
            json!({ "station": "spec", "model": "opus", "effort": "max" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let spec_view = thinking_of(&item, "spec");
    assert_eq!(
        (
            spec_view["model"].clone(),
            spec_view["effort"].clone(),
            spec_view["chosen_by"].clone(),
            spec_view["capped"].clone()
        ),
        (json!("opus"), json!("max"), json!("staff"), json!(false))
    );
    let (status, _) = app
        .post(
            "/items/SB-1/rerun",
            &p.staff,
            json!({ "station": "spec", "feedback": "Think harder." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let spec = lease(&app, &p.runner).await.expect("the spec again");
    assert_eq!(
        chosen(&spec.job),
        (
            Some("opus"),
            Some(Effort::Max),
            Some(ChosenBy::Staff),
            false
        )
    );

    // Leaving the model and clearing the effort keeps staff's model with the step's effort;
    // clearing both brings the plan's ask back, for the next run too.
    let (_, item) = app
        .put(
            "/items/SB-1/thinking",
            &p.staff,
            json!({ "station": "spec", "effort": null }),
        )
        .await;
    let spec_view = thinking_of(&item, "spec");
    assert_eq!(
        (spec_view["model"].clone(), spec_view["effort"].clone()),
        (json!("opus"), json!("high"))
    );
    let (_, item) = app
        .put(
            "/items/SB-1/thinking",
            &p.staff,
            json!({ "station": "spec", "model": null }),
        )
        .await;
    let spec_view = thinking_of(&item, "spec");
    assert_eq!(
        (
            spec_view["chosen_by"].clone(),
            spec_view["staff"].clone(),
            spec_view["model"].clone()
        ),
        (json!("artifact"), Value::Null, json!("claude-haiku-4-5"))
    );
    let by_staff = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "thinking" && e["data"]["by"] == "staff")
        .count();
    assert_eq!(by_staff, 3);
    app.post(
        "/items/SB-1/rerun",
        &p.staff,
        json!({ "station": "spec", "feedback": "Again." }),
    )
    .await;
    let spec = lease(&app, &p.runner).await.expect("the spec a third time");
    assert_eq!(
        chosen(&spec.job),
        (
            Some("claude-haiku-4-5"),
            Some(Effort::Low),
            Some(ChosenBy::Artifact),
            false
        ),
        "a rerun keeps the stored choice"
    );
}

/// The step caps the sort's choice too: the submit that queues such a job is
/// accepted, and the job says the sort chose and the step capped it. Before, the board built
/// the job, refused it as malformed and answered the submit 500 (SB-12 on 2026-11-06).
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_sort_choice_over_the_ceiling_is_capped_and_its_job_queued(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    ceilings(&app, &p).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    // What a sort chose for the plan, above the plan step's sonnet/medium.
    sqlx::query("UPDATE items SET thinking = $1 WHERE key = 'SB-1'")
        .bind(json!({ "plan": { "sort": { "model": "opus", "effort": "max" } } }))
        .execute(&app.state.db)
        .await
        .unwrap();

    // The triage asks nothing of the plan, so the sort's choice is the one that counts.
    pass(&app, &p, StationKind::Triage, TRIAGE_PASS, None).await;
    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(plan.job.station.kind, StationKind::Plan);
    assert_eq!(
        chosen(&plan.job),
        (
            Some("sonnet"),
            Some(Effort::Medium),
            Some(ChosenBy::Sort),
            true
        )
    );
    let item = app.item("SB-1", &p.staff).await;
    let view = thinking_of(&item, "plan");
    assert_eq!(
        (view["chosen_by"].clone(), view["capped"].clone()),
        (json!("sort"), json!(true))
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_model_of_no_known_family_is_neither_chosen_nor_capped(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let mut w = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    w["stations"]["plan"][1]["model"] = json!("fable");
    w["stations"]["plan"][1]["effort"] = json!("medium");
    let (status, body) = app.put("/orgs/SB/workflow", &p.staff, w).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    pass(
        &app,
        &p,
        StationKind::Triage,
        TRIAGE_PASS,
        Some(think(Some("opus"), Some(Effort::Low))),
    )
    .await;
    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(
        chosen(&plan.job),
        (
            Some("fable"),
            Some(Effort::Low),
            Some(ChosenBy::Artifact),
            false
        ),
        "the step's model applies; the effort is asked"
    );
}
