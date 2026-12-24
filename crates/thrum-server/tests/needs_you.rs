//! "Needs you" depends on who is looking: an item says who it waits on
//! (`waiting.on`) and whether that is the reader (`needs_you`); an epic counts the members that
//! wait for the reader among those the reader sees.

mod common;

use common::{
    Org, TestApp, accepted, answer, artifact, file, lease, org, signed, spawn, spawn_with, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Link, LinkKind, StationKind, Verdict};

/// The chat's next run on `key` ends needing a person: with questions it waits for the
/// reporter, without them a station holds it for staff.
async fn triage_needs_human(app: &TestApp, p: &Org, key: &str, questions: bool) {
    let leased = lease(app, &p.runner).await.expect("a triage job");
    assert_eq!(leased.job.item.key.to_string(), key);
    let body = if questions {
        "## Questions\n1. Which statement?"
    } else {
        "## Handover\nStaff, look."
    };
    let (status, answered) = submit(
        app,
        &leased,
        &artifact(&leased.job, Verdict::NeedsHuman, body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
}

/// `(waiting.on, needs_you)` of `key` for each reader, in the order given.
async fn seen_by(app: &TestApp, key: &str, readers: &[&str]) -> Vec<(Value, Value)> {
    let mut out = Vec::new();
    for token in readers {
        let item = app.item(key, token).await;
        out.push((item["waiting"]["on"].clone(), item["needs_you"].clone()));
    }
    out
}

fn yes(on: &str) -> (Value, Value) {
    (json!(on), json!(true))
}

fn no(on: &str) -> (Value, Value) {
    (json!(on), json!(false))
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_reporters_answer_needs_the_reporter_not_staff(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    triage_needs_human(&app, &p, "AC-1", true).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "reporter", "on": "reporter" })
    );
    // Staff did not file it, and a tester only answers what they filed.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.reporter, &p.tester, &p.staff]).await,
        [yes("reporter"), no("reporter"), no("reporter")]
    );
    // Another space never learns of it.
    let (status, _) = app.get("/items/AC-1", &p.other_reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_tester_who_filed_the_item_is_its_reporter(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.tester, "Tom found it").await;
    triage_needs_human(&app, &p, "AC-1", true).await;
    // The space's reporter may answer too; staff did not file it.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.tester, &p.reporter, &p.staff]).await,
        [yes("reporter"), yes("reporter"), no("reporter")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_held_station_needs_staff_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    triage_needs_human(&app, &p, "AC-1", false).await;
    assert_eq!(
        app.item("AC-1", &p.reporter).await["waiting"],
        json!({ "kind": "held", "station": "triage", "verdict": "needs_human", "on": "staff" })
    );
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.staff, &p.reporter, &p.tester]).await,
        [yes("staff"), no("staff"), no("staff")]
    );
    // The list says the same as the item, per reader.
    for (token, needs) in [(&p.staff, true), (&p.reporter, false)] {
        let (status, list) = app.get("/orgs/AC/items", token).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        assert_eq!(list[0]["key"], "AC-1");
        assert_eq!(list[0]["needs_you"], needs);
    }
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_approval_needs_staff_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // AC-1 waits in Spec for its approval.
    accepted(&app, &p).await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "approval", "station": "spec", "on": "staff" })
    );
    // Its reporter filed it, but an approval is staff's.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.staff, &p.reporter, &p.tester]).await,
        [yes("staff"), no("staff"), no("staff")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_test_needs_a_tester_only(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "It is broken").await;
    // Straight to Test with nothing running: it waits for a tester.
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    app.sql("UPDATE items SET state = 'test' WHERE key = 'AC-1'")
        .await;
    assert_eq!(
        app.item("AC-1", &p.staff).await["waiting"],
        json!({ "kind": "tester", "on": "tester" })
    );
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.tester, &p.reporter, &p.staff]).await,
        [yes("tester"), no("tester"), no("tester")]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_epic_counts_what_waits_for_its_reader_among_what_they_see(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Asks the reporter").await; // AC-1, Acme
    file(&app, &p, &p.reporter, "Held for staff").await; // AC-2, Acme
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Staff's own, held", "body": "b", "kind": "task" }),
        )
        .await; // AC-3, internal
    assert_eq!(status, StatusCode::OK, "{body}");
    triage_needs_human(&app, &p, "AC-1", true).await;
    triage_needs_human(&app, &p, "AC-2", false).await;
    triage_needs_human(&app, &p, "AC-3", false).await;
    let (status, body) = app
        .post(
            "/orgs/AC/items",
            &p.staff,
            json!({ "title": "Goal", "body": "The goal.", "kind": "epic", "space_id": p.acme }),
        )
        .await; // AC-4, Acme
    assert_eq!(status, StatusCode::OK, "{body}");
    for member in ["AC-1", "AC-2", "AC-3"] {
        let (status, body) = app
            .put(
                &format!("/items/{member}/epic"),
                &p.staff,
                json!({ "epic": "AC-4" }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let needs = |epic: &Value| -> Vec<(String, bool)> {
        epic["members"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    m["key"].as_str().unwrap().to_owned(),
                    m["needs_you"].as_bool().unwrap(),
                )
            })
            .collect()
    };

    // Staff: the two held members, not the reporter's answer.
    let staff = app.item("AC-4", &p.staff).await;
    assert_eq!(staff["needs_you"], false, "an epic waits for nobody itself");
    assert_eq!(staff["progress"]["needs_you"], 2);
    assert_eq!(
        needs(&staff),
        [
            ("AC-3".to_owned(), true),
            ("AC-2".to_owned(), true),
            ("AC-1".to_owned(), false)
        ]
    );
    assert_eq!(staff["members"][2]["waiting"]["on"], "reporter");

    // The reporter: their answer only; the internal held member is neither listed nor
    // counted.
    let reporter = app.item("AC-4", &p.reporter).await;
    assert_eq!(reporter["progress"]["needs_you"], 1);
    assert_eq!(reporter["progress"]["total"], 2);
    assert_eq!(
        needs(&reporter),
        [("AC-2".to_owned(), false), ("AC-1".to_owned(), true)]
    );
    assert_eq!(reporter["members"][0]["waiting"]["on"], "staff");

    // The tester: nothing is theirs.
    let tester = app.item("AC-4", &p.tester).await;
    assert_eq!(tester["progress"]["needs_you"], 0);
    assert_eq!(
        needs(&tester),
        [("AC-2".to_owned(), false), ("AC-1".to_owned(), false)]
    );
}

