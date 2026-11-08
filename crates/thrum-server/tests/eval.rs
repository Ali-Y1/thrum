//! The related-items search scored on the org's marks.

mod common;

use common::{TestApp, org, spawn};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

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

fn score<'a>(eval: &'a Value, search: &str, floor: Option<f64>) -> &'a Value {
    eval["scores"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["search"] == search && s["floor"].as_f64() == floor)
        .unwrap_or_else(|| panic!("no {search} {floor:?} in {eval}"))
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn marks_are_imported_and_the_search_is_scored_on_them(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let a = file_as(&app, &p.reporter, "Print does nothing").await;
    let b = file_as(&app, &p.reporter, "Cannot download the PDF").await;
    let c = file_as(&app, &p.reporter, "Login is slow").await;
    let d = file_as(&app, &p.reporter, "Slow print of the login page").await;
    for (key, vector) in [
        (&a, "[1,0,0.1]"),
        (&b, "[1,0,0.12]"),
        (&c, "[0,1,0.1]"),
        (&d, "[0.7,0.7,0.1]"),
    ] {
        app.sql(&format!(
            "INSERT INTO item_embeddings (item_id, org_id, model, content_md5, embedding) \
             SELECT id, org_id, 'test', 'x', '{vector}' FROM items WHERE key = '{key}'"
        ))
        .await;
    }
    let marks = json!({ "marks": [
        { "item": a, "related": b, "verdict": "related" },
        { "item": a, "related": c, "verdict": "not_related" },
        { "item": c, "related": d, "verdict": "not_related" },
        { "item": c, "related": "SB-99", "verdict": "related" },
    ]});
    let (status, _) = app
        .post("/orgs/SB/related/marks", &p.reporter, marks.clone())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, imported) = app.post("/orgs/SB/related/marks", &p.staff, marks).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert_eq!(imported, json!({ "imported": 3, "unknown": ["SB-99"] }));

    let (status, _) = app
        .get("/orgs/SB/related/eval?floor=0.7", &p.reporter)
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = app.get("/orgs/SB/related/eval?floor=2", &p.staff).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, eval) = app
        .get("/orgs/SB/related/eval?floor=0.7,0.9", &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK, "{eval}");
    assert_eq!(
        (
            &eval["judged_items"],
            &eval["related_pairs"],
            &eval["not_related_pairs"]
        ),
        (&json!(2), &json!(1), &json!(2))
    );
    // At 0.7 the first gets its pair and an unjudged one (never held against it); the third
    // gets one judged unrelated: half right, all found, the item with nothing related not empty.
    let loose = score(&eval, "meaning", Some(0.7));
    assert_eq!(
        (&loose["given"], &loose["judged_given"], &loose["right"]),
        (&json!(3), &json!(2), &json!(1))
    );
    assert_eq!(loose["right_among_given"], 0.5);
    assert_eq!(loose["found_share"], 1.0);
    assert_eq!(
        (&loose["none_related"], &loose["left_empty"]),
        (&json!(1), &json!(0))
    );
    // At 0.9 only the true pair is left, and the third stays empty.
    let strict = score(&eval, "meaning", Some(0.9));
    assert_eq!(strict["right_among_given"], 1.0);
    assert_eq!(strict["left_empty"], 1);
    assert!(score(&eval, "words", None)["given"].as_u64().is_some());
}
