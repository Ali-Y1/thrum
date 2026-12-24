//! The board's tools for a station's agent: search, read an item, the answered
//! decisions, all through the job's token and limited to its scope.

mod common;

use common::{TestApp, artifact, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{ArtifactSchema, Verdict};

async fn file_as(app: &TestApp, token: &str, title: &str, body: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/AC/items",
            token,
            json!({ "title": title, "body": body, "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

async fn as_job(app: &TestApp, token: &str, path: &str) -> (StatusCode, Value) {
    let response = app
        .http
        .get(format!("{}/api/v1{path}", app.url))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let status = response.status();
    (status, response.json().await.unwrap_or(Value::Null))
}

fn keys(found: &Value) -> Vec<String> {
    found
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["item"]["key"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_searches_and_reads_only_its_scope(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let invoice = file_as(
        &app,
        &p.reporter,
        "Invoice totals overflow",
        "Since OPS-645.",
    )
    .await;
    let globex = file_as(
        &app,
        &p.other_reporter,
        "Invoice totals overflow too",
        "OPS-645 here.",
    )
    .await;
    app.sql("UPDATE jobs SET status = 'cancelled'").await;
    let mine = file_as(&app, &p.reporter, "Print preview", "Totals of the invoice.").await;
    let leased = lease(&app, &p.runner).await.expect("its triage");
    assert_eq!(leased.job.item.key.to_string(), mine);
    let job = leased.job.id;
    let token = leased.token.clone();

    // Without the job's token, nothing.
    let (status, _) = as_job(
        &app,
        &p.reporter,
        &format!("/runner/jobs/{job}/search?q=invoice"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // By words, and by the identifier: the space's item, never Globex's.
    let (status, found) = as_job(
        &app,
        &token,
        &format!("/runner/jobs/{job}/search?q=invoice%20totals"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(keys(&found), [invoice.as_str()]);
    let (_, found) = as_job(
        &app,
        &token,
        &format!("/runner/jobs/{job}/search?q=OPS-645"),
    )
    .await;
    assert_eq!(keys(&found), [invoice.as_str()]);
    assert!(found[0]["similarity"].is_null());
    let (status, _) = as_job(&app, &token, &format!("/runner/jobs/{job}/search?q=%20")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Reads its own item and its space's; another space's is not found.
    let (status, read) = as_job(&app, &token, &format!("/runner/jobs/{job}/items/{invoice}")).await;
    assert_eq!(status, StatusCode::OK, "{read}");
    assert_eq!(read["body"], "Since OPS-645.");
    let (status, _) = as_job(&app, &token, &format!("/runner/jobs/{job}/items/{mine}")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = as_job(&app, &token, &format!("/runner/jobs/{job}/items/{globex}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A station without tools may not.
    app.sql(&format!(
        "UPDATE jobs SET payload = jsonb_set(payload, '{{station,kind}}', '\"build\"') WHERE id = '{job}'"
    ))
    .await;
    let (status, _) = as_job(
        &app,
        &token,
        &format!("/runner/jobs/{job}/search?q=invoice"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_station_reads_the_decisions_staff_answered_in_its_scope(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // An item of Acme's whose triage asked staff which layout is current.
    let asked = file_as(&app, &p.reporter, "Statement layout", "Which one?").await;
    let triage = lease(&app, &p.runner).await.expect("its triage");
    let mut a = artifact(
        &triage.job,
        Verdict::NeedsHuman,
        "## Handover\nWhich layout?\n",
    );
    a.schema = ArtifactSchema::V3;
    a.decisions = vec![thrum_protocol::Decision {
        id: "layout".to_owned(),
        question: "Which statement layout is current?".to_owned(),
        why: None,
        options: vec![
            thrum_protocol::DecisionOption {
                label: "The 2026 one".to_owned(),
                effect: None,
                recommended: true,
            },
            thrum_protocol::DecisionOption {
                label: "The 2025 one".to_owned(),
                effect: None,
                recommended: false,
            },
        ],
        other: false,
        answered: None,
    }];
    let (status, body) = submit(&app, &triage, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item(&asked, &p.staff).await;
    let decision = item["decisions"][0]["id"].as_str().unwrap().to_owned();
    let (status, body) = app
        .post(
            &format!("/items/{asked}/decisions/{decision}/answer"),
            &p.staff,
            json!({ "choice": 0 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .await;

    // Acme's next item reads it; Globex's does not.
    file_as(&app, &p.reporter, "Statement totals", "").await;
    let acme = lease(&app, &p.runner).await.expect("a triage");
    let (status, found) = as_job(
        &app,
        &acme.token,
        &format!("/runner/jobs/{}/decisions?q=layout", acme.job.id),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found[0]["item"], asked);
    assert_eq!(found[0]["answer"], "The 2026 one");
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .await;
    file_as(&app, &p.other_reporter, "Statement totals", "").await;
    let globex = lease(&app, &p.runner).await.expect("Globex's triage");
    let (_, found) = as_job(
        &app,
        &globex.token,
        &format!("/runner/jobs/{}/decisions", globex.job.id),
    )
    .await;
    assert_eq!(found, json!([]));
}
