//! The feature map: staff keep each project's map of its app's screens,
//! the actions that lead from one to the next and the flows through them; verify runs and
//! surveys keep it current, a field staff changed is theirs (a run's other value waits as a
//! proposal), and the jobs of verify, spec, plan and build carry what fits.

mod common;

use common::*;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{FileRef, Job, Sha256, StationKind, Verdict};

const KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
const MAP: &str = "/orgs/AC/projects/main/feature-map";
const VERIFIED: &str = "## Steps\n1. Opened the invoices.\n\n## Evidence\n1. They show.";
const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\nnot really a picture";

async fn board(pool: PgPool) -> (TestApp, Org) {
    let app = spawn_with(pool, |config| {
        config.secrets_key = Some(thrum_server::vault::SecretsKey::parse(KEY).unwrap());
    })
    .await;
    let p = org(&app).await;
    (app, p)
}

async fn entry(app: &TestApp, p: &Org, slug: &str, body: Value) -> (StatusCode, Value) {
    app.put(&format!("{MAP}/entries/{slug}"), &p.staff, body)
        .await
}

async fn map(app: &TestApp, p: &Org) -> Value {
    let (status, map) = app.get(MAP, &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{map}");
    map
}

fn find<'a>(map: &'a Value, slug: &str) -> &'a Value {
    map["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["slug"] == slug)
        .unwrap_or_else(|| panic!("no entry {slug} in {map}"))
}

/// The labels of an entry's actions, in their order.
fn labels(entry: &Value) -> Vec<&str> {
    entry["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["label"].as_str().unwrap())
        .collect()
}

fn action<'a>(entry: &'a Value, label: &str) -> &'a Value {
    entry["actions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["label"] == label)
        .unwrap_or_else(|| panic!("no action {label} on {entry}"))
}

fn flow<'a>(map: &'a Value, slug: &str) -> &'a Value {
    map["flows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["slug"] == slug)
        .unwrap_or_else(|| panic!("no flow {slug} in {map}"))
}

