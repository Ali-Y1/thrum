//! A running board per test: its own database (sqlx::test), its own port, its own files.

#![allow(dead_code)]

use std::collections::BTreeMap;

use chrono::Utc;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{
    Artifact, ArtifactSchema, Cost, Inputs, Job, ModelRef, RunnerKind, RunnerRef, StationRef,
    Verdict,
};
use thrum_server::{AppState, Config, router};
use uuid::Uuid;

pub struct TestApp {
    pub url: String,
    pub http: reqwest::Client,
    pub state: AppState,
    pub admin: String,
}

pub async fn spawn(pool: PgPool) -> TestApp {
    spawn_with(pool, |_| {}).await
}

pub async fn spawn_with(pool: PgPool, tune: impl FnOnce(&mut Config)) -> TestApp {
    // The server logs the cause of a 500 and answers only "something went wrong": keep the log.
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .try_init();
    let files = std::env::temp_dir().join(format!("thrum-test-{}", Uuid::new_v4()));
    let mut config = Config::for_tests(files);
    tune(&mut config);
    let state = AppState::new(pool, config);
    thrum_server::notices::listen(&state).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = router(state.clone());
    // A test pool hands the connections it took back to the binary's shared twenty only when
    // its last clone drops: end the server with the pool, or sqlx::test's cleanup waits for
    // them (30 s) while other tests' boards still hold theirs.
    let closed = state.db.close_event();
    tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(closed)
            .await
            .unwrap()
    });
    let mut conn = state.db.acquire().await.unwrap();
    thrum_server::http::create_user(
        &mut conn,
        "admin@example.com",
        "Admin",
        Some("admin-password"),
        true,
    )
    .await
    .unwrap();
    // The test pools of every test in this binary share twenty connections: give this one
    // back before the login below needs its own.
    drop(conn);
    let http = reqwest::Client::new();
    let mut app = TestApp {
        url,
        http,
        state,
        admin: String::new(),
    };
    app.admin = app.login("admin@example.com", "admin-password").await;
    app
}

