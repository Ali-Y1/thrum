//! Insights: what is open and waits, the weekly flow, time per column, station quality.

mod common;

use common::{PLAN_PASS, TRIAGE_PASS, answer, file, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{StationKind, Verdict};

fn station<'a>(insights: &'a Value, name: &str) -> &'a Value {
    insights["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == name)
        .unwrap()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn insights_show_the_board_flow_and_the_stations(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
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
    app.post(
        "/items/AC-1/rerun",
        &p.staff,
        json!({ "station": "plan", "feedback": "Smaller, please." }),
    )
    .await;
    answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    file(&app, &p, &p.other_reporter, "Not a bug").await;
    app.post(
        "/items/AC-2/moves",
        &p.staff,
        json!({ "to": "close", "reason": "Works as designed." }),
    )
    .await;

    let (status, _) = app.get("/orgs/AC/insights", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, i) = app.get("/orgs/AC/insights?days=30", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{i}");
    assert_eq!(i["days"], 30);
    assert_eq!(i["open"][0], json!({ "column": "plan", "items": 1 }));
    assert_eq!(
        i["open"].as_array().unwrap().len(),
        6,
        "every column but close"
    );
    assert_eq!(i["waiting"]["approval"], 1, "AC-1's plan waits for staff");
    let week = i["weeks"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(
        (week["filed"].clone(), week["wont_do"].clone()),
        (json!(2), json!(1))
    );
    assert_eq!(i["weeks"].as_array().unwrap().len(), 8);
    // AC-2 spent its time in Plan before it was closed.
    assert_eq!(i["column_hours"][0]["column"], "plan");
    assert_eq!(i["column_hours"][0]["count"], 1);
    assert_eq!(i["cycle_hours"]["count"], 0, "nothing done yet");
    let plan = station(&i, "plan");
    assert_eq!(
        (plan["runs"].clone(), plan["pass"].clone()),
        (json!(2), json!(2))
    );
    assert_eq!(plan["sent_back"], 1);
    assert!(plan.get("cost_usd_micros").is_none(), "no cost in insights");
    assert_eq!(station(&i, "triage")["runs"], 1);
    assert!(i.get("spend").is_none());
    // Features, bugs and tasks: both are bugs; one closed as won't do, none done.
    assert_eq!(
        i["kinds"][1],
        json!({ "kind": "bug", "open": 1, "filed": 2, "done": 0 })
    );
    // Not connected to GitHub: no pull requests, no commits, and it says so.
    assert_eq!(i["pull_requests"]["synced_at"], Value::Null);
    assert_eq!(i["commits"]["synced_at"], Value::Null);
    assert_eq!(i["commits"]["weeks"].as_array().unwrap().len(), 8);

    // One space's view.
    let (_, globex) = app
        .get(
            &format!("/orgs/AC/insights?space_id={}", p.globex),
            &p.staff,
        )
        .await;
    assert_eq!(globex["open"][0]["items"], 0);
    assert_eq!(station(&globex, "plan")["runs"], 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn pull_requests_and_commits_come_from_github(pool: PgPool) {
    use chrono::{Duration, Utc};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let github = MockServer::start().await;
    let at = |days: i64| (Utc::now() - Duration::days(days)).to_rfc3339();
    let merged = "https://github.com/example/api/pull/5";
    Mock::given(method("GET"))
        .and(path("/repos/example/api/pulls"))
        .and(header("authorization", "Bearer gh-read-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            { "number": 6, "html_url": "https://github.com/example/api/pull/6", "title": "wip",
              "user": { "login": "kim" }, "state": "open", "draft": true,
              "created_at": at(1), "updated_at": at(1), "merged_at": null, "closed_at": null },
            { "number": 5, "html_url": merged, "title": "feat(calc-core): profit",
              "user": { "login": "kim" }, "state": "closed", "draft": false,
              "created_at": at(3), "updated_at": at(2), "merged_at": at(2), "closed_at": at(2) },
            { "number": 1, "html_url": "https://github.com/example/api/pull/1", "title": "old",
              "user": null, "state": "closed", "draft": false,
              "created_at": at(400), "updated_at": at(400), "merged_at": at(400), "closed_at": at(400) }
        ])))
        .mount(&github)
        .await;
    for (n, adds) in [(5, 120), (6, 7)] {
        Mock::given(method("GET"))
            .and(path(format!("/repos/example/api/pulls/{n}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "commits": 2, "additions": adds, "deletions": 30 })),
            )
            .mount(&github)
            .await;
    }
    let commit = |sha: &str, message: &str, days: i64| {
        json!({ "sha": sha, "author": { "login": "kim" },
                "commit": { "message": message, "committer": { "date": at(days) } } })
    };
    Mock::given(method("GET"))
        .and(path("/repos/example/api/commits"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            commit("a1", "feat(calc-core): profit in the invoice currency\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>", 2),
            commit("a2", "fix(reports): totals", 3),
            commit("a3", "Merge pull request #5 from example/thrum/ac-2", 2),
            commit("a4", "Update README.md", 4),
        ])))
        .mount(&github)
        .await;

    let uri = github.uri();
    let app = thrum_server_test_app(pool, uri).await;
    let p = org(&app).await;
    let (status, _) = app
        .post(
            "/orgs/AC/projects/main/repositories",
            &p.staff,
            json!({ "name": "api", "url": "https://github.com/example/api" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    file(&app, &p, &p.reporter, "Profit in XOF").await;
    app.sql(&format!(
        "INSERT INTO item_links (item_id, kind, url) SELECT id, 'pull_request', '{merged}' FROM items WHERE key = 'AC-1'"
    ))
    .await;

    let (status, _) = app
        .post("/orgs/AC/history/sync", &p.reporter, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, synced) = app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(synced["repositories"], 1);
    // A second read changes nothing.
    app.post("/orgs/AC/history/sync", &p.staff, json!({})).await;

    let (_, i) = app.get("/orgs/AC/insights?days=30", &p.staff).await;
    let prs = &i["pull_requests"];
    assert!(prs["synced_at"].is_string(), "{i}");
    assert_eq!(
        (
            prs["open"].clone(),
            prs["draft"].clone(),
            prs["opened"].clone(),
            prs["merged"].clone()
        ),
        (json!(1), json!(1), json!(2), json!(1))
    );
    assert_eq!(prs["from_board"], 1, "AC-1 links the merged one");
    assert_eq!(prs["additions"], 120);
    assert_eq!(prs["merge_hours"]["median"], 24.0);
    assert_eq!(prs["repositories"][0]["repository"], "example/api");
    let commits = &i["commits"];
    assert_eq!(
        (
            commits["total"].clone(),
            commits["merges"].clone(),
            commits["ai"].clone()
        ),
        (json!(4), json!(1), json!(1))
    );
    let kinds: Vec<(String, i64)> = commits["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            (
                k["kind"].as_str().unwrap().to_owned(),
                k["count"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [("feat".into(), 1), ("fix".into(), 1), ("other".into(), 1)]
    );
    let weeks = commits["weeks"].as_array().unwrap();
    let total: i64 = weeks.iter().map(|w| w["count"].as_i64().unwrap()).sum();
    assert_eq!(total, 3, "merges are not counted as work");
}

/// A board that reads GitHub at `github` with a read token.
async fn thrum_server_test_app(pool: PgPool, github: String) -> common::TestApp {
    common::spawn_with(pool, move |c| {
        c.github_api = github;
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "gh-read-token".to_owned());
    })
    .await
}
