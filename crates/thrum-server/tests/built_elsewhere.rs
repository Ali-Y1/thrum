//! Staff move work built in a session of their own into Review from Plan or Spec,
//! naming its pull requests. One pull request: the item links it and its check starts. Several:
//! one part per pull request, stacked by branch in one repository. A draft holds its check until
//! it is ready; with `ready_after_build` the board marks it ready.

mod common;

use std::time::Duration;

use common::{
    Leased, Org, PLAN_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, lease, org, signed,
    submit,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Link, LinkKind, StationKind, Verdict};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const API_12: &str = "https://github.com/example/api/pull/12";
const API_13: &str = "https://github.com/example/api/pull/13";
const WEB_3: &str = "https://github.com/example/web/pull/3";

const GATES: &str = "## Gates\ncargo test: 3 passed\n\n## Diff summary\nOne file.";
const REVIEWED: &str = "## Findings\nNone.\n\n## Contracts\nUnchanged.";

/// A pull request as GitHub's REST API returns it, open.
fn pull(repository: &str, number: u64, head: &str, base: &str, draft: bool) -> Value {
    json!({
        "state": "open", "draft": draft, "merged": false, "node_id": format!("PR_node{number}"),
        "title": format!("feat: the work of #{number}"),
        "head": { "ref": head, "repo": { "full_name": repository } },
        "base": { "ref": base, "repo": { "default_branch": "main" } },
    })
}

