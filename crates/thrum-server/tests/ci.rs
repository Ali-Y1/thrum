//! A pull request's failed CI is rerun once per head commit and workflow; a second
//! failure is on the item's timeline with its jobs and on its wait for a merge; a credential
//! that may not rerun is said once.

mod common;

use common::{TestApp, file, org, signed};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PULL: &str = "https://github.com/example/app/pull/3";

fn run(head: &str, conclusion: &str, attempt: i64) -> Value {
    json!({
        "action": "completed",
        "workflow_run": {
            "id": 77, "workflow_id": 5, "name": "CI", "head_sha": head,
            "conclusion": conclusion, "run_attempt": attempt,
            "html_url": "https://github.com/example/app/actions/runs/77",
            "pull_requests": [{ "number": 3, "head": { "ref": "thrum/ac-1", "sha": head },
                                "base": { "ref": "main", "sha": "000" } }],
        },
        "repository": { "full_name": "example/app", "html_url": "https://github.com/example/app" },
    })
}

async fn deliver(app: &TestApp, secret: &str, body: &Value) -> Value {
    let (bytes, signature) = signed(secret, body);
    let (status, answer) = app
        .post_raw(
            "/forge/github/AC",
            &[
                ("x-github-event", "workflow_run".to_owned()),
                ("x-hub-signature-256", signature),
            ],
            bytes,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

fn timeline_of(item: &Value, kind: &str) -> Vec<Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .cloned()
        .collect()
}

/// AC-1 stands in Review on pull request 3, its check and review passed: it waits for the merge.
async fn waiting_for_merge(app: &TestApp) {
    app.sql(&format!(
        "INSERT INTO item_links (item_id, kind, url, title) \
         SELECT id, 'pull_request', '{PULL}', 'fix(statement): grow the box' FROM items \
         WHERE key = 'AC-1'"
    ))
    .await;
    for sql in [
        "UPDATE items SET state = 'review' WHERE key = 'AC-1'",
        "UPDATE jobs SET status = 'cancelled' WHERE status IN ('queued', 'leased')",
        "INSERT INTO events (item_id, kind, actor_kind, data) \
         SELECT id, 'moved', 'staff', '{\"from\": \"build\", \"to\": \"review\"}' FROM items \
         WHERE key = 'AC-1'",
        "INSERT INTO events (item_id, kind, actor_kind, data) \
         SELECT id, 'artifact', 'agent', jsonb_build_object('station', s, 'verdict', 'pass') \
         FROM items, unnest(ARRAY['check', 'review']) AS s WHERE key = 'AC-1'",
    ] {
        app.sql(sql).await;
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_ci_run_is_rerun_once_and_a_second_failure_shown(pool: PgPool) {
    let github = MockServer::start().await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    waiting_for_merge(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    Mock::given(method("POST"))
        .and(path("/repos/example/app/actions/runs/77/rerun-failed-jobs"))
        .respond_with(ResponseTemplate::new(201))
        .expect(1)
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/actions/runs/77/jobs"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "jobs": [
            { "name": "test (ubuntu)", "conclusion": "failure" },
            { "name": "lint", "conclusion": "success" },
        ] })))
        .mount(&github)
        .await;

    // The first failure on this head: rerun once, said on the timeline.
    deliver(&app, &p.webhook_secret, &run("abc123", "failure", 1)).await;
    let item = app.item("AC-1", &p.staff).await;
    let reran = timeline_of(&item, "ci_rerun");
    assert_eq!(reran.len(), 1, "{item}");
    assert_eq!(reran[0]["data"]["workflow"], "CI");
    assert_eq!(reran[0]["data"]["url"], PULL);
    // GitHub delivering it twice is one failure.
    deliver(&app, &p.webhook_secret, &run("abc123", "failure", 1)).await;
    assert!(timeline_of(&app.item("AC-1", &p.staff).await, "ci_failed").is_empty());

    // It fails again: the jobs that failed, on the timeline and on the wait for the merge.
    deliver(&app, &p.webhook_secret, &run("abc123", "failure", 2)).await;
    let item = app.item("AC-1", &p.staff).await;
    let failed = timeline_of(&item, "ci_failed");
    assert_eq!(failed.len(), 1, "{item}");
    assert_eq!(failed[0]["data"]["jobs"], json!(["test (ubuntu)"]));
    assert_eq!(failed[0]["data"]["attempt"], 2);
    assert_eq!(
        item["waiting"],
        json!({ "kind": "merge", "ci_failed": ["test (ubuntu)"], "on": "staff" })
    );
    assert_eq!(item["needs_you"], true);
    // Reporters see none of it.
    let seen = app.item("AC-1", &p.reporter).await;
    assert!(timeline_of(&seen, "ci_failed").is_empty());
    assert!(timeline_of(&seen, "ci_rerun").is_empty());
    // A third failure reruns nothing and says nothing more.
    deliver(&app, &p.webhook_secret, &run("abc123", "failure", 3)).await;
    assert_eq!(
        timeline_of(&app.item("AC-1", &p.staff).await, "ci_failed").len(),
        1
    );
    // Someone reran it and it passed: the failure no longer stands.
    deliver(&app, &p.webhook_secret, &run("abc123", "success", 4)).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    // A run on a commit that is not the pull request's head changes nothing.
    let mut old = run("abc123", "failure", 1);
    old["workflow_run"]["head_sha"] = json!("0ld");
    let answer = deliver(&app, &p.webhook_secret, &old).await;
    assert_eq!(answer["items"], json!([]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_credential_that_may_not_rerun_is_said_once(pool: PgPool) {
    let github = MockServer::start().await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    waiting_for_merge(&app).await;
    Mock::given(method("POST"))
        .and(path("/repos/example/app/actions/runs/77/rerun-failed-jobs"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({ "message": "Resource not accessible by integration" })),
        )
        .expect(2)
        .mount(&github)
        .await;
    deliver(&app, &p.webhook_secret, &run("abc123", "failure", 1)).await;
    deliver(&app, &p.webhook_secret, &run("def456", "failure", 1)).await;
    let (_, events) = app
        .get("/orgs/AC/events?kind=ci_rerun_unavailable", &p.staff)
        .await;
    let events = events.as_array().unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        events[0]["data"]["reason"]
            .as_str()
            .unwrap()
            .contains("403"),
        "{events:?}"
    );
    let item = app.item("AC-1", &p.staff).await;
    assert!(timeline_of(&item, "ci_rerun").is_empty());
    assert!(timeline_of(&item, "ci_rerun_failed").is_empty());
}
