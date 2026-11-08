//! Related items tune themselves: a run queues its judge as a board task a runner
//! takes, keeps the verdicts the runner sends as marks, scores every setting on the
//! marks and proposes the best; staff accept or reject it.

mod common;

use std::time::Duration;

use common::{TestApp, org, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_server::{triage::embeddings, triage::related_tuning};

async fn spawn_judged(pool: PgPool) -> TestApp {
    spawn_with(pool, |c| {
        // On, but never called: nothing refreshes vectors in a test.
        c.vars.insert(
            embeddings::URL_NAME.to_owned(),
            "http://127.0.0.1:9/v1/embeddings".to_owned(),
        );
        c.vars
            .insert(embeddings::MODEL_NAME.to_owned(), "test".to_owned());
    })
    .await
}

/// The stand-in judge: a candidate is related when its text opens with the item's first word.
fn judge(task: &Value) -> Value {
    let group = |v: &Value| {
        v["text"]
            .as_str()
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned()
    };
    let verdicts: Vec<Value> = task["payload"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            let related: Vec<&Value> = item["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| group(c) == group(item))
                .map(|c| &c["key"])
                .collect();
            json!({ "item": item["key"], "related": related })
        })
        .collect();
    json!(verdicts)
}

/// A token's POST, for the task routes.
async fn post_as(app: &TestApp, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
    app.call(Method::POST, path, token, Some(body)).await
}

/// The runner leases the judge's task, once the board queued it.
async fn lease_task(app: &TestApp, runner: &str) -> Value {
    for _ in 0..200 {
        let (status, leased) = app
            .post("/runner/lease", runner, json!({ "tasks": true }))
            .await;
        if status == StatusCode::OK {
            assert!(leased.get("task").is_some(), "{leased}");
            return leased;
        }
        assert_eq!(status, StatusCode::NO_CONTENT, "{leased}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no task was queued");
}

async fn file(app: &TestApp, token: &str, title: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            token,
            json!({ "title": title, "body": "", "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

/// Three groups of four: two items on the group's axis, two leaning off it on an axis of their
/// own, 0.62 from the first two. At the board's 0.70 a station misses half of each group.
async fn groups(app: &TestApp, token: &str) -> Vec<(String, &'static str)> {
    let mut items = Vec::new();
    let mut own = 3;
    for (g, name) in ["Alpha", "Bravo", "Charlie"].into_iter().enumerate() {
        for n in 0..4 {
            let mut v = [0.0_f64; 9];
            let lean = if n < 2 {
                v[g] = 1.0;
                "core"
            } else {
                v[g] = 0.62;
                v[own] = 0.7846;
                own += 1;
                "far"
            };
            let key = file(app, token, &format!("{name} issue {n}")).await;
            let vector = format!(
                "[{}]",
                v.iter().map(f64::to_string).collect::<Vec<_>>().join(",")
            );
            app.sql(&format!(
                "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
                 SELECT id, org_id, 'test', 'x', '{vector}' FROM items WHERE key = '{key}'"
            ))
            .await;
            items.push((key, lean));
        }
    }
    items
}

/// No station job stands in the task's way.
async fn no_jobs(app: &TestApp) {
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .await;
}

/// The view once the run ended; the tick ends a run whose task ended.
async fn ended(app: &TestApp, token: &str) -> Value {
    for _ in 0..200 {
        related_tuning::run_due(&app.state).await.unwrap();
        let (status, view) = app.get("/orgs/SB/related/tuning", token).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        if view["tunings"][0]["status"] != "running" {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the tuning never ended");
}

async fn patch(app: &TestApp, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
    app.call(Method::PATCH, path, token, Some(body)).await
}

async fn due(app: &TestApp) -> usize {
    let mut conn = app.state.db.acquire().await.unwrap();
    related_tuning::due(&mut conn).await.unwrap().len()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_judges_and_the_board_proposes_what_staff_accept(pool: PgPool) {
    let app = spawn_judged(pool).await;
    let p = org(&app).await;
    let items = groups(&app, &p.reporter).await;
    // Twelve items changed: not yet due; twenty are.
    assert_eq!(due(&app).await, 0);
    for n in 0..8 {
        file(&app, &p.reporter, &format!("Filler {n}")).await;
    }
    assert_eq!(due(&app).await, 1);
    no_jobs(&app).await;

    for (method, path) in [
        ("get", "/orgs/SB/related/tuning"),
        ("post", "/orgs/SB/related/tune"),
    ] {
        let (status, _) = match method {
            "get" => app.get(path, &p.reporter).await,
            _ => app.post(path, &p.reporter, json!({})).await,
        };
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (_, view) = app.get("/orgs/SB/related/tuning", &p.staff).await;
    assert_eq!(view["embeddings"], true);
    assert_eq!(
        view["setting"],
        json!({ "min_similarity": 0.70, "identifiers_first": true, "tuned": false })
    );

    let (status, started) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    // A runner that does not take tasks never gets it.
    let (status, _) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let leased = lease_task(&app, &p.runner).await;
    let task = &leased["task"];
    let token = leased["task_token"].as_str().unwrap();
    assert_eq!(task["kind"], "related_judge");
    assert_eq!(task["org"], "SB");
    assert_eq!(
        (&task["model"], &task["effort"]),
        (&json!("claude-sonnet-5-5"), &json!("low"))
    );
    let asked = task["payload"]["items"].as_array().unwrap().len();
    assert_eq!(asked, 12, "{task}");
    let (_, view) = app.get("/orgs/SB/related/tuning", &p.staff).await;
    let run = &view["tunings"][0];
    assert_eq!(
        (&run["status"], &run["judge"]),
        (&json!("running"), &json!("leased"))
    );
    assert_eq!((&run["to_judge"], &run["judged"]), (&json!(12), &json!(0)));

    let id = task["id"].as_str().unwrap();
    let verdicts = judge(task);
    // The token is the task's own: a runner's or a staff token is refused, and so is an item
    // the task did not ask about.
    let path = format!("/runner/tasks/{id}/verdicts");
    let (status, _) = post_as(&app, &path, &p.runner, json!({ "verdicts": [] })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, refused) = post_as(
        &app,
        &path,
        token,
        json!({ "verdicts": [{ "item": "SB-999", "related": [] }] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    // Sent in two parts, as the runner goes; the progress follows.
    let (first, rest) = verdicts.as_array().unwrap().split_at(5);
    let (status, sent) = post_as(&app, &path, token, json!({ "verdicts": first })).await;
    assert_eq!(status, StatusCode::OK, "{sent}");
    assert_eq!(sent["judged"], 5);
    let (_, view) = app.get("/orgs/SB/related/tuning", &p.staff).await;
    assert_eq!(view["tunings"][0]["judged"], 5);
    let (_, sent) = post_as(&app, &path, token, json!({ "verdicts": rest })).await;
    assert_eq!(sent["judged"], 12);
    let (status, _) = post_as(
        &app,
        &format!("/runner/tasks/{id}/finish"),
        token,
        json!({ "cost_usd_micros": 12_000 }),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    // Spent: the token answers nothing more.
    let (status, _) = post_as(&app, &path, token, json!({ "verdicts": [] })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let view = ended(&app, &p.staff).await;
    let run = &view["tunings"][0];
    assert_eq!(run["status"], "proposed", "{run}");
    assert_eq!(run["cost_usd_micros"], 12_000);
    assert!(run["judge"].is_null());
    // The best floor takes the leaning items in; the groups never mix.
    assert_eq!(
        (&run["min_similarity"], &run["identifiers_first"]),
        (&json!(0.60), &json!(true))
    );
    let (best, base) = (&run["scores"]["best"], &run["scores"]["base"]);
    assert_eq!(best["right_among_given"], 1.0);
    assert!(best["found_share"].as_f64().unwrap() > base["found_share"].as_f64().unwrap());
    assert_eq!(due(&app).await, 0);
    let judged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM related_marks WHERE source = 'judge'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert!(judged >= 36, "{judged}");

    // Until accepted, a station still gets what the board's floor gives.
    let far = &items.iter().find(|(_, lean)| *lean == "far").unwrap().0;
    let (_, related) = app.get(&format!("/items/{far}/related"), &p.staff).await;
    assert_eq!(related, json!([]));
    let id = run["id"].as_str().unwrap();
    let path = format!("/orgs/SB/related/tunings/{id}");
    let (status, _) = patch(&app, &path, &p.reporter, json!({ "status": "accepted" })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, decided) = patch(&app, &path, &p.staff, json!({ "status": "accepted" })).await;
    assert_eq!(status, StatusCode::OK, "{decided}");
    assert_eq!(decided["status"], "accepted");
    assert!(decided["decided_by"].is_string());
    let (status, _) = patch(&app, &path, &p.staff, json!({ "status": "rejected" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (_, view) = app.get("/orgs/SB/related/tuning", &p.staff).await;
    assert_eq!(
        view["setting"],
        json!({ "min_similarity": 0.60, "identifiers_first": true, "tuned": true })
    );
    let (_, related) = app.get(&format!("/items/{far}/related"), &p.staff).await;
    assert_eq!(related.as_array().unwrap().len(), 2, "{related}");

    // Again: every pair is marked, no task is queued, and the setting as it is scores best.
    let (status, _) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let view = ended(&app, &p.staff).await;
    let again = &view["tunings"][0];
    assert_eq!(again["status"], "no_better", "{again}");
    assert_eq!(again["cause"], "the current setting scores best");
    let tasks: i64 = sqlx::query_scalar("SELECT count(*) FROM board_tasks")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(tasks, 1);
    let events: Vec<String> = sqlx::query_scalar(
        "SELECT data ->> 'outcome' FROM org_events WHERE kind = 'related_tuned' ORDER BY created_at",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(events, ["proposed", "no_better"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn nothing_is_tuned_without_embeddings(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, refused) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (_, view) = app.get("/orgs/SB/related/tuning", &p.staff).await;
    assert_eq!(view["embeddings"], false);
    assert_eq!(due(&app).await, 0);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_judge_no_runner_takes_or_that_fails_fails_the_run(pool: PgPool) {
    let app = spawn_judged(pool).await;
    let p = org(&app).await;
    groups(&app, &p.reporter).await;
    no_jobs(&app).await;
    let (status, _) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    // One run at a time.
    let (status, _) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    // Queued, and no runner takes it in time.
    let leased = lease_task(&app, &p.runner).await;
    app.sql(
        "UPDATE board_tasks SET status = 'queued', token_hash = NULL, attempts = 0, \
         created_at = now() - interval '7 hours'",
    )
    .await;
    drop(leased);
    let view = ended(&app, &p.staff).await;
    let run = &view["tunings"][0];
    assert_eq!(run["status"], "failed", "{run}");
    assert!(
        run["cause"]
            .as_str()
            .unwrap()
            .contains("waited for a runner in vain"),
        "{run}"
    );

    // The next one's runner fails: the run fails with its cause; what it sent stays.
    let (status, _) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let leased = lease_task(&app, &p.runner).await;
    let id = leased["task"]["id"].as_str().unwrap();
    let token = leased["task_token"].as_str().unwrap();
    let first = judge(&leased["task"])[0].clone();
    let (status, _) = post_as(
        &app,
        &format!("/runner/tasks/{id}/verdicts"),
        token,
        json!({ "verdicts": [first] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = post_as(
        &app,
        &format!("/runner/tasks/{id}/finish"),
        token,
        json!({ "error": "Claude Code is not signed in", "cost_usd_micros": 1_000 }),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let view = ended(&app, &p.staff).await;
    let run = &view["tunings"][0];
    assert_eq!(run["status"], "failed", "{run}");
    assert_eq!(
        run["cause"],
        "the judge failed: Claude Code is not signed in"
    );
    assert_eq!(run["judged"], 1);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn one_run_at_a_time_and_a_stopped_one_fails(pool: PgPool) {
    let app = spawn_judged(pool).await;
    let p = org(&app).await;
    let running = "INSERT INTO related_tunings (id, org_id, base_min_similarity, \
                   base_identifiers, beat_at) SELECT gen_random_uuid(), id, 0.7, true, now() \
                   FROM orgs WHERE key = 'SB'";
    app.sql(running).await;
    let (status, _) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    // One that stopped moving (the board restarted under it) fails, and another may start.
    app.sql("UPDATE related_tunings SET beat_at = now() - interval '1 hour'")
        .await;
    let (status, started) = app.post("/orgs/SB/related/tune", &p.staff, json!({})).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{started}");
    let view = ended(&app, &p.staff).await;
    let statuses: Vec<&str> = view["tunings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, ["no_better", "failed"], "{view}");
    assert!(
        view["tunings"][1]["cause"]
            .as_str()
            .unwrap()
            .contains("restarted")
    );
    assert!(
        view["tunings"][0]["cause"]
            .as_str()
            .unwrap()
            .contains("related pairs")
    );
}
