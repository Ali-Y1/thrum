//! Stations as files, lessons learnt from feedback, and related items.

mod common;

use common::{
    PLAN_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, kinds, lease, org, spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{Job, StationKind, Verdict};

/// The payload of the newest job of `station` on `key`.
async fn job_of(app: &TestApp, key: &str, station: &str) -> Job {
    let payload: Value = sqlx::query_scalar(
        "SELECT j.payload FROM jobs j JOIN items i ON i.id = j.item_id \
         WHERE i.key = $1 AND j.station = $2 ORDER BY j.created_at DESC LIMIT 1",
    )
    .bind(key)
    .bind(station)
    .fetch_one(&app.state.db)
    .await
    .unwrap();
    serde_json::from_value(payload).unwrap()
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_org_edits_its_station_definitions(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, _) = app.get("/orgs/SB/stations", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, list) = app.get("/orgs/SB/stations", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list.as_array().unwrap().len(), 9);
    assert_eq!(list[1]["station"], "plan");
    assert_eq!(list[1]["column"], "plan");
    assert_eq!(list[1]["definition"]["version"], "1");
    assert_eq!(list[1]["definition"]["custom"], false);

    let (status, _) = app
        .put("/orgs/SB/stations/plan", &p.staff, json!({ "body": "  " }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = app
        .put("/orgs/SB/stations/banana", &p.staff, json!({ "body": "x" }))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, plan) = app
        .put(
            "/orgs/SB/stations/plan",
            &p.staff,
            json!({ "body": "You plan acme work. Money comes first." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["definition"]["version"], "custom-1");
    assert!(plan["builtin"].as_str().unwrap().contains("plan station"));

    // The next plan runs with the org's definition, and records its version.
    file(&app, &p, &p.reporter, "Totals outside the box").await;
    answer(
        &app,
        &p.runner,
        StationKind::Triage,
        Verdict::Pass,
        TRIAGE_PASS,
    )
    .await;
    let job = lease(&app, &p.runner).await.expect("the plan");
    assert_eq!(job.job.station.version, "custom-1");
    assert!(
        job.job
            .station
            .instructions
            .starts_with("You plan acme work. Money comes first.")
    );
    assert!(job.job.station.instructions.contains("## Approach"));

    // Back to the built-in one; both versions are kept.
    let (_, plan) = app
        .put("/orgs/SB/stations/plan", &p.staff, json!({ "body": null }))
        .await;
    assert_eq!(plan["definition"]["version"], "1");
    assert_eq!(plan["versions"].as_array().unwrap().len(), 2);
    assert_eq!(plan["versions"][0]["body"], Value::Null);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn feedback_teaches_a_station_a_lesson_staff_approve(pool: PgPool) {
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
    let first = answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    assert!(
        !first.job.station.instructions.contains("`## Lesson`"),
        "no feedback, no ask"
    );

    // Staff send it back; the run is asked for a lesson and gives one.
    app.post(
        "/items/SB-1/rerun",
        &p.staff,
        json!({ "station": "plan", "feedback": "Leave the export alone." }),
    )
    .await;
    let again = lease(&app, &p.runner).await.expect("the plan again");
    assert!(again.job.station.instructions.contains("`## Lesson`"));
    let body = format!("{PLAN_PASS}\n## Lesson\nNever touch the export when fixing a report.\n");
    let (status, _) = submit(&app, &again, &artifact(&again.job, Verdict::Pass, &body)).await;
    assert_eq!(status, StatusCode::OK);
    let item = app.item("SB-1", &p.staff).await;
    assert!(kinds(&item).contains(&"lesson_proposed".to_owned()));

    let (status, _) = app.get("/orgs/SB/lessons", &p.reporter).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, proposed) = app.get("/orgs/SB/lessons?status=proposed", &p.staff).await;
    let lesson = &proposed[0];
    assert_eq!(lesson["station"], "plan");
    assert_eq!(
        lesson["text"],
        "Never touch the export when fixing a report."
    );
    assert_eq!(lesson["feedback"], "Leave the export alone.");
    assert_eq!(lesson["item_key"], "SB-1");
    let id = lesson["id"].as_str().unwrap().to_owned();
    let (_, plan) = app.get("/orgs/SB/stations/plan", &p.staff).await;
    assert_eq!(plan["proposed_lessons"], 1);
    assert_eq!(plan["sent_back_30d"], 1);

    // A proposed lesson reaches nobody; an accepted one reaches every run after.
    app.post("/items/SB-1/rerun", &p.staff, json!({ "station": "plan" }))
        .await;
    let unread = job_of(&app, "SB-1", "plan").await;
    assert!(
        !unread
            .station
            .instructions
            .contains("Lessons from this org")
    );
    let (status, accepted) = app
        .call(
            reqwest::Method::PATCH,
            &format!("/orgs/SB/lessons/{id}"),
            &p.staff,
            Some(json!({ "status": "active",
                         "text": "Never change the export when fixing a report." })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["decided_by"], "sam@board.example");
    app.post("/items/SB-1/rerun", &p.staff, json!({ "station": "plan" }))
        .await;
    let taught = job_of(&app, "SB-1", "plan").await;
    assert!(
        taught
            .station
            .instructions
            .contains("- Never change the export when fixing a report.")
    );
    let carried: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT lesson_ids FROM jobs WHERE id = $1")
        .bind(taught.id)
        .fetch_one(&app.state.db)
        .await
        .unwrap();
    assert_eq!(carried, [id.parse::<uuid::Uuid>().unwrap()]);

    // Retired, it is gone from the next run; a decision has to make sense.
    let decide = |status: &'static str| {
        let path = format!("/orgs/SB/lessons/{id}");
        let token = p.staff.clone();
        let app = &app;
        async move {
            app.call(
                reqwest::Method::PATCH,
                &path,
                &token,
                Some(json!({ "status": status })),
            )
            .await
            .0
        }
    };
    assert_eq!(decide("retired").await, StatusCode::OK);
    assert_eq!(decide("rejected").await, StatusCode::UNPROCESSABLE_ENTITY);
    app.post("/items/SB-1/rerun", &p.staff, json!({ "station": "plan" }))
        .await;
    let forgot = job_of(&app, "SB-1", "plan").await;
    assert!(
        !forgot
            .station
            .instructions
            .contains("Lessons from this org")
    );

    // Staff write one by hand: it is active at once; a full station takes no more.
    let (status, written) = app
        .post(
            "/orgs/SB/lessons",
            &p.staff,
            json!({ "station": "spec", "text": "Name the ADR number only after checking open PRs." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{written}");
    assert_eq!(written["status"], "active");
    app.sql(
        "INSERT INTO station_lessons (id, org_id, station, text, status) \
         SELECT gen_random_uuid(), org_id, 'spec', 'filler ' || n, 'active' \
         FROM station_lessons, generate_series(1, 29) AS n WHERE station = 'spec'",
    )
    .await;
    let (status, _) = app
        .post(
            "/orgs/SB/lessons",
            &p.staff,
            json!({ "station": "spec", "text": "One too many." }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn related_items_come_from_the_same_space(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let file_as = |token: &str, title: &'static str, body: &'static str| {
        let token = token.to_owned();
        let app = &app;
        async move {
            let (status, item) = app
                .post(
                    "/orgs/SB/items",
                    &token,
                    json!({ "title": title, "body": body, "kind": "bug" }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{item}");
            item["key"].as_str().unwrap().to_owned()
        }
    };
    let first = file_as(
        &p.reporter,
        "Profit shown in EUR on XOF invoices",
        "The invoice profit column ignores the XOF currency.",
    )
    .await;
    file_as(
        &p.other_reporter,
        "XOF profit wrong",
        "Invoice profit in XOF is wrong for us too.",
    )
    .await;
    file_as(&p.reporter, "Login page is slow", "It takes ten seconds.").await;
    let fourth = file_as(
        &p.reporter,
        "Invoice profit currency",
        "Profit should follow the invoice currency, XOF here.",
    )
    .await;

    let triage = job_of(&app, &fourth, "triage").await;
    let keys: Vec<String> = triage.related.iter().map(|r| r.key.to_string()).collect();
    assert_eq!(
        keys,
        [first.as_str()],
        "Acme's own, not Globex's, not the unrelated one"
    );
    assert_eq!(triage.related[0].state, thrum_lifecycle::State::Plan);
    // The first had nothing like it when it was filed.
    let lone = job_of(&app, &first, "triage").await;
    assert!(lone.related.is_empty(), "nothing like it existed yet");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_stations_frontmatter_must_fit_it_and_never_reaches_the_agent(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    // The built-in one's frontmatter stays the board's.
    file(&app, &p, &p.reporter, "Totals overflow").await;
    let triage = job_of(&app, "SB-1", "triage").await;
    assert!(!triage.station.instructions.contains("allowed-tools:"));
    assert!(
        triage
            .station
            .instructions
            .starts_with("You are the **triage station**")
    );

    let skill = |tools: &str, body: &str| {
        format!(
            "---\nname: plan\ndescription: Plans.\nversion: 2\nallowed-tools: [{tools}]\n\
             inputs: [item, related]\noutput: [Approach, Files, Risks, Size]\ndecisions: true\n---\n{body}"
        )
    };
    let (status, refused) = app
        .put(
            "/orgs/SB/stations/plan",
            &p.staff,
            json!({ "body": skill("Read, Bash", "You plan.") }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!(["allowed-tools names Bash, which the plan station is not granted"])
    );
    let (status, saved) = app
        .put(
            "/orgs/SB/stations/plan",
            &p.staff,
            json!({ "body": skill("Read, mcp__thrum__search_items", "You plan carefully.") }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    // A version without frontmatter, as before definitions had one, stands.
    let (status, _) = app
        .put(
            "/orgs/SB/stations/spec",
            &p.staff,
            json!({ "body": "You write specs." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}
