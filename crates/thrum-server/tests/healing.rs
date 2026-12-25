//! Failed runs heal themselves. A run ended by its runner's trouble runs again on a
//! healthy runner, at most three times; the runner that failed takes nothing until it says it
//! can work, and staff see it; a run stopped at its budget runs once more with half as much
//! again, and a second stop asks staff.

mod common;

use common::{Leased, TestApp, artifact, file, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{ArtifactSchema, Cause, StationKind, Verdict};

/// Answer `leased` with an error that names `cause`.
async fn fail(app: &TestApp, leased: &Leased, cause: Cause, reason: &str) {
    let mut a = artifact(
        &leased.job,
        Verdict::Error,
        &format!("## Error\n\n{reason}\n"),
    );
    a.schema = ArtifactSchema::V3;
    a.cause = Some(cause);
    let (status, body) = submit(app, leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn timeline_of<'a>(item: &'a Value, kind: &str) -> Vec<&'a Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

async fn health(app: &TestApp, token: &str, body: Value) -> (StatusCode, Value) {
    app.call(reqwest::Method::PUT, "/runner/health", token, Some(body))
        .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_run_ended_by_its_runner_runs_again_on_a_healthy_one(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    // The builder runner's Claude Code is signed out: it says so, then answers its triage.
    let first = lease(&app, &p.builder).await.expect("the triage job");
    let (status, runner) = health(
        &app,
        &p.builder,
        json!({ "cause": "agent_sign_in", "detail": "Failed to authenticate: OAuth session expired",
                "next_check_at": "2099-01-01T00:00:00Z" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{runner}");
    assert_eq!(runner["health"]["cause"], "agent_sign_in");
    assert_eq!(runner["online"], true);
    fail(
        &app,
        &first,
        Cause::AgentSignIn,
        "Claude Code reported an error: Failed to authenticate",
    )
    .await;

    // The board queued the triage again; the runner that cannot work takes nothing.
    let item = app.item("AC-1", &p.staff).await;
    let requeued = timeline_of(&item, "requeued");
    assert_eq!(requeued.len(), 1, "{item}");
    assert_eq!(requeued[0]["data"]["cause"], "agent_sign_in");
    assert_eq!(requeued[0]["data"]["attempt"], 1);
    assert_eq!(
        item["waiting"],
        Value::Null,
        "a job is queued, nothing holds it"
    );
    assert!(lease(&app, &p.builder).await.is_none());

    // Staff see the runner and what fixes it; the job is not stranded: the laptop may take it.
    let (status, attention) = app.get("/orgs/AC/attention", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{attention}");
    assert_eq!(attention["runners"].as_array().unwrap().len(), 1);
    assert_eq!(attention["runners"][0]["name"], "builder");
    let fix = attention["runners"][0]["health"]["fix"].as_str().unwrap();
    assert!(
        fix.starts_with("Sign Claude Code in again on runner builder"),
        "{fix}"
    );
    // The laptop was seen when the org was made, long ago for a board: online now by lease.
    let second = lease(&app, &p.runner)
        .await
        .expect("the healthy runner takes it");
    assert_eq!(second.job.station.kind, StationKind::Triage);
    assert_eq!(second.job.feedback, first.job.feedback);
    // Reporters see none of it.
    let seen = app.item("AC-1", &p.reporter).await;
    assert!(timeline_of(&seen, "requeued").is_empty());
    let (status, _) = app.get("/orgs/AC/attention", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Recovered, the builder leases again and staff no longer see it.
    let (status, runner) = health(&app, &p.builder, json!({ "cause": null })).await;
    assert_eq!(status, StatusCode::OK, "{runner}");
    assert_eq!(runner["health"], Value::Null);
    let (_, attention) = app.get("/orgs/AC/attention", &p.staff).await;
    assert_eq!(attention["runners"], json!([]));
    let (_, events) = app.get("/orgs/AC/events", &p.staff).await;
    let kinds: Vec<&str> = events
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .filter(|k| k.starts_with("runner_"))
        .collect();
    assert_eq!(kinds, ["runner_recovered", "runner_unhealthy"]);
    // A runner reports its own trouble, never a budget.
    let (status, _) = health(&app, &p.builder, json!({ "cause": "time_budget" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_runs_again_at_most_three_times_for_its_runners_trouble(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    for attempt in 1..=3 {
        let leased = lease(&app, &p.runner).await.expect("a triage job");
        fail(&app, &leased, Cause::DiskFull, "No space left on device").await;
        let item = app.item("AC-1", &p.staff).await;
        assert_eq!(timeline_of(&item, "requeued").len(), attempt);
    }
    // The fourth holds the item for staff, saying why.
    let leased = lease(&app, &p.runner).await.expect("the third run again");
    fail(
        &app,
        &leased,
        Cause::ModelProvider,
        "API Error: 529 overloaded",
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(timeline_of(&item, "requeued").len(), 3);
    let stopped = timeline_of(&item, "requeue_stopped");
    assert_eq!(stopped.len(), 1);
    assert_eq!(stopped[0]["data"]["times"], 3);
    assert_eq!(item["waiting"]["kind"], "held");
    assert!(lease(&app, &p.runner).await.is_none());

    // Staff run it: the count starts again.
    let (status, body) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let leased = lease(&app, &p.runner).await.expect("staff's run");
    fail(
        &app,
        &leased,
        Cause::RepositoryAccess,
        "could not read Username",
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(timeline_of(&item, "requeued").len(), 4);
    assert!(lease(&app, &p.runner).await.is_some());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_budget_stop_runs_once_more_with_half_as_much_again(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let first = lease(&app, &p.runner).await.expect("the triage job");
    let set = first.job.budget;
    fail(
        &app,
        &first,
        Cause::TimeBudget,
        "the agent ran past its budget of 3600 s and was stopped",
    )
    .await;
    let stopped_id = {
        let item = app.item("AC-1", &p.staff).await;
        let raised = timeline_of(&item, "budget_raised");
        assert_eq!(raised.len(), 1, "{item}");
        assert_eq!(raised[0]["data"]["from"], set.seconds);
        assert_eq!(raised[0]["data"]["to"], set.seconds * 3 / 2);
        assert_eq!(raised[0]["data"]["by"], "board");
        raised[0]["data"]["artifact_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let second = lease(&app, &p.runner).await.expect("the continuation");
    assert_eq!(second.job.budget.seconds, set.seconds * 3 / 2);
    assert_eq!(
        second.job.budget.usd_micros, set.usd_micros,
        "dollars as they were"
    );
    assert_eq!(second.job.continues.unwrap().to_string(), stopped_id);
    assert!(
        second
            .job
            .readable_artifacts
            .contains(&second.job.continues.unwrap())
    );

    // It stops too: staff choose, and nothing runs until they do.
    fail(
        &app,
        &second,
        Cause::TimeBudget,
        "the agent ran past its budget of 5400 s and was stopped",
    )
    .await;
    assert!(lease(&app, &p.runner).await.is_none());
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "held");
    let decision = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "raise-budget")
        .unwrap_or_else(|| panic!("a budget decision: {item}"))
        .clone();
    assert_eq!(decision["status"], "open");
    assert_eq!(decision["blocking"], false);
    assert_eq!(
        decision["options"][0]["label"],
        format!("Raise to {} s and run again", 8100)
    );
    assert_eq!(decision["options"][1]["label"], "Leave it");
    let id = decision["id"].as_str().unwrap();
    let (status, body) = app
        .post(
            &format!("/items/AC-1/decisions/{id}/answer"),
            &p.staff,
            json!({ "choice": 0, "lesson": true }),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "no lesson: {body}"
    );
    let (status, body) = app
        .post(
            &format!("/items/AC-1/decisions/{id}/answer"),
            &p.staff,
            json!({ "choice": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let third = lease(&app, &p.runner).await.expect("staff's raise");
    assert_eq!(
        third.job.budget.seconds, 8100,
        "a person's raise: no ceiling"
    );
    assert!(third.job.continues.is_some());
    let item = app.item("AC-1", &p.staff).await;
    let raised = timeline_of(&item, "budget_raised");
    assert_eq!(raised.len(), 2);
    assert_eq!(raised[1]["data"]["by"], "staff");
    assert_eq!(raised[1]["actor"]["kind"], "staff");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_dollar_stop_raises_the_dollars_never_past_twice_the_step(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let first = lease(&app, &p.runner).await.expect("the triage job");
    let set = first.job.budget;
    fail(
        &app,
        &first,
        Cause::DollarBudget,
        "the agent spent its budget ($4) and was stopped",
    )
    .await;
    let second = lease(&app, &p.runner).await.expect("the continuation");
    assert_eq!(second.job.budget.usd_micros, set.usd_micros * 3 / 2);
    assert_eq!(second.job.budget.seconds, set.seconds);

    // A run that already had twice the step's dollars is a second stop, whoever raised it.
    app.sql(&format!(
        "UPDATE jobs SET payload = jsonb_set(jsonb_set(payload, '{{budget,usd_micros}}', '{}'), \
         '{{continues}}', 'null'::jsonb) - 'continues' WHERE id = '{}'",
        set.usd_micros * 2,
        second.job.id
    ))
    .await;
    fail(
        &app,
        &second,
        Cause::DollarBudget,
        "the agent spent its budget ($8) and was stopped",
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(timeline_of(&item, "budget_raised").len(), 1);
    let decision = item["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["key"] == "raise-budget")
        .unwrap_or_else(|| panic!("a budget decision: {item}"))
        .clone();
    assert_eq!(
        decision["options"][0]["label"],
        format!(
            "Raise to ${}.00 and run again",
            set.usd_micros * 3 / 1_000_000
        )
    );
    // "Leave it" runs nothing.
    let id = decision["id"].as_str().unwrap();
    let (status, body) = app
        .post(
            &format!("/items/AC-1/decisions/{id}/answer"),
            &p.staff,
            json!({ "choice": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(lease(&app, &p.runner).await.is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_job_no_runner_may_take_is_shown_to_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    // Both runners report trouble; the triage waits for them.
    for token in [&p.runner, &p.builder] {
        let (status, body) = health(
            &app,
            token,
            json!({ "cause": "model_provider", "detail": "API Error: 529" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (_, attention) = app.get("/orgs/AC/attention", &p.staff).await;
    assert_eq!(attention["runners"].as_array().unwrap().len(), 2);
    let waiting = attention["waiting"].as_array().unwrap();
    assert_eq!(waiting.len(), 1, "{attention}");
    assert_eq!(waiting[0]["item"]["key"], "AC-1");
    assert_eq!(waiting[0]["station"], "triage");
    assert_eq!(waiting[0]["why"], "unhealthy");
    assert_eq!(waiting[0]["runners"], json!(["builder", "laptop"]));
    // One recovers and is online: nothing is stranded.
    health(&app, &p.runner, json!({ "cause": null })).await;
    let (_, attention) = app.get("/orgs/AC/attention", &p.staff).await;
    assert_eq!(attention["waiting"], json!([]));
    assert_eq!(attention["runners"].as_array().unwrap().len(), 1);
    // Its health shows in the runners' list too.
    let (status, runners) = app.get("/orgs/AC/runners", &p.staff).await;
    assert_eq!(status, StatusCode::OK);
    let builder = runners
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "builder")
        .unwrap();
    assert_eq!(builder["health"]["cause"], "model_provider");
    assert_eq!(builder["health"]["detail"], "API Error: 529");
}
