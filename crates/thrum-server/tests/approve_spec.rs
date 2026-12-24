//! In a project whose staff approve specs only, a passing plan takes its item to Spec
//! by itself; in one with `ready_after_build`, the board marks a passing build's draft pull
//! requests ready for review on GitHub and the item moves to Review.

mod common;

use std::time::Duration;

use common::{
    Leased, Org, PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, accepted, answer, artifact, file,
    lease, org, submit,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, Decision, DecisionOption, Finding, Link, LinkKind, Severity, StationKind,
    Verdict,
};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PR: &str = "https://github.com/example/api/pull/5";
const READY_PR: &str = "https://github.com/example/api/pull/6";

async fn project(app: &TestApp, p: &Org, body: Value) -> Value {
    let (status, project) = app
        .call(
            Method::PATCH,
            &format!("/orgs/{}/projects/main", p.key),
            &p.staff,
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    project
}

async fn pusher(app: &TestApp, p: &Org) -> String {
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
}

fn timeline_of<'a>(item: &'a Value, kind: &str) -> Vec<&'a Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

fn link(url: &str) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: url.parse().unwrap(),
        title: None,
    }
}

/// Lease the next job `runner` may take, which must be `station`'s on `key`.
async fn next(app: &TestApp, runner: &str, station: StationKind, key: &str) -> Leased {
    let leased = lease(app, runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job"));
    assert_eq!(leased.job.station.kind, station);
    assert_eq!(leased.job.item.key.to_string(), key);
    leased
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_plan_takes_the_item_to_spec_when_staff_approve_specs_only(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;

    // As before (the default): the plan waits for staff to approve it.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    let first = app.item("AC-1", &p.staff).await;
    assert_eq!(first["state"], "plan");
    assert_eq!(first["waiting"]["kind"], "approval");
    assert_eq!(first["jobs"], json!([]));

    // Off: the plan's pass moves the item on, the board's move, and approves nothing.
    let set = project(&app, &p, json!({ "approve_plans": false })).await;
    assert_eq!(set["approve_plans"], false);
    file(&app, &p, &p.reporter, "Export the statement").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    let plan_id = latest_artifact_id(&app, &p, "AC-2", "plan").await;
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["state"], "spec", "{item}");
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(last["actor"]["kind"], "system");
    assert_eq!(
        last["data"],
        json!({ "from": "plan", "to": "spec", "plan": plan_id, "approve_plans": false })
    );
    assert_eq!(item["approved"], json!({}));

    // The spec reads the plan as the latest that passed: staff approved none.
    let spec = next(&app, &p.runner, StationKind::Spec, "AC-2").await;
    assert!(spec.job.approved.is_empty(), "{:?}", spec.job.approved);
    let (status, body) = submit(&app, &spec, &artifact(&spec.job, Verdict::Pass, SPEC_PASS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "approval");
    assert_eq!(item["waiting"]["station"], "spec");

    // Sent back to Plan, the plan runs again and moves on again on its next pass.
    let (status, item) = app
        .post(
            "/items/AC-2/moves",
            &p.staff,
            json!({ "to": "plan", "reason": "Plan the CSV only" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    assert_eq!(app.item("AC-2", &p.staff).await["state"], "spec");
    // AC-1, planned before, still waits for staff.
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "plan");
}

/// The id of `key`'s latest artifact from `station`, as the item lists it.
async fn latest_artifact_id(app: &TestApp, p: &Org, key: &str, station: &str) -> String {
    let item = app.item(key, &p.staff).await;
    item["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == station)
        .unwrap_or_else(|| panic!("no {station} on {key}: {item}"))["artifact_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_plan_that_asks_staff_waits_for_them_when_they_approve_specs_only(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    project(&app, &p, json!({ "approve_plans": false })).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let plan = next(&app, &p.runner, StationKind::Plan, "AC-1").await;
    let mut asked = artifact(&plan.job, Verdict::Pass, PLAN_PASS);
    asked.schema = ArtifactSchema::V3;
    asked.decisions = vec![Decision {
        id: "header-scope".to_owned(),
        question: "Fix the PDF header too?".to_owned(),
        why: None,
        options: ["Yes, both", "Screen only"]
            .iter()
            .enumerate()
            .map(|(i, l)| DecisionOption {
                label: (*l).to_owned(),
                effect: None,
                recommended: i == 0,
            })
            .collect(),
        other: false,
        answered: None,
    }];
    let (status, body) = submit(&app, &plan, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["waiting"]["kind"], "approval");

    // Staff answer, which moves nothing, then approve it as before.
    let id = item["decisions"][0]["id"].as_str().unwrap().to_owned();
    let (status, item) = app
        .post(
            &format!("/items/AC-1/decisions/{id}/answer"),
            &p.staff,
            json!({ "choice": 1 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "plan");
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(last["actor"]["kind"], "staff");
    assert!(last["data"]["approved"]["plan"].is_string(), "{last}");
}

/// A GitHub that reads pull requests 5 (a draft) and 6 (ready), and answers the GraphQL
/// mutation for 5 with `answer`.
async fn github(answer: Value) -> MockServer {
    let github = MockServer::start().await;
    for (number, draft) in [(5, true), (6, false)] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/example/api/pulls/{number}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "state": "open", "draft": draft, "node_id": format!("PR_node{number}"),
            })))
            .mount(&github)
            .await;
    }
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_partial_json(
            json!({ "variables": { "id": "PR_node5" } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(&github)
        .await;
    github
}

async fn with_github(pool: PgPool, github: &MockServer, token: bool) -> TestApp {
    let uri = github.uri();
    common::spawn_with(pool, move |c| {
        c.github_api = uri;
        if token {
            c.vars
                .insert("THRUM_GITHUB_WRITE_TOKEN".to_owned(), "gh-write".to_owned());
        }
    })
    .await
}

const MARKED: &str =
    r#"{ "data": { "markPullRequestReadyForReview": { "pullRequest": { "isDraft": false } } } }"#;

async fn pass_build(app: &TestApp, runner: &str, urls: &[&str]) {
    let leased = next(app, runner, StationKind::Build, "AC-1").await;
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\n3 passed",
    );
    built.links.extend(urls.iter().map(|u| link(u)));
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// The board marks pull requests ready in the background: wait until `done` holds of AC-1.
async fn until(app: &TestApp, p: &Org, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let item = app.item("AC-1", &p.staff).await;
        if done(&item) {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("AC-1 never got there: {}", app.item("AC-1", &p.staff).await);
}

/// AC-1 in Build, its spec approved, its build queued for a runner that may push.
async fn in_build(app: &TestApp, p: &Org) -> String {
    let builder = pusher(app, p).await;
    accepted(app, p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    builder
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_build_marks_its_draft_pull_requests_ready_and_the_item_moves_to_review(
    pool: PgPool,
) {
    let github = github(serde_json::from_str(MARKED).unwrap()).await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    let set = project(
        &app,
        &p,
        json!({ "ready_after_build": true, "auto_fix": true }),
    )
    .await;
    assert_eq!(set["ready_after_build"], true);
    let builder = in_build(&app, &p).await;
    pass_build(&app, &builder, &[PR, READY_PR]).await;

    let item = until(&app, &p, |i| i["state"] == "review").await;
    // Only the draft is marked; the ready one records nothing.
    let marked = timeline_of(&item, "marked_ready");
    assert_eq!(marked.len(), 1, "{item}");
    assert_eq!(marked[0]["actor"]["kind"], "system");
    assert_eq!(marked[0]["data"], json!({ "url": PR }));
    assert!(timeline_of(&item, "mark_ready_failed").is_empty());
    assert!(timeline_of(&item, "mark_ready_skipped").is_empty());
    // It moved as GitHub's ready_for_review moves it: the forge's move, the check first.
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(last["actor"]["kind"], "forge");
    assert_eq!(last["data"], json!({ "from": "build", "to": "review" }));
    let forge = timeline_of(&item, "forge");
    assert_eq!(
        forge.last().unwrap()["data"],
        json!({ "event": "pull_request.ready_for_review", "url": PR, "ignored": null,
                "via": "board" })
    );
    let check = next(&app, &builder, StationKind::Check, "AC-1").await;

    // The fix loop takes it back to Review itself: nothing is marked again.
    let mut checked = artifact(
        &check.job,
        Verdict::Pass,
        "## Gates\ncargo test: 3 passed\n\n## Diff summary\nOne file.",
    );
    checked.links.push(link(PR));
    let (status, body) = submit(&app, &check, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let review = next(&app, &p.runner, StationKind::Review, "AC-1").await;
    let mut failed = artifact(
        &review.job,
        Verdict::Fail,
        "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    );
    failed.schema = ArtifactSchema::V3;
    failed.findings = vec![Finding {
        severity: Severity::Major,
        repository: None,
        file: "src/profit.rs".to_owned(),
        line: Some(12),
        locations: Vec::new(),
        problem: "A major problem.".to_owned(),
        fix: "Do the right thing.".to_owned(),
        verification: None,
    }];
    let (status, body) = submit(&app, &review, &failed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");
    pass_build(&app, &builder, &[PR]).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["data"],
        json!({ "from": "build", "to": "review", "auto_fix": { "round": 1 } })
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let graphql = github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/graphql")
        .count();
    assert_eq!(graphql, 1, "marked once");
    assert_eq!(
        timeline_of(&app.item("AC-1", &p.staff).await, "marked_ready").len(),
        1
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_the_setting_nothing_is_marked_and_a_refusal_is_on_the_timeline(pool: PgPool) {
    let refused = json!({ "data": null, "errors": [
        { "type": "FORBIDDEN", "message": "Resource not accessible by integration" },
    ] });
    let github = github(refused).await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;

    // Off (the default): the build passes, GitHub is not asked, the item waits in Build.
    let builder = in_build(&app, &p).await;
    pass_build(&app, &builder, &[PR]).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    assert!(timeline_of(&item, "marked_ready").is_empty());
    assert!(github.received_requests().await.unwrap().is_empty());

    // On: GitHub refuses, and the item says so and stays in Build; a link that is no GitHub
    // pull request cannot be marked either.
    project(&app, &p, json!({ "ready_after_build": true })).await;
    let (status, item) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "build", "feedback": "Again" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let elsewhere = "https://git.example.com/example/api/-/merge_requests/3";
    pass_build(&app, &builder, &[PR, elsewhere]).await;
    let item = until(&app, &p, |i| {
        !timeline_of(i, "mark_ready_failed").is_empty()
    })
    .await;
    assert_eq!(
        timeline_of(&item, "mark_ready_failed")[0]["data"],
        json!({ "url": PR,
                "error": "GitHub refused to mark it ready: Resource not accessible by integration" })
    );
    assert_eq!(
        timeline_of(&item, "mark_ready_skipped")[0]["data"]["url"],
        elsewhere
    );
    assert_eq!(item["state"], "build");
    assert!(timeline_of(&item, "marked_ready").is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_a_github_token_the_item_says_why_its_pull_request_was_not_marked(pool: PgPool) {
    let github = github(serde_json::from_str(MARKED).unwrap()).await;
    let app = with_github(pool, &github, false).await;
    let p = org(&app).await;
    project(&app, &p, json!({ "ready_after_build": true })).await;
    let builder = in_build(&app, &p).await;
    pass_build(&app, &builder, &[PR]).await;
    let item = until(&app, &p, |i| {
        !timeline_of(i, "mark_ready_skipped").is_empty()
    })
    .await;
    let skipped = &timeline_of(&item, "mark_ready_skipped")[0]["data"];
    assert_eq!(skipped["url"], PR);
    assert!(
        skipped["reason"]
            .as_str()
            .unwrap()
            .contains("neither a GitHub App installation"),
        "{skipped}"
    );
    assert_eq!(item["state"], "build");
    assert!(github.received_requests().await.unwrap().is_empty());
}

/// AC-17.3's case: staff send an item back from Review to Build while its pull request stays
/// ready for review. GitHub sends no `ready_for_review` when the build passes again, so the
/// board moves the item to Review itself, as the event would.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_build_whose_pull_requests_are_ready_already_returns_to_review(pool: PgPool) {
    let github = github(serde_json::from_str(MARKED).unwrap()).await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    project(&app, &p, json!({ "ready_after_build": true })).await;
    let builder = in_build(&app, &p).await;
    pass_build(&app, &builder, &[READY_PR]).await;
    let item = until(&app, &p, |i| i["state"] == "review").await;
    assert_eq!(
        timeline_of(&item, "already_ready")[0]["data"],
        json!({ "urls": [READY_PR] })
    );
    let moved = timeline_of(&item, "moved");
    assert_eq!(moved.last().unwrap()["actor"]["kind"], "forge");
    next(&app, &builder, StationKind::Check, "AC-1").await;

    // Staff send it back with a reason; the pull request stays ready on GitHub.
    let (status, item) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "build", "reason": "CI failed on the style ratchet" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "build");
    pass_build(&app, &builder, &[READY_PR]).await;
    let item = until(&app, &p, |i| i["state"] == "review").await;
    assert_eq!(timeline_of(&item, "already_ready").len(), 2, "{item}");
    let last = timeline_of(&item, "moved").last().cloned().unwrap();
    assert_eq!(last["actor"]["kind"], "forge");
    assert_eq!(last["data"], json!({ "from": "build", "to": "review" }));
    next(&app, &builder, StationKind::Check, "AC-1").await;
    assert!(timeline_of(&item, "marked_ready").is_empty());
    let graphql = github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/graphql")
        .count();
    assert_eq!(graphql, 0, "nothing to mark");
}

/// A draft the board cannot mark keeps its item in Build even when another of its pull
/// requests is ready already.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_draft_the_board_cannot_mark_keeps_the_item_in_build(pool: PgPool) {
    let refused = json!({ "data": null, "errors": [{ "message": "Resource not accessible" }] });
    let github = github(refused).await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    project(&app, &p, json!({ "ready_after_build": true })).await;
    let builder = in_build(&app, &p).await;
    pass_build(&app, &builder, &[PR, READY_PR]).await;
    until(&app, &p, |i| {
        !timeline_of(i, "mark_ready_failed").is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    assert!(timeline_of(&item, "already_ready").is_empty());
}
