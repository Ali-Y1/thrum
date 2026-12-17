//! Org secrets: sealed at rest, never answered back, delivered only to the jobs of
//! the station kinds and projects they name, audited by name, and refused without the key.

mod common;

use common::{file, lease, org, spawn, spawn_with};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const STAGE: &str = "stage-token-0123456789";

fn keyed(config: &mut thrum_server::Config) {
    config.secrets_key = Some(thrum_server::vault::SecretsKey::parse(KEY).unwrap());
}

async fn put(app: &common::TestApp, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
    app.put(&format!("/orgs/SB/secrets/{path}"), token, body)
        .await
}

/// Every text the database holds of the org, as one string: jobs, artifacts, events,
/// messages, org events and the secrets' own rows.
async fn everything_stored(app: &common::TestApp) -> String {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT payload::text FROM jobs \
         UNION ALL SELECT payload::text FROM artifacts \
         UNION ALL SELECT data::text FROM events \
         UNION ALL SELECT body FROM messages \
         UNION ALL SELECT data::text FROM org_events \
         UNION ALL SELECT encode(ciphertext, 'escape') FROM secrets",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    rows.join("\n")
}

async fn event_kinds(app: &common::TestApp, token: &str) -> Vec<String> {
    let (status, events) = app.get("/orgs/SB/events", token).await;
    assert_eq!(status, StatusCode::OK, "{events}");
    events
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|e| e["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn without_the_key_the_api_answers_409_and_leases_go_on(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    for (method, path) in [
        (Method::GET, "/orgs/SB/secrets"),
        (Method::PUT, "/orgs/SB/secrets/STAGE_TOKEN"),
        (Method::DELETE, "/orgs/SB/secrets/STAGE_TOKEN"),
    ] {
        let (status, body) = app
            .call(
                method.clone(),
                path,
                &p.staff,
                Some(json!({ "value": STAGE, "stations": ["triage"] })),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{method} {path}: {body}");
        assert!(body.to_string().contains("THRUM_SECRETS_KEY"), "{body}");
    }
    // Staff come first: a reporter is refused before the key is asked for.
    let (status, _) = app.get("/orgs/SB/secrets", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A secret sealed while the board had its key, now gone: the job runs without it, and
    // the org's log says so by name.
    let org_id: Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let key = thrum_server::vault::SecretsKey::parse(KEY).unwrap();
    let (nonce, sealed) = key.seal(
        &thrum_server::vault::aad(org_id, None, "STAGE_TOKEN"),
        STAGE,
    );
    sqlx::query(
        "INSERT INTO secrets (id, org_id, name, ciphertext, nonce, key_id, stations) \
         VALUES ($1, $2, 'STAGE_TOKEN', $3, $4, $5, '{triage}')",
    )
    .bind(Uuid::new_v4())
    .bind(org_id)
    .bind(&sealed)
    .bind(&nonce)
    .bind(key.id())
    .execute(&app.state.db)
    .await
    .unwrap();
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, leased) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["env"], json!({}));
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    assert_eq!(events[0]["kind"], "secrets_withheld");
    assert_eq!(events[0]["data"]["names"], json!(["STAGE_TOKEN"]));
    assert_eq!(events[0]["data"]["to"], json!({ "runner": "laptop" }));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_value_is_sealed_and_never_answered_back(pool: PgPool) {
    let app = spawn_with(pool, keyed).await;
    let p = org(&app).await;
    let (status, set) = put(
        &app,
        &p.staff,
        "STAGE_TOKEN",
        json!({ "value": STAGE, "stations": ["verify", "triage", "verify"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["name"], "STAGE_TOKEN");
    assert_eq!(set["project"], Value::Null);
    assert_eq!(set["stations"], json!(["triage", "verify"]));
    assert_eq!(set["sessions"], false);
    assert_eq!(set["key_matches"], true);
    assert_eq!(set["set_by"], "sam@board.example");
    let (status, list) = app.get("/orgs/SB/secrets", &p.staff).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1);
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    for answer in [&set, &list, &events] {
        assert!(!answer.to_string().contains(STAGE), "{answer}");
    }

    // At rest: AES-GCM bound to its row; the key opens it, nothing else does.
    let (org_id, nonce, sealed): (Uuid, Vec<u8>, Vec<u8>) =
        sqlx::query_as("SELECT org_id, nonce, ciphertext FROM secrets WHERE name = 'STAGE_TOKEN'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    let key = thrum_server::vault::SecretsKey::parse(KEY).unwrap();
    let aad = thrum_server::vault::aad(org_id, None, "STAGE_TOKEN");
    assert_eq!(key.open(&aad, &nonce, &sealed).as_deref(), Some(STAGE));
    assert_eq!(
        key.open(
            &thrum_server::vault::aad(org_id, None, "OTHER"),
            &nonce,
            &sealed
        ),
        None
    );

    // The run gets it; the job document, the timeline and the item do not.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, leased) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["env"], json!({ "STAGE_TOKEN": STAGE }));
    assert!(!leased["job"].to_string().contains(STAGE));
    let item = app.item("SB-1", &p.staff).await;
    assert!(!item.to_string().contains(STAGE));
    assert!(!everything_stored(&app).await.contains(STAGE));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_lease_carries_only_its_project_and_station_kind(pool: PgPool) {
    let app = spawn_with(pool, keyed).await;
    let p = org(&app).await;
    let (status, web) = app
        .post(
            "/orgs/SB/projects",
            &p.staff,
            json!({ "slug": "web", "name": "Web" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{web}");
    for (path, body) in [
        (
            "ORG_TRIAGE",
            json!({ "value": "org-triage", "stations": ["triage"] }),
        ),
        (
            "ORG_PLAN",
            json!({ "value": "org-plan", "stations": ["plan"] }),
        ),
        (
            "MAIN_TRIAGE?project=main",
            json!({ "value": "main-triage", "stations": ["triage"] }),
        ),
        (
            "SHADOWED",
            json!({ "value": "org-shadowed", "stations": ["triage"] }),
        ),
        // main's own SHADOWED reaches plan only: it hides the org's from main's triage.
        (
            "SHADOWED?project=main",
            json!({ "value": "main-shadowed", "stations": ["plan"] }),
        ),
        (
            "OVERRIDDEN",
            json!({ "value": "org-overridden", "stations": ["triage"] }),
        ),
        (
            "OVERRIDDEN?project=web",
            json!({ "value": "web-overridden", "stations": ["triage"] }),
        ),
        (
            "SESSION_ONLY",
            json!({ "value": "for-sessions", "stations": ["triage"], "sessions": true }),
        ),
        ("THRUM_GITHUB_TOKEN", json!({ "value": "board-token" })),
    ] {
        let (status, body) = put(&app, &p.staff, path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
    }
    let (_, list) = app.get("/orgs/SB/secrets", &p.staff).await;
    let listed: Vec<(String, Value)> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap().to_owned(), s["project"].clone()))
        .collect();
    assert_eq!(listed.len(), 9);
    assert!(listed.contains(&("SHADOWED".to_owned(), json!("main"))));
    let board_own = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "THRUM_GITHUB_TOKEN")
        .unwrap();
    assert_eq!(board_own["board_own"], true);

    let (status, in_main) = app
        .post(
            "/orgs/SB/items",
            &p.reporter,
            json!({ "title": "In main", "body": "b", "kind": "bug", "project": "main" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{in_main}");
    let (status, in_web) = app
        .post(
            "/orgs/SB/items",
            &p.staff,
            json!({ "title": "In web", "body": "b", "kind": "bug", "project": "web" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{in_web}");

    let mut seen = std::collections::BTreeMap::new();
    for _ in 0..2 {
        let (status, leased) = app.post("/runner/lease", &p.runner, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{leased}");
        assert_eq!(leased["job"]["station"]["kind"], "triage");
        seen.insert(
            leased["job"]["item"]["key"].as_str().unwrap().to_owned(),
            leased["env"].clone(),
        );
    }
    assert_eq!(
        seen["SB-1"],
        json!({ "MAIN_TRIAGE": "main-triage", "ORG_TRIAGE": "org-triage",
                "OVERRIDDEN": "org-overridden", "SESSION_ONLY": "for-sessions" })
    );
    assert_eq!(
        seen["SB-2"],
        json!({ "ORG_TRIAGE": "org-triage", "OVERRIDDEN": "web-overridden",
                "SESSION_ONLY": "for-sessions", "SHADOWED": "org-shadowed" })
    );
    // Each delivery is logged with the names, never a value.
    let (_, delivered) = app
        .get("/orgs/SB/events?kind=secrets_delivered", &p.staff)
        .await;
    let delivered = delivered.as_array().unwrap();
    assert_eq!(delivered.len(), 2);
    let names: Vec<&Value> = delivered.iter().map(|e| &e["data"]["names"]).collect();
    assert!(names.contains(&&json!([
        "MAIN_TRIAGE",
        "ORG_TRIAGE",
        "OVERRIDDEN",
        "SESSION_ONLY"
    ])));
    assert_eq!(delivered[0]["data"]["station"], "triage");
    assert!(!json!(delivered).to_string().contains("org-triage"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_session_gets_only_what_staff_let_sessions_have(pool: PgPool) {
    let app = spawn_with(pool, keyed).await;
    let p = org(&app).await;
    put(
        &app,
        &p.staff,
        "RUNNERS_ONLY",
        json!({ "value": "for-runners", "stations": ["triage"] }),
    )
    .await;
    put(
        &app,
        &p.staff,
        "SESSIONS_TOO",
        json!({ "value": "for-sessions", "stations": ["triage"], "sessions": true }),
    )
    .await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (status, claimed) = app
        .post(
            "/items/SB-1/claim",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    assert_eq!(claimed["env"], json!({ "SESSIONS_TOO": "for-sessions" }));
    let (_, events) = app
        .get("/orgs/SB/events?kind=secrets_delivered", &p.staff)
        .await;
    assert_eq!(events[0]["actor"], "sam@board.example");
    assert_eq!(events[0]["data"]["names"], json!(["SESSIONS_TOO"]));
    assert!(events[0]["data"]["to"]["session"].is_string());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn set_rotate_rescope_and_delete_are_audited(pool: PgPool) {
    let app = spawn_with(pool, keyed).await;
    let p = org(&app).await;
    let first = json!({ "value": "first-value", "stations": ["verify"] });
    for token in [&p.reporter, &p.tester] {
        let (status, _) = put(&app, token, "STAGE_TOKEN", first.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = app.get("/orgs/SB/events", token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert_eq!(
        put(&app, &p.staff, "STAGE_TOKEN", first).await.0,
        StatusCode::OK
    );
    let (status, rotated) = put(
        &app,
        &p.staff,
        "STAGE_TOKEN",
        json!({ "value": "second-value", "stations": ["verify"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let (status, rescoped) = put(
        &app,
        &p.staff,
        "STAGE_TOKEN",
        json!({ "stations": ["verify", "build"], "sessions": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rescoped}");
    assert_eq!(rescoped["stations"], json!(["build", "verify"]));
    assert_eq!(rescoped["sessions"], true);
    let (status, _) = app
        .call(
            Method::DELETE,
            "/orgs/SB/secrets/STAGE_TOKEN",
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(
            Method::DELETE,
            "/orgs/SB/secrets/STAGE_TOKEN",
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        event_kinds(&app, &p.staff).await,
        vec![
            "secret_set",
            "secret_rotated",
            "secret_scoped",
            "secret_deleted"
        ]
    );
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    assert_eq!(
        events[0]["data"],
        json!({ "name": "STAGE_TOKEN", "project": null })
    );
    assert_eq!(events[3]["actor"], "sam@board.example");
    let text = events.to_string();
    assert!(!text.contains("first-value") && !text.contains("second-value"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn names_scopes_and_values_are_checked_together(pool: PgPool) {
    let app = spawn_with(pool, keyed).await;
    let p = org(&app).await;
    let (status, body) = put(
        &app,
        &p.staff,
        "stage",
        json!({ "value": "", "stations": [] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["details"].as_array().unwrap().len(), 3, "{body}");
    let (status, body) = put(
        &app,
        &p.staff,
        "THRUM_GITHUB_TOKEN",
        json!({ "value": "t", "stations": ["build"] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, body) = put(&app, &p.staff, "NEW_ONE", json!({ "stations": ["build"] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.to_string().contains("a new secret needs a value"));
    let (status, _) = put(
        &app,
        &p.staff,
        "A_TOKEN?project=nope",
        json!({ "value": "v", "stations": ["build"] }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = put(
        &app,
        &p.staff,
        "A_TOKEN",
        json!({ "value": "v", "stations": ["build"], "extra": 1 }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(event_kinds(&app, &p.staff).await.is_empty());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_webhook_secret_is_shown_once_or_rotated(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // Shown at creation already.
    let (status, _) = app
        .post("/orgs/SB/webhook-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post("/orgs/SB/webhook-secret/rotate", &p.reporter, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, rotated) = app
        .post("/orgs/SB/webhook-secret/rotate", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let new = rotated["webhook_secret"].as_str().unwrap().to_owned();
    assert_ne!(new, p.webhook_secret);
    let stored: String = sqlx::query_scalar("SELECT webhook_secret FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(stored, new);

    // An org made by an earlier version shows it once more.
    app.sql("UPDATE orgs SET webhook_secret_shown = false")
        .await;
    let (status, revealed) = app
        .post("/orgs/SB/webhook-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{revealed}");
    assert_eq!(revealed["webhook_secret"], new.as_str());
    let (status, _) = app
        .post("/orgs/SB/webhook-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        event_kinds(&app, &p.staff).await,
        vec!["webhook_secret_rotated", "webhook_secret_revealed"]
    );
    let (_, events) = app.get("/orgs/SB/events", &p.staff).await;
    assert!(!events.to_string().contains(&new));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_reads_its_github_token_from_a_secret_before_its_host(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        keyed(c);
        c.vars
            .insert("THRUM_GITHUB_TOKEN".to_owned(), "host-token".to_owned());
        c.vars
            .insert("THRUM_SECRETS_KEY".to_owned(), KEY.to_owned());
    })
    .await;
    let p = org(&app).await;
    let org_id: Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    let read = |name: &'static str| thrum_server::vault::board_value(&app.state, org_id, name);
    assert_eq!(
        read("THRUM_GITHUB_TOKEN").await.as_deref(),
        Some("host-token")
    );
    // No setting may name the master key.
    assert_eq!(read("THRUM_SECRETS_KEY").await, None);
    put(
        &app,
        &p.staff,
        "THRUM_GITHUB_TOKEN",
        json!({ "value": "org-token" }),
    )
    .await;
    assert_eq!(
        read("THRUM_GITHUB_TOKEN").await.as_deref(),
        Some("org-token")
    );
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    assert!(lease(&app, &p.runner).await.is_some());
    let (_, delivered) = app
        .get("/orgs/SB/events?kind=secrets_delivered", &p.staff)
        .await;
    assert_eq!(
        delivered,
        json!([]),
        "the board's own token is never delivered"
    );
}

const NEW_KEY: &str = "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff000102030405060708090a0b0c0d0e0f";

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_rotated_key_opens_the_old_rows_until_a_rekey_seals_them_again(pool: PgPool) {
    // The board restarted with a new key, the old one beside it.
    let app = spawn_with(pool, |c| {
        c.secrets_key = Some(thrum_server::vault::SecretsKey::parse(NEW_KEY).unwrap());
        c.secrets_key_previous = Some(thrum_server::vault::SecretsKey::parse(KEY).unwrap());
    })
    .await;
    let p = org(&app).await;
    let staff = p.staff.clone();
    let org_id: Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'SB'")
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    // Rows the board sealed under the old key, and one under a key nobody has any more.
    let old = thrum_server::vault::SecretsKey::parse(KEY).unwrap();
    let lost = thrum_server::vault::SecretsKey::parse(&KEY.replace('0', "9")).unwrap();
    for (key, name, value) in [
        (&old, "STAGE_TOKEN", "STAGE_TOKEN-value"),
        (&old, "OTHER_TOKEN", "OTHER_TOKEN-value"),
        (&lost, "LOST_TOKEN", "gone"),
    ] {
        let (nonce, sealed) = key.seal(&thrum_server::vault::aad(org_id, None, name), value);
        sqlx::query(
            "INSERT INTO secrets (id, org_id, name, ciphertext, nonce, key_id, stations) \
             VALUES ($1, $2, $3, $4, $5, $6, '{triage}')",
        )
        .bind(Uuid::new_v4())
        .bind(org_id)
        .bind(name)
        .bind(&sealed)
        .bind(&nonce)
        .bind(key.id())
        .execute(&app.state.db)
        .await
        .unwrap();
    }
    let (_, list) = app.get("/orgs/SB/secrets", &staff).await;
    let state = |list: &Value, name: &str| {
        let s = list
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .unwrap()
            .clone();
        (s["key_matches"].clone(), s["opens"].clone())
    };
    assert_eq!(state(&list, "STAGE_TOKEN"), (json!(false), json!(true)));
    assert_eq!(state(&list, "LOST_TOKEN"), (json!(false), json!(false)));
    // A lease still gets the old rows, and not the lost one.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    let (_, leased) = app.post("/runner/lease", &p.runner, json!({})).await;
    assert_eq!(
        leased["env"],
        json!({ "OTHER_TOKEN": "OTHER_TOKEN-value", "STAGE_TOKEN": "STAGE_TOKEN-value" })
    );

    let (status, _) = app
        .post("/orgs/SB/secrets/rekey", &p.reporter, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, done) = app.post("/orgs/SB/secrets/rekey", &staff, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{done}");
    assert_eq!(
        done,
        json!({ "rekeyed": ["OTHER_TOKEN", "STAGE_TOKEN"], "skipped": 0, "unreadable": ["LOST_TOKEN"] })
    );
    let (_, done) = app.post("/orgs/SB/secrets/rekey", &staff, json!({})).await;
    assert_eq!(
        done,
        json!({ "rekeyed": [], "skipped": 2, "unreadable": ["LOST_TOKEN"] })
    );
    // Now under the new key alone: a board without the old one opens them.
    let new_only = thrum_server::vault::SecretsKey::parse(NEW_KEY).unwrap();
    let ids: Vec<String> =
        sqlx::query_scalar("SELECT key_id FROM secrets WHERE name <> 'LOST_TOKEN' ORDER BY name")
            .fetch_all(&app.state.db)
            .await
            .unwrap();
    assert_eq!(
        ids,
        vec![new_only.id().to_owned(), new_only.id().to_owned()]
    );
    let (_, list) = app.get("/orgs/SB/secrets", &staff).await;
    assert_eq!(state(&list, "STAGE_TOKEN"), (json!(true), json!(true)));
    let (_, events) = app
        .get("/orgs/SB/events?kind=secrets_rekeyed", &staff)
        .await;
    assert_eq!(events.as_array().unwrap().len(), 2);
    assert_eq!(
        events[1]["data"]["from"],
        json!([thrum_server::vault::SecretsKey::parse(KEY).unwrap().id()])
    );
    assert_eq!(events[1]["data"]["to"], new_only.id());
    assert!(!everything_stored(&app).await.contains("STAGE_TOKEN-value"));
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_handoff_secret_is_shown_once_or_rotated(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app
        .post("/orgs/SB/handoff-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "shown at creation");
    let (status, _) = app
        .post("/orgs/SB/handoff-secret/rotate", &p.tester, json!({}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, rotated) = app
        .post("/orgs/SB/handoff-secret/rotate", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{rotated}");
    let new = rotated["handoff_secret"].as_str().unwrap().to_owned();
    assert_ne!(new, p.handoff_secret);
    let stored: (String, String) =
        sqlx::query_as("SELECT handoff_secret, webhook_secret FROM orgs WHERE key = 'SB'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(
        stored,
        (new.clone(), p.webhook_secret.clone()),
        "the webhook's stays"
    );
    // A handoff signed with the old secret is refused at once.
    let report =
        json!({ "report_id": "r-1", "title": "Totals overflow", "body": "On the statement." });
    let (bytes, old_sig) = common::signed(&p.handoff_secret, &report);
    let (status, _) = app
        .post_raw(
            "/handoff/SB/reports",
            &[("x-thrum-signature", old_sig)],
            bytes.clone(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    app.sql("UPDATE orgs SET handoff_secret_shown = false")
        .await;
    let (status, revealed) = app
        .post("/orgs/SB/handoff-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{revealed}");
    assert_eq!(revealed["handoff_secret"], new.as_str());
    let (status, _) = app
        .post("/orgs/SB/handoff-secret/reveal", &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        event_kinds(&app, &p.staff).await,
        vec!["handoff_secret_rotated", "handoff_secret_revealed"]
    );
}
