//! Runners, jobs, artifacts, the stations each column runs in order, and the forge: an item's
//! whole life cycle.

mod common;

use common::{
    Org, PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, accepted, answer, artifact, file, kinds,
    lease, org, signed, spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_lifecycle::State;
use thrum_protocol::{FileRef, Link, LinkKind, Sha256, StationKind, Verdict};

async fn webhook(app: &TestApp, p: &Org, event: &str, body: Value) -> (StatusCode, Value) {
    let (bytes, signature) = signed(&p.webhook_secret, &body);
    app.post_raw(
        &format!("/forge/github/{}", p.key),
        &[
            ("x-github-event", event.to_owned()),
            ("x-hub-signature-256", signature),
        ],
        bytes,
    )
    .await
}

fn pull_request(action: &str, branch: &str, draft: bool, merged: bool) -> Value {
    json!({
        "action": action,
        "pull_request": {
            "html_url": "https://github.com/example/app/pull/7", "title": "Fix the totals",
            "draft": draft, "merged": merged, "head": { "ref": branch },
        },
    })
}

async fn skip(app: &TestApp, token: &str, station: &str, reason: &str) -> (StatusCode, Value) {
    app.post(
        "/items/AC-1/skip",
        token,
        json!({ "station": station, "reason": reason }),
    )
    .await
}

/// File AC-1 as the reporter and finish its triage with a pass.
async fn triaged(app: &TestApp, p: &Org) {
    file(app, p, &p.reporter, "Totals outside the box").await;
    let job = lease(app, &p.runner).await.expect("the triage job");
    let (status, body) = submit(app, &job, &artifact(&job.job, Verdict::Pass, TRIAGE_PASS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Staff approve AC-1's spec: it enters Build, where its build waits for a runner that may push.
async fn approve_spec(app: &TestApp, p: &Org) {
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["jobs"][0]["station"], "build");
}

fn pr() -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/app/pull/7".parse().unwrap(),
        title: None,
    }
}

/// AC-1's pull request opens for review and its check passes; the review is left running.
async fn reviewed(app: &TestApp, p: &Org) {
    webhook(
        app,
        p,
        "pull_request",
        pull_request("opened", "fix/AC-1", false, false),
    )
    .await;
    let check = lease(app, &p.builder).await.expect("the check");
    let mut pass = artifact(
        &check.job,
        Verdict::Pass,
        "## Gates\nall green\n\n## Diff summary\n1 file",
    );
    pass.links.push(pr());
    let (status, body) = submit(app, &check, &pass).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let review = lease(app, &p.runner).await.expect("the review");
    assert_eq!(review.job.station.kind, StationKind::Review);
}

/// AC-1 reaches Test: approved, reviewed and merged.
async fn on_stage(app: &TestApp, p: &Org) {
    accepted(app, p).await;
    approve_spec(app, p).await;
    reviewed(app, p).await;
    webhook(
        app,
        p,
        "pull_request",
        pull_request("closed", "fix/AC-1", false, true),
    )
    .await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn triage_pass_writes_the_contract_and_starts_the_plan(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    let leased = lease(&app, &p.runner).await.expect("a job");
    let job = &leased.job;
    assert_eq!(job.validate(), Ok(()));
    assert_eq!(job.station.kind, StationKind::Triage);
    assert_eq!((job.column, job.step), (State::Plan, 0));
    assert_eq!(job.item.key.to_string(), "AC-1");
    assert_eq!(job.item.context["page"], "/reports");
    assert!(job.station.instructions.contains("## Directive"));
    assert!(
        lease(&app, &p.runner).await.is_none(),
        "one job, leased once"
    );

    let (status, body) = submit(&app, &leased, &artifact(job, Verdict::Pass, TRIAGE_PASS)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "accepted": true, "flags": [] }));

    let item = app.item("AC-1", &p.reporter).await;
    assert_eq!(item["contract"]["directive"], "Totals fit their box.");
    assert_eq!(
        item["contract"]["verification"],
        "Open a statement at 390 px."
    );
    // The chat validated it; the plan, the column's next station, is queued.
    assert_eq!(item["state"], "plan");
    assert_eq!(
        kinds(&item),
        ["filed", "job_queued", "artifact", "job_queued"]
    );
    assert_eq!(item["timeline"][3]["data"]["station"], "plan");
    assert_eq!(item["stations"][0]["station"], "triage");
    assert_eq!(item["stations"][0]["verdict"], "pass");
    let entry = &item["timeline"][2];
    assert_eq!(entry["actor"]["kind"], "agent");
    assert_eq!(entry["data"]["verdict"], "pass");
    let artifact_id = entry["data"]["artifact_id"].as_str().unwrap();
    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!((plan.job.column, plan.job.step), (State::Plan, 1));

    let (status, doc) = app
        .get(&format!("/artifacts/{artifact_id}"), &p.reporter)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["schema"], "artifact/v2");
    let (status, _) = app
        .get(&format!("/artifacts/{artifact_id}"), &p.other_reporter)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // The job token died with the accepted artifact.
    let (status, _) = submit(&app, &leased, &artifact(job, Verdict::Pass, TRIAGE_PASS)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The plan passes: the item waits for staff's approval, in the same column.
    let (status, _) = submit(&app, &plan, &artifact(&plan.job, Verdict::Pass, PLAN_PASS)).await;
    assert_eq!(status, StatusCode::OK);
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "approval", "station": "plan", "on": "staff" })
    );
    assert_eq!(item["needs_you"], true);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn triage_questions_wait_for_the_reporter(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    let leased = lease(&app, &p.runner).await.unwrap();
    let body = "## Questions\n1. Which statement?\n2. Which browser?";
    let (status, _) = submit(
        &app,
        &leased,
        &artifact(&leased.job, Verdict::NeedsHuman, body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // The questions were the chat's; the reporter went quiet, so it waits for them in Plan.
    let item = app.item("AC-1", &p.reporter).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "reporter", "on": "reporter" })
    );
    assert_eq!(item["needs_you"], true);
    assert_eq!(kinds(&item), ["filed", "job_queued", "artifact"]);
    assert_eq!(item["moves"], json!([]));

    // Staff writing does not start it again; the reporter's answer does.
    app.post(
        "/items/AC-1/messages",
        &p.staff,
        json!({ "body": "Noted." }),
    )
    .await;
    assert!(
        app.item("AC-1", &p.staff).await["jobs"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let (status, message) = app
        .post(
            "/items/AC-1/messages",
            &p.reporter,
            json!({ "body": "The March statement, in Firefox." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    let item = app.item("AC-1", &p.reporter).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["jobs"][0]["station"], "triage");
    let again = lease(&app, &p.runner).await.unwrap();
    let conversation = again.job.conversation.as_ref().expect("a conversation");
    assert_eq!(conversation.idle_seconds, 600);
    assert_eq!(conversation.messages.len(), 2);
    assert_eq!(
        conversation.messages[1].body,
        "The March statement, in Firefox."
    );
    assert_eq!(again.job.station.kind, StationKind::Triage);
    assert_eq!(
        again.job.readable_artifacts.len(),
        1,
        "it may read the first triage"
    );
    let first = again.job.readable_artifacts[0];
    let (status, doc) = app
        .get(
            &format!("/runner/jobs/{}/artifacts/{first}", again.job.id),
            &again.token,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["verdict"], "needs_human");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_who_filed_the_item_answer_as_its_reporter(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.staff, "Staff found it").await;
    let leased = lease(&app, &p.runner).await.unwrap();
    let body = "## Questions\n1. Which import?";
    let (status, _) = submit(
        &app,
        &leased,
        &artifact(&leased.job, Verdict::NeedsHuman, body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        item["waiting"],
        json!({ "kind": "reporter", "on": "reporter" })
    );
    assert_eq!(
        item["needs_you"], true,
        "staff filed it: they are its reporter"
    );

    // Staff filed it, so staff are the reporter the chat waits for: their answer starts it.
    let (status, message) = app
        .post(
            "/items/AC-1/messages",
            &p.staff,
            json!({ "body": "The journal voucher import." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["jobs"][0]["station"], "triage");
    let again = lease(&app, &p.runner).await.unwrap();
    assert_eq!(again.job.station.kind, StationKind::Triage);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn refused_artifacts_and_uploaded_files(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;
    let leased = lease(&app, &p.runner).await.unwrap();

    // Malformed and mismatched, all reasons at once; the job stays leased.
    let mut bad = artifact(&leased.job, Verdict::Pass, "## Directive\nonly this");
    bad.item = "AC-99".parse().unwrap();
    bad.summary = String::new();
    let (status, body) = submit(&app, &leased, &bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let details: Vec<&str> = body["details"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d.as_str().unwrap())
        .collect();
    assert_eq!(
        details,
        [
            "summary is empty",
            "a triage artifact with verdict pass lacks the sections [\"Context\", \"Verification\", \"Severity\"]",
            "artifact is for AC-99, the job for AC-1",
        ]
    );
    let (status, body) = app
        .call(
            reqwest::Method::POST,
            &format!("/runner/jobs/{}/artifact", leased.job.id),
            &leased.token,
            Some(json!({ "schema": "artifact/v1" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    // A file the artifact names must have been uploaded for this job.
    let mut with_file = artifact(&leased.job, Verdict::Pass, TRIAGE_PASS);
    with_file.files.push(FileRef {
        name: "shot.png".to_owned(),
        media_type: "image/png".to_owned(),
        sha256: Sha256::of(b"PNG"),
        bytes: 3,
    });
    let (status, body) = submit(&app, &leased, &with_file).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        body["details"][0],
        "file \"shot.png\" was not uploaded for this job"
    );

    let (status, uploaded) = app
        .post_raw(
            &format!(
                "/runner/jobs/{}/files?name=shot.png&media_type=image/png",
                leased.job.id
            ),
            &[("authorization", format!("Bearer {}", leased.token))],
            b"PNG".to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{uploaded}");
    assert_eq!(uploaded["sha256"], Sha256::of(b"PNG").as_str());
    let (status, body) = submit(&app, &leased, &with_file).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-1", &p.staff).await;
    let id = item["timeline"][2]["data"]["artifact_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .http
        .get(format!("{}/api/v1/artifacts/{id}/files/shot.png", app.url))
        .bearer_auth(&p.reporter)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"PNG");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn runners_take_only_jobs_their_labels_cover(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await;

    approve_spec(&app, &p).await;
    let (status, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request("opened", "fix/AC-1-totals", false, false),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(item["column_stations"], json!(["check", "review"]));
    assert_eq!(item["jobs"][0]["station"], "check");
    assert_eq!(item["waiting"], Value::Null, "the check works on it");
    let moves: Vec<&str> = item["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["to"].as_str().unwrap())
        .collect();
    assert_eq!(moves, ["build", "test", "close", "ship"]);

    assert!(
        lease(&app, &p.runner).await.is_none(),
        "the check needs a build runner"
    );
    let check = lease(&app, &p.builder).await.expect("the check job");
    assert_eq!((check.job.column, check.job.step), (State::Review, 0));
    assert_eq!(
        check.job.item.links[0].url.as_str(),
        "https://github.com/example/app/pull/7"
    );

    // A paused runner gets nothing.
    let (_, runners) = app.get("/orgs/AC/runners", &p.staff).await;
    let laptop = runners
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "laptop")
        .unwrap()["id"]
        .clone();
    let (status, r) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/AC/runners/{}", laptop.as_str().unwrap()),
            &p.staff,
            Some(json!({ "paused": true })),
        )
        .await;
    assert_eq!((status, r["paused"].clone()), (StatusCode::OK, json!(true)));
    let (status, r) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/AC/runners/{}", laptop.as_str().unwrap()),
            &p.staff,
            Some(json!({ "labels": ["push", "build", "push"] })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["labels"], json!(["build", "push"]));
    assert_eq!(r["paused"], true, "labels leave the pause alone");
    let (status, _) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/AC/runners/{}", laptop.as_str().unwrap()),
            &p.staff,
            Some(json!({ "labels": ["Push"] })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    file(&app, &p, &p.reporter, "Two").await;
    assert!(lease(&app, &p.runner).await.is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_check_holds_until_staff_skip_it(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    approve_spec(&app, &p).await;
    webhook(
        &app,
        &p,
        "pull_request",
        pull_request("opened", "fix/AC-1", false, false),
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["jobs"][0]["station"], "check",
        "the build's run is moot"
    );

    let check = lease(&app, &p.builder).await.unwrap();
    let fail = "## Gates\nclippy: 3 warnings\n\n## Diff summary\n2 files";
    let mut a = artifact(&check.job, Verdict::Fail, fail);
    a.links.push(pr());
    let (status, body) = submit(&app, &check, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "check", "verdict": "fail", "on": "staff" })
    );
    assert!(
        item["jobs"].as_array().unwrap().is_empty(),
        "the review waits"
    );

    let (status, _) = skip(&app, &p.reporter, "check", "please").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = skip(&app, &p.staff, "check", " ").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = app
        .post(
            "/items/AC-1/skip",
            &p.staff,
            json!({ "station": "review", "reason": "x" }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "the review holds nothing");
    let (status, item) = skip(&app, &p.staff, "check", "lint only, fixed in a follow-up").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["waiting"], Value::Null);
    let tail: Vec<String> = kinds(&item).into_iter().rev().take(2).collect();
    assert_eq!(tail, ["job_queued", "skipped"]);
    let review = lease(&app, &p.runner).await.unwrap();
    assert_eq!(review.job.station.kind, StationKind::Review);
    assert_eq!((review.job.column, review.job.step), (State::Review, 1));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn new_commits_rerun_a_held_check_and_draft_goes_back_to_build(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    approve_spec(&app, &p).await;
    webhook(
        &app,
        &p,
        "pull_request",
        pull_request("opened", "fix/AC-1", false, false),
    )
    .await;
    let check = lease(&app, &p.builder).await.unwrap();
    submit(
        &app,
        &check,
        &artifact(&check.job, Verdict::Error, "## Error\nno disk"),
    )
    .await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"]["verdict"],
        "error"
    );

    webhook(
        &app,
        &p,
        "pull_request",
        pull_request("synchronize", "fix/AC-1", false, false),
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], Value::Null);
    let rerun = lease(&app, &p.builder).await.expect("the check runs again");
    assert_eq!(rerun.job.station.kind, StationKind::Check);

    webhook(
        &app,
        &p,
        "pull_request",
        pull_request("converted_to_draft", "fix/AC-1", true, false),
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    assert_eq!(item["jobs"][0]["station"], "build", "the build runs again");
    // The cancelled check's token no longer works.
    let (status, _) = submit(
        &app,
        &rerun,
        &artifact(&rerun.job, Verdict::Error, "## Error\nx"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_forge_carries_an_item_to_close(pool: PgPool) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let github = MockServer::start().await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    triaged(&app, &p).await;

    // Bad signature: refused before anything moves.
    let (status, _) = app
        .post_raw(
            "/forge/github/AC",
            &[
                ("x-github-event", "pull_request".to_owned()),
                ("x-hub-signature-256", "sha256=00".to_owned()),
            ],
            br#"{"action":"opened"}"#.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // A pull request before the spec is approved moves nothing: the forge never approves.
    let (_, body) = webhook(
        &app,
        &p,
        "pull_request",
        pull_request("opened", "fix/AC-1-totals", false, false),
    )
    .await;
    assert_eq!(
        body["items"][0]["ignored"],
        "no forge move leads from plan to review"
    );

    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    answer(&app, &p.runner, StationKind::Spec, Verdict::Pass, SPEC_PASS).await;
    approve_spec(&app, &p).await;
    reviewed(&app, &p).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "review");

    webhook(
        &app,
        &p,
        "pull_request",
        pull_request("closed", "fix/AC-1", false, true),
    )
    .await;
    let item = app.item("AC-1", &p.tester).await;
    assert_eq!(item["state"], "test");
    assert_eq!(item["links"][0]["kind"], "pull_request");
    let verify = lease(&app, &p.builder)
        .await
        .expect("verify needs stage access");
    assert_eq!(verify.job.station.kind, StationKind::Verify);
    let (status, _) = submit(
        &app,
        &verify,
        &artifact(
            &verify.job,
            Verdict::Pass,
            "## Steps\nOpened it.\n\n## Evidence\nFits.",
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let item = app.item("AC-1", &p.tester).await;
    assert_eq!(item["waiting"], json!({ "kind": "tester", "on": "tester" }));
    assert_eq!(item["needs_you"], true);

    // The tester passes it; the release note is written; the release closes it as done.
    let moves: Vec<&str> = item["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["to"].as_str().unwrap())
        .collect();
    assert_eq!(moves, ["ship", "build"]);
    let (status, item) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "ship");
    let release = lease(&app, &p.runner).await.unwrap();
    assert_eq!(release.job.station.kind, StationKind::Release);

    // The release's commits hold the pull request's merge commit, which the board asks
    // GitHub for: the merge event carried none.
    Mock::given(method("GET"))
        .and(path("/repos/example/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "closed", "merged_at": "2026-10-20T09:00:00Z", "merge_commit_sha": "c7c7",
        })))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "tag_name": "v1.2.0", "draft": false, "published_at": "2026-10-21T09:00:00Z",
              "html_url": "https://github.com/example/app/releases/tag/v1.2.0" },
            { "tag_name": "v1.1.0", "draft": false, "published_at": "2026-10-01T09:00:00Z",
              "html_url": "https://github.com/example/app/releases/tag/v1.1.0" },
        ])))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/compare/v1.1.0...v1.2.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "commits": [{ "sha": "c7c7" }] })),
        )
        .mount(&github)
        .await;
    let (_, body) = webhook(
        &app,
        &p,
        "release",
        json!({ "action": "published", "repository": { "full_name": "example/app" },
            "release": {
            "tag_name": "v1.2.0", "name": "1.2.0", "body": "Fixes OPS-3",
            "html_url": "https://github.com/example/app/releases/tag/v1.2.0" } }),
    )
    .await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1, "{body}");
    let item = app.item("AC-1", &p.reporter).await;
    assert_eq!(item["state"], "close");
    assert_eq!(item["outcome"], "done");
    assert_eq!(item["moves"], json!([]));
    assert!(
        item["jobs"].as_array().unwrap().is_empty(),
        "done needs no close note"
    );
    let states: Vec<String> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moved")
        .map(|e| {
            format!(
                "{}>{} by {}",
                e["data"]["from"].as_str().unwrap(),
                e["data"]["to"].as_str().unwrap(),
                e["actor"]["kind"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(
        states,
        [
            "plan>spec by staff",
            "spec>build by staff",
            "build>review by forge",
            "review>test by forge",
            "test>ship by tester",
            "ship>close by forge",
        ]
    );
    let released: Option<String> =
        sqlx::query_scalar("SELECT released_version FROM items WHERE key = 'AC-1'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(released.as_deref(), Some("v1.2.0"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_test_goes_back_to_build_with_the_testers_reason(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    on_stage(&app, &p).await;
    let (status, _) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "build" }))
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "failing needs a reason"
    );
    let (status, item) = app
        .post(
            "/items/AC-1/moves",
            &p.tester,
            json!({ "to": "build", "reason": "The totals still overflow at 360 px." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "build");
    assert_eq!(item["jobs"][0]["station"], "build");
    let (_, r) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    let rebuild = lease(&app, r["token"].as_str().unwrap())
        .await
        .expect("the build");
    assert_eq!(
        rebuild.job.feedback.as_deref(),
        Some("The totals still overflow at 360 px.")
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn closing_needs_a_reason_and_writes_why(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    let (status, _) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "close" }))
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "closing needs a reason"
    );
    let (status, item) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "duplicate of AC-4" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "close");
    assert_eq!(item["outcome"], "wont_do");
    let moved = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["kind"] == "moved")
        .unwrap();
    assert_eq!(moved["data"]["reason"], "duplicate of AC-4");
    assert_eq!(moved["data"]["outcome"], "wont_do");
    let close = lease(&app, &p.runner).await.expect("the close note");
    assert_eq!(close.job.station.kind, StationKind::Close);
    assert_eq!(close.job.feedback.as_deref(), Some("duplicate of AC-4"));
}

fn pull(n: u32) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: format!("https://github.com/example/app/pull/{n}")
            .parse()
            .unwrap(),
        title: Some(format!("#{n}")),
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn triage_and_plan_link_the_pull_requests_already_doing_the_work(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    // A crashed run proves nothing: its links are not kept.
    let job = lease(&app, &p.runner).await.expect("the triage");
    let mut crashed = artifact(&job.job, Verdict::Error, "## Error\nno disk");
    crashed.links.push(pull(238));
    let (status, body) = submit(&app, &job, &crashed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item("AC-1", &p.staff).await["links"], json!([]));

    let (status, body) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = lease(&app, &p.runner).await.expect("the triage again");
    let mut triaged = artifact(&job.job, Verdict::Pass, TRIAGE_PASS);
    triaged.links.push(pull(239));
    let (status, body) = submit(&app, &job, &triaged).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(
        plan.job.item.links,
        [pull(239)],
        "the plan reads what the triage found"
    );
    let mut planned = artifact(&plan.job, Verdict::Pass, PLAN_PASS);
    planned.links.extend([pull(239), pull(240)]);
    let (status, body) = submit(&app, &plan, &planned).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let item = app.item("AC-1", &p.staff).await;
    let urls: Vec<&str> = item["links"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        urls,
        [
            "https://github.com/example/app/pull/239",
            "https://github.com/example/app/pull/240"
        ]
    );
    assert_eq!(item["state"], "plan", "a linked pull request moves nothing");
}
