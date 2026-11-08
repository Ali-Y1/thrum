//! The related items a station gets, as staff check them, and the marks the board keeps of
//! related pairs.

mod common;

use common::{PLAN_PASS, TRIAGE_PASS, TestApp, artifact, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{ArtifactSchema, StationKind, Verdict};

async fn file_as(app: &TestApp, token: &str, title: &str) -> String {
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

async fn file_body(app: &TestApp, token: &str, title: &str, body: &str) -> String {
    let (status, item) = app
        .post(
            "/orgs/SB/items",
            token,
            json!({ "title": title, "body": body, "kind": "bug" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item["key"].as_str().unwrap().to_owned()
}

/// Give items vectors by hand, as if embedded: `(key, "[x,y,z]")`.
async fn embed(app: &TestApp, vectors: &[(&str, &str)]) {
    for (key, vector) in vectors {
        app.sql(&format!(
            "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
             SELECT id, org_id, 'test', 'x', '{vector}' FROM items WHERE key = '{key}'"
        ))
        .await;
    }
}

async fn marks(app: &TestApp) -> Vec<(String, String, String, String)> {
    sqlx::query_as(
        "SELECT i.key, r.key, m.verdict, m.source FROM related_marks m \
         JOIN items i ON i.id = m.item_id JOIN items r ON r.id = m.related_id \
         ORDER BY i.key, r.key, m.source",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap()
}

fn keys(similar: &Value) -> Vec<String> {
    similar
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn related_items_stay_in_the_space_and_only_staff_see_them(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let print = file_as(&app, &p.reporter, "Print does nothing").await;
    let download = file_as(&app, &p.reporter, "Cannot download the PDF").await;
    let globex = file_as(&app, &p.other_reporter, "PDF export fails").await;
    let slow = file_as(&app, &p.reporter, "Login is slow").await;
    embed(
        &app,
        &[
            (&print, "[1,0,0.1]"),
            (&download, "[1,0,0.15]"),
            (&globex, "[1,0,0.12]"),
            (&slow, "[0,1,0.1]"),
        ],
    )
    .await;

    // Staff see the space's like item, with its similarity; Globex's never shows.
    let (status, similar) = app
        .get(&format!("/items/{download}/related"), &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK, "{similar}");
    assert_eq!(keys(&similar), [print.as_str()]);
    assert!(similar[0]["similarity"].as_f64().unwrap() > 0.99);
    // People no longer see related items; another company's reporter never learns
    // the item exists.
    let (status, _) = app
        .get(&format!("/items/{download}/related"), &p.reporter)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = app
        .get(&format!("/items/{download}/related"), &p.other_reporter)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Nobody marks pairs by hand any more.
    let (status, _) = app
        .put(
            &format!("/items/{download}/related/{print}"),
            &p.staff,
            json!({ "verdict": "related" }),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(marks(&app).await.is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_plan_that_names_a_related_item_marks_it_cited(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let print = file_as(&app, &p.staff, "Print does nothing").await;
    let other = file_as(&app, &p.staff, "Print preview is blank").await;
    let download = file_as(&app, &p.staff, "Cannot download the PDF").await;
    embed(
        &app,
        &[
            (&print, "[1,0,0.1]"),
            (&other, "[1,0,0.2]"),
            (&download, "[1,0,0.15]"),
        ],
    )
    .await;
    app.sql(&format!(
        "UPDATE jobs SET status = 'cancelled' WHERE item_id <> (SELECT id FROM items WHERE key = '{download}')"
    ))
    .await;
    let triage = lease(&app, &p.runner).await.expect("the triage");
    assert_eq!(triage.job.item.key.to_string(), download);
    let (status, body) = submit(
        &app,
        &triage,
        &artifact(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let plan = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(plan.job.station.kind, StationKind::Plan);
    let mut related: Vec<String> = plan.job.related.iter().map(|r| r.key.to_string()).collect();
    related.sort();
    assert_eq!(related, [print.clone(), other.clone()]);
    // It plans on top of the first; the second it never names.
    let body = PLAN_PASS.replace(
        "Grow the header box.",
        &format!("Reuse the fix of {print}."),
    );
    let mut a = artifact(&plan.job, Verdict::Pass, &body);
    a.schema = ArtifactSchema::V3;
    let (status, answer) = submit(&app, &plan, &a).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        marks(&app).await,
        [(download, print, "related".to_owned(), "cited".to_owned())]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_shared_identifier_makes_items_related_whatever_their_meaning(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let invoice = file_body(
        &app,
        &p.reporter,
        "Invoice totals wrong",
        "Since OPS-645 was fixed.",
    )
    .await;
    let login = file_body(
        &app,
        &p.reporter,
        "Login is slow",
        "Ten seconds. Maybe OPS-645?",
    )
    .await;
    let globex = file_body(&app, &p.other_reporter, "Totals", "Also OPS-645 here.").await;
    let named = file_body(
        &app,
        &p.reporter,
        "Print does nothing",
        &format!("Same as {invoice}."),
    )
    .await;
    embed(
        &app,
        &[
            (&invoice, "[1,0,0]"),
            (&login, "[0,1,0]"),
            (&globex, "[1,0,0]"),
            (&named, "[0,0,1]"),
        ],
    )
    .await;
    // Unlike by meaning, alike by the finding they name; Globex's never shows.
    let (_, similar) = app.get(&format!("/items/{login}/related"), &p.staff).await;
    assert_eq!(keys(&similar), [invoice.as_str()]);
    assert!(similar[0]["similarity"].is_null());
    // An item that names another's key finds it, and is found by it.
    let (_, similar) = app.get(&format!("/items/{named}/related"), &p.staff).await;
    assert_eq!(keys(&similar), [invoice.as_str()]);
    let (_, similar) = app
        .get(&format!("/items/{invoice}/related"), &p.staff)
        .await;
    assert_eq!(keys(&similar), [named.clone(), login.clone()]);
}