/// The latest `feature_map_observed` event's data.
async fn observed(app: &TestApp) -> Value {
    sqlx::query_scalar(
        "SELECT data FROM org_events WHERE kind = 'feature_map_observed' \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap()
}

/// AC-1 in Test with a verify job staff take into their session.
async fn in_test(app: &TestApp, p: &Org, title: &str) -> Leased {
    file(app, p, &p.reporter, title).await;
    app.sql("UPDATE jobs SET status = 'cancelled' WHERE status = 'queued'")
        .await;
    app.sql("UPDATE items SET state = 'test' WHERE key = 'AC-1'")
        .await;
    verify_again(app, p).await
}

async fn verify_again(app: &TestApp, p: &Org) -> Leased {
    verify_as(app, p, json!({ "station": "verify" })).await
}

/// AC-1's verify taken with `body`: `"flows": true` for a session that reads them.
async fn verify_as(app: &TestApp, p: &Org, body: Value) -> Leased {
    let (status, claimed) = app.post("/items/AC-1/claim", &p.staff, body).await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    let job: Job = serde_json::from_value(claimed["job"].clone()).unwrap();
    assert_eq!(job.station.kind, StationKind::Verify);
    Leased {
        job,
        token: claimed["job_token"].as_str().unwrap().to_owned(),
    }
}

/// Upload `bytes` as the job's file `name`: its reference for the artifact.
async fn upload(app: &TestApp, leased: &Leased, name: &str, media: &str, bytes: &[u8]) -> FileRef {
    let (status, body) = app
        .post_raw(
            &format!(
                "/runner/jobs/{}/files?name={name}&media_type={media}",
                leased.job.id
            ),
            &[("authorization", format!("Bearer {}", leased.token))],
            bytes.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    FileRef {
        name: name.to_owned(),
        media_type: media.to_owned(),
        sha256: Sha256::of(bytes),
        bytes: bytes.len() as u64,
    }
}

/// Verify answers with `report` as its `feature-map.json` and a picture beside it.
async fn verified(app: &TestApp, leased: &Leased, report: &[u8]) {
    let files = vec![
        upload(app, leased, "01-invoices.png", "image/png", PICTURE).await,
        upload(
            app,
            leased,
            thrum_protocol::FEATURE_MAP_FILE,
            "application/json",
            report,
        )
        .await,
    ];
    let mut a = artifact(&leased.job, Verdict::Pass, VERIFIED);
    a.files = files;
    let (status, body) = submit(app, leased, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn verify_keeps_the_map_and_staff_fields_stand(pool: PgPool) {
    let (app, p) = board(pool).await;
    // Staff only: a reporter or a tester gets 403.
    for token in [&p.reporter, &p.tester] {
        let (status, _) = app.get(MAP, token).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = app
            .put(
                &format!("{MAP}/entries/invoices"),
                token,
                json!({ "title": "x" }),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let empty = map(&app, &p).await;
    assert_eq!(empty["version"], 0);
    assert_eq!(empty["entries"], json!([]));
    assert_eq!(empty["survey"]["browser"], false);

    // Every problem of an edit at once.
    let (status, refused) = entry(
        &app,
        &p,
        "Invoices",
        json!({ "url": "https://stage.example.test/invoices", "menu": ["a", "b", "c", "d", "e", "f", "g", "h", "i"] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "slug \"Invoices\" is not lower-case letters, digits and -, starting with a letter or digit, at most 64",
            "a new entry needs a title",
            "menu has more than 8 entries",
            "url \"https://stage.example.test/invoices\" is not a path from the app's base address: it starts with one /, and holds no space",
        ])
    );
    let (status, unknown) = entry(
        &app,
        &p,
        "invoices",
        json!({ "title": "x", "colour": "red" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{unknown}");

    // Staff map the invoices: those fields are theirs.
    let (status, made) = entry(
        &app,
        &p,
        "invoices",
        json!({ "title": "Invoices", "area": "invoices", "url": "/accounting/invoices",
                "menu": ["Accounting", "Invoices"] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(
        made["staff_fields"],
        json!(["title", "area", "url", "menu"])
    );
    assert_eq!(made["version"], 1);
    // The same values again change nothing.
    let (_, same) = entry(&app, &p, "invoices", json!({ "title": "Invoices" })).await;
    assert_eq!(same["version"], 1);

    // Verify reads the map.
    let leased = in_test(&app, &p, "Invoices list is empty").await;
    let carried = leased
        .job
        .feature_map
        .clone()
        .expect("verify carries the map");
    assert_eq!(carried.version, 1);
    assert_eq!(carried.entries[0].slug, "invoices");
    assert_eq!(
        carried.entries[0].url.as_deref(),
        Some("/accounting/invoices")
    );

    // What its run saw: the invoices under another path, and their actions; a new screen; one
    // it could not reach that the map does not know; one new without a title.
    let report = json!({
        "schema": "feature-map/v1",
        "screens": [
            { "slug": "invoices", "reached": true, "title": "Invoices", "url": "/sales/invoices",
              "actions": ["New invoice"], "screenshot": "01-invoices.png",
              "api": [{ "method": "GET", "path": "/api/v1/invoices" }] },
            { "slug": "reports-statement", "reached": true, "title": "Statement",
              "area": "reports", "url": "/reports/statement" },
            { "slug": "reports-aging", "reached": false, "reason": "no Aging in the menu" },
            { "slug": "nameless", "reached": true, "url": "/x" }
        ]
    });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    assert_eq!(after["version"], 2);
    assert_eq!(
        after["counts"],
        json!({ "seen": 2, "stale": 0, "proposals": 1, "flows": 0, "stale_flows": 0,
                "backlog": 0 })
    );
    let invoices = find(&after, "invoices");
    // Staff's path stands; the run's waits beside it. The actions were nobody's: the run's. A
    // label of a v1 report is a button that leads nowhere known yet, seen by that run.
    assert_eq!(invoices["url"], "/accounting/invoices");
    assert_eq!(
        invoices["actions"],
        json!([{ "label": "New invoice", "kind": "button", "to": null, "state": null,
                 "changes_data": false, "condition": null, "status": "seen",
                 "status_reason": null,
                 "seen": { "at": invoices["actions"][0]["seen"]["at"], "item": "AC-1",
                           "survey": null } }])
    );
    assert_eq!(invoices["kind"], "page");
    assert!(invoices["parent"].is_null() && invoices["step"].is_null());
    assert_eq!(
        invoices["api"],
        json!([{ "method": "GET", "path": "/api/v1/invoices" }])
    );
    assert_eq!(invoices["proposals"][0]["field"], "url");
    assert_eq!(invoices["proposals"][0]["value"], "/sales/invoices");
    assert_eq!(invoices["proposals"][0]["item"], "AC-1");
    assert_eq!(invoices["seen"]["item"], "AC-1");
    assert_eq!(invoices["screenshot"]["name"], "01-invoices.png");
    let statement = find(&after, "reports-statement");
    assert_eq!(statement["staff_fields"], json!([]));
    assert_eq!(statement["status"], "seen");
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT data FROM org_events WHERE kind = 'feature_map_observed' ORDER BY created_at",
    )
    .fetch_all(&app.state.db)
    .await
    .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (
            &events[0]["seen"],
            &events[0]["added"],
            &events[0]["proposed"]
        ),
        (&json!(2), &json!(1), &json!(1))
    );
    assert_eq!(
        events[0]["left_out"],
        json!([
            "reports-aging: not reached and not mapped",
            "nameless: a new screen without a title"
        ])
    );

    // The picture is served from the map.
    let res = app
        .http
        .get(format!(
            "{}/api/v1{MAP}/entries/invoices/screenshot",
            app.url
        ))
        .bearer_auth(&p.staff)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.bytes().await.unwrap().as_ref(), PICTURE);
    let (status, _) = app
        .get(
            &format!("{MAP}/entries/reports-statement/screenshot"),
            &p.staff,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A second run that sees the actions again adds to them; one that cannot reach the
    // statement makes it stale with why.
    let leased = verify_again(&app, &p).await;
    let report = json!({
        "schema": "feature-map/v1",
        "screens": [
            { "slug": "invoices", "reached": true, "actions": ["Export"],
              "url": "/sales/invoices" },
            { "slug": "reports-statement", "reached": false, "reason": "the page answers 404" }
        ]
    });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let invoices = find(&after, "invoices");
    assert_eq!(labels(invoices), ["New invoice", "Export"]);
    assert_eq!(invoices["proposals"].as_array().unwrap().len(), 1);
    let statement = find(&after, "reports-statement");
    assert_eq!(statement["status"], "stale");
    assert_eq!(statement["status_reason"], "the page answers 404");

    // Staff accept the run's path: it is the runs' to keep again.
    let (status, accepted) = app
        .post(
            &format!("{MAP}/entries/invoices/proposals/url/accept"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["url"], "/sales/invoices");
    assert_eq!(accepted["staff_fields"], json!(["title", "area", "menu"]));
    assert_eq!(accepted["proposals"], json!([]));
    let (status, _) = app
        .post(
            &format!("{MAP}/entries/invoices/proposals/url/dismiss"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Staff mark it; a reason goes with stale only.
    let (status, refused) = app
        .post(
            &format!("{MAP}/entries/invoices/mark"),
            &p.staff,
            json!({ "status": "seen", "reason": "why" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, marked) = app
        .post(
            &format!("{MAP}/entries/invoices/mark"),
            &p.staff,
            json!({ "status": "stale", "reason": "moved in 2.0" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{marked}");
    assert_eq!(marked["status"], "stale");

    // A file of which no screen holds is named in an event; the artifact and the map stand.
    let leased = verify_again(&app, &p).await;
    let before = map(&app, &p).await["version"].clone();
    verified(
        &app,
        &leased,
        br#"{"schema":"feature-map/v1","screens":[{"slug":"x"}]}"#,
    )
    .await;
    assert_eq!(map(&app, &p).await["version"], before);
    let refused: Value =
        sqlx::query_scalar("SELECT data FROM org_events WHERE kind = 'feature_map_refused'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(
        refused["problems"],
        json!(["screens[0] (x): reached is not true or false"])
    );

    // Staff delete an entry; its last content stays in its change.
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("{MAP}/entries/reports-statement"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let after = map(&app, &p).await;
    assert_eq!(after["entries"].as_array().unwrap().len(), 1);
    let (status, changes) = app
        .get(&format!("{MAP}/changes?entry=reports-statement"), &p.staff)
        .await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let kinds: Vec<&str> = changes
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["deleted", "stale", "created"]);
    assert_eq!(changes[0]["fields"]["title"], "Statement");
    assert_eq!(changes[0]["by"], "sam@board.example");
    assert_eq!(changes[2]["item"], "AC-1");
    let (_, all) = app.get(&format!("{MAP}/changes"), &p.staff).await;
    let kinds: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "deleted", "marked", "accepted", "stale", "updated", "created", "proposed", "updated",
            "created"
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_job_carries_what_fits_and_build_only_what_is_like_its_item(pool: PgPool) {
    let (app, p) = board(pool).await;
    // Thirty screens of 600 characters each: more than a job carries in full.
    for n in 0..30 {
        let (status, made) = entry(
            &app,
            &p,
            &format!("screen-{n:02}"),
            json!({ "title": format!("Screen {n}"), "area": "settings",
                    "url": format!("/settings/{n}"), "summary": "s".repeat(600) }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{made}");
    }
    entry(
        &app,
        &p,
        "invoices-new",
        json!({ "title": "New invoice", "area": "invoices", "url": "/invoices/new",
                "fields": ["Customer", "Date"] }),
    )
    .await;
    file(&app, &p, &p.reporter, "Saving a new invoice loses the date").await;
    let mut conn = app.state.db.acquire().await.unwrap();
    let item = thrum_server::db::item_by_key(&mut conn, "AC-1", false)
        .await
        .unwrap()
        .unwrap();
    let verify = thrum_server::feature_map::for_job(&mut conn, &item, StationKind::Verify, true)
        .await
        .unwrap()
        .unwrap();
    // The invoice form first, in full; the rest as lines, within the limit.
    assert_eq!(verify.entries[0].slug, "invoices-new");
    assert!(verify.chars() <= thrum_protocol::FEATURE_MAP_MAX_CHARS);
    assert_eq!(
        verify.entries.len() + verify.index.len() + verify.omitted as usize,
        31
    );
    assert!(!verify.index.is_empty());
    // Build gets only what is like the item.
    let build = thrum_server::feature_map::for_job(&mut conn, &item, StationKind::Build, true)
        .await
        .unwrap()
        .unwrap();
    let slugs: Vec<&str> = build.entries.iter().map(|e| e.slug.as_str()).collect();
    assert_eq!(slugs, ["invoices-new"]);
    assert!(build.index.is_empty());
    // Triage and review get none.
    for station in [StationKind::Triage, StationKind::Review] {
        assert!(
            thrum_server::feature_map::for_job(&mut conn, &item, station, true)
                .await
                .unwrap()
                .is_none()
        );
    }
}

/// A runner that said it cannot work is leased no survey, though it asks
/// for one; once it says it can, the survey is its.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_runner_that_cannot_work_takes_no_survey(pool: PgPool) {
    let (app, p) = board(pool).await;
    let (status, browser) = app
        .put(
            "/orgs/AC/connections/browser",
            &p.staff,
            json!({ "title": "Browser", "server": { "type": "stdio", "command": "npx",
                    "args": ["@playwright/mcp@0.0.84", "--output-dir=${THRUM_OUT_DIR}"] },
                    "grants": { "stations": [{ "station": "verify" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{browser}");
    let (status, run) = app
        .post(&format!("{MAP}/surveys"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    let asks = json!({ "tasks": true, "surveys": true, "mcp_commands": true, "flows": true });
    let (status, sick) = app
        .put(
            "/runner/health",
            &p.builder,
            json!({ "cause": "agent_sign_in", "detail": "OAuth session expired" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{sick}");
    let (status, _) = app.post("/runner/lease", &p.builder, asks.clone()).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, well) = app
        .put("/runner/health", &p.builder, json!({ "cause": null }))
        .await;
    assert_eq!(status, StatusCode::OK, "{well}");
    let (status, leased) = app.post("/runner/lease", &p.builder, asks).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["task"]["kind"], "feature_survey");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_survey_walks_the_app_on_a_runner_that_says_so(pool: PgPool) {
    let (app, p) = board(pool).await;
    // No browser granted to verify: nothing to survey with.
    let (status, refused) = app
        .post(&format!("{MAP}/surveys"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, browser) = app
        .put(
            "/orgs/AC/connections/browser",
            &p.staff,
            json!({ "title": "Browser", "server": { "type": "stdio", "command": "npx",
                    "args": ["@playwright/mcp@0.0.84", "--output-dir=${THRUM_OUT_DIR}"] },
                    "grants": { "stations": [{ "station": "verify" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{browser}");
    let (status, secret) = app
        .put(
            "/orgs/AC/secrets/STAGE_PASSWORD",
            &p.staff,
            json!({ "value": "stage-only-password", "stations": ["verify"] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{secret}");
    entry(
        &app,
        &p,
        "invoices",
        json!({ "title": "Invoices", "url": "/invoices", "fields": ["Number", "Customer"],
                "actions": ["New invoice", "Export"] }),
    )
    .await;
    // Settings: at most daily.
    let (status, refused) = app
        .put(
            &format!("{MAP}/survey"),
            &p.staff,
            json!({ "schedule": "0 * * * *" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let (status, survey) = app
        .put(
            &format!("{MAP}/survey"),
            &p.staff,
            json!({ "schedule": "0 6 * * 1", "timezone": "Europe/Berlin", "max_usd_micros": 2000000 }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{survey}");
    assert!(survey["next_at"].is_string());
    assert_eq!(survey["browser"], true);
    assert_eq!(survey["settings"]["max_turns"], 150);

    let (status, run) = app
        .post(&format!("{MAP}/surveys"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    assert_eq!(run["status"], "queued");
    let (status, _) = app
        .post(&format!("{MAP}/surveys"), &p.staff, json!({}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Only a runner that takes tasks, surveys and commands gets it, and reports what a survey
    // asks (`flows`), and only one that may run verify: the settings name no runner
    // labels, so the survey carries verify's.
    for body in [
        json!({ "tasks": true, "flows": true }),
        json!({ "tasks": true, "surveys": true, "flows": true }),
        json!({ "tasks": true, "mcp_commands": true, "flows": true }),
        json!({ "tasks": true, "surveys": true, "mcp_commands": true }),
    ] {
        let (status, _) = app.post("/runner/lease", &p.builder, body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    let all = json!({ "tasks": true, "surveys": true, "mcp_commands": true, "flows": true });
    let (status, _) = app.post("/runner/lease", &p.runner, all.clone()).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the laptop has no stage-access"
    );
    let (status, leased) = app.post("/runner/lease", &p.builder, all).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["task"]["kind"], "feature_survey");
    let payload = &leased["task"]["payload"];
    assert_eq!(payload["project"], "main");
    assert_eq!(payload["entries"][0]["slug"], "invoices");
    assert!(
        payload["instructions"]
            .as_str()
            .unwrap()
            .contains("Exploring is your job")
    );
    assert!(payload.to_string().find("stage-only-password").is_none());
    assert_eq!(leased["env"]["STAGE_PASSWORD"], "stage-only-password");
    assert!(leased["connections"]["servers"]["browser"].is_object());
    let task = leased["task"]["id"].as_str().unwrap().to_owned();
    let token = format!("Bearer {}", leased["task_token"].as_str().unwrap());

    let (status, kept) = app
        .post_raw(
            &format!("/runner/tasks/{task}/files?name=01-invoices.png&media_type=image/png"),
            &[("authorization", token.clone())],
            PICTURE.to_vec(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    // What it saw: the invoices with one field (a survey sees the whole screen, so its list
    // replaces staff's: proposed), a new screen whose picture it never uploaded, a flow (a
    // survey walks none), and what it saw a way to and did not open.
    let report = json!({
        "summary": "Two screens reached.",
        "report": "Walked the main menu.",
        "map": {
            "schema": "feature-map/v2",
            "screens": [
                { "slug": "invoices", "reached": true, "fields": ["Number"],
                  "actions": [{ "label": "New invoice", "to": "customers" },
                              { "label": "Print", "kind": "link" }],
                  "screenshot": "01-invoices.png" },
                { "slug": "customers", "reached": true, "title": "Customers",
                  "url": "/customers", "screenshot": "02-missing.png" }
            ],
            "flows": [{ "slug": "add-a-customer", "title": "Add a customer",
                        "steps": [{ "entry": "customers", "note": "Fill the form" }] }]
        },
        "not_opened": [
            { "label": "Suppliers", "where": "Purchases menu", "reason": "ran out of turns" },
            "Banks",
            { "where": "nowhere" }
        ]
    });
    let path = format!("/runner/tasks/{task}/map");
    // No screen that holds: every problem at once, and nothing is taken.
    let (status, refused) = app
        .post_raw(
            &path,
            &[
                ("authorization", token.clone()),
                ("content-type", "application/json".to_owned()),
            ],
            json!({ "summary": " ", "map": { "schema": "feature-map/v2",
                    "screens": [{ "slug": "Bad Slug", "reached": true }] } })
            .to_string()
            .into_bytes(),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "summary is 1 to 300 characters",
            "map: screens[0]: slug \"Bad Slug\" is not lower-case letters, digits and -, starting with a letter or digit, at most 64",
        ])
    );
    let (status, observed) = app
        .post_raw(
            &path,
            &[
                ("authorization", token.clone()),
                ("content-type", "application/json".to_owned()),
            ],
            report.to_string().into_bytes(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{observed}");
    assert_eq!(
        observed,
        json!({ "seen": 2, "added": 1, "stale": 0, "proposed": 2, "flows": 0, "not_opened": 2,
                "left_out": [
                    "customers: screenshot left out: 02-missing.png was not uploaded",
                    "flow add-a-customer: a survey walks no flow",
                    "1 of not_opened left out: a label of 1 to 120 characters is what names one",
                ] })
    );
    let (status, _) = app
        .post_raw(
            &path,
            &[
                ("authorization", token.clone()),
                ("content-type", "application/json".to_owned()),
            ],
            report.to_string().into_bytes(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, _) = app
        .post_raw(
            &format!("/runner/tasks/{task}/finish"),
            &[
                ("authorization", token.clone()),
                ("content-type", "application/json".to_owned()),
            ],
            json!({ "cost_usd_micros": 420000 })
                .to_string()
                .into_bytes(),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let after = map(&app, &p).await;
    // A survey's list replaces what was there, and staff's fields are staff's, so it is
    // proposed. Its actions add to the entry's, never replace them (the Export it did not
    // name stays): staff's list stands, and the run's waits beside it.
    let invoices = find(&after, "invoices");
    assert_eq!(invoices["fields"], json!(["Number", "Customer"]));
    assert_eq!(labels(invoices), ["New invoice", "Export"]);
    assert_eq!(invoices["proposals"][0]["field"], "fields");
    assert_eq!(invoices["proposals"][0]["value"], json!(["Number"]));
    assert!(invoices["proposals"][0]["survey"].is_string());
    assert_eq!(invoices["proposals"][1]["field"], "actions");
    assert_eq!(
        invoices["proposals"][1]["value"],
        json!([
            { "label": "New invoice", "kind": "button", "to": "customers", "state": null,
              "changes_data": false, "condition": null },
            { "label": "Export", "kind": "button", "to": null, "state": null,
              "changes_data": false, "condition": null },
            { "label": "Print", "kind": "link", "to": null, "state": null,
              "changes_data": false, "condition": null },
        ])
    );
    // What it saw of an action that is staff's is still an observation: seen by the survey.
    assert!(action(invoices, "New invoice")["seen"]["survey"].is_string());
    assert!(action(invoices, "Export")["seen"].is_null());
    assert!(invoices["seen"]["survey"].is_string());
    assert_eq!(invoices["screenshot"]["name"], "01-invoices.png");
    let customers = find(&after, "customers");
    assert_eq!(customers["url"], "/customers");
    assert!(customers["screenshot"].is_null());
    assert_eq!(after["flows"], json!([]));
    // What it did not open is the map's backlog, and its summary says so.
    assert_eq!(
        after["backlog"],
        json!([
            { "label": "Suppliers", "where": "Purchases menu", "reason": "ran out of turns" },
            { "label": "Banks", "where": null, "reason": null },
        ])
    );
    assert!(after["backlog_at"].is_string());
    assert_eq!(after["counts"]["backlog"], 2);
    let last = &after["survey"]["last"];
    assert_eq!(last["status"], "done");
    assert_eq!(last["cost_usd_micros"], 420000);
    assert_eq!((&last["seen"], &last["added"]), (&json!(2), &json!(1)));
    assert_eq!(last["not_opened"], 2);
    assert_eq!(
        last["summary"],
        "Two screens reached. 2 seen and not opened yet: the next survey starts with them."
    );
    let id = last["id"].as_str().unwrap();
    let (status, run) = app.get(&format!("/feature-surveys/{id}"), &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{run}");
    assert_eq!(run["report"], "Walked the main menu.");
    let (status, _) = app.get(&format!("/feature-surveys/{id}"), &p.tester).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, runs) = app.get(&format!("{MAP}/surveys"), &p.staff).await;
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert!(runs[0].get("report").is_none());
    let delivered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM org_events WHERE kind = 'secrets_delivered' \
         AND data->>'survey_id' = $1",
    )
    .bind(id)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(delivered, 1);

    // The schedule starts the next one when it is due; it counts in the month's spend.
    app.sql("UPDATE feature_maps SET survey_next_at = now() - interval '1 minute'")
        .await;
    thrum_server::feature_map::run_due(&app.state)
        .await
        .unwrap();
    let (_, runs) = app.get(&format!("{MAP}/surveys"), &p.staff).await;
    assert_eq!(runs[0]["trigger"], "schedule");
    assert_eq!(runs[0]["status"], "queued");
    // It is handed the backlog to visit first, and the map with its screens' actions.
    let payload: Value = sqlx::query_scalar(
        "SELECT t.payload FROM feature_surveys s JOIN board_tasks t ON t.id = s.task_id \
         WHERE s.status = 'queued'",
    )
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    assert_eq!(payload["backlog"], after["backlog"]);
    let known = payload["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["slug"] == "invoices")
        .unwrap();
    assert_eq!(known["kind"], "page");
    assert_eq!(
        known["actions"][0],
        json!({ "label": "New invoice", "kind": "button", "to": null, "changes_data": false,
                "status": "seen" })
    );
    let mut conn = app.state.db.acquire().await.unwrap();
    let org_id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM orgs WHERE key = 'AC'")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert!(
        thrum_server::db::month_spend(&mut conn, org_id)
            .await
            .unwrap()
            >= 420000
    );
}

/// A survey whose settings name no runner labels goes where verify goes (it reaches
/// stage with verify's browser and sign-in), scheduled or by hand; staff's explicit none is any
/// runner that takes tasks, and so is a verify step that names no label.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_survey_without_runner_labels_goes_where_verify_goes(pool: PgPool) {
    let (app, p) = board(pool).await;
    let (status, browser) = app
        .put(
            "/orgs/AC/connections/browser",
            &p.staff,
            json!({ "title": "Browser", "server": { "type": "http", "url": "https://browser.example.test/mcp" },
                    "grants": { "stations": [{ "station": "verify" }] } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{browser}");
    let asks = json!({ "tasks": true, "surveys": true, "flows": true });
    // Labels of the task each survey queued, newest first.
    let labels = async || -> Vec<Vec<String>> {
        sqlx::query_scalar(
            "SELECT t.runner_labels FROM feature_surveys s JOIN board_tasks t ON t.id = s.task_id \
             ORDER BY s.created_at DESC",
        )
        .fetch_all(&app.state.db)
        .await
        .unwrap()
    };
    let survey_now = async || {
        let (status, run) = app
            .post(&format!("{MAP}/surveys"), &p.staff, json!({}))
            .await;
        assert_eq!(status, StatusCode::ACCEPTED, "{run}");
    };
    // The leased survey ends, so the next may start.
    let done = async || {
        app.sql("UPDATE feature_surveys SET status = 'done', finished_at = now()")
            .await;
    };

    // Never set: verify's step's labels, by hand and on the schedule.
    let (_, before) = app.get(MAP, &p.staff).await;
    assert!(
        before["survey"]["settings"]["runner_labels"].is_null(),
        "{before}"
    );
    survey_now().await;
    assert_eq!(labels().await[0], ["stage-access"]);
    let (status, _) = app.post("/runner/lease", &p.runner, asks.clone()).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the laptop has no stage-access"
    );
    let (status, leased) = app.post("/runner/lease", &p.builder, asks.clone()).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["task"]["kind"], "feature_survey");
    done().await;
    // A schedule saved without labels keeps them unset.
    let (status, survey) = app
        .put(
            &format!("{MAP}/survey"),
            &p.staff,
            json!({ "schedule": "0 6 * * 1" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{survey}");
    assert!(survey["settings"]["runner_labels"].is_null(), "{survey}");
    app.sql("UPDATE feature_maps SET survey_next_at = now() - interval '1 minute'")
        .await;
    thrum_server::feature_map::run_due(&app.state)
        .await
        .unwrap();
    assert_eq!(labels().await[0], ["stage-access"]);
    done().await;

    // Staff's explicit none: any runner that takes tasks.
    let (status, survey) = app
        .put(
            &format!("{MAP}/survey"),
            &p.staff,
            json!({ "schedule": "0 6 * * 1", "runner_labels": [] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{survey}");
    assert_eq!(survey["settings"]["runner_labels"], json!([]));
    survey_now().await;
    assert!(labels().await[0].is_empty());
    let (status, leased) = app.post("/runner/lease", &p.runner, asks.clone()).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    done().await;

    // Never set again, with a verify step that names no label: any runner too.
    let (status, survey) = app
        .put(
            &format!("{MAP}/survey"),
            &p.staff,
            json!({ "schedule": "0 6 * * 1", "runner_labels": null }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{survey}");
    let mut workflow = thrum_lifecycle::Workflow::standard();
    for step in workflow.stations.values_mut().flatten() {
        if step.station == StationKind::Verify {
            step.runner_labels.clear();
        }
    }
    let (status, body) = app
        .put("/orgs/AC/workflow", &p.staff, json!(workflow))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    survey_now().await;
    assert!(labels().await[0].is_empty());
    let (status, leased) = app.post("/runner/lease", &p.runner, asks).await;
    assert_eq!(status, StatusCode::OK, "{leased}");
}

/// A screen whose notes are empty is kept with everything else it saw. Empty notes say
/// nothing: a new entry has none, an entry's notes stand, and nothing is proposed of them.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_screen_with_empty_notes_is_kept(pool: PgPool) {
    let (app, p) = board(pool).await;
    let (status, saved) = entry(
        &app,
        &p,
        "invoices",
        json!({ "title": "Invoices", "notes": "Pick the company first." }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let leased = in_test(&app, &p, "The suppliers list").await;
    let report = json!({ "schema": "feature-map/v1", "screens": [
        { "slug": "invoices", "reached": true, "notes": "" },
        { "slug": "suppliers", "reached": true, "title": "Suppliers", "url": "/suppliers",
          "menu": ["Purchases", "Suppliers"], "fields": ["Name"], "actions": ["New supplier"],
          "notes": " " }
    ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let suppliers = find(&after, "suppliers");
    assert_eq!(suppliers["url"], "/suppliers");
    assert_eq!(suppliers["menu"], json!(["Purchases", "Suppliers"]));
    assert!(suppliers["notes"].is_null(), "{suppliers}");
    let invoices = find(&after, "invoices");
    assert_eq!(invoices["notes"], "Pick the company first.");
    assert!(
        invoices["proposals"].as_array().unwrap().is_empty(),
        "{invoices}"
    );
}

/// A verify run's `feature-map/v2` report names the screens it used (some inside
/// others), the actions it took with where each leads, the data-changing ones included, and
/// the flow it walked; an action that no longer works is stale, and a flow with such a step
/// shows it.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn screens_nest_actions_lead_and_a_flow_is_walked(pool: PgPool) {
    let (app, p) = board(pool).await;
    let leased = in_test(&app, &p, "Issue a ticket invoice").await;
    assert!(
        leased.job.feature_map.is_none(),
        "an empty map is not carried"
    );
    let report = serde_json::to_vec(&ticket_invoice()).unwrap();
    verified(&app, &leased, &report).await;
    let after = map(&app, &p).await;
    assert_eq!(after["version"], 1, "one run, one version");
    assert_eq!(
        after["counts"],
        json!({ "seen": 4, "stale": 0, "proposals": 0, "flows": 1, "stale_flows": 0,
                "backlog": 0 })
    );
    // The Ticket form lives in the new invoice, which was added by the same run further up;
    // the saved invoice is one row of the list.
    let form = find(&after, "invoices-new-ticket");
    assert_eq!(
        (&form["kind"], &form["parent"], &form["step"]),
        (
            &json!("form"),
            &json!("invoices-new"),
            &json!("click the \"Ticket\" tile")
        )
    );
    let invoice = find(&after, "invoice");
    assert_eq!(invoice["kind"], "record");
    assert_eq!(invoice["parent"], "invoices");
    assert_eq!(invoice["url"], "/accounting/invoices/{id}");
    // An action says where it leads, in what state, whether it changes data and what a person
    // must know; one that leads to a screen the map does not have loses that lead.
    let new = find(&after, "invoices-new");
    assert_eq!(labels(new), ["Ticket", "Save as Draft", "Hotel"]);
    let save = action(new, "Save as Draft");
    assert_eq!(
        (
            &save["kind"],
            &save["to"],
            &save["state"],
            &save["changes_data"]
        ),
        (
            &json!("button"),
            &json!("invoice"),
            &json!("saved as a draft"),
            &json!(true)
        )
    );
    assert_eq!(save["seen"]["item"], "AC-1");
    let ticket = action(new, "Ticket");
    assert_eq!(ticket["kind"], "tile");
    assert_eq!(ticket["to"], "invoices-new-ticket");
    assert_eq!(
        ticket["condition"],
        "Customer is disabled until a Branch is chosen"
    );
    assert!(action(new, "Hotel")["to"].is_null());
    let seen = observed(&app).await;
    assert_eq!(
        (&seen["seen"], &seen["added"], &seen["flows"]),
        (&json!(4), &json!(4), &json!(1))
    );
    assert_eq!(
        seen["left_out"],
        json!([
            "invoices-new: action \"Hotel\" leads to invoices-new-hotel, which is not in the map",
            "invoice: action \"Allocations\" is stale and not mapped",
            "reports-aging: not reached and not mapped",
        ])
    );
    // The flow it walked, each step read against the map: what its action is and where it
    // leads.
    let walked = flow(&after, "issue-a-ticket-invoice");
    assert_eq!(walked["title"], "Issue a ticket invoice");
    assert_eq!(walked["status"], "seen");
    assert_eq!(walked["walked"]["item"], "AC-1");
    assert_eq!(walked["staff_fields"], json!([]));
    let steps = walked["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 6);
    assert_eq!(
        steps[0],
        json!({ "entry": "invoices", "entry_title": "Invoices", "action": "+ Travel Invoice",
                "note": null, "kind": "button", "to": "invoices-new", "state": null,
                "changes_data": false, "stale": null })
    );
    assert_eq!(steps[1]["note"], "Choose a Branch");
    assert!(steps[1]["action"].is_null() && steps[1]["kind"].is_null());
    assert_eq!(steps[4]["changes_data"], true);
    assert_eq!(steps[4]["to"], "invoice");

    // A session that says it reads flows carries them; one that does not gets the map as
    // the first version carried it: flat entries, actions as labels, no flow.
    let mut conn = app.state.db.acquire().await.unwrap();
    let item = thrum_server::db::item_by_key(&mut conn, "AC-1", false)
        .await
        .unwrap()
        .unwrap();
    let flat = thrum_server::feature_map::for_job(&mut conn, &item, StationKind::Verify, false)
        .await
        .unwrap()
        .unwrap();
    drop(conn);
    assert!(flat.flows.is_empty() && flat.flow_index.is_empty());
    assert!(flat.entries.iter().all(|e| e.parent.is_none()
        && e.step.is_none()
        && e.kind == thrum_protocol::ScreenKind::Page
        && e.actions.iter().all(thrum_protocol::MapAction::is_plain)));
    let leased = verify_as(&app, &p, json!({ "station": "verify", "flows": true })).await;
    let full = leased.job.feature_map.clone().unwrap();
    assert_eq!(full.flows.len(), 1);
    assert_eq!(full.flows[0].walked_by.as_deref(), Some("AC-1"));
    assert_eq!(full.flows[0].steps[2].action.as_deref(), Some("Ticket"));
    let form = full
        .entries
        .iter()
        .find(|e| e.slug == "invoices-new-ticket")
        .unwrap();
    assert_eq!(form.parent.as_deref(), Some("invoices-new"));
    assert_eq!(form.kind, thrum_protocol::ScreenKind::Form);
    let carried = full
        .entries
        .iter()
        .find(|e| e.slug == "invoices-new")
        .unwrap();
    assert_eq!(carried.actions[1].to.as_deref(), Some("invoice"));
    assert!(carried.actions[1].changes_data);

    // The next run finds Submit gone, and sees Save as Draft without taking it: the first is
    // stale with why, the second keeps where it leads. A screen it puts inside itself, or
    // inside one the map does not have, keeps its place.
    let report = json!({ "schema": "feature-map/v2", "screens": [
        { "slug": "invoice", "reached": true, "parent": "invoices-new-ticket-gone",
          "step": "open a row",
          "actions": [{ "label": "submit", "stale": "a submitted invoice has no Submit" }] },
        { "slug": "invoices", "reached": true, "parent": "invoice" },
        { "slug": "invoices-new", "reached": true,
          "actions": [{ "label": "Save as Draft", "changes_data": true }] },
    ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let submit = action(find(&after, "invoice"), "Submit");
    assert_eq!(submit["status"], "stale");
    assert_eq!(submit["status_reason"], "a submitted invoice has no Submit");
    assert_eq!(find(&after, "invoice")["parent"], "invoices");
    assert!(find(&after, "invoices")["parent"].is_null());
    let save = action(find(&after, "invoices-new"), "Save as Draft");
    assert_eq!(
        (&save["to"], &save["state"]),
        (&json!("invoice"), &json!("saved as a draft"))
    );
    assert_eq!(
        observed(&app).await["left_out"],
        json!([
            "invoice: parent left out: its parent invoices-new-ticket-gone is not in the map",
            "invoices: parent left out: invoice lives in invoices itself",
        ])
    );
    // The flow shows its stale step, and is stale with it.
    let walked = flow(&after, "issue-a-ticket-invoice");
    assert_eq!(walked["status"], "stale");
    assert_eq!(
        walked["steps"][5]["stale"],
        "\"Submit\" is stale: a submitted invoice has no Submit"
    );
    assert!(walked["steps"][4]["stale"].is_null());
    assert_eq!(after["counts"]["stale_flows"], 1);
    let (_, changes) = app
        .get(&format!("{MAP}/changes?entry=invoice"), &p.staff)
        .await;
    assert_eq!(changes[0]["kind"], "stale");
    assert_eq!(
        changes[0]["fields"],
        json!({ "action": "Submit", "reason": "a submitted invoice has no Submit" })
    );
    // A run that takes it again sees it: seen once more, and the flow holds.
    let leased = verify_again(&app, &p).await;
    let report = json!({ "schema": "feature-map/v2", "screens": [
        { "slug": "invoice", "reached": true,
          "actions": [{ "label": "Submit", "state": "submitted", "changes_data": true }] } ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    assert_eq!(action(find(&after, "invoice"), "Submit")["status"], "seen");
    assert_eq!(flow(&after, "issue-a-ticket-invoice")["status"], "seen");
}

/// What a verify of "Issue a ticket invoice" reports: the protocol's own example, with one
/// action that leads to a screen the map does not have.
fn ticket_invoice() -> Value {
    let mut report: Value = serde_json::from_str(include_str!(
        "../../../schemas/examples/feature-map.v2.json"
    ))
    .unwrap();
    report["screens"][1]["actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "label": "Hotel", "kind": "tile", "to": "invoices-new-hotel" }));
    report
}

/// Staff's fields stand for what the change added too. The entry's actions, its
/// parent and a flow's steps are theirs once they change them; a run that sees otherwise
/// leaves a proposal, accepted or dismissed. Staff add, edit and delete flows; deleting an
/// entry lets its children stand on their own and tells the flows that walked it.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_keep_actions_and_flows_and_runs_propose(pool: PgPool) {
    let (app, p) = board(pool).await;
    let leased = in_test(&app, &p, "Issue a ticket invoice").await;
    verified(
        &app,
        &leased,
        &serde_json::to_vec(&ticket_invoice()).unwrap(),
    )
    .await;

    // Every problem of an entry's edit: what the format checks, then what only the map knows.
    let (status, refused) = entry(
        &app,
        &p,
        "invoices-new-ticket",
        json!({ "parent": "invoice-gone", "kind": "form",
                "actions": [{ "label": "Add", "to": "nowhere" }, { "label": "add" }] }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "action \"add\" is named twice",
            "parent: its parent invoice-gone is not in the map",
            "action \"Add\" leads to nowhere, which is not in the map",
        ])
    );
    let (status, refused) = entry(&app, &p, "invoices", json!({ "parent": "invoice" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!(["parent: invoice lives in invoices itself"])
    );
    let (status, refused) = entry(&app, &p, "invoices", json!({ "kind": "window" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");

    // Staff correct the form's actions: the list is theirs, and what a run saw of each
    // action stays an observation beside it.
    let (status, saved) = entry(
        &app,
        &p,
        "invoices-new-ticket",
        json!({ "actions": [
            { "label": "Add", "to": "invoices-new", "state": "an item line is added",
              "condition": "Ticket number is 13 digits" },
            "Cancel"
        ] }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["staff_fields"], json!(["actions"]));
    assert_eq!(labels(&saved), ["Add", "Cancel"]);
    assert_eq!(
        action(&saved, "Add")["condition"],
        "Ticket number is 13 digits"
    );
    assert_eq!(action(&saved, "Add")["seen"]["item"], "AC-1");
    assert!(action(&saved, "Cancel")["seen"].is_null());
    // A run that sees one more action proposes the list; staff's stands.
    let leased = verify_again(&app, &p).await;
    let report = json!({ "schema": "feature-map/v2", "screens": [
        { "slug": "invoices-new-ticket", "reached": true, "parent": "invoice",
          "step": "click Edit on a ticket line",
          "actions": [{ "label": "Add another", "kind": "link" }] } ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let form = find(&after, "invoices-new-ticket");
    assert_eq!(labels(form), ["Add", "Cancel"]);
    assert_eq!(form["proposals"][0]["field"], "actions");
    assert_eq!(
        form["proposals"][0]["value"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["label"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["Add", "Cancel", "Add another"]
    );
    // The parent was the runs': it follows the run. Staff set it back, and it is theirs.
    assert_eq!(form["parent"], "invoice");
    let (status, saved) = entry(
        &app,
        &p,
        "invoices-new-ticket",
        json!({ "parent": "invoices-new", "step": "click the \"Ticket\" tile" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["staff_fields"], json!(["parent", "step", "actions"]));
    let (status, accepted) = app
        .post(
            &format!("{MAP}/entries/invoices-new-ticket/proposals/actions/accept"),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(labels(&accepted), ["Add", "Cancel", "Add another"]);
    assert_eq!(accepted["staff_fields"], json!(["parent", "step"]));
    // Clearing the parent clears the step that said how to get there from it.
    let (status, saved) = entry(&app, &p, "invoices-new-ticket", json!({ "parent": "" })).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert!(
        saved["parent"].is_null() && saved["step"].is_null(),
        "{saved}"
    );

    // Flows. Every problem of a flow's edit at once.
    let flows = |slug: &str| format!("{MAP}/flows/{slug}");
    let (status, refused) = app
        .put(
            &flows("Refund"),
            &p.staff,
            json!({ "steps": [{ "entry": "invoice-gone", "action": "Refund" },
                              { "entry": "invoice" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "slug \"Refund\" is not lower-case letters, digits and -, starting with a letter or digit, at most 64",
            "a new flow needs a title",
            "step 2 names no action and says nothing in note",
            "step 1: invoice-gone is not an entry of the map",
        ])
    );
    for token in [&p.reporter, &p.tester] {
        let (status, _) = app
            .put(&flows("refund"), token, json!({ "title": "x" }))
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // Staff name a flow of their own; a step may use an action the map does not have yet,
    // and then reads as stale.
    let (status, made) = app
        .put(
            &flows("refund-a-ticket"),
            &p.staff,
            json!({ "title": "Refund a ticket", "summary": "A refund note for one ticket.",
                    "steps": [{ "entry": "invoices", "action": "Open an invoice" },
                              { "entry": "invoice", "action": "Refund",
                                "note": "Only on a submitted invoice" }] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["staff_fields"], json!(["title", "summary", "steps"]));
    assert_eq!(made["status"], "stale");
    assert_eq!(
        made["steps"][1]["stale"],
        "Invoice has no action \"Refund\" in the map"
    );
    assert!(made["walked"].is_null());
    // Staff rename the flow the run walked: the title is theirs. The next run walks it one
    // step shorter under its old name: the steps were the runs' and follow it, the title
    // waits as a proposal.
    let (status, renamed) = app
        .put(
            &flows("issue-a-ticket-invoice"),
            &p.staff,
            json!({ "title": "Issue a ticket" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{renamed}");
    assert_eq!(renamed["staff_fields"], json!(["title"]));
    let leased = verify_again(&app, &p).await;
    let report = json!({ "schema": "feature-map/v2",
        "screens": [{ "slug": "invoices", "reached": true }],
        "flows": [
            { "slug": "issue-a-ticket-invoice", "title": "Issue a ticket invoice",
              "steps": [{ "entry": "invoices", "action": "+ Travel Invoice" },
                        { "entry": "invoices-new", "action": "Save as Draft" }] },
            { "slug": "nameless", "steps": [{ "entry": "invoices", "note": "look" }] }
        ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let walked = flow(&after, "issue-a-ticket-invoice");
    assert_eq!(walked["title"], "Issue a ticket");
    assert_eq!(walked["steps"].as_array().unwrap().len(), 2);
    assert_eq!(walked["proposals"][0]["field"], "title");
    assert_eq!(walked["proposals"][0]["value"], "Issue a ticket invoice");
    assert_eq!(walked["proposals"][0]["item"], "AC-1");
    let seen = observed(&app).await;
    assert_eq!(seen["flows"], 1);
    assert_eq!(
        seen["left_out"],
        json!(["flow nameless: a new flow without a title"])
    );
    let (status, dismissed) = app
        .post(
            &format!(
                "{}/proposals/title/dismiss",
                flows("issue-a-ticket-invoice")
            ),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{dismissed}");
    assert_eq!(dismissed["title"], "Issue a ticket");
    assert_eq!(dismissed["proposals"], json!([]));
    let (status, _) = app
        .post(
            &format!("{}/proposals/steps/accept", flows("issue-a-ticket-invoice")),
            &p.staff,
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A flow's changes are in the map's log, under its own name.
    let (status, changes) = app
        .get(
            &format!("{MAP}/changes?flow=issue-a-ticket-invoice"),
            &p.staff,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{changes}");
    let kinds: Vec<&str> = changes
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["dismissed", "proposed", "updated", "edited", "created"]
    );
    assert_eq!(changes[0]["flow"], "issue-a-ticket-invoice");
    assert!(changes[0]["entry"].is_null());
    assert_eq!(changes[4]["item"], "AC-1");

    // Deleting the list: the saved invoice that lived in it stands on its own, and the flows
    // that walked the list say so.
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("{MAP}/entries/invoices"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let after = map(&app, &p).await;
    let invoice = find(&after, "invoice");
    assert!(
        invoice["parent"].is_null() && invoice["step"].is_null(),
        "{invoice}"
    );
    let (_, changes) = app
        .get(&format!("{MAP}/changes?entry=invoice"), &p.staff)
        .await;
    assert_eq!(changes[0]["kind"], "updated");
    assert_eq!(
        changes[0]["fields"],
        json!({ "parent": null, "step": null })
    );
    assert_eq!(
        flow(&after, "refund-a-ticket")["steps"][0]["stale"],
        "invoices is not in the map"
    );
    // Deleting the saved invoice: the action that led there leads nowhere.
    assert_eq!(
        action(find(&after, "invoices-new"), "Save as Draft")["to"],
        "invoice"
    );
    let (status, _) = app
        .call(
            Method::DELETE,
            &format!("{MAP}/entries/invoice"),
            &p.staff,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let after = map(&app, &p).await;
    assert!(
        action(find(&after, "invoices-new"), "Save as Draft")["to"].is_null(),
        "{after}"
    );
    let (status, _) = app
        .call(Method::DELETE, &flows("refund-a-ticket"), &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, _) = app
        .call(Method::DELETE, &flows("refund-a-ticket"), &p.staff, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(map(&app, &p).await["flows"].as_array().unwrap().len(), 1);
}

/// One field that does not hold costs a run that field, never the screen. The second
/// live survey lost its Help screen to one shortcut longer than the format takes; before it,
/// 33 screens were lost to empty notes. A screen is refused only when what identifies it does
/// not hold, in a file of either version.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_field_that_does_not_hold_costs_the_field_and_never_the_screen(pool: PgPool) {
    let (app, p) = board(pool).await;
    let leased = in_test(&app, &p, "The help page").await;
    let long_keys = "Ctrl+Shift+Alt+".repeat(4);
    let report = json!({ "schema": "feature-map/v1", "screens": [
        { "slug": "help", "reached": true, "title": "Help", "url": "/help",
          "actions": ["Print", ""],
          "shortcuts": [{ "keys": "?", "does": "open this page" },
                        { "keys": long_keys, "does": "open the palette" }] },
        { "slug": "invoices", "reached": true, "title": "Invoices", "url": "invoices",
          "summary": "s".repeat(1_001), "menu": "Accounting > Invoices", "colour": "red",
          "fields": ["Number"] },
        { "slug": "Bad Slug", "reached": true, "title": "Nothing" },
        { "slug": "aging", "reached": false },
    ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    assert_eq!(after["counts"]["seen"], 2, "{after}");
    let help = find(&after, "help");
    assert_eq!(help["url"], "/help");
    assert_eq!(labels(help), ["Print"]);
    assert_eq!(
        help["shortcuts"],
        json!([{ "keys": "?", "does": "open this page" }])
    );
    let invoices = find(&after, "invoices");
    assert_eq!(invoices["fields"], json!(["Number"]));
    assert!(invoices["url"].is_null() && invoices["summary"].is_null());
    assert_eq!(invoices["menu"], json!([]));
    assert_eq!(
        observed(&app).await["left_out"],
        json!([
            "help: 1 of its actions left out: one has no label",
            "help: 1 of its shortcuts left out: one's keys are longer than 40 characters",
            "invoices: url left out: it is not a path from the app's base address: it starts with one /, and holds no space",
            "invoices: menu left out: it is not a list of labels of 1 to 60 characters",
            "invoices: summary left out: it is longer than 1000 characters",
            "invoices: colour left out: the format has no such field",
            "screens[2]: slug \"Bad Slug\" is not lower-case letters, digits and -, starting with a letter or digit, at most 64",
            "screens[3] (aging): a screen not reached says why in reason",
        ])
    );
    let refused: i64 =
        sqlx::query_scalar("SELECT count(*) FROM org_events WHERE kind = 'feature_map_refused'")
            .fetch_one(&app.state.db)
            .await
            .unwrap();
    assert_eq!(refused, 0);

    // The same in a v2 file: an action keeps what holds of it.
    let leased = verify_again(&app, &p).await;
    let report = json!({ "schema": "feature-map/v2", "screens": [
        { "slug": "help", "reached": true, "kind": "window", "step": "press ?",
          "actions": [{ "label": "Print", "kind": "knob", "to": "The Printer",
                        "changes_data": "no", "state": "the print dialog is open" }] } ] });
    verified(&app, &leased, report.to_string().as_bytes()).await;
    let after = map(&app, &p).await;
    let print = action(find(&after, "help"), "Print");
    assert_eq!(print["state"], "the print dialog is open");
    assert_eq!(print["kind"], "button");
    assert_eq!(find(&after, "help")["kind"], "page");
    assert_eq!(
        observed(&app).await["left_out"],
        json!([
            "help: kind left out: it is not one of page, record, tab, dialog, form",
            "help: step left out: it says how the screen is reached from its parent, and it has none",
            "help: action \"Print\": kind left out: it is not one of menu, button, tab, tile, row, link, shortcut",
            "help: action \"Print\": to left out: it is not a slug",
            "help: action \"Print\": changes_data left out: it is not true or false",
        ])
    );
}
