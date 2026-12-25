//! A published release closes what its commits contain, and a project may ship an item when
//! its verification passes.

mod common;

use common::{Org, TestApp, accepted, artifact, lease, org, signed, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Link, LinkKind, StationKind, Verdict};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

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

/// The pull request at `url` is merged as `sha`; `None`: the event carries no merge commit.
async fn merged(app: &TestApp, p: &Org, url: &str, sha: Option<&str>) {
    let (status, body) = webhook(
        app,
        p,
        "pull_request",
        json!({
            "action": "closed",
            "pull_request": {
                "html_url": url, "title": "fix(profit): show it in XOF", "draft": false,
                "merged": true, "merge_commit_sha": sha, "head": { "ref": "thrum/ac-1" },
            },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn published(app: &TestApp, p: &Org, repository: &str, tag: &str) -> Value {
    let (status, body) = webhook(
        app,
        p,
        "release",
        json!({
            "action": "published",
            "repository": { "full_name": repository },
            "release": {
                "tag_name": tag, "name": tag, "body": "No keys in here.",
                "html_url": format!("https://github.com/{repository}/releases/tag/{tag}"),
            },
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn pr(url: &str) -> Link {
    Link {
        kind: LinkKind::PullRequest,
        url: url.parse().unwrap(),
        title: None,
    }
}

/// Lease the build `runner` may take next, which must be `key`'s, and pass it with `url`.
async fn build(app: &TestApp, runner: &str, key: &str, url: &str) {
    let leased = lease(app, runner).await.expect("a build job");
    assert_eq!(leased.job.station.kind, StationKind::Build);
    assert_eq!(leased.job.item.key.to_string(), key);
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\n3 passed",
    );
    built.links.push(pr(url));
    let (status, body) = submit(app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn pusher(app: &TestApp, p: &Org) -> String {
    let (status, r) = app
        .post(
            &format!("/orgs/{}/runners", p.key),
            &p.staff,
            json!({ "name": "pusher", "kind": "device",
                    "labels": ["build", "push", "stage-access"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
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

/// GitHub's releases of `repository`, newest first: `(tag, days ago)`.
async fn releases(github: &MockServer, repository: &str, tags: &[(&str, i64)]) {
    let listed: Vec<Value> = tags
        .iter()
        .map(|(tag, ago)| {
            json!({
                "tag_name": tag, "draft": false,
                "html_url": format!("https://github.com/{repository}/releases/tag/{tag}"),
                "published_at": (chrono::Utc::now() - chrono::Duration::days(*ago)).to_rfc3339(),
            })
        })
        .collect();
    Mock::given(method("GET"))
        .and(path(format!("/repos/{repository}/releases")))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed))
        .mount(github)
        .await;
}

fn shas(list: &[&str]) -> Value {
    Value::Array(list.iter().map(|s| json!({ "sha": s })).collect())
}

async fn board_with_github(pool: PgPool) -> (TestApp, MockServer) {
    let github = MockServer::start().await;
    let uri = github.uri();
    let app = common::spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    (app, github)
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

const API_PR: &str = "https://github.com/example/api/pull/5";
const WEB_PR: &str = "https://github.com/example/web/pull/6";
const API_RELEASE: &str = "https://github.com/example/api/releases/tag/v1.4.0";
const WEB_RELEASE: &str = "https://github.com/example/web/releases/tag/v2.0.0";

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_release_links_the_parts_it_contains_and_the_item_closes_once_every_repository_is_released(
    pool: PgPool,
) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let parts = json!({ "parts": [
        { "title": "api", "repository": "api", "tasks": "- [ ] api" },
        { "title": "web", "repository": "web", "tasks": "- [ ] web" },
    ] });
    let (status, item) = app.post("/items/AC-1/parts", &p.staff, parts).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    build(&app, &builder, "AC-1.1", API_PR).await;
    build(&app, &builder, "AC-1.2", WEB_PR).await;
    merged(&app, &p, API_PR, Some("a5a5")).await;
    merged(&app, &p, WEB_PR, Some("b6b6")).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    let (status, shipped) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{shipped}");
    assert_eq!(app.item("AC-1.1", &p.staff).await["state"], "ship");

    // The API's release holds the API part's merge commit between v1.3.0 and v1.4.0.
    releases(&github, "example/api", &[("v1.4.0", 0), ("v1.3.0", 7)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/compare/v1.3.0...v1.4.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "commits": shas(&["0000", "a5a5"]) })),
        )
        .expect(1)
        .mount(&github)
        .await;
    let body = published(&app, &p, "example/api", "v1.4.0").await;
    assert_eq!(
        body,
        json!({ "event": "release.published",
                "items": [{ "key": "AC-1.1", "closed": true, "ignored": null }] })
    );
    let api = app.item("AC-1.1", &p.staff).await;
    assert_eq!(links_of(&api, "release"), [API_RELEASE]);
    let released = timeline_of(&api, "released");
    assert_eq!(
        released[0]["data"],
        json!({ "url": API_RELEASE, "tag": "v1.4.0", "pull_requests": [API_PR] })
    );
    assert_eq!(
        (&api["state"], &api["outcome"]),
        (&json!("close"), &json!("done"))
    );
    let web = app.item("AC-1.2", &p.staff).await;
    assert_eq!(web["state"], "ship", "the web is not released yet");
    assert!(links_of(&web, "release").is_empty());
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["state"], "ship", "a part is still to release");

    // The web's first release: every commit of its tag.
    releases(&github, "example/web", &[("v2.0.0", 0)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/commits"))
        .and(query_param("sha", "v2.0.0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(shas(&["b6b6", "1111"])))
        .mount(&github)
        .await;
    published(&app, &p, "example/web", "v2.0.0").await;
    let web = app.item("AC-1.2", &p.staff).await;
    assert_eq!(links_of(&web, "release"), [WEB_RELEASE]);
    assert_eq!(web["outcome"], "done");
    let parent = app.item("AC-1", &p.staff).await;
    assert_eq!(parent["state"], "close");
    assert_eq!(parent["outcome"], "done");

    // The same release again matches nothing.
    let again = published(&app, &p, "example/api", "v1.4.0").await;
    assert_eq!(again["ignored"], "matched already");
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_release_links_an_item_outside_ship_and_closes_it_when_it_gets_there(pool: PgPool) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    build(&app, &builder, "AC-1", API_PR).await;
    // The merge event carries no commit: the release asks GitHub.
    merged(&app, &p, API_PR, None).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "closed", "merged_at": chrono::Utc::now().to_rfc3339(),
            "merge_commit_sha": "a5a5",
        })))
        .expect(1)
        .mount(&github)
        .await;
    releases(&github, "example/api", &[("v1.4.0", 0), ("v1.3.0", 7)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/compare/v1.3.0...v1.4.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "commits": shas(&["a5a5"]) })),
        )
        .mount(&github)
        .await;

    let body = published(&app, &p, "example/api", "v1.4.0").await;
    assert_eq!(
        body["items"],
        json!([{ "key": "AC-1", "closed": false,
                 "ignored": "linked only: it is in test, and only Ship closes on a release" }])
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test", "linked, not moved");
    assert_eq!(links_of(&item, "release"), [API_RELEASE]);
    assert_eq!(timeline_of(&item, "released").len(), 1);

    // The tester passes it: the release already holds it, so it closes at once.
    let (status, _) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK);
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        (&item["state"], &item["outcome"]),
        (&json!("close"), &json!("done"))
    );
    let released: Option<String> =
        sqlx::query_scalar("SELECT released_version FROM items WHERE key = 'AC-1'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(released.as_deref(), Some("v1.4.0"));
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_release_the_board_cannot_read_moves_nothing(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let body = published(&app, &p, "example/api", "v1.4.0").await;
    assert_eq!(body["items"], json!([]));
    assert!(
        body["ignored"]
            .as_str()
            .unwrap()
            .contains("THRUM_GITHUB_TOKEN"),
        "{body}"
    );
}

// ---------------------------------------------------------------------------------------
// Ship on verify

/// AC-1 reaches Test with its verification queued.
async fn on_stage(app: &TestApp, p: &Org, builder: &str) {
    accepted(app, p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    build(app, builder, "AC-1", API_PR).await;
    merged(app, p, API_PR, Some("a5a5")).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
}

async fn verify(app: &TestApp, builder: &str, verdict: Verdict) {
    let leased = lease(app, builder).await.expect("the verification");
    let leased = if leased.job.station.kind == StationKind::Check {
        // The check queued in Review was cancelled by the merge; a lease skips it.
        lease(app, builder).await.expect("the verification")
    } else {
        leased
    };
    assert_eq!(leased.job.station.kind, StationKind::Verify);
    let body = match verdict {
        Verdict::Pass => "## Steps\nOpened it.\n\n## Evidence\nFits.",
        _ => "## Steps\nOpened it.\n\n## Evidence\nStill overflows.",
    };
    let (status, answered) = submit(app, &leased, &artifact(&leased.job, verdict, body)).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_verification_ships_the_item_where_its_project_says_so(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    let (status, project) = app
        .call(
            reqwest::Method::PATCH,
            "/orgs/AC/projects/main",
            &p.staff,
            Some(json!({ "ship_on_verify": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    assert_eq!(project["ship_on_verify"], true);
    on_stage(&app, &p, &builder).await;
    verify(&app, &builder, Verdict::Pass).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "ship");
    let moved = timeline_of(&item, "moved");
    let last = moved.last().unwrap();
    assert_eq!(
        last["data"],
        json!({ "from": "test", "to": "ship", "ship_on_verify": true })
    );
    assert_eq!(last["actor"]["kind"], "system");
    let release = lease(&app, &p.runner).await.expect("the release note");
    assert_eq!(release.job.station.kind, StationKind::Release);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passing_verification_leaves_the_item_in_test_by_default(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    let (_, projects) = app.get("/orgs/AC/projects", &p.staff).await;
    assert_eq!(projects[0]["ship_on_verify"], false, "off by default");
    on_stage(&app, &p, &builder).await;
    verify(&app, &builder, Verdict::Pass).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test", "a tester passes it");
    assert_eq!(item["waiting"], json!({ "kind": "tester", "on": "tester" }));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_verification_stays_in_test_and_the_tester_still_fails_it(pool: PgPool) {
    let app = common::spawn(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    app.call(
        reqwest::Method::PATCH,
        "/orgs/AC/projects/main",
        &p.staff,
        Some(json!({ "ship_on_verify": true })),
    )
    .await;
    on_stage(&app, &p, &builder).await;
    verify(&app, &builder, Verdict::Fail).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    let (status, item) = app
        .post(
            "/items/AC-1/moves",
            &p.tester,
            json!({ "to": "build", "reason": "The totals still overflow at 360 px." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "build");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_history_sync_reads_releases_and_closes_what_they_hold(pool: PgPool) {
    use wiremock::matchers::path_regex;
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    build(&app, &builder, "AC-1", API_PR).await;

    let now = chrono::Utc::now().to_rfc3339();
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 5, "html_url": API_PR, "title": "fix(profit): x",
            "user": { "login": "thrum-bot" }, "state": "closed", "draft": false,
            "created_at": now, "updated_at": now, "merged_at": now, "closed_at": now,
            "head": { "sha": "h5" }, "merge_commit_sha": "a5a5",
        }])))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "commits": 1, "additions": 2, "deletions": 0 })),
        )
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path_regex("^/repos/example/(api|web)/commits$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    // The first read sees no release yet; the merge takes the item to Test.
    Mock::given(method("GET"))
        .and(path("/repos/example/api/releases"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .up_to_n_times(1)
        .mount(&github)
        .await;
    let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    let (status, _) = app
        .post("/items/AC-1/moves", &p.tester, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::OK);

    // The next read finds v1.4.0, which holds the merge: the item closes as done.
    releases(&github, "example/api", &[("v1.4.0", 0), ("v1.3.0", 7)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/compare/v1.3.0...v1.4.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "commits": shas(&["a5a5"]) })),
        )
        .expect(1)
        .mount(&github)
        .await;
    app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        (&item["state"], &item["outcome"]),
        (&json!("close"), &json!("done"))
    );
    assert_eq!(links_of(&item, "release"), [API_RELEASE]);
    // Read again, v1.4.0 is matched already; v1.3.0 holds nothing linked.
    app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(
        timeline_of(&app.item("AC-1", &p.staff).await, "released").len(),
        1
    );
    github.verify().await;
}

// ---------------------------------------------------------------------------------------
// Shipped elsewhere

/// Staff ship `key` from where it stands, with `reason`.
async fn ship_elsewhere(app: &TestApp, p: &Org, key: &str, reason: &str) -> (StatusCode, Value) {
    app.post(
        &format!("/items/{key}/moves"),
        &p.staff,
        json!({ "to": "ship", "reason": reason }),
    )
    .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn work_shipped_elsewhere_links_the_pull_requests_its_reason_names_and_closes_as_done(
    pool: PgPool,
) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    repositories(&app, &p).await;
    common::file(&app, &p, &p.reporter, "Built in a session").await;
    common::file(&app, &p, &p.reporter, "Merged, not released").await;
    // The pull request merged and shipped in v1.4.0 before any item linked it.
    merged(&app, &p, API_PR, Some("a5a5")).await;
    releases(&github, "example/api", &[("v1.4.0", 0), ("v1.3.0", 7)]).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/compare/v1.3.0...v1.4.0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "commits": shas(&["a5a5"]) })),
        )
        .mount(&github)
        .await;
    assert_eq!(
        published(&app, &p, "example/api", "v1.4.0").await["items"],
        json!([])
    );

    // A reason is required, and it names a pull request; nobody but staff ships from Plan.
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "ship" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "plan → ship needs a reason");
    let (status, body) = ship_elsewhere(&app, &p, "AC-1", "Shipped by hand").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["message"],
        "say which pull requests shipped AC-1: a link, owner/name#12, or a repository's name \
         and number (api#12)"
    );
    for who in [&p.reporter, &p.tester] {
        let (status, body) = app
            .post(
                "/items/AC-1/moves",
                who,
                json!({ "to": "ship", "reason": "api#5" }),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "plan");

    // Its pull request is in a release already: it closes as done at once.
    let reason = "Built and merged in a session: api#5.";
    let (status, body) = ship_elsewhere(&app, &p, "AC-1", reason).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        (&item["state"], &item["outcome"]),
        (&json!("close"), &json!("done"))
    );
    assert_eq!(links_of(&item, "pull_request"), [API_PR]);
    let moved = timeline_of(&item, "moved");
    assert_eq!(
        moved[0]["data"],
        json!({ "from": "plan", "to": "ship", "reason": reason, "pull_requests": [API_PR] })
    );
    assert_eq!(moved[1]["data"]["outcome"], "done");

    // One the board knows nothing of waits in Ship, where the release station runs; staff
    // close it as done from there.
    let (status, body) =
        ship_elsewhere(&app, &p, "AC-2", &format!("See {WEB_PR} and api#5 again")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-2", &p.staff).await;
    assert_eq!(item["state"], "ship");
    assert_eq!(links_of(&item, "pull_request"), [API_PR, WEB_PR]);
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT j.station FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = 'AC-2' AND j.status = 'queued'",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(jobs, ["release"]);
    let (status, body) = app
        .post("/items/AC-2/moves", &p.staff, json!({ "to": "close" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(app.item("AC-2", &p.staff).await["outcome"], "done");
}

// ---------------------------------------------------------------------------------------
// Catching up on Ship

/// The board matched these releases of `repository` before: `(tag, days ago)`.
async fn matched_before(app: &TestApp, repository: &str, tags: &[(&str, i64)]) {
    for (tag, ago) in tags {
        sqlx::query(
            "INSERT INTO forge_releases (org_id, repository, tag, url, published_at) \
             SELECT id, $1, $2, $3, now() - make_interval(days => $4) FROM orgs WHERE key = 'AC'",
        )
        .bind(repository)
        .bind(tag)
        .bind(format!(
            "https://github.com/{repository}/releases/tag/{tag}"
        ))
        .bind(i32::try_from(*ago).unwrap())
        .execute(&app.state.db)
        .await
        .unwrap();
    }
}

/// GitHub compares tag `tag` with commit `sha` and says `status`, once.
async fn compared(github: &MockServer, tag: &str, sha: &str, status: &str, times: u64) {
    Mock::given(method("GET"))
        .and(path(format!("/repos/example/api/compare/{tag}...{sha}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": status })))
        .expect(times)
        .mount(github)
        .await;
}

async fn catch_up(app: &TestApp) {
    thrum_server::board::releases::catch_up_due(&app.state)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn ship_learns_a_merge_the_board_missed_and_closes_in_the_earliest_release_holding_it(
    pool: PgPool,
) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    // Three releases were matched before the board knew the merge: none linked it.
    matched_before(
        &app,
        "example/api",
        &[("v1.3.0", 21), ("v1.4.0", 14), ("v1.5.0", 7)],
    )
    .await;
    common::file(&app, &p, &p.reporter, "Shipped weeks ago").await;
    let (status, body) = ship_elsewhere(&app, &p, "AC-1", "Merged long ago: example/api#5").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "ship", "the board does not know the merge");

    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/5"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "closed", "merged_at": (chrono::Utc::now() - chrono::Duration::days(18)).to_rfc3339(),
            "merge_commit_sha": "a5a5",
        })))
        .expect(1)
        .mount(&github)
        .await;
    // The newest holds it, the oldest does not, v1.4.0 is the first that does.
    compared(&github, "v1.5.0", "a5a5", "behind", 1).await;
    compared(&github, "v1.3.0", "a5a5", "ahead", 1).await;
    compared(&github, "v1.4.0", "a5a5", "behind", 1).await;
    catch_up(&app).await;

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        (&item["state"], &item["outcome"]),
        (&json!("close"), &json!("done"))
    );
    let v140 = "https://github.com/example/api/releases/tag/v1.4.0";
    assert_eq!(links_of(&item, "release"), [v140]);
    let released = timeline_of(&item, "released");
    assert_eq!(
        released[0]["data"],
        json!({ "url": v140, "tag": "v1.4.0", "pull_requests": [API_PR] })
    );
    let (version, release): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT i.released_version, m.release_tag FROM items i, forge_merges m \
         WHERE i.key = 'AC-1' AND m.url = $1",
    )
    .bind(API_PR)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(
        (version.as_deref(), release.as_deref()),
        (Some("v1.4.0"), Some("v1.4.0"))
    );

    // Nothing is left to catch up: GitHub is not asked again.
    catch_up(&app).await;
    assert_eq!(
        timeline_of(&app.item("AC-1", &p.staff).await, "released").len(),
        1
    );
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_merge_no_release_holds_yet_stays_in_ship(pool: PgPool) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    merged(&app, &p, API_PR, Some("a5a5")).await;
    matched_before(&app, "example/api", &[("v1.3.0", 14), ("v1.4.0", 7)]).await;
    common::file(&app, &p, &p.reporter, "Shipped weeks ago").await;
    let (status, body) = ship_elsewhere(&app, &p, "AC-1", "example/api#5").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The newest release does not hold the merge, so no older one does: one call a pass.
    compared(&github, "v1.4.0", "a5a5", "ahead", 2).await;
    compared(&github, "v1.3.0", "a5a5", "ahead", 0).await;
    catch_up(&app).await;
    catch_up(&app).await;

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "ship");
    assert!(links_of(&item, "release").is_empty());
    assert!(timeline_of(&item, "released").is_empty());
    let release: Option<String> =
        sqlx::query_scalar("SELECT release_url FROM forge_merges WHERE url = $1")
            .bind(API_PR)
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(release, None);
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_catch_up_asks_github_at_most_its_share_a_pass(pool: PgPool) {
    use wiremock::matchers::path_regex;
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    let cap = thrum_server::board::releases::MAX_CATCH_UP_CALLS;
    let reason: Vec<String> = (1..=cap + 10).map(|n| format!("example/api#{n}")).collect();
    common::file(&app, &p, &p.reporter, "Shipped weeks ago").await;
    let (status, body) = ship_elsewhere(&app, &p, "AC-1", &reason.join(" ")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        links_of(&app.item("AC-1", &p.staff).await, "pull_request").len(),
        cap + 10
    );

    // Every one is still open: nothing is learnt, and each pass asks `cap` of them.
    Mock::given(method("GET"))
        .and(path_regex(r"^/repos/example/api/pulls/\d+$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "open", "merged_at": null, "merge_commit_sha": null,
        })))
        .expect(u64::try_from(cap).unwrap())
        .mount(&github)
        .await;
    let org_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let done = thrum_server::board::releases::catch_up(&app.state, org_id)
        .await
        .unwrap();
    assert_eq!((done.calls, done.learnt), (cap, 0));
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "ship");
    github.verify().await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_catch_up_leaves_items_outside_ship_alone(pool: PgPool) {
    let (app, github) = board_with_github(pool).await;
    let p = org(&app).await;
    let builder = pusher(&app, &p).await;
    accepted(&app, &p).await;
    app.post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    build(&app, &builder, "AC-1", API_PR).await;
    merged(&app, &p, API_PR, Some("a5a5")).await;
    assert_eq!(app.item("AC-1", &p.staff).await["state"], "test");
    matched_before(&app, "example/api", &[("v1.4.0", 7)]).await;
    // Another item, in Plan, links a pull request the board does not know.
    common::file(&app, &p, &p.reporter, "Not shipped").await;
    sqlx::query(
        "INSERT INTO item_links (item_id, kind, url) \
         SELECT id, 'pull_request', $1 FROM items WHERE key = 'AC-2'",
    )
    .bind(WEB_PR)
    .execute(&app.state.db)
    .await
    .unwrap();
    // A third stands in Ship, so the pass runs: only its pull request is asked.
    common::file(&app, &p, &p.reporter, "Shipped, still open").await;
    let (status, body) = ship_elsewhere(&app, &p, "AC-3", "example/api#9").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    compared(&github, "v1.4.0", "a5a5", "behind", 0).await;
    Mock::given(method("GET"))
        .and(path("/repos/example/web/pulls/6"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "open", "merged_at": null, "merge_commit_sha": null,
        })))
        .expect(1)
        .mount(&github)
        .await;
    catch_up(&app).await;

    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "test");
    assert!(links_of(&item, "release").is_empty());
    assert_eq!(app.item("AC-2", &p.staff).await["state"], "plan");
    assert_eq!(app.item("AC-3", &p.staff).await["state"], "ship");
    github.verify().await;
}