async fn serve(github: &MockServer, repository: &str, number: u64, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/{repository}/pulls/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(github)
        .await;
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

async fn repositories(app: &TestApp, p: &Org) {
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
}

async fn project(app: &TestApp, p: &Org, body: Value) {
    let (status, project) = app
        .call(
            Method::PATCH,
            &format!("/orgs/{}/projects/main", p.key),
            &p.staff,
            Some(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
}

/// Staff move `key` into Review, saying `reason`.
async fn review(app: &TestApp, p: &Org, key: &str, reason: &str) -> (StatusCode, Value) {
    app.post(
        &format!("/items/{key}/moves"),
        &p.staff,
        json!({ "to": "review", "reason": reason }),
    )
    .await
}

fn timeline_of<'a>(item: &'a Value, kind: &str) -> Vec<&'a Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == kind)
        .collect()
}

fn links_of(item: &Value, kind: &str) -> Vec<String> {
    item["links"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|l| l["kind"] == kind)
        .map(|l| l["url"].as_str().unwrap().to_owned())
        .collect()
}

/// The queued or leased jobs of `key`, by station.
async fn open_jobs(app: &TestApp, key: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT j.station FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.status IN ('queued', 'leased') ORDER BY j.created_at",
    )
    .bind(key)
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

/// Lease the next job `runner` may take, which must be `station`'s on `key`.
async fn next(app: &TestApp, runner: &str, station: StationKind, key: &str) -> Leased {
    let leased = lease(app, runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job for {key}"));
    assert_eq!(leased.job.station.kind, station);
    assert_eq!(leased.job.item.key.to_string(), key);
    leased
}

/// Answer `leased` with `verdict`, linking `url`.
async fn pass(app: &TestApp, leased: &Leased, body: &str, url: &str) {
    let mut done = artifact(&leased.job, Verdict::Pass, body);
    done.links.push(Link {
        kind: LinkKind::PullRequest,
        url: url.parse().unwrap(),
        title: None,
    });
    let (status, answered) = submit(app, leased, &done).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
}

async fn webhook(app: &TestApp, p: &Org, action: &str, url: &str, merged: bool) {
    let body = json!({
        "action": action,
        "pull_request": {
            "html_url": url, "title": "feat: built in a session", "draft": false,
            "merged": merged, "head": { "ref": "feat/elsewhere" },
        },
    });
    let (bytes, signature) = signed(&p.webhook_secret, &body);
    let (status, answer) = app
        .post_raw(
            &format!("/forge/github/{}", p.key),
            &[
                ("x-github-event", "pull_request".to_owned()),
                ("x-hub-signature-256", signature),
            ],
            bytes,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

/// The board marks pull requests ready in the background: wait until `done` holds of `key`.
async fn until(app: &TestApp, p: &Org, key: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..100 {
        let item = app.item(key, &p.staff).await;
        if done(&item) {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{key} never got there: {}", app.item(key, &p.staff).await);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn work_built_elsewhere_enters_review_from_plan_or_spec_and_its_check_starts(pool: PgPool) {
    let github = MockServer::start().await;
    serve(
        &github,
        "example/api",
        12,
        pull("example/api", 12, "feat/totals", "main", false),
    )
    .await;
    serve(
        &github,
        "example/api",
        13,
        pull("example/api", 13, "feat/export", "main", false),
    )
    .await;
    let mut merged = pull("example/web", 4, "feat/old", "main", false);
    merged["state"] = json!("closed");
    merged["merged"] = json!(true);
    serve(&github, "example/web", 4, merged).await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let filed = file(&app, &p, &p.reporter, "Totals outside the box").await;
    assert_eq!(open_jobs(&app, "AC-1").await, ["triage"]);
    let staff_view = app.item("AC-1", &p.staff).await;
    let moves: Vec<&str> = staff_view["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["to"].as_str().unwrap())
        .collect();
    assert_eq!(moves, ["spec", "close", "review", "ship"], "{filed}");

    // A reason is required, it names a pull request in one of the project's repositories, and
    // only staff make the move.
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "plan → review needs a reason");
    let (status, body) = review(&app, &p, "AC-1", "Built in my session").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        "say which pull requests carry AC-1's work: a link, owner/name#12, or a repository's \
         name and number (api#12)"
    );
    let (status, body) = review(&app, &p, "AC-1", "See other/tool#2 and api#12").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "AC-1's pull requests cannot be reviewed");
    assert_eq!(
        body["details"],
        json!([
            "other/tool#2 is in none of the project's repositories (api, web): the check and \
             the review read only those"
        ])
    );
    // A pull request GitHub says is merged is shipped, not reviewed.
    let (status, body) = review(&app, &p, "AC-1", "web#4").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"],
        json!(["web#4 is merged already: ship AC-1 naming it instead"])
    );
    for who in [&p.reporter, &p.tester] {
        let (status, body) = app
            .post(
                "/items/AC-1/moves",
                who,
                json!({ "to": "review", "reason": "api#12" }),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "plan");

    // From Plan: the item links its pull request, the triage is cancelled, and the check starts
    // on the pull request's own branch, the reason as its feedback.
    let reason = "Built in a session: api#12.";
    let (status, item) = review(&app, &p, "AC-1", reason).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "review");
    assert_eq!(links_of(&item, "pull_request"), [API_12]);
    let moved = timeline_of(&item, "moved");
    assert_eq!(moved.last().unwrap()["actor"]["kind"], "staff");
    assert_eq!(
        moved.last().unwrap()["data"],
        json!({ "from": "plan", "to": "review", "reason": reason, "pull_requests": [API_12] })
    );
    assert_eq!(open_jobs(&app, "AC-1").await, ["check"]);
    let check = next(&app, &p.builder, StationKind::Check, "AC-1").await;
    assert_eq!(check.job.item.branch.as_deref(), Some("feat/totals"));
    assert_eq!(check.job.feedback.as_deref(), Some(reason));

    // The check and the review pass: it waits for staff to merge it, as any reviewed item.
    pass(&app, &check, GATES, API_12).await;
    let reviewed = next(&app, &p.runner, StationKind::Review, "AC-1").await;
    pass(&app, &reviewed, REVIEWED, API_12).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));

    // From Spec as well: the spec's run is cancelled.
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
    let (status, item) = app
        .post("/items/AC-2/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(open_jobs(&app, "AC-2").await, ["spec"]);
    let (status, item) = review(&app, &p, "AC-2", &format!("Done by hand in {API_13}")).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "review");
    assert_eq!(links_of(&item, "pull_request"), [API_13]);
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["data"]["from"],
        "spec"
    );
    assert_eq!(open_jobs(&app, "AC-2").await, ["check"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_draft_holds_the_check_until_it_is_ready_and_ready_after_build_marks_it(pool: PgPool) {
    let github = MockServer::start().await;
    serve(
        &github,
        "example/api",
        5,
        pull("example/api", 5, "feat/held", "main", true),
    )
    .await;
    serve(
        &github,
        "example/api",
        6,
        pull("example/api", 6, "feat/marked", "main", true),
    )
    .await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(body_partial_json(
            json!({ "variables": { "id": "PR_node6" } }),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": { "markPullRequestReadyForReview": { "pullRequest": { "isDraft": false } } },
        })))
        .mount(&github)
        .await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let held = "https://github.com/example/api/pull/5";
    let marked = "https://github.com/example/api/pull/6";

    // Without ready_after_build: the item is in Review, but its draft holds the check, and the
    // board leaves the pull request alone.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, item) = review(&app, &p, "AC-1", "api#5").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "review");
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["data"]["drafts"],
        json!([held])
    );
    assert!(open_jobs(&app, "AC-1").await.is_empty());
    assert_eq!(item["waiting"], Value::Null);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let marks = github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.url.path() == "/graphql")
        .count();
    assert_eq!(marks, 0, "nothing is marked without the setting");

    // GitHub says it is ready: the check starts.
    webhook(&app, &p, "ready_for_review", held, false).await;
    assert_eq!(open_jobs(&app, "AC-1").await, ["check"]);
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        timeline_of(&item, "forge").last().unwrap()["data"]["ignored"],
        Value::Null
    );
    // Said again, it starts nothing more.
    webhook(&app, &p, "ready_for_review", held, false).await;
    assert_eq!(open_jobs(&app, "AC-1").await, ["check"]);

    // With ready_after_build: staff moving it is the sign-off, and the board marks it ready.
    project(&app, &p, json!({ "ready_after_build": true })).await;
    file(&app, &p, &p.reporter, "Export the statement").await;
    let (status, item) = review(&app, &p, "AC-2", "api#6").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let item = until(&app, &p, "AC-2", |i| {
        !timeline_of(i, "marked_ready").is_empty() && !i["jobs"].as_array().unwrap().is_empty()
    })
    .await;
    assert_eq!(
        timeline_of(&item, "marked_ready")[0]["data"],
        json!({ "url": marked })
    );
    assert_eq!(item["state"], "review");
    assert_eq!(open_jobs(&app, "AC-2").await, ["check"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn several_pull_requests_split_the_item_into_parts_stacked_by_branch(pool: PgPool) {
    let github = MockServer::start().await;
    serve(
        &github,
        "example/api",
        12,
        pull("example/api", 12, "feat/a", "main", false),
    )
    .await;
    serve(
        &github,
        "example/api",
        13,
        pull("example/api", 13, "feat/b", "feat/a", false),
    )
    .await;
    serve(
        &github,
        "example/web",
        3,
        pull("example/web", 3, "feat/w", "main", false),
    )
    .await;
    Mock::given(method("PATCH"))
        .and(path("/repos/example/api/pulls/13"))
        .and(body_partial_json(json!({ "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&github)
        .await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    file(&app, &p, &p.reporter, "Journal voucher import").await;

    // Named upper part first: the stack is read from the branches, not from the order named.
    let reason = "Stack api#13 on api#12, and web#3";
    let (status, item) = review(&app, &p, "AC-1", reason).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    // The item follows its parts from Build; each part is in Review.
    assert_eq!(item["state"], "build");
    assert!(links_of(&item, "pull_request").is_empty());
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["data"],
        json!({ "from": "plan", "to": "build", "reason": reason,
                "pull_requests": [API_12, API_13, WEB_3] })
    );
    let split = timeline_of(&item, "split");
    let parts: Vec<(&str, &str, &Value)> = split[0]["data"]["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["key"].as_str().unwrap(),
                p["repository"].as_str().unwrap(),
                &p["waits"],
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            ("AC-1.1", "api", &json!([])),
            (
                "AC-1.2",
                "api",
                &json!([{ "key": "AC-1.1", "until": "stack" }])
            ),
            ("AC-1.3", "web", &json!([])),
        ]
    );
    let rows = item["parts"].as_array().unwrap();
    for (row, (title, url)) in rows.iter().zip([
        ("feat: the work of #12", API_12),
        ("feat: the work of #13", API_13),
        ("feat: the work of #3", WEB_3),
    ]) {
        assert_eq!(row["state"], "review", "{row}");
        assert_eq!(row["title"], title, "{row}");
        assert_eq!(row["pull_request"]["url"], url, "{row}");
        // Built elsewhere: the part stacked on another is not held for its build.
        assert_eq!(row["blocked"], false, "{row}");
    }
    assert_eq!(rows[1]["base"], "feat/a");
    let part = app.item("AC-1.2", &p.staff).await;
    assert_eq!(links_of(&part, "pull_request"), [API_13]);
    assert_eq!(
        timeline_of(&part, "filed")[0]["data"],
        json!({ "state": "review", "part_of": "AC-1", "number": 2, "pull_request": API_13 })
    );

    // Each part's check starts, on its own branch; the upper one reads its diff against the
    // branch it targets.
    for (key, branch, base) in [
        ("AC-1.1", "feat/a", None),
        ("AC-1.2", "feat/b", Some("feat/a")),
        ("AC-1.3", "feat/w", None),
    ] {
        assert_eq!(open_jobs(&app, key).await, ["check"], "{key}");
        let check = next(&app, &p.builder, StationKind::Check, key).await;
        assert_eq!(check.job.item.branch.as_deref(), Some(branch), "{key}");
        let repository = check
            .job
            .item
            .repositories
            .iter()
            .find(|r| r.base.is_some() || r.name == "api")
            .unwrap();
        assert_eq!(repository.base.as_deref(), base, "{key}");
    }
    assert!(open_jobs(&app, "AC-1").await.is_empty());

    // The lower part merges: it is in Test, and the board points the upper pull request at the
    // default branch, as for any stack; the item waits for its other parts.
    webhook(&app, &p, "closed", API_12, true).await;
    assert_eq!(app.item("AC-1.1", &p.staff).await["state"], "test");
    let upper = app.item("AC-1.2", &p.staff).await;
    assert_eq!(
        timeline_of(&upper, "retargeted")[0]["data"],
        json!({ "url": API_13, "by": "AC-1.1", "from": "feat/a", "to": "main" })
    );
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "build");
    webhook(&app, &p, "closed", API_13, true).await;
    webhook(&app, &p, "closed", WEB_3, true).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test");
    assert_eq!(open_jobs(&app, "AC-1").await, ["verify"]);
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stack_the_board_cannot_read_is_refused_and_one_per_repository_is_not(pool: PgPool) {
    let github = MockServer::start().await;
    // No token at all: GitHub cannot be read.
    let app = with_github(pool, &github, false).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    file(&app, &p, &p.reporter, "Journal voucher import").await;

    let (status, body) = review(&app, &p, "AC-1", "api#12 then api#13").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let why = "the board has neither a GitHub App installation on this repository's owner nor \
               a GitHub token (THRUM_GITHUB_WRITE_TOKEN)";
    assert_eq!(
        body["details"],
        json!([
            format!(
                "api#12: the board could not read its branch on GitHub ({why}), so it cannot \
                 tell what it stacks on in api"
            ),
            format!(
                "api#13: the board could not read its branch on GitHub ({why}), so it cannot \
                 tell what it stacks on in api"
            ),
        ])
    );
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "plan");

    // One per repository needs no branches: each part starts its check at once.
    let (status, item) = review(&app, &p, "AC-1", "api#12, web#3").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "build");
    for key in ["AC-1.1", "AC-1.2"] {
        assert_eq!(open_jobs(&app, key).await, ["check"], "{key}");
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_item_built_elsewhere_is_verified_in_a_session_and_staff_pass_it(pool: PgPool) {
    let github = MockServer::start().await;
    let app = with_github(pool, &github, false).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, item) = review(&app, &p, "AC-1", "api#12").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    webhook(&app, &p, "closed", API_12, true).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test");

    // Staff take the verification into their own session; its job says what there
    // is to run: no contract Verification and no approved spec.
    let (status, claimed) = app
        .post(
            "/items/AC-1/claim",
            &p.staff,
            json!({ "station": "verify" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    let job: thrum_protocol::Job = serde_json::from_value(claimed["job"].clone()).unwrap();
    assert_eq!(job.station.kind, StationKind::Verify);
    assert!(job.item.contract.is_none(), "{:?}", job.item.contract);
    assert!(!job.approved.contains_key(&StationKind::Spec));
    let leased = Leased {
        job,
        token: claimed["job_token"].as_str().unwrap().to_owned(),
    };
    let asked = artifact(
        &leased.job,
        Verdict::NeedsHuman,
        "## Steps\nNone: AC-1 has no Verification.\n\n## Evidence\nNothing run.\n\n\
         ## Handover\nWrite a Verification or test it yourself.",
    );
    let (status, body) = submit(&app, &leased, &asked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test");
    assert_eq!(item["waiting"]["kind"], "held");

    // Staff tested it themselves and pass it.
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "ship");
}

/// Answer the review job of `key` as failed, with one major finding.
async fn fail_review(app: &TestApp, runner: &str, key: &str) {
    let leased = next(app, runner, StationKind::Review, key).await;
    let mut a = artifact(
        &leased.job,
        Verdict::Fail,
        "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    );
    a.schema = thrum_protocol::ArtifactSchema::V3;
    a.findings = vec![thrum_protocol::Finding {
        severity: thrum_protocol::Severity::Major,
        repository: None,
        file: "src/totals.rs".to_owned(),
        line: Some(12),
        locations: Vec::new(),
        problem: "The sign is ignored.".to_owned(),
        fix: "Count it.".to_owned(),
        verification: None,
    }];
    let (status, body) = submit(app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Work built elsewhere has no approved spec. When its review fails in a project with
/// `auto_fix`, the build the fix loop queues says so (`fix_without_spec`), with the findings, the
/// pull request and its branch; its pass takes the item back to Review. Sent back with a reason
/// by a person it is such a fix too; with nothing said it is not, and neither is a build that
/// has its spec.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_fix_round_of_work_built_elsewhere_builds_without_a_spec(pool: PgPool) {
    let github = MockServer::start().await;
    serve(
        &github,
        "example/api",
        12,
        pull("example/api", 12, "feat/totals", "main", false),
    )
    .await;
    let app = with_github(pool, &github, true).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    project(&app, &p, json!({ "auto_fix": true })).await;
    // The build runs on a runner that may push.
    let (status, pusher) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{pusher}");
    let pusher = pusher["token"].as_str().unwrap().to_owned();
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, item) = review(&app, &p, "AC-1", "Built in a session: api#12.").await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let check = next(&app, &p.builder, StationKind::Check, "AC-1").await;
    assert!(!check.job.fix_without_spec, "a build's only");
    pass(&app, &check, GATES, API_12).await;
    fail_review(&app, &p.runner, "AC-1").await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build", "the fix loop sent it back");

    // The fix loop's build: no spec, and the job says it is a fix of what exists.
    let fix = next(&app, &pusher, StationKind::Build, "AC-1").await;
    assert!(fix.job.fix_without_spec);
    assert_eq!(fix.job.validate(), Ok(()));
    assert!(fix.job.approved.is_empty());
    assert_eq!(fix.job.item.branch.as_deref(), Some("feat/totals"));
    assert_eq!(
        fix.job
            .item
            .links
            .iter()
            .filter(|l| l.kind == LinkKind::PullRequest)
            .map(|l| l.url.to_string())
            .collect::<Vec<_>>(),
        [API_12]
    );
    let feedback = fix.job.feedback.as_deref().unwrap();
    assert!(feedback.contains("fix round 1 of 3"), "{feedback}");
    assert!(
        feedback.contains("- [major] src/totals.rs:12: The sign is ignored. Fix: Count it."),
        "{feedback}"
    );
    let stored: Value = sqlx::query_scalar("SELECT payload FROM jobs WHERE id = $1")
        .bind(fix.job.id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(stored["fix_without_spec"], true);
    // Its pass brings the item back to Review, where the check starts again.
    pass(
        &app,
        &fix,
        "## Changes\nThe sign counts.\n\n## Tests\n3 passed",
        API_12,
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(open_jobs(&app, "AC-1").await, ["check"]);

    // Staff send it back saying what to change: a fix as well.
    let (status, item) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "build", "reason": "Round the totals to two places." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let said = next(&app, &pusher, StationKind::Build, "AC-1").await;
    assert!(said.job.fix_without_spec);
    assert_eq!(
        said.job.feedback.as_deref(),
        Some("Round the totals to two places.")
    );
    pass(
        &app,
        &said,
        "## Changes\nRounded.\n\n## Tests\n3 passed",
        API_12,
    )
    .await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // Sent back with nothing said, the build has neither a spec nor anything to fix: the job
    // is not marked, and its runner refuses it as it refuses a first build without a spec.
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let silent = next(&app, &pusher, StationKind::Build, "AC-1").await;
    assert!(!silent.job.fix_without_spec);
    assert!(silent.job.approved.is_empty() && silent.job.feedback.is_none());

    // An item that went through Spec builds from its approved spec, feedback or not.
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
    for (to, spec) in [("spec", true), ("build", false)] {
        let (status, item) = app
            .post("/items/AC-2/moves", &p.staff, json!({ "to": to }))
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
        if spec {
            answer(
                &app,
                &p.runner,
                StationKind::Spec,
                Verdict::Pass,
                common::SPEC_PASS,
            )
            .await;
        }
    }
    let built = next(&app, &pusher, StationKind::Build, "AC-2").await;
    assert!(!built.job.fix_without_spec);
    assert!(built.job.approved.contains_key(&StationKind::Spec));
}
