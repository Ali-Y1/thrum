//! What became of each review finding: recorded when the review is accepted, judged
//! against GitHub once its pull request ends, marked wrong by staff, counted in Insights.

mod common;

use base64::Engine as _;
use common::{Leased, Org, TestApp, accepted, artifact, lease, org, signed, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, Finding, Link, LinkKind, Location, PullRead, Severity, StationKind, Verdict,
};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PR: &str = "https://github.com/example/api/pull/5";
const WEB_PR: &str = "https://github.com/example/web/pull/6";
const REVIEWED: &str = "1111111111111111111111111111111111111111";
const FINAL: &str = "2222222222222222222222222222222222222222";
const FILE: &str = "src/profit.rs";
const BEFORE: &str = "fn a() {}\nfn b() {}\nfn c() {}\nlet x = 1;\nfn d() {}\nfn e() {}\n\
                      fn f() {}\nfn g() {}\nfn h() {}\nlet y = 2;\nfn i() {}\nfn j() {}\n";
const AFTER: &str = "fn a() {}\nfn b() {}\nfn c() {}\nlet x = 1 + 1;\nfn d() {}\nfn e() {}\n\
                     fn f() {}\nfn g() {}\nfn h() {}\nlet y = 2;\nfn i() {}\nfn j() {}\n";

async fn with_github(pool: PgPool, github: &MockServer) -> TestApp {
    let uri = github.uri();
    common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-read".to_owned());
    })
    .await
}

