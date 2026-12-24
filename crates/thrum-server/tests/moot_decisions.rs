//! An open decision does not outlive the column it was asked in. Closing an item drops
//! every open decision of it; leaving a column drops those of the stations of that column that
//! do not run in the one it enters; the sort's stay until the item closes, the release's while
//! it stands in Ship.

mod common;

use common::{Org, TestApp, accepted, artifact, file, lease, org, spawn, submit};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Link, LinkKind, StationKind, Verdict};
use uuid::Uuid;

/// Ask an open decision of `station` on `key`, as an artifact of the item would have.
async fn ask(pool: &PgPool, key: &str, station: &str, blocking: bool) {
    let (item_id, artifact_id): (Uuid, Uuid) = sqlx::query_as(
        "SELECT i.id, a.id FROM items i JOIN artifacts a ON a.item_id = i.id \
         WHERE i.key = $1 ORDER BY a.created_at LIMIT 1",
    )
    .bind(key)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO decisions (id, item_id, artifact_id, station, key, question, options, \
                                other, blocking) \
         VALUES ($1, $2, $3, $4, $5, $6, '[]', true, $7)",
    )
    .bind(Uuid::new_v4())
    .bind(item_id)
    .bind(artifact_id)
    .bind(station)
    .bind(format!("{station}-question"))
    .bind(format!("What should the {station} do?"))
    .bind(blocking)
    .execute(pool)
    .await
    .unwrap();
}

/// The item's decisions by station, with their status, in station order.
async fn standing(pool: &PgPool, key: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT d.station, d.status FROM decisions d JOIN items i ON i.id = d.item_id \
         WHERE i.key = $1 ORDER BY d.station",
    )
    .bind(key)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn dropped_entries(item: &Value) -> Vec<&Value> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "decisions_dropped")
        .collect()
}

fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

async fn moved(app: &TestApp, p: &Org, to: &str, reason: Option<&str>) -> Value {
    let mut body = json!({ "to": to });
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    let (status, item) = app.post("/items/AC-1/moves", &p.staff, body).await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_move_from_plan_to_spec_drops_the_plan_s_decisions_and_keeps_the_spec_s(pool: PgPool) {
    let app = spawn(pool.clone()).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    common::answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        common::TRIAGE_PASS,
    )
    .await;
    common::answer(
        &app,
        &p.runner,
        StationKind::Plan,
        Verdict::Pass,
        common::PLAN_PASS,
    )
    .await;
    for station in ["triage", "plan", "spec", "sort"] {
        ask(&pool, "AC-1", station, false).await;
    }
    moved(&app, &p, "spec", None).await;
    // Leaving Plan drops the triage's and the plan's; the spec's is not the column's to drop:
    // it falls to its own station's new run, as before. The sort's stays.
    assert_eq!(
        standing(&pool, "AC-1").await,
        pairs(&[
            ("plan", "dropped"),
            ("sort", "open"),
            ("spec", "dropped"),
            ("triage", "dropped")
        ])
    );
    let item = app.item("AC-1", &p.staff).await;
    let dropped = dropped_entries(&item);
    assert_eq!(dropped.len(), 2, "{item}");
    assert_eq!(dropped[0]["actor"]["kind"], "system");
    assert_eq!(dropped[0]["data"]["reason"], "the item left plan");
    let stations = |e: &Value| -> Vec<String> {
        let mut s: Vec<String> = e["data"]["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["station"].as_str().unwrap().to_owned())
            .collect();
        s.sort();
        s
    };
    assert_eq!(stations(dropped[0]), ["plan", "triage"]);
    assert_eq!(dropped[1]["data"]["reason"], "a new run of the spec");
    assert_eq!(stations(dropped[1]), ["spec"]);

    // What the spec asks in Spec stays while the item stands there.
    common::answer(
        &app,
        &p.runner,
        StationKind::Spec,
        Verdict::Pass,
        common::SPEC_PASS,
    )
    .await;
    sqlx::query("DELETE FROM decisions WHERE station = 'spec'")
        .execute(&pool)
        .await
        .unwrap();
    ask(&pool, "AC-1", "spec", false).await;
    assert_eq!(
        standing(&pool, "AC-1").await,
        pairs(&[
            ("plan", "dropped"),
            ("sort", "open"),
            ("spec", "open"),
            ("triage", "dropped")
        ])
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["decisions_open"], 2);
    // Staff's: a reporter reads no drop.
    assert!(dropped_entries(&app.item("AC-1", &p.reporter).await).is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn closing_an_item_drops_every_open_decision(pool: PgPool) {
    let app = spawn(pool.clone()).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    for station in ["triage", "spec", "sort", "verify"] {
        ask(&pool, "AC-1", station, true).await;
    }
    moved(&app, &p, "close", Some("Not worth it")).await;
    assert_eq!(
        standing(&pool, "AC-1").await,
        pairs(&[
            ("sort", "dropped"),
            ("spec", "dropped"),
            ("triage", "dropped"),
            ("verify", "dropped")
        ])
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["decisions_open"], 0);
    let dropped = dropped_entries(&item);
    assert_eq!(dropped.len(), 1);
    assert_eq!(dropped[0]["data"]["reason"], "the item closed");
    assert_eq!(dropped[0]["data"]["decisions"].as_array().unwrap().len(), 4);
    let (_, open) = app.get("/orgs/AC/decisions", &p.staff).await;
    assert_eq!(open, json!([]));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn ship_keeps_the_release_s_decisions_and_drops_the_verify_s(pool: PgPool) {
    let app = spawn(pool.clone()).await;
    let p = org(&app).await;
    let (status, r) = app
        .post(
            "/orgs/AC/runners",
            &p.staff,
            json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    let pusher = r["token"].as_str().unwrap().to_owned();
    accepted(&app, &p).await;
    moved(&app, &p, "build", None).await;
    let leased = lease(&app, &pusher).await.expect("the build");
    let mut built = artifact(
        &leased.job,
        Verdict::Pass,
        "## Changes\nDone.\n\n## Tests\nok",
    );
    built.links.push(Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/api/pull/5".parse().unwrap(),
        title: None,
    });
    let (status, body) = submit(&app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    moved(&app, &p, "review", None).await;
    moved(&app, &p, "test", None).await;
    ask(&pool, "AC-1", "verify", true).await;
    moved(&app, &p, "ship", Some("Verified by hand on stage")).await;
    // The release asks in Ship (AC-63's hold): it stays while the item stands there.
    ask(&pool, "AC-1", "release", true).await;
    assert_eq!(
        standing(&pool, "AC-1").await,
        pairs(&[("release", "open"), ("verify", "dropped")])
    );
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(
        dropped_entries(&item).last().unwrap()["data"]["reason"],
        "the item left test"
    );
    assert_eq!(item["decisions_open"], 1);
    // Closing ends the release's too.
    moved(&app, &p, "close", Some("Released by hand")).await;
    assert_eq!(
        standing(&pool, "AC-1").await,
        pairs(&[("release", "dropped"), ("verify", "dropped")])
    );
}