const PR: &str = "https://github.com/example/app/pull/7";

const REVIEW_PASS: &str = "## Findings\nOne nit.\n\n## Contracts\nKept.";
const REVIEW_FAIL: &str = "## Findings\nA major one.\n\n## Contracts\nBroken.";

/// AC-1 in Review with its check passed and its review queued: staff move it there from Build,
/// as the forge does when its pull request is ready.
async fn in_review(app: &TestApp, p: &Org) {
    accepted(app, p).await;
    for to in ["build", "review"] {
        let (status, item) = app
            .post("/items/AC-1/moves", &p.staff, json!({ "to": to }))
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
    }
    pass_check(app, p).await;
}

/// AC-1's queued check passes, linking its pull request.
async fn pass_check(app: &TestApp, p: &Org) {
    let check = lease(app, &p.builder).await.expect("the check");
    assert_eq!(check.job.station.kind, StationKind::Check);
    let mut passed = artifact(
        &check.job,
        Verdict::Pass,
        "## Gates\nAll.\n\n## Diff summary\nSmall.",
    );
    passed.links.push(Link {
        kind: LinkKind::PullRequest,
        url: PR.parse().unwrap(),
        title: None,
    });
    let (status, body) = submit(app, &check, &passed).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_passed_check_and_review_wait_for_staff_to_merge(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    in_review(&app, &p).await;
    // The review still runs: nothing waits.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], Value::Null);
    assert_eq!(item["needs_you"], false);

    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review", "nothing moves");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    // Its reporter filed it, but the merge is staff's.
    assert_eq!(
        seen_by(&app, "AC-1", &[&p.staff, &p.reporter, &p.tester]).await,
        [yes("staff"), no("staff"), no("staff")]
    );
    // The list says it too.
    let (status, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list[0]["waiting"]["kind"], "merge");
    assert_eq!(list[0]["needs_you"], true);
    // And the insights count it.
    let (status, insights) = app.get("/orgs/AC/insights", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{insights}");
    assert_eq!(insights["waiting"]["merge"], 1);

    // Sent back, the review runs again: nothing waits until it passes again.
    let (status, item) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "review", "feedback": "Look at the totals again." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["waiting"], Value::Null);
    assert_eq!(item["needs_you"], false);
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;
    assert_eq!(app.item("AC-1", &p.staff).await["waiting"]["kind"], "merge");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_failed_review_holds_the_item_and_a_skip_leaves_it_to_merge(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    in_review(&app, &p).await;
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Fail,
        REVIEW_FAIL,
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review", "no fix loop in this project");
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "review", "verdict": "fail", "on": "staff" })
    );
    // Staff skip the review with a reason: the check passed, so the merge is theirs.
    let (status, item) = app
        .post(
            "/items/AC-1/skip",
            &p.staff,
            json!({ "station": "review", "reason": "reviewed by hand" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert_eq!(item["needs_you"], true);

    // Back to Build and into Review again: the earlier results do not count.
    for to in ["build", "review"] {
        let (status, item) = app
            .post("/items/AC-1/moves", &p.staff, json!({ "to": to }))
            .await;
        assert_eq!(status, StatusCode::OK, "{item}");
    }
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status IN ('queued', 'leased')")
        .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(item["waiting"], Value::Null, "its check has not run again");
    assert_eq!(item["needs_you"], false);
}

/// New commits reach AC-1's pull request, whose head is now `head`: GitHub's `synchronize`.
async fn pushed(app: &TestApp, p: &Org, head: &str) -> Value {
    let body = json!({
        "action": "synchronize",
        "pull_request": {
            "html_url": PR, "title": "Fix the totals", "draft": false, "merged": false,
            "head": { "ref": "fix/AC-1", "sha": head },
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
    answer
}

/// The data of the item's `restarted` entries, oldest first.
fn restarts(item: &Value) -> Vec<Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "restarted")
        .map(|e| e["data"].clone())
        .collect()
}

fn queued(item: &Value) -> Vec<&str> {
    item["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j["station"].as_str().unwrap())
        .collect()
}

/// AC-1 in Review, its check and review passed: it waits for the merge.
async fn waiting_for_the_merge(app: &TestApp, p: &Org) {
    in_review(app, p).await;
    answer(
        app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"]["kind"], "merge");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn new_commits_run_the_review_column_again_before_the_merge(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    waiting_for_the_merge(&app, &p).await;

    // The review read an older head: the column starts again from the check.
    pushed(&app, &p, "b2").await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "review");
    assert_eq!(item["waiting"], Value::Null);
    assert_eq!(item["needs_you"], false);
    assert_eq!(queued(&item), ["check"]);
    assert_eq!(
        restarts(&item),
        [json!({ "column": "review", "because": "new_commits", "cancelled": [] })]
    );
    let tail: Vec<&str> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .take(3)
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert_eq!(tail, ["forge", "job_queued", "restarted"]);

    // The check passes on the new head; until the review does too, nothing waits for the
    // merge. New commits while the review runs cancel it.
    pass_check(&app, &p).await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        (item["waiting"].clone(), queued(&item)),
        (Value::Null, vec!["review"])
    );
    let review = lease(&app, &p.runner).await.expect("the review");
    pushed(&app, &p, "b3").await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(queued(&item), ["check"]);
    assert_eq!(restarts(&item)[1]["cancelled"], json!(["review"]));
    let (status, _) = submit(
        &app,
        &review,
        &artifact(&review.job, Verdict::Pass, REVIEW_PASS),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::OK,
        "the cancelled review's answer is refused"
    );
    assert_eq!(app.item("AC-1", &p.staff).await["waiting"], Value::Null);

    pass_check(&app, &p).await;
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
    assert_eq!(item["needs_you"], true);

    // In Build the commits are the build's own: nothing starts again.
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let answer = pushed(&app, &p, "b4").await;
    assert_eq!(answer["items"][0]["ignored"], "no check runs in build");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(queued(&item), ["build"]);
    assert_eq!(restarts(&item).len(), 2);
}

/// GitHub as the history sync reads it: AC-1's pull request, open, at `head`; once.
async fn github_reads(github: &wiremock::MockServer, head: &str) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};
    let now = chrono::Utc::now().to_rfc3339();
    Mock::given(method("GET"))
        .and(path("/repos/example/app/pulls"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "number": 7, "html_url": PR, "title": "Fix the totals", "user": { "login": "sam" },
            "state": "open", "draft": false, "created_at": now, "updated_at": now,
            "merged_at": null, "closed_at": null, "head": { "sha": head },
        }])))
        .up_to_n_times(1)
        .mount(github)
        .await;
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_history_sync_runs_the_column_again_once_per_new_head(pool: PgPool) {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let github = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/pulls/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "state": "open", "commits": 2, "additions": 3, "deletions": 1,
        })))
        .mount(&github)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/example/app/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&github)
        .await;
    let uri = github.uri();
    let app = spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    let (status, repo) = app
        .post(
            "/orgs/AC/projects/main/repositories",
            &p.staff,
            json!({ "name": "app", "url": "https://github.com/example/app",
                    "github_full_name": "example/app" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{repo}");
    waiting_for_the_merge(&app, &p).await;
    app.sql(&format!(
        "INSERT INTO item_links (item_id, kind, url) SELECT id, 'pull_request', '{PR}' \
         FROM items WHERE key = 'AC-1'"
    ))
    .await;
    let sync = || async {
        let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{synced}");
        app.item("AC-1", &p.staff).await
    };

    // The first read only learns the head.
    github_reads(&github, "a1").await;
    let item = sync().await;
    assert_eq!(item["waiting"]["kind"], "merge");
    assert!(restarts(&item).is_empty());

    // The next sees new commits no webhook told of: the column starts again.
    github_reads(&github, "b1").await;
    let item = sync().await;
    assert_eq!(item["waiting"], Value::Null);
    assert_eq!(queued(&item), ["check"]);
    assert_eq!(restarts(&item).len(), 1);
    let forge: Vec<&Value> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "forge")
        .collect();
    assert_eq!(forge.last().unwrap()["data"]["via"], "sync");
    assert_eq!(
        forge.last().unwrap()["data"]["event"],
        "pull_request.synchronize"
    );
    pass_check(&app, &p).await;
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;

    // A webhook told of the next commits: the sync reading the same head starts nothing again.
    pushed(&app, &p, "c1").await;
    pass_check(&app, &p).await;
    answer(
        &app,
        &p.runner,
        StationKind::Review,
        Verdict::Pass,
        REVIEW_PASS,
    )
    .await;
    github_reads(&github, "c1").await;
    let item = sync().await;
    assert_eq!(restarts(&item).len(), 2, "one for b1, one for c1");
    assert_eq!(item["waiting"], json!({ "kind": "merge", "on": "staff" }));
}
