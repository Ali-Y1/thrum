//! Lost leases, the monthly cap, GitHub dispatch and product handoffs.

mod common;

use chrono::Utc;
use common::{
    TRIAGE_PASS, accepted, artifact, file, kinds, lease, org, org_with, signed, spawn, spawn_with,
    submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::Verdict;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_lost_lease_is_requeued_then_expires(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;

    for attempt in 1..=3 {
        let leased = lease(&app, &p.runner)
            .await
            .unwrap_or_else(|| panic!("attempt {attempt}"));
        // A heartbeat keeps it; silence loses it.
        let (status, _) = app
            .post(
                &format!("/runner/jobs/{}/heartbeat", leased.job.id),
                &leased.token,
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        app.sql("UPDATE jobs SET lease_expires_at = now() - interval '1 second' WHERE status = 'leased'").await;
        thrum_server::tick(&app.state).await.unwrap();
        let (status, _) = app
            .post(
                &format!("/runner/jobs/{}/heartbeat", leased.job.id),
                &leased.token,
                json!({}),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "the old token died");
    }
    assert!(
        lease(&app, &p.runner).await.is_none(),
        "expired after three attempts"
    );
    let item = app.item("SB-1", &p.staff).await;
    assert_eq!(
        kinds(&item),
        [
            "filed",
            "job_queued",
            "job_requeued",
            "job_requeued",
            "job_expired"
        ]
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_expired_check_holds_the_item_in_review(pool: PgPool) {
    let app = spawn_with(pool, |c| c.max_attempts = 1).await;
    let p = org(&app).await;
    accepted(&app, &p).await;
    app.post("/items/SB-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    let body = json!({ "action": "opened", "pull_request": {
        "html_url": "https://github.com/example/app/pull/1", "title": "SB-1", "draft": false,
        "merged": false, "head": { "ref": "fix/SB-1" } } });
    let (bytes, sig) = signed(&p.webhook_secret, &body);
    app.post_raw(
        "/forge/github/SB",
        &[
            ("x-github-event", "pull_request".into()),
            ("x-hub-signature-256", sig),
        ],
        bytes,
    )
    .await;
    assert_eq!(app.item("SB-1", &p.staff).await["state"], "review");
    lease(&app, &p.builder).await.expect("check");
    app.sql(
        "UPDATE jobs SET lease_expires_at = now() - interval '1 second' WHERE status = 'leased'",
    )
    .await;
    thrum_server::tick(&app.state).await.unwrap();
    let item = app.item("SB-1", &p.staff).await;
    assert_eq!(
        item["waiting"],
        json!({ "kind": "held", "station": "check", "verdict": "error", "on": "staff" })
    );
    assert_eq!(item["needs_you"], true);
    // Staff skip it with a reason; the review runs.
    let (status, item) = app
        .post(
            "/items/SB-1/skip",
            &p.staff,
            json!({ "station": "check", "reason": "CI is down; checked by hand" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["jobs"][0]["station"], "review");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_monthly_cap_stops_new_jobs(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org_with(
        &app,
        json!({ "key": "SB", "name": "Capped", "monthly_cap_usd_micros": 1_000 }),
    )
    .await;
    file(&app, &p, &p.reporter, "One").await;
    let job = lease(&app, &p.runner).await.unwrap();
    // This run costs the whole cap.
    let (status, _) = submit(&app, &job, &artifact(&job.job, Verdict::Pass, TRIAGE_PASS)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = app.get("/orgs/SB", &p.staff).await;
    assert_eq!(detail["spent_this_month_usd_micros"], 1_000);

    let item = file(&app, &p, &p.reporter, "Two").await;
    assert_eq!(kinds(&item), ["filed", "cap_reached"]);
    assert_eq!(item["timeline"][1]["data"]["cap_usd_micros"], 1_000);
    assert!(lease(&app, &p.runner).await.is_none());
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn overruns_are_flagged_and_kept(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;
    let job = lease(&app, &p.runner).await.unwrap();
    let mut a = artifact(&job.job, Verdict::Pass, TRIAGE_PASS);
    a.cost.tokens_in = job.job.budget.tokens + 1;
    let (status, body) = submit(&app, &job, &a).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let flag = body["flags"][0].as_str().unwrap();
    assert!(flag.starts_with("the run used"), "{flag}");
    let item = app.item("SB-1", &p.staff).await;
    assert_eq!(item["timeline"][2]["data"]["flags"][0], flag);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn github_jobs_are_dispatched(pool: PgPool) {
    let github = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(
            "/repos/example/app/actions/workflows/thrum-station.yml/dispatches",
        ))
        .and(header("authorization", "Bearer gh-test-token"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&github)
        .await;
    let uri = github.uri();
    let app = spawn_with(pool, move |c| {
        c.github_api = uri;
        c.vars
            .insert("THRUM_TEST_GH_TOKEN".to_owned(), "gh-test-token".to_owned());
    })
    .await;
    let p = org(&app).await;
    // A dispatch filed before the rename names CAIRN_TEST_GH_TOKEN; the host has renamed it
    // THRUM_TEST_GH_TOKEN, which the board reads in its place.
    let (status, _) = app
        .put(
            "/orgs/SB/dispatch",
            &p.staff,
            json!({ "repo": "example/app", "workflow": "thrum-station.yml", "ref": "main", "token_env": "CAIRN_TEST_GH_TOKEN" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // Triage runs on GitHub in this org.
    let mut workflow = serde_json::to_value(thrum_lifecycle::Workflow::standard()).unwrap();
    workflow["stations"]["plan"][0]["runner_labels"] = json!(["github"]);
    let (status, body) = app.put("/orgs/SB/workflow", &p.staff, workflow).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    file(&app, &p, &p.reporter, "One").await;
    assert!(
        lease(&app, &p.runner).await.is_none(),
        "not for a device without the label"
    );

    thrum_server::tick(&app.state).await.unwrap();
    thrum_server::tick(&app.state).await.unwrap();
    github.verify().await;
    let requests = github.received_requests().await.unwrap();
    let sent: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(sent["ref"], "main");
    let job_id = sent["inputs"]["job_id"].as_str().unwrap().to_owned();

    // The workflow's runner (kind github) leases exactly that job.
    let (_, created) = app
        .post(
            "/orgs/SB/runners",
            &p.staff,
            json!({ "name": "actions", "kind": "github", "labels": [] }),
        )
        .await;
    assert_eq!(created["runner"]["labels"], json!(["github"]));
    let token = created["token"].as_str().unwrap();
    let (status, leased) = app
        .post("/runner/lease", token, json!({ "job_id": job_id }))
        .await;
    assert_eq!(status, StatusCode::OK, "{leased}");
    assert_eq!(leased["job"]["id"], job_id);
}

fn report(report_id: &str, email: &str, space: &str) -> Value {
    json!({
        "report_id": report_id,
        "issued_at": Utc::now(),
        "reporter": { "external_id": "u-1", "email": email, "name": "Ana" },
        "space": { "external_id": space, "name": format!("Space {space}") },
        "item": { "title": "Totals are off", "body": "On the statement.", "kind": "bug",
                  "context": { "app_version": "1.4.0" } },
    })
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn a_product_hands_over_a_report(pool: PgPool) {
    let app = spawn_with(pool, |c| {
        c.public_url = Some("https://thrum.example".to_owned())
    })
    .await;
    let p = org(&app).await;
    let send = |body: Value, secret: String| {
        let (bytes, sig) = signed(&secret, &body);
        let app = &app;
        async move {
            app.post_raw("/handoff/SB/reports", &[("x-thrum-signature", sig)], bytes)
                .await
        }
    };

    let (status, _) = send(
        report("r-1", "new@client.example", "c-9"),
        "wrong".to_owned(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut stale = report("r-0", "new@client.example", "c-9");
    stale["issued_at"] = json!(Utc::now() - chrono::Duration::minutes(10));
    let (status, _) = send(stale, p.handoff_secret.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, first) = send(
        report("r-1", "New@Client.example", "c-9"),
        p.handoff_secret.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["key"], "SB-1");
    let code = first["login_code"].as_str().unwrap();
    assert_eq!(
        first["url"],
        format!("https://thrum.example/#/exchange?code={code}&item=SB-1")
    );
    let (status, again) = send(
        report("r-1", "new@client.example", "c-9"),
        p.handoff_secret.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["key"], "SB-1", "the same report is the same item");

    // The code signs the reporter in, once.
    let (status, signed_in) = app
        .post("/auth/exchange", "", json!({ "code": code }))
        .await;
    assert_eq!(status, StatusCode::OK, "{signed_in}");
    let token = signed_in["token"].as_str().unwrap();
    let (status, _) = app
        .post("/auth/exchange", "", json!({ "code": code }))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let item = app.item("SB-1", token).await;
    assert_eq!(item["space"]["name"], "Space c-9");
    assert_eq!(item["context"]["app_version"], "1.4.0");
    assert_eq!(item["reporter"]["name"], "Ana");
    let (_, me) = app.get("/me", token).await;
    assert_eq!(me["memberships"][0]["role"], "reporter");
    // Without a password, the reporter cannot sign in the ordinary way.
    let (status, _) = app
        .post(
            "/auth/login",
            "",
            json!({ "email": "new@client.example", "password": "" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // An existing member from another space is refused.
    let (status, body) = send(
        report("r-2", "ana@acme.example", "c-9"),
        p.handoff_secret.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // A product that still sends the deprecated `client` key files into the same space,
    // for one release; naming it twice is refused.
    let mut old = report("r-3", "old@client.example", "c-9");
    let space = old.as_object_mut().unwrap().remove("space").unwrap();
    old["client"] = space.clone();
    let (status, third) = send(old.clone(), p.handoff_secret.clone()).await;
    assert_eq!(status, StatusCode::OK, "{third}");
    let item = app.item(third["key"].as_str().unwrap(), &p.staff).await;
    assert_eq!(item["space"]["name"], "Space c-9");
    old["report_id"] = json!("r-4");
    old["space"] = space;
    let (status, both) = send(old, p.handoff_secret.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{both}");

    // A product made before the rename signs with the deprecated header, read for one
    // release.
    let (bytes, sig) = signed(
        &p.handoff_secret,
        &report("r-5", "older@client.example", "c-9"),
    );
    let (status, fifth) = app
        .post_raw("/handoff/SB/reports", &[("x-cairn-signature", sig)], bytes)
        .await;
    assert_eq!(status, StatusCode::OK, "{fifth}");
}