impl TestApp {
    pub async fn call(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .request(method, format!("{}/api/v1{path}", self.url));
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        let value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text).unwrap_or(Value::String(text))
        };
        (status, value)
    }

    pub async fn get(&self, path: &str, token: &str) -> (StatusCode, Value) {
        self.call(Method::GET, path, token, None).await
    }

    pub async fn post(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::POST, path, token, Some(body)).await
    }

    pub async fn put(&self, path: &str, token: &str, body: Value) -> (StatusCode, Value) {
        self.call(Method::PUT, path, token, Some(body)).await
    }

    /// POST raw bytes with extra headers (webhooks, handoffs, uploads).
    pub async fn post_raw(
        &self,
        path: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> (StatusCode, Value) {
        let mut req = self
            .http
            .post(format!("{}/api/v1{path}", self.url))
            .body(body);
        for (name, value) in headers {
            req = req.header(*name, value);
        }
        let res = req.send().await.unwrap();
        let status = res.status();
        let text = res.text().await.unwrap();
        (
            status,
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
        )
    }

    pub async fn login(&self, email: &str, password: &str) -> String {
        let (status, body) = self
            .post(
                "/auth/login",
                "",
                json!({ "email": email, "password": password }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["token"].as_str().unwrap().to_owned()
    }

    pub async fn item(&self, key: &str, token: &str) -> Value {
        let (status, body) = self.get(&format!("/items/{key}"), token).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    pub async fn sql(&self, query: &str) {
        sqlx::query(query).execute(&self.state.db).await.unwrap();
    }
}

/// Org AC with two spaces, a reporter and a tester at Acme, a reporter
/// at Globex, a staff member, and two runners: one with any label (`device`) and one that
/// builds (`build`).
pub struct Org {
    pub key: String,
    pub webhook_secret: String,
    pub handoff_secret: String,
    pub acme: String,
    pub globex: String,
    pub reporter: String,
    pub tester: String,
    pub other_reporter: String,
    pub staff: String,
    pub runner: String,
    pub builder: String,
}

pub async fn org(app: &TestApp) -> Org {
    org_with(app, json!({ "key": "AC", "name": "Sample books" })).await
}

pub async fn org_with(app: &TestApp, body: Value) -> Org {
    let (status, created) = app.post("/orgs", &app.admin, body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let key = created["org"]["key"].as_str().unwrap().to_owned();
    let space = |name: &'static str| {
        let key = key.clone();
        async move {
            let (status, space) = app
                .post(
                    &format!("/orgs/{key}/spaces"),
                    &app.admin,
                    json!({ "name": name }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{space}");
            space["id"].as_str().unwrap().to_owned()
        }
    };
    let acme = space("Acme").await;
    let globex = space("Globex").await;
    let member = |email: &'static str, role: &'static str, space: Option<String>| {
        let key = key.clone();
        async move {
            let (status, m) = app
                .post(
                    &format!("/orgs/{key}/members"),
                    &app.admin,
                    json!({ "email": email, "name": email, "password": "long-enough-password-123",
                            "role": role, "space_id": space }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{m}");
            app.login(email, "long-enough-password-123").await
        }
    };
    let reporter = member("ana@acme.example", "reporter", Some(acme.clone())).await;
    let tester = member("tom@acme.example", "tester", Some(acme.clone())).await;
    let other_reporter = member("gus@globex.example", "reporter", Some(globex.clone())).await;
    let staff = member("sam@board.example", "staff", None).await;
    let runner = |name: &'static str, labels: Value| {
        let key = key.clone();
        let staff = staff.clone();
        async move {
            let (status, r) = app
                .post(
                    &format!("/orgs/{key}/runners"),
                    &staff,
                    json!({ "name": name, "kind": "device", "labels": labels }),
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{r}");
            r["token"].as_str().unwrap().to_owned()
        }
    };
    let plain = runner("laptop", json!([])).await;
    let builder = runner("builder", json!(["build", "stage-access"])).await;
    Org {
        webhook_secret: created["webhook_secret"].as_str().unwrap().to_owned(),
        handoff_secret: created["handoff_secret"].as_str().unwrap().to_owned(),
        key,
        acme,
        globex,
        reporter,
        tester,
        other_reporter,
        staff,
        runner: plain,
        builder,
    }
}

pub async fn file(app: &TestApp, p: &Org, token: &str, title: &str) -> Value {
    let (status, item) = app
        .post(
            &format!("/orgs/{}/items", p.key),
            token,
            json!({ "title": title, "body": "It is broken.", "kind": "bug",
                    "context": { "page": "/reports" } }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    item
}

pub struct Leased {
    pub job: Job,
    pub token: String,
}

pub async fn lease(app: &TestApp, runner_token: &str) -> Option<Leased> {
    let (status, body) = app.post("/runner/lease", runner_token, json!({})).await;
    match status {
        StatusCode::NO_CONTENT => None,
        StatusCode::OK => Some(Leased {
            job: serde_json::from_value(body["job"].clone()).unwrap(),
            token: body["job_token"].as_str().unwrap().to_owned(),
        }),
        other => panic!("lease answered {other}: {body}"),
    }
}

/// An artifact that answers `job`, with `verdict` and `body`: `artifact/v2` for an item,
/// which the board still reads, and `artifact/v3` for a part, whose key only v3 carries.
pub fn artifact(job: &Job, verdict: Verdict, body: &str) -> Artifact {
    let now = Utc::now();
    Artifact {
        schema: if job.item.key.is_part() {
            ArtifactSchema::V3
        } else {
            ArtifactSchema::V2
        },
        id: Uuid::new_v4(),
        job: job.id,
        item: job.item.key.clone(),
        column: job.column,
        step: job.step,
        station: StationRef {
            kind: job.station.kind,
            name: job.station.name.clone(),
            version: job.station.version.clone(),
        },
        runner: RunnerRef {
            kind: RunnerKind::Device,
            id: "laptop".to_owned(),
            run_url: None,
            fresh: false,
        },
        model: Some(ModelRef {
            name: "test-model".to_owned(),
            settings: BTreeMap::new(),
        }),
        started_at: now,
        finished_at: now,
        verdict,
        summary: format!("{} said {verdict}.", job.station.kind),
        body: body.to_owned(),
        files: Vec::new(),
        links: Vec::new(),
        parts: Vec::new(),
        next: None,
        decisions: Vec::new(),
        findings: Vec::new(),
        previous_findings: Vec::new(),
        duplicate_of: None,
        waits_for: Vec::new(),
        features: Vec::new(),
        cause: None,
        pull_requests: Vec::new(),
        inputs: Inputs {
            item_digest: job.item.digest(),
            artifacts: Vec::new(),
        },
        cost: Cost {
            tokens_in: 100,
            tokens_out: 20,
            usd_micros: 1_000,
        },
    }
}

pub async fn submit(app: &TestApp, leased: &Leased, artifact: &Artifact) -> (StatusCode, Value) {
    app.post(
        &format!("/runner/jobs/{}/artifact", leased.job.id),
        &leased.token,
        serde_json::to_value(artifact).unwrap(),
    )
    .await
}

pub const TRIAGE_PASS: &str = "## Directive\nTotals fit their box.\n\n## Context\nThe statement header.\n\n## Verification\nOpen a statement at 390 px.\n\n## Severity\nLow.\n";

pub const PLAN_PASS: &str = "## Approach\nGrow the header box.\n\n## Files\napp/lib/statement.dart\n\n## Risks\nNone.\n\n## Size\nS\n";

pub const SPEC_PASS: &str = "## Why\nTotals overflow.\n\n## Requirements\nThe totals fit.\n- Given a statement, when it is 390 px wide, then each total is inside its box.\n\n## Design\nThe box grows.\n\n## Tasks\n- [ ] Grow the box\n\n## Verification\nOpen a statement at 390 px.\n";

/// Lease the next job `runner_token` may take, which must be `station`, and answer it.
pub async fn answer(
    app: &TestApp,
    runner_token: &str,
    station: thrum_protocol::StationKind,
    verdict: Verdict,
    body: &str,
) -> Leased {
    let leased = lease(app, runner_token)
        .await
        .unwrap_or_else(|| panic!("a {station} job"));
    assert_eq!(leased.job.station.kind, station);
    let (status, answered) = submit(app, &leased, &artifact(&leased.job, verdict, body)).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    leased
}

/// File AC-1; the conversation validates it, its plan passes, staff approve the plan, its
/// spec passes. AC-1 then waits in Spec for its approval, with no job open.
pub async fn accepted(app: &TestApp, p: &Org) {
    use thrum_protocol::StationKind::{Plan, Spec, Triage};
    file(app, p, &p.reporter, "Totals outside the box").await;
    answer(app, &p.runner, Triage, Verdict::Pass, TRIAGE_PASS).await;
    answer(app, &p.runner, Plan, Verdict::Pass, PLAN_PASS).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    answer(app, &p.runner, Spec, Verdict::Pass, SPEC_PASS).await;
}

pub fn kinds(item: &Value) -> Vec<String> {
    item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_owned())
        .collect()
}

pub fn signed(secret: &str, body: &Value) -> (Vec<u8>, String) {
    let bytes = serde_json::to_vec(body).unwrap();
    let signature = thrum_server::identity::secrets::sign(secret, &bytes);
    (bytes, signature)
}
