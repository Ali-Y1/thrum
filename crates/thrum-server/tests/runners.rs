//! staff give a runner a new token, or remove it; what it held is queued again.

mod common;

use common::{TestApp, file, lease, org, spawn};
use reqwest::{Method, StatusCode};
use serde_json::json;
use sqlx::PgPool;

async fn runner_id(app: &TestApp, staff: &str, name: &str) -> String {
    let (_, runners) = app.get("/orgs/AC/runners", staff).await;
    runners
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no runner {name}: {runners}"))["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn lease_status(app: &TestApp, token: &str) -> StatusCode {
    app.post("/runner/lease", token, json!({})).await.0
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_new_token_replaces_the_old_one_at_once(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let id = runner_id(&app, &p.staff, "laptop").await;

    let (status, rotated) = app
        .post(&format!("/orgs/AC/runners/{id}/token"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    assert_eq!(rotated["runner"]["name"], "laptop");
    let new = rotated["token"].as_str().unwrap();
    assert_ne!(new, p.runner);

    assert_eq!(
        lease_status(&app, &p.runner).await,
        StatusCode::UNAUTHORIZED
    );
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let job = lease(&app, new).await.expect("the new token leases");
    assert_eq!(job.job.item.key.to_string(), "AC-1");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn removing_a_runner_queues_what_it_held_again(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let held = lease(&app, &p.runner).await.expect("the triage job");
    let id = runner_id(&app, &p.staff, "laptop").await;

    let (status, body) = app
        .call(
            Method::DELETE,
            &format!("/orgs/AC/runners/{id}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let (_, runners) = app.get("/orgs/AC/runners", &p.staff).await;
    let names: Vec<&str> = runners
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["builder"]);
    assert_eq!(
        lease_status(&app, &p.runner).await,
        StatusCode::UNAUTHORIZED
    );

    // The job it held is queued again, and its job token is dead.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["jobs"][0]["status"], "queued", "{item}");
    let kinds: Vec<&str> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"job_requeued"), "{kinds:?}");
    let (status, _) = app
        .post(
            &format!("/runner/jobs/{}/heartbeat", held.job.id),
            &held.token,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Another runner takes it.
    let (status, created) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "spare", "kind": "device", "labels": [] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let again = lease(&app, created["token"].as_str().unwrap())
        .await
        .expect("the job again");
    assert_eq!(again.job.id, held.job.id);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn only_staff_rotate_or_remove_and_only_their_own_runners(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let id = runner_id(&app, &p.staff, "laptop").await;
    let token_path = format!("/orgs/AC/runners/{id}/token");
    let runner_path = format!("/orgs/AC/runners/{id}");

    let (status, _) = app.post(&token_path, &p.reporter, json!({})).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .call(Method::DELETE, &runner_path, &p.reporter, None)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let unknown = "00000000-0000-4000-8000-000000000000";
    let (status, _) = app
        .post(
            &format!("/orgs/AC/runners/{unknown}/token"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("/orgs/AC/runners/{unknown}"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Nothing changed: the runner still leases with its token.
    assert_eq!(lease_status(&app, &p.runner).await, StatusCode::NO_CONTENT);
}
