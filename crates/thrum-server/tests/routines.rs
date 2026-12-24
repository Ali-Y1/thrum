//! Routines: staff define them, the tick and staff start runs, a runner that says it
//! runs routines leases them with the secrets they name, reports, and staff decide each
//! finding.

mod common;

use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;

const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

async fn board(pool: PgPool) -> (TestApp, Org) {
    let app = spawn_with(pool, |config| {
        config.secrets_key = Some(thrum_server::vault::SecretsKey::parse(KEY).unwrap());
    })
    .await;
    let p = org(&app).await;
    (app, p)
}

fn body() -> Value {
    json!({
        "title": "Production errors",
        "project": "main",
        "instructions": "Read the last day of error logs.",
        "schedule": "0 7 * * *",
        "max_usd_micros": 2_000_000,
        "connections": [{ "connection": "grafana" }],
        "findings": { "labels": ["routine"] }
    })
}

async fn set_secret(app: &TestApp, p: &Org, name: &str, connections: bool) {
    let (status, s) = app
        .put(
            &format!("/orgs/{}/secrets/{name}", p.key),
            &p.staff,
            json!({ "value": "grafana-value-1234", "connections": connections,
                    "stations": if connections { json!([]) } else { json!(["verify"]) } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{s}");
    assert_eq!(s["connections"], json!(connections));
}

/// The org's Grafana: an HTTP server whose token is the org secret GRAFANA_TOKEN.
async fn grafana(app: &TestApp, p: &Org) {
    let (status, c) = app
        .put(
            &format!("/orgs/{}/connections/grafana", p.key),
            &p.staff,
            json!({ "title": "Grafana", "server": { "type": "http",
                    "url": "https://grafana.example/mcp",
                    "headers": { "Authorization": "Bearer ${GRAFANA_TOKEN}" } } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{c}");
}

/// The runner leases a task with `routines`, past the jobs filing queued (a task is leased
/// last); `None` when there is none.
async fn lease_routine(app: &TestApp, runner: &str) -> Option<Value> {
    loop {
        let (status, leased) = app
            .post(
                "/runner/lease",
                runner,
                json!({ "tasks": true, "routines": true }),
            )
            .await;
        match status {
            StatusCode::NO_CONTENT => return None,
            StatusCode::OK if leased.get("job").is_some() => continue,
            StatusCode::OK => return Some(leased),
            other => panic!("lease answered {other}: {leased}"),
        }
    }
}

async fn report(app: &TestApp, leased: &Value, report: Value) -> (StatusCode, Value) {
    let id = leased["task"]["id"].as_str().unwrap();
    let token = leased["task_token"].as_str().unwrap();
    app.post(&format!("/runner/tasks/{id}/report"), token, report)
        .await
}

async fn finish(app: &TestApp, leased: &Value, cost: i64) {
    let id = leased["task"]["id"].as_str().unwrap();
    let token = leased["task_token"].as_str().unwrap();
    let (status, body) = app
        .post(
            &format!("/runner/tasks/{id}/finish"),
            token,
            json!({ "cost_usd_micros": cost }),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_routine_names_every_problem_and_only_staff_see_it(pool: PgPool) {
    let (app, p) = board(pool).await;
    let mut bad = body();
    bad["project"] = json!("gym");
    bad["schedule"] = json!("*/5 * * * *");
    bad["connections"] = json!([{ "connection": "grafana", "tools": ["a b"] }]);
    let (status, refused) = app
        .put(&format!("/orgs/{}/routines/Prod", p.key), &p.staff, bad)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let details: Vec<String> = serde_json::from_value(refused["details"].clone()).unwrap();
    assert_eq!(details.len(), 5, "{details:?}");
    assert!(
        details[0].contains("a routine's name is lower-case"),
        "{details:?}"
    );
    assert!(
        details[1].contains("at least 15 minutes apart"),
        "{details:?}"
    );
    assert_eq!(
        details[2],
        "connection grafana: \"a b\" is not a tool's name"
    );
    assert_eq!(details[3], "project \"gym\" is none of the org's projects");
    assert_eq!(
        details[4],
        "connection grafana is none of the org's connections"
    );

    set_secret(&app, &p, "GRAFANA_TOKEN", true).await;
    grafana(&app, &p).await;
    let (status, saved) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            body(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["name"], "prod-errors");
    assert_eq!(saved["enabled"], true);
    assert_eq!(saved["schedule_text"], "At 07:00.");
    assert!(saved["next_run_at"].is_string(), "{saved}");
    assert_eq!(saved["body"]["model"], "claude-sonnet-5-5");
    assert_eq!(saved["proposed"], 0);

    for who in [&p.reporter, &p.tester] {
        let (status, _) = app.get(&format!("/orgs/{}/routines", p.key), who).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, list) = app
        .get(&format!("/orgs/{}/routines", p.key), &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);

    // Disabled, it has no next run; staff may still run it by hand.
    let mut off = body();
    off["enabled"] = json!(false);
    let (_, saved) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            off,
        )
        .await;
    assert_eq!(saved["next_run_at"], Value::Null);
    let (status, run) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");

    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let failed: String = sqlx::query_scalar("SELECT cause FROM board_tasks")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(failed, "its routine was deleted");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_run_reports_findings_staff_file_add_and_see_again(pool: PgPool) {
    let (app, p) = board(pool).await;
    set_secret(&app, &p, "GRAFANA_TOKEN", true).await;
    grafana(&app, &p).await;
    let (status, _) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            body(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, run) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    assert_eq!(run["status"], "queued");
    assert_eq!(run["trigger"], "manual");
    let (status, again) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");

    // Neither a runner that takes no tasks nor one that runs no routines gets it.
    let (status, _) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .post("/runner/lease", &p.runner, json!({ "tasks": true }))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let leased = lease_routine(&app, &p.runner)
        .await
        .expect("the routine's run");
    let existing = file(&app, &p, &p.staff, "Invoice export times out").await;
    let existing_key = existing["key"].as_str().unwrap().to_owned();
    let task = &leased["task"];
    assert_eq!(task["kind"], "routine");
    assert_eq!(task["model"], "claude-sonnet-5-5");
    assert_eq!(task["max_usd_micros"], 2_000_000);
    let c = &leased["connections"];
    assert_eq!(c["env"], json!({ "GRAFANA_TOKEN": "grafana-value-1234" }));
    assert_eq!(c["tools"], json!(["mcp__grafana"]));
    assert_eq!(
        c["servers"]["grafana"]["headers"]["Authorization"], "Bearer ${GRAFANA_TOKEN}",
        "the runner fills it in"
    );
    assert_eq!(c["notes"][0]["title"], "Grafana");
    assert_eq!(
        task["payload"]["connections"],
        json!([{ "connection": "grafana", "tools": [] }])
    );
    assert_eq!(task["payload"]["known"], json!([]));
    assert!(
        !task.to_string().contains("grafana-value-1234"),
        "the stored task holds no secret"
    );
    let run_id = run["id"].as_str().unwrap().to_owned();
    let (_, view) = app.get(&format!("/routine-runs/{run_id}"), &p.staff).await;
    assert_eq!(view["status"], "running");

    let (status, refused) = report(
        &app,
        &leased,
        json!({ "summary": "", "findings": [{ "title": "x", "severity": "loud" }] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, answered) = report(
        &app,
        &leased,
        json!({
            "summary": "Two problems in the last day.",
            "report": "## Errors\n\n- 41 timeouts on /invoices/export\n- 3 failed logins",
            "findings": [
                { "title": "Invoice export times out", "body": "41 timeouts on /invoices/export.",
                  "severity": "high" },
                { "title": "Login fails for SSO users", "body": "3 failed SSO logins.",
                  "severity": "medium" }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["proposed"], 2);
    let (status, _) = report(&app, &leased, json!({ "summary": "again" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    finish(&app, &leased, 150_000).await;

    let (status, view) = app.get(&format!("/routine-runs/{run_id}"), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["status"], "done");
    assert_eq!(view["cost_usd_micros"], 150_000);
    assert_eq!(view["summary"], "Two problems in the last day.");
    let findings = view["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 2);
    assert_eq!(findings[0]["status"], "proposed");
    // The board's search shows what is filed already.
    assert_eq!(findings[0]["matches"][0]["key"], json!(existing_key));
    let (status, _) = app
        .get(&format!("/routine-runs/{run_id}"), &p.reporter)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Staff add the first to the item that is filed, and file the second.
    let first = findings[0]["id"].as_str().unwrap().to_owned();
    let second = findings[1]["id"].as_str().unwrap().to_owned();
    let (status, attached) = app
        .post(
            &format!("/routine-findings/{first}/attach"),
            &p.staff,
            json!({ "item": existing_key }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{attached}");
    assert_eq!(attached["status"], "attached");
    assert_eq!(attached["item"]["key"], json!(existing_key));
    let (status, _) = app
        .post(
            &format!("/routine-findings/{first}/dismiss"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, filed) = app
        .post(
            &format!("/routine-findings/{second}/file"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{filed}");
    assert_eq!(filed["status"], "filed");
    let key = filed["item"]["key"].as_str().unwrap().to_owned();
    let item = app.item(&key, &p.staff).await;
    assert_eq!(item["title"], "Login fails for SSO users");
    assert_eq!(item["kind"], "bug");
    assert_eq!(item["labels"], json!(["routine"]));
    assert!(
        item["body"]
            .as_str()
            .unwrap()
            .contains("Found by the routine Production errors (prod-errors)"),
        "{item}"
    );
    let (status, _) = app.get(&format!("/items/{key}"), &p.reporter).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an internal item");

    // The tick runs it when it is due; the run sees what it found before and names it again.
    app.sql("UPDATE routines SET next_run_at = now() - interval '1 minute'")
        .await;
    thrum_server::tick(&app.state).await.unwrap();
    let (_, detail) = app
        .get(&format!("/orgs/{}/routines/prod-errors", p.key), &p.staff)
        .await;
    assert_eq!(detail["runs"].as_array().unwrap().len(), 2);
    assert_eq!(detail["runs"][0]["trigger"], "schedule");
    assert!(
        detail["routine"]["next_run_at"].as_str().unwrap() > "2026",
        "{detail}"
    );
    let leased = lease_routine(&app, &p.runner)
        .await
        .expect("the scheduled run");
    let known = leased["task"]["payload"]["known"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(known.len(), 2, "{known:?}");
    let login = known
        .iter()
        .find(|k| k["id"] == json!(second))
        .expect("the filed finding");
    assert_eq!(login["status"], "filed");
    assert_eq!(login["item"]["key"], json!(key));
    let (status, answered) = report(
        &app,
        &leased,
        json!({ "summary": "Still failing.", "findings": [
            { "title": "Login still fails", "severity": "medium", "same_as": second }
        ] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["proposed"], 0);
    finish(&app, &leased, 0).await;
    let (_, waiting) = app
        .get(
            &format!("/orgs/{}/routine-findings?status=proposed", p.key),
            &p.staff,
        )
        .await;
    assert_eq!(waiting, json!([]));
    let (_, repeats) = app
        .get(
            &format!("/orgs/{}/routine-findings?status=repeat", p.key),
            &p.staff,
        )
        .await;
    assert_eq!(repeats[0]["repeat_of"], json!(second));
    let seen: i32 = sqlx::query_scalar("SELECT seen FROM routine_findings WHERE id = $1::uuid")
        .bind(&second)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(seen, 2);

    // A third run while the item is closed proposes it again: it came back after its fix.
    app.sql(&format!(
        "UPDATE items SET state = 'close', outcome = 'done' WHERE key = '{key}'"
    ))
    .await;
    app.post(
        &format!("/orgs/{}/routines/prod-errors/run", p.key),
        &p.staff,
        json!({}),
    )
    .await;
    let leased = lease_routine(&app, &p.runner).await.unwrap();
    let (_, answered) = report(
        &app,
        &leased,
        json!({ "summary": "Back.", "findings": [
            { "title": "Login fails again", "severity": "high", "same_as": second }
        ] }),
    )
    .await;
    assert_eq!(answered["proposed"], 1);
    finish(&app, &leased, 0).await;

    // Routine runs count in the month's spend.
    let mut conn = app.state.db.acquire().await.unwrap();
    let org: uuid::Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(
        thrum_server::db::month_spend(&mut conn, org).await.unwrap(),
        150_000
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_run_without_its_secrets_fails_and_a_capped_org_skips(pool: PgPool) {
    let (app, p) = board(pool).await;
    set_secret(&app, &p, "GRAFANA_TOKEN", true).await;
    grafana(&app, &p).await;
    app.put(
        &format!("/orgs/{}/routines/prod-errors", p.key),
        &p.staff,
        body(),
    )
    .await;
    // Unmarked after the routine was saved: the lease holds it back and fails the run.
    set_secret(&app, &p, "GRAFANA_TOKEN", false).await;
    let (_, run) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert!(lease_routine(&app, &p.runner).await.is_none());
    let (_, view) = app
        .get(
            &format!("/routine-runs/{}", run["id"].as_str().unwrap()),
            &p.staff,
        )
        .await;
    assert_eq!(view["status"], "failed");
    assert!(
        view["cause"]
            .as_str()
            .unwrap()
            .starts_with("connections left out: grafana needs the secrets GRAFANA_TOKEN"),
        "{view}"
    );

    // A scheduled run past the org's cap is skipped, with why; staff by hand are refused.
    app.sql("UPDATE orgs SET monthly_cap_usd_micros = 1").await;
    app.sql("UPDATE routine_runs SET cost_usd_micros = 5").await;
    app.sql("UPDATE routines SET next_run_at = now() - interval '1 minute'")
        .await;
    thrum_server::tick(&app.state).await.unwrap();
    let (_, detail) = app
        .get(&format!("/orgs/{}/routines/prod-errors", p.key), &p.staff)
        .await;
    assert_eq!(detail["runs"][0]["status"], "skipped");
    assert_eq!(
        detail["runs"][0]["cause"],
        "the org's monthly cap is reached"
    );
    let (status, refused) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_secret_keeps_its_connections_mark_when_an_older_app_leaves_it_out(pool: PgPool) {
    let (app, p) = board(pool).await;
    set_secret(&app, &p, "GRAFANA_TOKEN", true).await;
    // An older app sends stations and sessions only.
    let (status, s) = app
        .put(
            &format!("/orgs/{}/secrets/GRAFANA_TOKEN", p.key),
            &p.staff,
            json!({ "stations": ["verify"], "sessions": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{s}");
    assert_eq!(s["connections"], true);
    assert_eq!(s["stations"], json!(["verify"]));
    let (_, s) = app
        .put(
            &format!("/orgs/{}/secrets/GRAFANA_TOKEN", p.key),
            &p.staff,
            json!({ "stations": ["verify"], "connections": false }),
        )
        .await;
    assert_eq!(s["connections"], false);
}

/// A runner that said it cannot work is leased no routine run, though it asks for one;
/// once it says it can, the run is its.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_that_cannot_work_takes_no_routine(pool: PgPool) {
    let (app, p) = board(pool).await;
    set_secret(&app, &p, "GRAFANA_TOKEN", true).await;
    grafana(&app, &p).await;
    let (status, saved) = app
        .put(
            &format!("/orgs/{}/routines/prod-errors", p.key),
            &p.staff,
            body(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, run) = app
        .post(
            &format!("/orgs/{}/routines/prod-errors/run", p.key),
            &p.staff,
            json!({}),
        )
        .await;
    assert!(status.is_success(), "{status}: {run}");
    let (status, sick) = app
        .call(
            reqwest::Method::PUT,
            "/runner/health",
            &p.runner,
            Some(json!({ "cause": "agent_sign_in", "detail": "OAuth session expired" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sick}");
    assert!(
        lease_routine(&app, &p.runner).await.is_none(),
        "a runner that cannot work takes no routine"
    );
    let (status, well) = app
        .call(
            reqwest::Method::PUT,
            "/runner/health",
            &p.runner,
            Some(json!({ "cause": null })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{well}");
    assert!(
        lease_routine(&app, &p.runner).await.is_some(),
        "the run, once the runner works"
    );
}
