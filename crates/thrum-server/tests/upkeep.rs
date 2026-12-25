//! Upkeep: staff start one or schedule it; it is a board task for a runner that says
//! it runs upkeeps, handed the repositories and the features; it reports once, and a changed one
//! links the draft pull request it opened.

mod common;

use common::{TestApp, org};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn lease_task(app: &TestApp, runner: &str, upkeeps: bool) -> Option<Value> {
    let (status, body) = app
        .post(
            "/runner/lease",
            runner,
            json!({ "tasks": true, "upkeeps": upkeeps, "flows": true }),
        )
        .await;
    match status {
        StatusCode::NO_CONTENT => None,
        StatusCode::OK => Some(body),
        other => panic!("lease answered {other}: {body}"),
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_upkeep_reports_once_and_links_its_draft_pull_request(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let base = format!("/orgs/{}/projects/main/feature-map", p.key);

    // No repository on GitHub: nothing to open a pull request in.
    let (status, refused) = app
        .post(&format!("{base}/upkeeps"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, _) = app
        .post(
            &format!("/orgs/{}/projects/main/repositories", p.key),
            &p.staff,
            json!({ "name": "api", "url": "https://github.com/example/api" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // Its settings are the survey's type, checked the same way, kept apart.
    let (status, bad) = app
        .put(
            &format!("{base}/upkeep"),
            &p.staff,
            json!({ "schedule": "* * * * *" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    let (status, set) = app
        .put(
            &format!("{base}/upkeep"),
            &p.staff,
            json!({ "schedule": "0 6 * * 1", "max_turns": 80, "runner_labels": [] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["settings"]["max_turns"], 80);
    assert!(set["next_at"].is_string());
    let (_, survey) = app.get(&base, &p.staff).await;
    assert_eq!(
        survey["survey"]["settings"]["max_turns"], 150,
        "the survey's stand"
    );

    let (status, run) = app
        .post(&format!("{base}/upkeeps"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    assert_eq!(run["status"], "queued");
    assert_eq!(run["started_by"], "sam@board.example");
    let (status, _) = app
        .post(&format!("{base}/upkeeps"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // A runner that does not say it runs upkeeps gets none.
    assert!(lease_task(&app, &p.runner, false).await.is_none());
    let leased = lease_task(&app, &p.runner, true).await.expect("the upkeep");
    let task = &leased["task"];
    assert_eq!(task["kind"], "feature_upkeep");
    assert_eq!(task["payload"]["repositories"][0]["github"], "example/api");
    assert!(
        task["payload"]["instructions"]
            .as_str()
            .unwrap()
            .contains("you may edit only files under `.thrum/features/`")
    );
    let token = leased["task_token"].as_str().unwrap().to_owned();
    let id = task["id"].as_str().unwrap().to_owned();

    // A report that does not hold says every problem; one that does is kept once.
    let (status, refused) = app
        .post(
            &format!("/runner/tasks/{id}/upkeep"),
            &token,
            json!({ "outcome": "changed", "summary": "Fixed." }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let pr = "https://github.com/example/api/pull/9";
    let report = json!({
        "outcome": "changed", "summary": "Two routes moved; one feature added.",
        "report": "## Drift\n- `/invoices/new` is `/e/invoices/edit/new`.",
        "pull_requests": [{ "repository": "api", "url": pr,
                            "branch": "thrum/features-upkeep-2026-11-20" }],
        "findings": [{ "feature": "issue-invoice", "text": "Save as draft answers 500.",
                       "source": "src/invoices/save.rs" }],
    });
    let (status, kept) = app
        .post(
            &format!("/runner/tasks/{id}/upkeep"),
            &token,
            report.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["outcome"], "changed");
    let (status, _) = app
        .post(&format!("/runner/tasks/{id}/upkeep"), &token, report)
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post(
            &format!("/runner/tasks/{id}/finish"),
            &token,
            json!({ "cost_usd_micros": 1_200_000 }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, runs) = app.get(&format!("{base}/upkeeps"), &p.staff).await;
    assert_eq!(runs[0]["status"], "done");
    assert_eq!(runs[0]["outcome"], "changed");
    assert_eq!(runs[0]["pull_requests"][0]["url"], pr);
    assert_eq!(runs[0]["findings"][0]["source"], "src/invoices/save.rs");
    assert_eq!(runs[0]["cost_usd_micros"], 1_200_000);
    assert!(runs[0].get("report").is_none());
    let (_, one) = app
        .get(
            &format!("/feature-upkeeps/{}", runs[0]["id"].as_str().unwrap()),
            &p.staff,
        )
        .await;
    assert!(one["report"].as_str().unwrap().contains("## Drift"));
    let (status, _) = app
        .get(
            &format!("/feature-upkeeps/{}", runs[0]["id"].as_str().unwrap()),
            &p.tester,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The features page shows it.
    let (_, features) = app.get(&format!("{base}/features"), &p.staff).await;
    assert_eq!(features["upkeep"]["last"]["outcome"], "changed");
    assert_eq!(features["upkeep"]["settings"]["max_turns"], 80);
}