async fn repositories(app: &TestApp, p: &Org) {
    for (name, url) in [
        ("api", "https://github.com/example/api"),
        ("web", "https://github.com/example/web"),
    ] {
        let (status, body) = app
            .post(
                &format!("/orgs/{}/projects/main/repositories", p.key),
                &p.staff,
                json!({ "name": name, "url": url }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

async fn next(app: &TestApp, runner: &str, station: StationKind) -> Leased {
    let leased = lease(app, runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job"));
    assert_eq!(leased.job.station.kind, station);
    leased
}

fn pr_link(url: &str) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: url.parse().unwrap(),
        title: None,
    }
}

/// AC-1, filed by Acme's reporter, built with pull request 5 and in Review with its check
/// passed, its review queued.
async fn in_review(app: &TestApp) -> Org {
    let p = org(app).await;
    repositories(app, &p).await;
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let builder = r["token"].as_str().unwrap().to_owned();
    accepted(app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let leased = next(app, &builder, StationKind::Build).await;
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\nok",
    );
    built.links.push(pr_link(PR));
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let leased = next(app, &builder, StationKind::Check).await;
    let mut checked = artifact(
        &leased.job,
        Verdict::Pass,
        "## Gates\ncargo test: ok\n\n## Diff summary\nOne file.",
    );
    checked.links.push(pr_link(PR));
    let (status, body) = submit(app, &leased, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    p
}

fn finding(severity: Severity, repository: Option<&str>, line: Option<u32>) -> Finding {
    Finding {
        severity,
        repository: repository.map(str::to_owned),
        file: FILE.to_owned(),
        line,
        locations: Vec::new(),
        problem: format!("A {severity} problem."),
        fix: "Do the right thing.".to_owned(),
        verification: None,
    }
}

fn read(url: &str, repository: &str, head: &str) -> PullRead {
    PullRead {
        url: url.parse().unwrap(),
        repository: repository.to_owned(),
        head_sha: head.to_owned(),
        base: "main".to_owned(),
        contract_files: None,
    }
}

/// Answer the queued review with `findings`, having read `reads`.
async fn review(app: &TestApp, p: &Org, findings: Vec<Finding>, reads: Vec<PullRead>) {
    let leased = next(app, &p.runner, StationKind::Review).await;
    let verdict = if findings.iter().any(|f| f.severity.blocks()) {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    let mut a = artifact(
        &leased.job,
        verdict,
        "## Findings\nListed.\n\n## Contracts\nUnchanged.",
    );
    a.schema = ArtifactSchema::V3;
    a.findings = findings;
    a.pull_requests = reads;
    let (status, body) = submit(app, &leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn rerun_review(app: &TestApp, p: &Org) {
    let (status, body) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "review", "feedback": "Again." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn findings(app: &TestApp, p: &Org) -> Vec<Value> {
    let (status, list) = app.get("/items/AC-1/review-findings", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    list.as_array().unwrap().clone()
}

fn outcomes(list: &[Value]) -> Vec<(i64, String, String)> {
    list.iter()
        .map(|f| {
            (
                f["ordinal"].as_i64().unwrap(),
                f["outcome"].as_str().unwrap().to_owned(),
                f["basis"].as_str().unwrap_or("-").to_owned(),
            )
        })
        .collect()
}

async fn webhook(app: &TestApp, p: &Org, action: &str, merged: bool) {
    let body = json!({
        "action": action,
        "pull_request": {
            "html_url": PR, "title": "fix: profit", "draft": false, "merged": merged,
            "merge_commit_sha": if merged { FINAL } else { "" },
            "head": { "ref": "thrum/ac-1", "sha": FINAL },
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

fn contents(text: &str, blob: &str) -> Value {
    json!({
        "type": "file", "sha": blob, "size": text.len(), "encoding": "base64",
        "content": base64::engine::general_purpose::STANDARD.encode(text),
    })
}

/// GitHub: pull request 5 stands at `FINAL`, and the file reads `before` at `REVIEWED` and
/// `after` at `FINAL`.
async fn github_with(github: &MockServer, before: &str, after: Option<&str>) {
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "head": { "sha": FINAL } })))
        .mount(github)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/repos/example/api/contents/{FILE}")))
        .and(query_param("ref", REVIEWED))
        .respond_with(ResponseTemplate::new(200).set_body_json(contents(before, "b1")))
        .mount(github)
        .await;
    let last = match after {
        Some(text) => ResponseTemplate::new(200).set_body_json(contents(text, "b2")),
        None => ResponseTemplate::new(404).set_body_json(json!({ "message": "Not Found" })),
    };
    Mock::given(method("GET"))
        .and(path(format!("/repos/example/api/contents/{FILE}")))
        .and(query_param("ref", FINAL))
        .respond_with(last)
        .mount(github)
        .await;
}

async fn settle(app: &TestApp) {
    thrum_server::review_findings::run_due(&app.state)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn each_finding_is_recorded_with_its_pull_request_and_head(pool: PgPool) {
    let github = MockServer::start().await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, Some("web"), Some(4)),
            finding(Severity::Nit, None, None),
            finding(Severity::Minor, Some("api"), Some(10)),
        ],
        vec![read(PR, "api", REVIEWED), read(WEB_PR, "web", FINAL)],
    )
    .await;
    let list = findings(&app, &p).await;
    let shape: Vec<(i64, i64, &str, Option<&str>, &str)> = list
        .iter()
        .map(|f| {
            (
                f["ordinal"].as_i64().unwrap(),
                f["round"].as_i64().unwrap(),
                f["severity"].as_str().unwrap(),
                f["pull_url"].as_str(),
                f["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            (1, 1, "major", Some(WEB_PR), "open"),
            // Two pull requests read and no repository named: the item's only link.
            (2, 1, "nit", Some(PR), "open"),
            (3, 1, "minor", Some(PR), "open"),
        ]
    );
    assert_eq!(list[0]["problem"], "A major problem.");
    assert_eq!(list[0]["item"], "AC-1");
    assert_eq!(list[1]["line"], Value::Null);
    let heads: Vec<Option<String>> =
        sqlx::query_scalar("SELECT reviewed_head FROM review_findings ORDER BY ordinal")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(
        heads,
        [Some(FINAL.to_owned()), None, Some(REVIEWED.to_owned())]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_pull_requests_read_the_items_link_counts_and_without_one_it_is_unknown(
    pool: PgPool,
) {
    let github = MockServer::start().await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Major, None, Some(4))],
        Vec::new(),
    )
    .await;
    app.sql("DELETE FROM item_links WHERE kind = 'pull_request'")
        .await;
    rerun_review(&app, &p).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Blocking, None, Some(2))],
        Vec::new(),
    )
    .await;
    let list = findings(&app, &p).await;
    let rows: Vec<(i64, Option<&str>, &str, &str)> = list
        .iter()
        .map(|f| {
            (
                f["round"].as_i64().unwrap(),
                f["pull_url"].as_str(),
                f["outcome"].as_str().unwrap(),
                f["basis"].as_str().unwrap_or("-"),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (2, None, "unknown", "no_pull_request"),
            (1, Some(PR), "open", "-"),
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_merged_pull_request_makes_changed_findings_fixed_and_kept_ones_ignored(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, None, Some(4)),
            finding(Severity::Minor, None, Some(10)),
            finding(Severity::Nit, None, None),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    // Nothing is judged while the pull request is open.
    settle(&app).await;
    assert!(
        outcomes(&findings(&app, &p).await)
            .iter()
            .all(|o| o.1 == "open")
    );

    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    let list = findings(&app, &p).await;
    assert_eq!(
        outcomes(&list),
        [
            (1, "fixed".to_owned(), "window_changed".to_owned()),
            (2, "ignored".to_owned(), "window_kept".to_owned()),
            (3, "fixed".to_owned(), "file_changed".to_owned()),
        ]
    );
    assert_eq!(list[0]["pull_end"], "merged");
    let last: Vec<Option<String>> =
        sqlx::query_scalar("SELECT final_head FROM review_findings ORDER BY ordinal")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert!(last.iter().all(|h| h.as_deref() == Some(FINAL)));
    // Contents are read once per head in a pass, for all three findings.
    let reads = github
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|r| r.url.path().contains("/contents/"))
        .count();
    assert_eq!(reads, 2);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_finding_with_several_places_is_fixed_only_when_every_place_changed(pool: PgPool) {
    const OTHER: &str = "src/loss.rs";
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    for (head, text, blob) in [(REVIEWED, BEFORE, "o1"), (FINAL, AFTER, "o2")] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/example/api/contents/{OTHER}")))
            .and(query_param("ref", head))
            .respond_with(ResponseTemplate::new(200).set_body_json(contents(text, blob)))
            .mount(&github)
            .await;
    }
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    let at = |line| Location {
        file: OTHER.to_owned(),
        line: Some(line),
    };
    // Line 4 changed in both files, line 10 in neither.
    let fixed_at_one = Finding {
        locations: vec![at(10)],
        ..finding(Severity::Major, None, Some(4))
    };
    let fixed_at_all = Finding {
        locations: vec![at(4)],
        ..finding(Severity::Major, None, Some(4))
    };
    review(
        &app,
        &p,
        vec![fixed_at_one, fixed_at_all],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    assert_eq!(
        outcomes(&findings(&app, &p).await),
        [
            (1, "ignored".to_owned(), "window_kept".to_owned()),
            (2, "fixed".to_owned(), "window_changed".to_owned()),
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_pull_request_closed_unmerged_drops_kept_findings_and_fixes_changed_ones(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, None, Some(4)),
            finding(Severity::Minor, None, Some(10)),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", false).await;
    settle(&app).await;
    let list = findings(&app, &p).await;
    assert_eq!(
        outcomes(&list),
        [
            (1, "fixed".to_owned(), "window_changed".to_owned()),
            (2, "dropped".to_owned(), "window_kept".to_owned()),
        ]
    );
    assert_eq!(list[1]["pull_end"], "closed");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_file_gone_is_fixed_and_a_reviewed_head_is_found_from_the_commits(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, None).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "sha": REVIEWED, "commit": { "committer": { "date": "2020-01-01T00:00:00Z" } } },
            { "sha": FINAL, "commit": { "committer": { "date": "2999-01-01T00:00:00Z" } } },
        ])))
        .mount(&github)
        .await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    // A person's session reads no head.
    review(
        &app,
        &p,
        vec![finding(Severity::Major, None, Some(4))],
        Vec::new(),
    )
    .await;
    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    assert_eq!(
        outcomes(&findings(&app, &p).await),
        [(1, "fixed".to_owned(), "file_gone".to_owned())]
    );
    let head: Option<String> = sqlx::query_scalar("SELECT reviewed_head FROM review_findings")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(head.as_deref(), Some(REVIEWED));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_reopened_pull_request_is_judged_again_and_keeps_its_wrong_mark(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, None, Some(4)),
            finding(Severity::Minor, None, Some(10)),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", false).await;
    settle(&app).await;
    let list = findings(&app, &p).await;
    let id = list[1]["id"].as_str().unwrap().to_owned();
    let (status, marked) = app
        .post(&format!("/review-findings/{id}/wrong"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{marked}");

    webhook(&app, &p, "reopened", false).await;
    let list = findings(&app, &p).await;
    assert_eq!(
        outcomes(&list),
        [
            (1, "open".to_owned(), "-".to_owned()),
            (2, "wrong".to_owned(), "-".to_owned()),
        ]
    );
    assert_eq!(list[0]["pull_end"], Value::Null);

    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    let list = findings(&app, &p).await;
    assert_eq!(
        outcomes(&list),
        [
            (1, "fixed".to_owned(), "window_changed".to_owned()),
            (2, "wrong".to_owned(), "window_kept".to_owned()),
        ]
    );
    assert_eq!(list[1]["computed"], "ignored");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_mark_a_finding_wrong_before_and_after_the_end_and_restore_it(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, None, Some(4)),
            finding(Severity::Minor, None, Some(10)),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    let list = findings(&app, &p).await;
    let (first, second) = (
        list[0]["id"].as_str().unwrap().to_owned(),
        list[1]["id"].as_str().unwrap().to_owned(),
    );

    // Before the end, with a reason.
    let (status, marked) = app
        .post(
            &format!("/review-findings/{first}/wrong"),
            &p.staff,
            json!({ "reason": "  The caller checks it.  " }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{marked}");
    assert_eq!(marked["outcome"], "wrong");
    assert_eq!(marked["computed"], Value::Null);
    assert_eq!(marked["wrong_by"], "sam@board.example");
    assert_eq!(marked["wrong_reason"], "The caller checks it.");
    assert!(marked["wrong_at"].is_string());
    let (status, again) = app
        .post(
            &format!("/review-findings/{first}/wrong"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    let (status, long) = app
        .post(
            &format!("/review-findings/{second}/wrong"),
            &p.staff,
            json!({ "reason": "x".repeat(1_001) }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{long}");
    let (status, restored) = app
        .post(
            &format!("/review-findings/{second}/restore"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{restored}");

    // After the end, without a body.
    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    let (status, marked) = app
        .call(
            reqwest::Method::POST,
            &format!("/review-findings/{second}/wrong"),
            &app.admin,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{marked}");
    assert_eq!(marked["outcome"], "wrong");
    assert_eq!(marked["computed"], "ignored");
    assert_eq!(marked["wrong_reason"], Value::Null);

    let (status, restored) = app
        .post(
            &format!("/review-findings/{first}/restore"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    assert_eq!(restored["outcome"], "fixed");
    assert_eq!(restored["wrong_by"], Value::Null);
    assert_eq!(restored["wrong_at"], Value::Null);
    // No timeline event carries it.
    let item = app.item("AC-1", &p.staff).await;
    assert!(!item.to_string().contains("wrong_reason"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn past_reviews_are_backfilled_once_with_the_end_the_sync_saw(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![
            finding(Severity::Major, None, Some(4)),
            finding(Severity::Minor, None, Some(10)),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    // As before this shipped: no rows, and the sync saw the merge.
    app.sql("DELETE FROM review_findings").await;
    let org_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, \
            created_at, updated_at, merged_at, closed_at, head_sha) \
         VALUES ($1, 'example/api', 5, $2, 'fix', 'merged', false, now(), now(), now(), now(), $3)",
    )
    .bind(org_id)
    .bind(PR)
    .bind(FINAL)
    .execute(&app.state.db)
    .await
    .unwrap();

    assert_eq!(
        thrum_server::review_findings::backfill(&app.state)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        thrum_server::review_findings::backfill(&app.state)
            .await
            .unwrap(),
        0
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM review_findings")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(count, 2);
    settle(&app).await;
    assert_eq!(
        outcomes(&findings(&app, &p).await),
        [
            (1, "fixed".to_owned(), "window_changed".to_owned()),
            (2, "ignored".to_owned(), "window_kept".to_owned()),
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn github_errors_count_attempts_until_the_findings_are_unknown(pool: PgPool) {
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5"))
        .respond_with(ResponseTemplate::new(502))
        .mount(&github)
        .await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Major, None, Some(4))],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", true).await;
    for attempt in 1..=4 {
        settle(&app).await;
        let (attempts, outcome, error): (i32, Option<String>, Option<String>) =
            sqlx::query_as("SELECT settle_attempts, outcome, settle_error FROM review_findings")
                .fetch_one(&app.state.db)
                .await
                .unwrap();
        assert_eq!((attempts, outcome), (attempt, None));
        assert!(error.unwrap().contains("502"));
    }
    settle(&app).await;
    assert_eq!(
        outcomes(&findings(&app, &p).await),
        [(1, "unknown".to_owned(), "unreadable".to_owned())]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_a_credential_the_findings_wait_uncounted(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Major, None, Some(4))],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", true).await;
    if std::env::var("THRUM_GITHUB_TOKEN").is_ok() {
        return;
    }
    settle(&app).await;
    let (attempts, outcome): (i32, Option<String>) =
        sqlx::query_as("SELECT settle_attempts, outcome FROM review_findings")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!((attempts, outcome), (0, None));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn reporters_and_testers_neither_see_nor_mark_findings(pool: PgPool) {
    let github = MockServer::start().await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Major, None, Some(4))],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    let id = findings(&app, &p).await[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (token, status) in [
        (&p.reporter, StatusCode::FORBIDDEN),
        (&p.tester, StatusCode::FORBIDDEN),
        (&p.other_reporter, StatusCode::NOT_FOUND),
    ] {
        let (got, body) = app.get("/items/AC-1/review-findings", token).await;
        assert_eq!(got, status, "{body}");
        for action in ["wrong", "restore"] {
            let (got, body) = app
                .post(&format!("/review-findings/{id}/{action}"), token, json!({}))
                .await;
            assert_eq!(got, StatusCode::NOT_FOUND, "{body}");
        }
    }
    let item = app.item("AC-1", &p.reporter).await;
    let text = item.to_string();
    assert!(!text.contains("review_findings") && !text.contains("\"outcome\":\"open\""));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn insights_count_reviews_and_findings_by_outcome(pool: PgPool) {
    let github = MockServer::start().await;
    github_with(&github, BEFORE, Some(AFTER)).await;
    let app = with_github(pool, &github).await;
    let p = in_review(&app).await;
    // Round 1 fails with three findings; round 2 passes with one nit.
    review(
        &app,
        &p,
        vec![
            finding(Severity::Blocking, None, Some(4)),
            finding(Severity::Major, None, Some(10)),
            finding(Severity::Nit, None, Some(10)),
        ],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    rerun_review(&app, &p).await;
    review(
        &app,
        &p,
        vec![finding(Severity::Nit, None, Some(4))],
        vec![read(PR, "api", REVIEWED)],
    )
    .await;
    webhook(&app, &p, "closed", true).await;
    settle(&app).await;
    let list = findings(&app, &p).await;
    // Newest round first: the nit of round 2, then round 1's three.
    assert_eq!(
        list.iter()
            .map(|f| (f["round"].as_i64().unwrap(), f["ordinal"].as_i64().unwrap()))
            .collect::<Vec<_>>(),
        [(2, 1), (1, 1), (1, 2), (1, 3)]
    );
    let major = list[2]["id"].as_str().unwrap();
    let (status, _) = app
        .post(
            &format!("/review-findings/{major}/wrong"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, insights) = app.get("/orgs/AC/insights?project=main", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{insights}");
    let reviews = &insights["reviews"];
    assert_eq!(reviews["runs"], 2);
    assert_eq!(reviews["first_round"], json!({ "items": 1, "passed": 0 }));
    // fixed: blocking (line 4), nit (line 4); ignored: nit (line 10); wrong: major.
    assert_eq!(
        reviews["outcomes"],
        json!({ "fixed": 2, "ignored": 1, "wrong": 1, "dropped": 0, "open": 0, "unknown": 0 })
    );
    assert_eq!(reviews["wrong_rate"], 0.25);
    assert_eq!(reviews["fixed_share"], 0.667);
    let rows: Vec<(String, i64, f64)> = reviews["by_severity"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["severity"].as_str().unwrap().to_owned(),
                r["findings"].as_i64().unwrap(),
                r["per_review"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("blocking".to_owned(), 1, 0.5),
            ("major".to_owned(), 1, 0.5),
            ("minor".to_owned(), 0, 0.0),
            ("nit".to_owned(), 2, 1.0),
        ]
    );
    assert_eq!(reviews["by_severity"][3]["fixed"], 1);
    assert_eq!(reviews["by_severity"][3]["ignored"], 1);
    assert_eq!(reviews["by_severity"][1]["wrong"], 1);

    // Another project's figures leave these out.
    let (status, other) = app
        .post(
            "/orgs/AC/projects",
            &p.staff,
            json!({ "slug": "other", "name": "Other" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{other}");
    let (_, insights) = app.get("/orgs/AC/insights?project=other", &p.staff).await;
    assert_eq!(insights["reviews"]["runs"], 0);
    assert_eq!(insights["reviews"]["wrong_rate"], Value::Null);
    assert_eq!(
        insights["reviews"]["by_severity"][0]["per_review"],
        Value::Null
    );
}
