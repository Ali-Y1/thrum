//! In a project with `merge_after_review`, the board merges the pull requests whose
//! check and review passed on their current head and base and that touch no contract file;
//! everything else waits for a person, with the reason on the merge wait.

mod common;

use std::time::Duration;

use common::{Leased, Org, TestApp, accepted, artifact, lease, org, submit};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    ArtifactSchema, ContractRead, Link, LinkKind, PullRead, StationKind, Verdict,
};
use wiremock::matchers::{body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const PR: &str = "https://github.com/example/api/pull/5";
const UPPER_PR: &str = "https://github.com/example/api/pull/6";
const SHA: &str = "5555555555555555555555555555555555555555";
const UPPER_SHA: &str = "6666666666666666666666666666666666666666";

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

fn read(url: &str, sha: &str, base: &str, contract: Option<ContractRead>) -> PullRead {
    PullRead {
        url: url.parse().unwrap(),
        repository: "api".to_owned(),
        head_sha: sha.to_owned(),
        base: base.to_owned(),
        contract_files: contract,
    }
}

fn none() -> Option<ContractRead> {
    Some(ContractRead::Touched { files: Vec::new() })
}

/// A GitHub with the board's write token, where pull request `number` reads as `pull`.
async fn github() -> MockServer {
    MockServer::start().await
}

fn pull(head: &str, base: &str, state: &str, draft: bool) -> Value {
    json!({
        "state": "open", "draft": draft, "merged": false,
        "mergeable": state == "clean", "mergeable_state": state,
        "head": { "sha": head, "ref": "thrum/ac-1" },
        "base": { "ref": base, "repo": { "default_branch": "main" } },
    })
}

async fn reads_as(github: &MockServer, number: u64, answer: Value, times: Option<u64>) {
    let mock = Mock::given(method("GET"))
        .and(path(format!("/repos/example/api/pulls/{number}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer));
    match times {
        Some(n) => mock.up_to_n_times(n).mount(github).await,
        None => mock.mount(github).await,
    }
}

async fn merges(github: &MockServer, number: u64, sha: &str, status: u16, answer: Value) {
    Mock::given(method("PUT"))
        .and(path(format!("/repos/example/api/pulls/{number}/merge")))
        .and(body_json(json!({ "merge_method": "merge", "sha": sha })))
        .respond_with(ResponseTemplate::new(status).set_body_json(answer))
        .mount(github)
        .await;
}

async fn with_github(pool: PgPool, github: &MockServer) -> TestApp {
    let uri = github.uri();
    common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_WRITE_TOKEN".to_owned(), "gh-write".to_owned());
    })
    .await
}

async fn settings(app: &TestApp, p: &Org, body: Value) {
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

async fn repositories(app: &TestApp, p: &Org) {
    let (status, body) = app
        .post(
            &format!("/orgs/{}/projects/main/repositories", p.key),
            &p.staff,
            json!({ "name": "api", "url": "https://github.com/example/api" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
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

async fn next(app: &TestApp, runner: &str, station: StationKind, key: &str) -> Leased {
    let leased = lease(app, runner)
        .await
        .unwrap_or_else(|| panic!("a {station} job for {key}"));
    assert_eq!(leased.job.station.kind, station);
    assert_eq!(leased.job.item.key.to_string(), key);
    leased
}

async fn pass_build(app: &TestApp, builder: &str, key: &str, url: &str) {
    let leased = next(app, builder, StationKind::Build, key).await;
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\nok",
    );
    built.links.push(link(url));
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// `key`'s check and review pass, each having read `reads`.
async fn pass_column(app: &TestApp, p: &Org, checker: &str, key: &str, reads: &[PullRead]) {
    pass_column_with(app, p, checker, key, reads, reads).await;
}

/// `key`'s check passes having read `checked`, and its review having read `reviewed`: none
/// for a runner older than the record.
async fn pass_column_with(
    app: &TestApp,
    p: &Org,
    checker: &str,
    key: &str,
    reads: &[PullRead],
    reviewed_reads: &[PullRead],
) {
    let check = next(app, checker, StationKind::Check, key).await;
    let mut checked = artifact(
        &check.job,
        Verdict::Pass,
        "## Gates\ncargo test: ok\n\n## Diff summary\nOne file.",
    );
    checked.schema = ArtifactSchema::V3;
    checked
        .links
        .extend(reads.iter().map(|r| link(r.url.as_str())));
    if reads.is_empty() {
        // An older runner's check links what it checked all the same.
        checked.links.push(link(PR));
    }
    checked.pull_requests = reads
        .iter()
        .map(|r| PullRead {
            contract_files: None,
            ..r.clone()
        })
        .collect();
    let (status, body) = submit(app, &check, &checked).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let review = next(app, &p.runner, StationKind::Review, key).await;
    let mut reviewed = artifact(
        &review.job,
        Verdict::Pass,
        "## Findings\nNone.\n\n## Contracts\nUnchanged.",
    );
    reviewed.schema = ArtifactSchema::V3;
    reviewed.pull_requests = reviewed_reads.to_vec();
    let (status, body) = submit(app, &review, &reviewed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// AC-1 built with pull request 5 and moved to Review by staff, its check and review passed
/// having read `reads`. The setting is on unless `on` is false.
async fn reviewed(app: &TestApp, on: bool, reads: &[PullRead]) -> Org {
    let p = org(app).await;
    repositories(app, &p).await;
    settings(app, &p, json!({ "merge_after_review": on })).await;
    let builder = pusher(app, &p).await;
    accepted(app, &p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_build(app, &builder, "AC-1", PR).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_column(app, &p, &builder, "AC-1", reads).await;
    p
}

/// Wait until `done` holds of `key`, running the board's merge between looks.
async fn until(app: &TestApp, p: &Org, key: &str, done: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..60 {
        thrum_server::merge::run_due(&app.state).await.unwrap();
        let item = app.item(key, &p.staff).await;
        if done(&item) {
            return item;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{key} never got there: {}", app.item(key, &p.staff).await);
}

/// The board's merge has had its chance: the spawned look, then the tick's.
async fn settled(app: &TestApp) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    thrum_server::merge::run_due(&app.state).await.unwrap();
}

async fn merge_calls(github: &MockServer) -> usize {
    github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "PUT")
        .count()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_merges_a_pull_request_that_needs_no_person(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        200,
        json!({ "merged": true, "sha": "m".repeat(40) }),
    )
    .await;
    let app = with_github(pool, &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;

    let item = until(&app, &p, "AC-1", |i| i["state"] == "test").await;
    let merged = timeline_of(&item, "merged_by_board");
    assert_eq!(merged.len(), 1, "{item}");
    assert_eq!(merged[0]["actor"]["kind"], "system");
    assert_eq!(merged[0]["data"]["url"], PR);
    assert_eq!(merged[0]["data"]["head_sha"], SHA);
    assert!(
        merged[0]["data"]["why"]
            .as_str()
            .unwrap()
            .contains("touches no contract file"),
        "{item}"
    );
    // Then as GitHub's merge: the forge's move to Test.
    let forge = timeline_of(&item, "forge");
    assert_eq!(
        forge.last().unwrap()["data"],
        json!({ "event": "pull_request.merged", "url": PR, "ignored": null, "via": "board" })
    );
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["actor"]["kind"],
        "forge"
    );
    // Once: the next looks find nothing to merge.
    settled(&app).await;
    assert_eq!(merge_calls(&github).await, 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_the_setting_nothing_happens(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(&github, 5, SHA, 200, json!({ "merged": true, "sha": "m" })).await;
    let app = with_github(pool, &github).await;
    let p = reviewed(&app, false, &[read(PR, SHA, "main", none())]).await;
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert!(github.received_requests().await.unwrap().is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_pull_request_that_touches_contract_files_waits_for_staff(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool, &github).await;
    let touched = Some(ContractRead::Touched {
        files: vec!["migrations/0054.sql".to_owned(), "src/auth.rs".to_owned()],
    });
    let p = reviewed(&app, true, &[read(PR, SHA, "main", touched)]).await;
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": false, "because": "touches 2 contract files", "contract_files": 2 })
    );
    assert_eq!(item["needs_you"], true);
    assert!(github.received_requests().await.unwrap().is_empty());
    // A repository without a list keeps it for staff too; a reporter reads no board.
    let reporter = app.item("AC-1", &p.reporter).await;
    assert!(reporter["waiting"].get("board").is_none(), "{reporter}");
}

/// A review run from a person's session records the head it read, and the merge
/// stays theirs all the same.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_review_run_from_a_persons_session_leaves_the_merge_to_staff(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, false, &[read(PR, SHA, "main", none())]).await;
    app.sql(
        "UPDATE artifacts SET payload = jsonb_set(payload, '{runner}', \
           '{\"kind\": \"session\", \"id\": \"sam@board.example\", \"fresh\": true}') \
         WHERE station = 'review'",
    )
    .await;
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": false, "because": "the review ran from a person's session" })
    );
    assert!(github.received_requests().await.unwrap().is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_new_head_since_the_review_is_not_merged(pool: PgPool) {
    let github = github().await;
    let pushed = "7777777777777777777777777777777777777777";
    reads_as(&github, 5, pull(pushed, "main", "clean", false), None).await;
    let app = with_github(pool, &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| {
        i["waiting"]["board"]["because"]
            .as_str()
            .is_some_and(|b| b.contains("new commits"))
    })
    .await;
    assert_eq!(item["waiting"]["board"]["merges"], true, "{item}");
    // The board's to merge: it needs nobody's hand.
    assert_eq!(item["needs_you"], false);
    assert_eq!(merge_calls(&github).await, 0);
    assert!(timeline_of(&item, "merge_refused").is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_draft_is_refused_once_and_waits_for_staff(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "draft", true), None).await;
    let app = with_github(pool, &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| {
        !timeline_of(i, "merge_refused").is_empty()
    })
    .await;
    assert_eq!(
        timeline_of(&item, "merge_refused")[0]["data"],
        json!({ "url": PR, "head_sha": SHA, "reason": "it is a draft" })
    );
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": false, "because": "the board could not merge api#5: it is a draft" })
    );
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        timeline_of(&item, "merge_refused").len(),
        1,
        "recorded once"
    );
    assert_eq!(merge_calls(&github).await, 0);
    // A reporter does not read the refusal.
    assert!(timeline_of(&app.item("AC-1", &p.reporter).await, "merge_refused").is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_open_decision_or_a_block_keeps_the_merge_for_staff(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(&github, 5, SHA, 200, json!({ "merged": true, "sha": "m" })).await;
    let app = with_github(pool.clone(), &github).await;
    // Off while the item gets there, so nothing merges before the decision is asked.
    let p = reviewed(&app, false, &[read(PR, SHA, "main", none())]).await;
    let (item_id, review_id): (uuid::Uuid, uuid::Uuid) = sqlx::query_as(
        "SELECT i.id, a.id FROM items i JOIN artifacts a ON a.item_id = i.id \
         WHERE i.key = 'AC-1' AND a.station = 'review'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, options, \
                                other, blocking) \
         VALUES ($1, $2, $3, 'review', 'which-way', 'Which way?', '[]', true, true)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(item_id)
    .bind(review_id)
    .execute(&pool)
    .await
    .unwrap();
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": false, "because": "a decision is open: answer it" })
    );
    assert!(github.received_requests().await.unwrap().is_empty());

    // The decision dropped, a "blocked by" link still holds it.
    sqlx::query("UPDATE decisions SET status = 'dropped'")
        .execute(&pool)
        .await
        .unwrap();
    common::file(&app, &p, &p.staff, "The ledger it builds on").await;
    let (status, body) = app
        .post(
            "/items/AC-1/blockers",
            &p.staff,
            json!({ "blocker": "AC-2", "until": "merged" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    let because = item["waiting"]["board"]["because"].as_str().unwrap_or("");
    assert!(because.contains("AC-2"), "{item}");
    assert_eq!(item["waiting"]["board"]["merges"], false);
    assert_eq!(merge_calls(&github).await, 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_merge_github_does_not_permit_is_said_on_the_item_and_to_the_org(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        403,
        json!({ "message": "Resource not accessible by integration" }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| {
        !timeline_of(i, "merge_refused").is_empty()
    })
    .await;
    assert_eq!(item["state"], "review");
    let reason = timeline_of(&item, "merge_refused")[0]["data"]["reason"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        reason.contains("Resource not accessible by integration"),
        "{reason}"
    );
    assert_eq!(item["waiting"]["board"]["merges"], false);
    settled(&app).await;
    let said: Vec<(String,)> = sqlx::query_as(
        "SELECT data ->> 'repository' FROM org_events WHERE kind = 'merge_unavailable'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(said, [("example/api".to_owned(),)], "said once");
    assert_eq!(merge_calls(&github).await, 1);
}

/// A stack merges bottom up: the part above waits while the one below is not merged, is
/// retargeted when it is, passes its check and review again on the default branch, and only
/// then is merged.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stack_merges_bottom_up_and_the_upper_part_is_reviewed_again_on_its_new_base(
    pool: PgPool,
) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        200,
        json!({ "merged": true, "sha": "a".repeat(40) }),
    )
    .await;
    // Read once to retarget it (it targets the part below's branch), then at its new base.
    reads_as(
        &github,
        6,
        pull(UPPER_SHA, "thrum/ac-1.1", "clean", false),
        Some(1),
    )
    .await;
    reads_as(&github, 6, pull(UPPER_SHA, "main", "clean", false), None).await;
    Mock::given(method("PATCH"))
        .and(path("/repos/example/api/pulls/6"))
        .and(body_json(json!({ "base": "main" })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&github)
        .await;
    merges(
        &github,
        6,
        UPPER_SHA,
        200,
        json!({ "merged": true, "sha": "b".repeat(40) }),
    )
    .await;
    let app = with_github(pool, &github).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b",
          "after": [{ "part": 1, "wait": "stack" }] },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_build(&app, &builder, "AC-1.1", PR).await;
    pass_build(&app, &builder, "AC-1.2", UPPER_PR).await;

    // The upper part passes first: it waits for the part below.
    let (status, body) = app
        .post("/items/AC-1.2/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pass_column(
        &app,
        &p,
        &builder,
        "AC-1.2",
        &[read(UPPER_PR, UPPER_SHA, "thrum/ac-1.1", none())],
    )
    .await;
    settled(&app).await;
    let upper = app.item("AC-1.2", &p.staff).await;
    assert_eq!(upper["state"], "review");
    assert_eq!(upper["waiting"]["board"]["merges"], true, "{upper}");
    assert!(
        upper["waiting"]["board"]["because"]
            .as_str()
            .unwrap()
            .starts_with("AC-1.1 below it is merged"),
        "{upper}"
    );
    assert!(github.received_requests().await.unwrap().is_empty());

    // The lower part passes and is merged; the upper is retargeted and starts again.
    let (status, body) = app
        .post("/items/AC-1.1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    pass_column(
        &app,
        &p,
        &builder,
        "AC-1.1",
        &[read(PR, SHA, "main", none())],
    )
    .await;
    until(&app, &p, "AC-1.1", |i| i["state"] == "test").await;
    let upper = app.item("AC-1.2", &p.staff).await;
    assert_eq!(upper["state"], "review");
    assert_eq!(
        timeline_of(&upper, "retargeted")[0]["data"],
        json!({ "url": UPPER_PR, "by": "AC-1.1", "from": "thrum/ac-1.1", "to": "main" })
    );
    let restarted = timeline_of(&upper, "restarted");
    assert_eq!(
        restarted.last().unwrap()["data"]["because"],
        "new_base",
        "{upper}"
    );
    let puts: Vec<String> = github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "PUT")
        .map(|r| r.url.path().to_owned())
        .collect();
    assert_eq!(
        puts,
        ["/repos/example/api/pulls/5/merge"],
        "not the upper yet"
    );

    // Its check and review pass on main: now it is merged.
    pass_column(
        &app,
        &p,
        &builder,
        "AC-1.2",
        &[read(UPPER_PR, UPPER_SHA, "main", none())],
    )
    .await;
    let upper = until(&app, &p, "AC-1.2", |i| i["state"] == "test").await;
    assert_eq!(timeline_of(&upper, "merged_by_board").len(), 1);
    assert_eq!(merge_calls(&github).await, 2);
}

// ---------------------------------------------------------------------------------------
// A review written before the board recorded pull requests runs again.

/// The board's sync knows pull request `number` at `head` (as `history::sync_due` keeps it).
async fn known_head(pool: &PgPool, number: i32, head: &str) {
    sqlx::query(
        "INSERT INTO forge_pull_requests (org_id, repository, number, url, title, state, draft, \
                                          created_at, updated_at, head_sha) \
         SELECT id, 'example/api', $1, $2, 'A change', 'open', false, now(), now(), $3 \
         FROM orgs WHERE key = 'AC'",
    )
    .bind(number)
    .bind(format!("https://github.com/example/api/pull/{number}"))
    .bind(head)
    .execute(pool)
    .await
    .unwrap();
}

async fn org_id(pool: &PgPool) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn item_id(pool: &PgPool, key: &str) -> uuid::Uuid {
    sqlx::query_scalar("SELECT id FROM items WHERE key = $1")
        .bind(key)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// AC-1 built with pull request 5 and in Review, its check passed having read `checked` and
/// its review having read none, as an older runner wrote them. The board's sync
/// knows the pull request at [`SHA`]. The setting is off while it gets there (no look runs),
/// then on unless `on` is false. With the runner that builds and checks.
async fn reviewed_before_the_record(
    app: &TestApp,
    pool: &PgPool,
    on: bool,
    checked: &[PullRead],
) -> (Org, String) {
    let (p, builder) = in_review(app, pool).await;
    pass_column_with(app, &p, &builder, "AC-1", checked, &[]).await;
    // The looks the accepted artifacts spawned are over before the setting changes.
    settled(app).await;
    settings(app, &p, json!({ "merge_after_review": on })).await;
    (p, builder)
}

/// AC-1 built with pull request 5 and moved to Review, its check queued; the board's sync knows
/// the pull request at [`SHA`] and the setting is off. With the runner that builds and checks.
async fn in_review(app: &TestApp, pool: &PgPool) -> (Org, String) {
    let p = org(app).await;
    repositories(app, &p).await;
    settings(app, &p, json!({ "merge_after_review": false })).await;
    let builder = pusher(app, &p).await;
    accepted(app, &p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    pass_build(app, &builder, "AC-1", PR).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "review" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    known_head(pool, 5, SHA).await;
    (p, builder)
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_review_older_than_the_record_runs_again_once_per_head(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool.clone(), &github).await;
    let (p, _) =
        reviewed_before_the_record(&app, &pool, true, &[read(PR, SHA, "main", None)]).await;
    // The board's to do: nobody's hand is needed.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": true, "because": "its review re-run and pass: the review was \
                 written before the board recorded pull requests" }),
        "{item}"
    );
    assert_eq!(item["needs_you"], false);

    let org = org_id(&pool).await;
    let queued = thrum_server::merge::rerun_stale(&app.state, org, 10)
        .await
        .unwrap();
    assert_eq!(queued, 1);
    let item = app.item("AC-1", &p.staff).await;
    let rerun = timeline_of(&item, "review_rerun");
    assert_eq!(rerun.len(), 1, "{item}");
    assert_eq!(rerun[0]["actor"]["kind"], "system");
    assert_eq!(rerun[0]["data"]["stations"], json!(["review"]));
    assert_eq!(
        rerun[0]["data"]["heads"],
        json!([{ "url": PR, "head_sha": SHA }])
    );
    assert!(
        rerun[0]["data"]["why"]
            .as_str()
            .unwrap()
            .contains("written before the board recorded pull requests"),
        "{item}"
    );
    // Staff's alone, like the board's other housekeeping.
    assert!(timeline_of(&app.item("AC-1", &p.reporter).await, "review_rerun").is_empty());
    // A run queued is not queued twice.
    let again = thrum_server::merge::rerun_stale(&app.state, org, 10)
        .await
        .unwrap();
    assert_eq!(again, 0);

    // An older runner takes it and records nothing again: it is not run a third time.
    let review = next(&app, &p.runner, StationKind::Review, "AC-1").await;
    let reviewed = artifact(
        &review.job,
        Verdict::Pass,
        "## Findings\nNone.\n\n## Contracts\nUnchanged.",
    );
    let (status, body) = submit(&app, &review, &reviewed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    settled(&app).await;
    let again = thrum_server::merge::rerun_stale(&app.state, org, 10)
        .await
        .unwrap();
    assert_eq!(again, 0);
    thrum_server::merge::attempt(&app.state, item_id(&pool, "AC-1").await, true)
        .await
        .unwrap();
    assert!(lease(&app, &p.runner).await.is_none());
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(timeline_of(&item, "review_rerun").len(), 1, "{item}");
    assert_eq!(item["waiting"]["board"]["merges"], false, "{item}");
    assert!(
        item["waiting"]["board"]["because"]
            .as_str()
            .unwrap()
            .starts_with("its review ran again on this head and still recorded no pull requests"),
        "{item}"
    );
    assert!(github.received_requests().await.unwrap().is_empty());
}

/// The look that follows an event queues it at once; a check older than the record runs again
/// first, the review after it, and then the board merges.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_check_and_review_older_than_the_record_run_again_and_the_board_merges(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        200,
        json!({ "merged": true, "sha": "m".repeat(40) }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let (p, builder) = reviewed_before_the_record(&app, &pool, true, &[]).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"]["board"]["because"],
        "its check and review re-run and pass: the check and the review were written before \
         the board recorded pull requests"
    );
    // As after a webhook or an accepted artifact.
    thrum_server::merge::attempt(&app.state, item_id(&pool, "AC-1").await, true)
        .await
        .unwrap();
    let item = app.item("AC-1", &p.staff).await;
    let rerun = timeline_of(&item, "review_rerun");
    assert_eq!(rerun.len(), 1, "{item}");
    assert_eq!(rerun[0]["data"]["stations"], json!(["check", "review"]));

    pass_column(&app, &p, &builder, "AC-1", &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| i["state"] == "test").await;
    assert_eq!(timeline_of(&item, "merged_by_board").len(), 1, "{item}");
    assert_eq!(timeline_of(&item, "review_rerun").len(), 1, "{item}");
    assert_eq!(merge_calls(&github).await, 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_the_setting_an_older_review_is_not_run_again(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool.clone(), &github).await;
    let (p, _) =
        reviewed_before_the_record(&app, &pool, false, &[read(PR, SHA, "main", None)]).await;
    let queued = thrum_server::merge::rerun_stale(&app.state, org_id(&pool).await, 10)
        .await
        .unwrap();
    assert_eq!(queued, 0);
    thrum_server::merge::attempt(&app.state, item_id(&pool, "AC-1").await, true)
        .await
        .unwrap();
    let item = app.item("AC-1", &p.staff).await;
    assert!(timeline_of(&item, "review_rerun").is_empty(), "{item}");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert!(lease(&app, &p.runner).await.is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_open_decision_keeps_an_older_review_from_running_again(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool.clone(), &github).await;
    let (p, _) =
        reviewed_before_the_record(&app, &pool, false, &[read(PR, SHA, "main", None)]).await;
    let (item, review_id): (uuid::Uuid, uuid::Uuid) = sqlx::query_as(
        "SELECT i.id, a.id FROM items i JOIN artifacts a ON a.item_id = i.id \
         WHERE i.key = 'AC-1' AND a.station = 'review'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // Not even a blocking one: a new run would make it moot.
    sqlx::query(
        "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, options, \
                                other, blocking) \
         VALUES ($1, $2, $3, 'review', 'which-way', 'Which way?', '[]', true, false)",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(item)
    .bind(review_id)
    .execute(&pool)
    .await
    .unwrap();
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    let queued = thrum_server::merge::rerun_stale(&app.state, org_id(&pool).await, 10)
        .await
        .unwrap();
    assert_eq!(queued, 0);
    thrum_server::merge::attempt(&app.state, item, true)
        .await
        .unwrap();
    let item = app.item("AC-1", &p.staff).await;
    assert!(timeline_of(&item, "review_rerun").is_empty(), "{item}");
    assert_eq!(item["waiting"]["board"]["merges"], false, "{item}");
    assert!(
        item["waiting"]["board"]["because"]
            .as_str()
            .unwrap()
            .contains("a decision is open"),
        "{item}"
    );
    assert!(lease(&app, &p.runner).await.is_none());
}

/// A sweep queues at most its share: the re-runs already open count against it.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_sweep_keeps_its_reruns_under_the_cap(pool: PgPool) {
    let github = github().await;
    let app = with_github(pool.clone(), &github).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "a", "repository": "api", "tasks": "- [ ] a" },
        { "title": "b", "repository": "api", "tasks": "- [ ] b" },
        { "title": "c", "repository": "api", "tasks": "- [ ] c" },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    for n in 1..=3 {
        let url = format!("https://github.com/example/api/pull/{}", 4 + n);
        pass_build(&app, &builder, &format!("AC-1.{n}"), &url).await;
    }
    for n in 1..=3 {
        let key = format!("AC-1.{n}");
        let url = format!("https://github.com/example/api/pull/{}", 4 + n);
        let head = n.to_string().repeat(40);
        let (status, body) = app
            .post(
                &format!("/items/{key}/moves"),
                &p.staff,
                json!({ "to": "review" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        known_head(&pool, 4 + n, &head).await;
        pass_column_with(
            &app,
            &p,
            &builder,
            &key,
            &[read(&url, &head, "main", None)],
            &[],
        )
        .await;
    }
    settled(&app).await;
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    let org = org_id(&pool).await;
    let sweep = |most| {
        let state = app.state.clone();
        async move {
            thrum_server::merge::rerun_stale(&state, org, most)
                .await
                .unwrap()
        }
    };
    assert_eq!(sweep(2).await, 2, "the first two, oldest first");
    assert_eq!(sweep(2).await, 0, "both still open");
    assert_eq!(sweep(3).await, 1, "the third, at the next pass");
    let reruns: Vec<String> = sqlx::query_scalar(
        "SELECT i.key FROM events e JOIN items i ON i.id = e.item_id \
         WHERE e.kind = 'review_rerun' ORDER BY e.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(reruns, ["AC-1.1", "AC-1.2", "AC-1.3"]);
}

/// The live case of 2026-11-23: the review was run again by hand and records its pull request,
/// the check does not. The check runs again, the review after it, and then the board merges.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_check_older_than_the_record_runs_again_with_the_review_after_it(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        200,
        json!({ "merged": true, "sha": "m".repeat(40) }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let (p, builder) = in_review(&app, &pool).await;
    pass_column_with(
        &app,
        &p,
        &builder,
        "AC-1",
        &[],
        &[read(PR, SHA, "main", none())],
    )
    .await;
    settled(&app).await;
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"]["board"]["because"],
        "its check and review re-run and pass: the check was written before the board \
         recorded pull requests"
    );
    let queued = thrum_server::merge::rerun_stale(&app.state, org_id(&pool).await, 10)
        .await
        .unwrap();
    assert_eq!(queued, 1);
    let item = app.item("AC-1", &p.staff).await;
    let rerun = timeline_of(&item, "review_rerun");
    assert_eq!(rerun.len(), 1, "{item}");
    assert_eq!(rerun[0]["data"]["stations"], json!(["check", "review"]));
    assert!(
        rerun[0]["data"]["why"]
            .as_str()
            .unwrap()
            .starts_with("the check was written before the board recorded pull requests"),
        "{item}"
    );
    pass_column(&app, &p, &builder, "AC-1", &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| i["state"] == "test").await;
    assert_eq!(timeline_of(&item, "merged_by_board").len(), 1, "{item}");
    assert_eq!(merge_calls(&github).await, 1);
}

/// GitHub's check runs on [`SHA`]: still running, or all finished a minute from now (after
/// any check this test ran).
async fn check_runs(github: &MockServer, finished: bool, times: Option<u64>) {
    let run = if finished {
        json!({ "status": "completed", "conclusion": "success",
                "completed_at": (chrono::Utc::now() + chrono::Duration::minutes(1)).to_rfc3339() })
    } else {
        json!({ "status": "in_progress", "conclusion": null, "completed_at": null })
    };
    let mock = Mock::given(method("GET"))
        .and(path(format!("/repos/example/api/commits/{SHA}/check-runs")))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "total_count": 1, "check_runs": [run] })),
        );
    match times {
        Some(n) => mock.up_to_n_times(n).mount(github).await,
        None => mock.mount(github).await,
    }
}

async fn check_rerun_count(app: &TestApp, p: &Org) -> usize {
    timeline_of(&app.item("AC-1", &p.staff).await, "check_rerun").len()
}

/// The check ran while CI was still running and handed over to a person; once every check run
/// on the head finished, the board runs the check again, once for that head.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_check_that_ran_before_ci_finished_runs_again_once_ci_has(pool: PgPool) {
    let github = github().await;
    check_runs(&github, false, Some(1)).await;
    check_runs(&github, true, None).await;
    let app = with_github(pool.clone(), &github).await;
    let (p, builder) = in_review(&app, &pool).await;
    let check = next(&app, &builder, StationKind::Check, "AC-1").await;
    let mut unfinished = artifact(
        &check.job,
        Verdict::NeedsHuman,
        "## Handover\nCI on the head has not finished.",
    );
    unfinished.links.push(link(PR));
    let (status, body) = submit(&app, &check, &unfinished).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let org = org_id(&pool).await;
    let sweep = || async {
        thrum_server::merge::rerun_stale(&app.state, org, 10)
            .await
            .unwrap()
    };

    // Without the setting, GitHub is not even asked.
    assert_eq!(sweep().await, 0);
    assert!(github.received_requests().await.unwrap().is_empty());
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    // CI still running: nothing yet.
    assert_eq!(sweep().await, 0);
    assert_eq!(check_rerun_count(&app, &p).await, 0);
    // CI finished: the check runs again.
    assert_eq!(sweep().await, 1);
    let item = app.item("AC-1", &p.staff).await;
    let rerun = timeline_of(&item, "check_rerun");
    assert_eq!(rerun.len(), 1, "{item}");
    assert_eq!(rerun[0]["actor"]["kind"], "system");
    assert_eq!(
        rerun[0]["data"]["heads"],
        json!([{ "url": PR, "head_sha": SHA }])
    );
    assert!(timeline_of(&app.item("AC-1", &p.reporter).await, "check_rerun").is_empty());
    // It hands over again: not a third time on this head.
    let check = next(&app, &builder, StationKind::Check, "AC-1").await;
    let mut again = artifact(
        &check.job,
        Verdict::NeedsHuman,
        "## Handover\nStill unsure.",
    );
    again.links.push(link(PR));
    let (status, body) = submit(&app, &check, &again).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(sweep().await, 0);
    thrum_server::merge::soon_for_pull(&app.state, org, vec![PR.to_owned()]);
    settled(&app).await;
    assert_eq!(check_rerun_count(&app, &p).await, 1);
    assert!(lease(&app, &builder).await.is_none());
}

/// A webhook that says CI finished runs the held check at once.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_finished_ci_webhook_runs_the_held_check_at_once(pool: PgPool) {
    let github = github().await;
    check_runs(&github, true, None).await;
    let app = with_github(pool.clone(), &github).await;
    let (p, builder) = in_review(&app, &pool).await;
    settings(&app, &p, json!({ "merge_after_review": true })).await;
    let check = next(&app, &builder, StationKind::Check, "AC-1").await;
    let mut broke = artifact(
        &check.job,
        Verdict::Error,
        "## Error\nCI on the head has not finished.",
    );
    broke.links.push(link(PR));
    let (status, body) = submit(&app, &check, &broke).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    thrum_server::merge::soon_for_pull(&app.state, org_id(&pool).await, vec![PR.to_owned()]);
    for _ in 0..60 {
        if check_rerun_count(&app, &p).await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(check_rerun_count(&app, &p).await, 1);
    next(&app, &builder, StationKind::Check, "AC-1").await;
}

// ---------------------------------------------------------------------------------------
// A pull request in a GitHub stack is merged through GitHub's stack merge.

const UUID: &str = "630b9d5e-3f2a-4f7e-8b0c-2d5f9a8c1e42";

/// `pull` as GitHub has it when it belongs to a GitHub stack: its bottom part.
fn in_a_stack(mut pull: Value) -> Value {
    pull["stack"] = json!({
        "id": 123_456, "number": 50, "size": 3, "position": 1,
        "base": { "ref": "main", "sha": "d".repeat(40) },
    });
    pull
}

/// GitHub's asynchronous merge of pull request `number` at `sha` answers `status` and `answer`.
async fn merges_stacked(github: &MockServer, number: u64, sha: &str, status: u16, answer: Value) {
    Mock::given(method("PUT"))
        .and(path(format!(
            "/repos/example/api/pulls/{number}/merge-async"
        )))
        .and(body_json(json!({
            "merge_method": "merge", "merge_action": "direct_merge", "sha": sha,
        })))
        .respond_with(ResponseTemplate::new(status).set_body_json(answer))
        .mount(github)
        .await;
}

fn pending() -> Value {
    json!({
        "status": "pending",
        "details": {
            "message": "Merge request enqueued.", "uuid": UUID, "merge_method": "merge",
            "merge_action": "direct_merge", "expected_head_sha": SHA,
        },
    })
}

/// The stack merge `UUID` of pull request 5 reads as `answer`.
async fn stack_merge_reads(github: &MockServer, answer: Value) {
    Mock::given(method("GET"))
        .and(path(format!(
            "/repos/example/api/pulls/5/merge-async/{UUID}"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .mount(github)
        .await;
}

async fn puts(github: &MockServer) -> Vec<String> {
    github
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() == "PUT")
        .map(|r| r.url.path().to_owned())
        .collect()
}

async fn webhook_merged(app: &TestApp, p: &Org, url: &str, sha: &str) {
    let body = json!({
        "action": "closed",
        "pull_request": {
            "html_url": url, "title": "fix(gdpr): mask it", "draft": false,
            "merged": true, "merge_commit_sha": sha, "head": { "ref": "thrum/ac-1" },
        },
    });
    let (bytes, signature) = common::signed(&p.webhook_secret, &body);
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

async fn merge_row(pool: &PgPool) -> (String, String, Option<String>) {
    sqlx::query_as("SELECT state, reason, github_request FROM board_merges WHERE url = $1")
        .bind(PR)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// As on acme-api#455 (AC-104): the plain merge says the pull request is stacked, so the
/// board asks GitHub's stack merge, which runs in the background; the merge is under way until
/// GitHub's `closed` webhook says it landed, and then the item moves to Test.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stacked_pull_request_is_merged_through_githubs_stack_merge(pool: PgPool) {
    let github = github().await;
    reads_as(&github, 5, pull(SHA, "main", "clean", false), None).await;
    merges(
        &github,
        5,
        SHA,
        403,
        json!({
            "message": "Merging stacked PRs via this endpoint is not supported. Use the \
                        asynchronous merge endpoint instead.",
        }),
    )
    .await;
    merges_stacked(&github, 5, SHA, 202, pending()).await;
    stack_merge_reads(&github, pending()).await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;

    let item = until(&app, &p, "AC-1", |i| {
        i["waiting"]["board"]["because"] == "GitHub finishes merging it with its stack merge"
    })
    .await;
    assert_eq!(item["state"], "review");
    assert_eq!(item["waiting"]["board"]["merges"], true, "{item}");
    assert_eq!(item["needs_you"], false, "{item}");
    assert!(timeline_of(&item, "merge_refused").is_empty(), "{item}");
    assert!(timeline_of(&item, "merged_by_board").is_empty(), "{item}");
    assert_eq!(
        merge_row(&pool).await,
        (
            "merging".to_owned(),
            "GitHub is merging it with its stack merge".to_owned(),
            Some(UUID.to_owned())
        )
    );
    // The looks after it follow the request; none asks again.
    thrum_server::merge::attempt(&app.state, item_id(&pool, "AC-1").await, true)
        .await
        .unwrap();
    settled(&app).await;
    assert_eq!(
        puts(&github).await,
        [
            "/repos/example/api/pulls/5/merge",
            "/repos/example/api/pulls/5/merge-async"
        ]
    );
    assert_eq!(org_events(&pool, "merge_unavailable").await, 0);

    // GitHub says it landed.
    let landed = "e".repeat(40);
    webhook_merged(&app, &p, PR, &landed).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test", "{item}");
    let merged = timeline_of(&item, "merged_by_board");
    assert_eq!(merged.len(), 1, "{item}");
    assert_eq!(merged[0]["data"]["url"], PR);
    assert_eq!(merged[0]["data"]["head_sha"], SHA);
    assert_eq!(merged[0]["data"]["merge_sha"], landed.as_str());
    assert!(
        merged[0]["data"]["why"]
            .as_str()
            .unwrap()
            .contains("GitHub merged it with its stack merge"),
        "{item}"
    );
    // The webhook's own move to Test.
    assert_eq!(
        timeline_of(&item, "moved").last().unwrap()["actor"]["kind"],
        "forge"
    );
    assert_eq!(merge_row(&pool).await.0, "merged");
    settled(&app).await;
    assert_eq!(puts(&github).await.len(), 2);
}

/// A pull request GitHub says is in a stack goes to the stack merge at once, and the board's
/// own look at the request finishes it when no webhook comes.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_pull_request_in_a_stack_goes_to_the_stack_merge_and_a_look_finishes_it(pool: PgPool) {
    let github = github().await;
    reads_as(
        &github,
        5,
        in_a_stack(pull(SHA, "main", "clean", false)),
        None,
    )
    .await;
    merges_stacked(&github, 5, SHA, 202, pending()).await;
    let landed = "f".repeat(40);
    stack_merge_reads(
        &github,
        json!({ "status": "merged", "details": { "message": "Pull request was merged.",
                                                 "sha": landed } }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    until(&app, &p, "AC-1", |i| {
        i["waiting"]["board"]["because"] == "GitHub finishes merging it with its stack merge"
    })
    .await;
    thrum_server::merge::attempt(&app.state, item_id(&pool, "AC-1").await, true)
        .await
        .unwrap();
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test", "{item}");
    let merged = timeline_of(&item, "merged_by_board");
    assert_eq!(merged.len(), 1, "{item}");
    assert_eq!(merged[0]["data"]["merge_sha"], landed.as_str());
    assert_eq!(
        timeline_of(&item, "forge").last().unwrap()["data"]["via"],
        "board"
    );
    assert_eq!(
        puts(&github).await,
        ["/repos/example/api/pulls/5/merge-async"]
    );
    // The webhook that follows finds it done.
    webhook_merged(&app, &p, PR, &landed).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(timeline_of(&item, "merged_by_board").len(), 1, "{item}");
}

/// A stack merge GitHub could not finish (a conflict, a rule) is refused once for that head,
/// and the item waits for staff with GitHub's reason.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stack_merge_that_fails_is_refused_once(pool: PgPool) {
    let github = github().await;
    reads_as(
        &github,
        5,
        in_a_stack(pull(SHA, "main", "clean", false)),
        None,
    )
    .await;
    merges_stacked(&github, 5, SHA, 202, pending()).await;
    stack_merge_reads(
        &github,
        json!({ "status": "failed",
                "details": { "message": "Merge conflict: the pull request could not be merged." } }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    let id = item_id(&pool, "AC-1").await;
    until(&app, &p, "AC-1", |i| {
        i["waiting"]["board"]["because"] == "GitHub finishes merging it with its stack merge"
    })
    .await;
    thrum_server::merge::attempt(&app.state, id, true)
        .await
        .unwrap();
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    let reason =
        "GitHub's stack merge failed: Merge conflict: the pull request could not be merged.";
    assert_eq!(
        timeline_of(&item, "merge_refused")
            .iter()
            .map(|e| e["data"].clone())
            .collect::<Vec<_>>(),
        [json!({ "url": PR, "head_sha": SHA, "reason": reason })]
    );
    assert_eq!(
        item["waiting"]["board"],
        json!({ "merges": false, "because": format!("the board could not merge api#5: {reason}") })
    );
    // Once: neither a later look nor the tick asks again.
    thrum_server::merge::attempt(&app.state, id, true)
        .await
        .unwrap();
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        timeline_of(&item, "merge_refused").len(),
        1,
        "recorded once"
    );
    assert_eq!(
        puts(&github).await,
        ["/repos/example/api/pulls/5/merge-async"]
    );
    assert_eq!(merge_row(&pool).await.0, "refused");
}

/// A stack merge GitHub refuses at once (the pull request cannot be merged as asked) is refused
/// once too.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stack_merge_github_refuses_at_once_is_refused_once(pool: PgPool) {
    let github = github().await;
    reads_as(
        &github,
        5,
        in_a_stack(pull(SHA, "main", "clean", false)),
        None,
    )
    .await;
    merges_stacked(
        &github,
        5,
        SHA,
        400,
        json!({ "status": "failed", "details": { "message": "Pull request is closed." } }),
    )
    .await;
    let app = with_github(pool.clone(), &github).await;
    let p = reviewed(&app, true, &[read(PR, SHA, "main", none())]).await;
    let item = until(&app, &p, "AC-1", |i| {
        !timeline_of(i, "merge_refused").is_empty()
    })
    .await;
    assert_eq!(
        timeline_of(&item, "merge_refused")[0]["data"]["reason"],
        "GitHub's stack merge failed: Pull request is closed."
    );
    settled(&app).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        timeline_of(&item, "merge_refused").len(),
        1,
        "recorded once"
    );
    assert_eq!(puts(&github).await.len(), 1);
    assert_eq!(org_events(&pool, "merge_unavailable").await, 0);
}

async fn org_events(pool: &PgPool, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM org_events WHERE kind = $1")
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap()
}
