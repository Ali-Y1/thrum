//! The flow: the validation conversation, the plan and the spec staff approve or send
//! back, the build, and the long-polls that wake the app and the runners at once.

mod common;

use std::time::{Duration, Instant};

use common::{
    Leased, PLAN_PASS, SPEC_PASS, TRIAGE_PASS, TestApp, answer, artifact, file, kinds, lease, org,
    spawn, submit,
};
use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use thrum_protocol::{LinkKind, StationKind, Verdict};

async fn say_as_agent(app: &TestApp, job: &Leased, body: &str) -> Value {
    let (status, message) = app
        .post(
            &format!("/runner/jobs/{}/messages", job.job.id),
            &job.token,
            json!({ "body": body }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    message
}

async fn runner_with(app: &TestApp, staff: &str, name: &str, labels: Value) -> String {
    let (status, r) = app
        .post(
            "/orgs/AC/runners",
            staff,
            json!({ "name": name, "kind": "device", "labels": labels }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{r}");
    r["token"].as_str().unwrap().to_owned()
}

fn station_of(item: &Value, kind: &str) -> Value {
    item["stations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["station"] == kind)
        .cloned()
        .unwrap_or(Value::Null)
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn from_conversation_to_draft_pull_request(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "Totals outside the box").await;

    // The conversation: the agent asks, the reporter answers, the runner reads it.
    let triage = lease(&app, &p.runner).await.expect("the conversation");
    assert_eq!(triage.job.station.kind, StationKind::Triage);
    assert!(
        triage
            .job
            .conversation
            .as_ref()
            .unwrap()
            .messages
            .is_empty()
    );
    let asked = say_as_agent(&app, &triage, "Which statement, and on which screen?").await;
    assert_eq!(asked["from"], "agent");
    assert_eq!(asked["name"], Value::Null);
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "waiting");
    app.post(
        "/items/AC-1/messages",
        &p.reporter,
        json!({ "body": "March, on my phone." }),
    )
    .await;
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "working");
    let after = asked["id"].as_i64().unwrap();
    let (status, heard) = app
        .get(
            &format!("/runner/jobs/{}/messages?after={after}", triage.job.id),
            &triage.token,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{heard}");
    assert_eq!(heard["messages"][0]["body"], "March, on my phone.");
    assert_eq!(heard["messages"][0]["from"], "reporter");
    let (status, done) = submit(
        &app,
        &triage,
        &artifact(&triage.job, Verdict::Pass, TRIAGE_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");

    // Validated by the chat; the plan runs next in the same column. Staff send it back once,
    // then approve.
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "plan");
    assert_eq!(item["reruns"], json!(["triage", "plan"]));
    let first = answer(&app, &p.runner, StationKind::Plan, Verdict::Pass, PLAN_PASS).await;
    let (status, item) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "plan", "feedback": "Leave the export alone." }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(
        item["timeline"].as_array().unwrap().last().unwrap()["kind"],
        "job_queued"
    );
    let sent_back = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["kind"] == "sent_back")
        .unwrap();
    assert_eq!(sent_back["data"]["feedback"], "Leave the export alone.");
    let second = lease(&app, &p.runner).await.expect("the plan again");
    assert_eq!(
        second.job.feedback.as_deref(),
        Some("Leave the export alone.")
    );
    assert_eq!(
        (second.job.column, second.job.step),
        (first.job.column, first.job.step)
    );
    let (status, _) = submit(
        &app,
        &second,
        &artifact(&second.job, Verdict::Pass, PLAN_PASS),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "spec" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["state"], "spec");
    let plan = station_of(&item, "plan");
    assert_eq!(plan["approved"], true);
    assert_eq!(item["approved"]["plan"], plan["artifact_id"]);
    let moved = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|e| e["kind"] == "moved")
        .unwrap();
    assert_eq!(moved["data"]["approved"]["plan"], plan["artifact_id"]);

    // The spec reads the approved plan, and the conversation where people ruled; a failed
    // spec cannot be approved.
    let spec = lease(&app, &p.runner).await.expect("the spec");
    assert_eq!(spec.job.station.kind, StationKind::Spec);
    let read = spec.job.conversation.as_ref().expect("the conversation");
    assert_eq!(read.messages.len(), 2);
    assert_eq!(read.messages[1].body, "March, on my phone.");
    let approved_plan: uuid::Uuid = plan["artifact_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(spec.job.approved[&StationKind::Plan], approved_plan);
    let (status, _) = submit(
        &app,
        &spec,
        &artifact(
            &spec.job,
            Verdict::Fail,
            "## Reason\nThe plan contradicts itself.",
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    app.post("/items/AC-1/rerun", &p.staff, json!({ "station": "spec" }))
        .await;
    answer(&app, &p.runner, StationKind::Spec, Verdict::Pass, SPEC_PASS).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");

    // The build needs a runner that may push; it opens the draft pull request, and the item
    // stays in Build until the pull request is ready for review.
    assert!(lease(&app, &p.runner).await.is_none());
    assert!(lease(&app, &p.builder).await.is_none());
    let pusher = runner_with(&app, &p.staff, "pusher", json!(["build", "push"])).await;
    let build = lease(&app, &pusher).await.expect("the build");
    assert_eq!(build.job.station.kind, StationKind::Build);
    assert_eq!(build.job.approved.len(), 2);
    let mut built = artifact(
        &build.job,
        Verdict::Pass,
        "## Changes\nThe header box grows.\n\n## Tests\nflutter test: 61 passed",
    );
    let (status, refused) = submit(&app, &build, &built).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    built.links.push(thrum_protocol::Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/app/pull/12".parse().unwrap(),
        title: Some("fix(statement): keep the totals inside their box".to_owned()),
    });
    let (status, body) = submit(&app, &build, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    assert_eq!(
        item["links"],
        json!([{ "kind": "pull_request", "url": "https://github.com/example/app/pull/12",
                 "title": "fix(statement): keep the totals inside their box" }])
    );
    let states: Vec<String> = item["timeline"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "moved")
        .map(|e| {
            format!(
                "{}>{} by {}",
                e["data"]["from"].as_str().unwrap(),
                e["data"]["to"].as_str().unwrap(),
                e["actor"]["kind"].as_str().unwrap()
            )
        })
        .collect();
    assert_eq!(states, ["plan>spec by staff", "spec>build by staff"]);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn send_back_rules(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;

    let (status, _) = app
        .post(
            "/items/AC-1/rerun",
            &p.reporter,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = app
        .post("/items/AC-1/rerun", &p.staff, json!({ "station": "spec" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["message"], "the spec station does not run in plan");
    let item = app.item("AC-1", &p.reporter).await;
    assert_eq!(item["reruns"], json!([]), "reporters are offered none");

    // Running the conversation again cancels the open run first: one job stays.
    let (status, item) = app
        .post(
            "/items/AC-1/rerun",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(
        kinds(&item),
        ["filed", "job_queued", "sent_back", "job_queued"]
    );
    assert_eq!(item["timeline"][2]["data"]["feedback"], Value::Null);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn long_polls_answer_as_soon_as_something_changes(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;

    // A runner waiting for work gets the job the moment it is queued.
    let url = app.url.clone();
    let runner = p.runner.clone();
    let waiting = tokio::spawn(async move {
        let started = Instant::now();
        let res = reqwest::Client::new()
            .post(format!("{url}/api/v1/runner/lease"))
            .bearer_auth(runner)
            .json(&json!({ "wait": 20 }))
            .send()
            .await
            .unwrap();
        let status = res.status();
        let body: Value = res.json().await.unwrap();
        (status, body, started.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    file(&app, &p, &p.reporter, "One").await;
    let (status, leased, took) = waiting.await.unwrap();
    assert_eq!(status, StatusCode::OK);
    assert!(took < Duration::from_secs(10), "took {took:?}");
    let job_id = leased["job"]["id"].as_str().unwrap().to_owned();
    let job_token = leased["job_token"].as_str().unwrap().to_owned();

    // The app waiting on the conversation hears the agent at once.
    let url = app.url.clone();
    let reporter = p.reporter.clone();
    let listening = tokio::spawn(async move {
        let started = Instant::now();
        let body: Value = reqwest::Client::new()
            .get(format!("{url}/api/v1/items/AC-1/messages?wait=20"))
            .bearer_auth(reporter)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        (body, started.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (status, said) = app
        .post(
            &format!("/runner/jobs/{job_id}/messages"),
            &job_token,
            json!({ "body": "Which statement?" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{said}");
    let (body, took) = listening.await.unwrap();
    assert!(took < Duration::from_secs(10), "took {took:?}");
    assert_eq!(body["messages"][0]["body"], "Which statement?");
    assert_eq!(body["assistant"]["status"], "waiting");

    // The runner waiting on the reporter hears them at once, and only what is new.
    let after = said["id"].as_i64().unwrap();
    let url = app.url.clone();
    let hearing = tokio::spawn(async move {
        let started = Instant::now();
        let body: Value = reqwest::Client::new()
            .get(format!(
                "{url}/api/v1/runner/jobs/{job_id}/messages?after={after}&wait=20"
            ))
            .bearer_auth(job_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        (body, started.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.post(
        "/items/AC-1/messages",
        &p.reporter,
        json!({ "body": "March." }),
    )
    .await;
    let (body, took) = hearing.await.unwrap();
    assert!(took < Duration::from_secs(10), "took {took:?}");
    assert_eq!(body["messages"].as_array().unwrap().len(), 1);
    assert_eq!(body["messages"][0]["body"], "March.");

    // Nothing to wait for: the answer comes when the wait runs out.
    let started = Instant::now();
    let (status, none) = app
        .post("/runner/lease", &p.runner, json!({ "wait": 1 }))
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{none}");
    assert!(started.elapsed() >= Duration::from_secs(1));
}

/// How many days a closed item stays on the board is the org's setting, the host's
/// `THRUM_BOARD_CLOSED_DAYS` when it sets none; the board says when each item closed.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_org_sets_how_long_closed_items_stay_on_the_board(pool: PgPool) {
    let app = common::spawn_with(pool, |c| c.board_closed_days = 10).await;
    let p = org(&app).await;
    let patch = |token: String, body: Value| {
        let app = &app;
        async move {
            app.call(reqwest::Method::PATCH, "/orgs/AC", &token, Some(body))
                .await
        }
    };
    let (_, detail) = app.get("/orgs/AC", &p.reporter).await;
    assert_eq!(
        (
            &detail["closed_days"],
            &detail["closed_days_own"],
            &detail["closed_days_default"]
        ),
        (&json!(10), &Value::Null, &json!(10))
    );
    let (status, _) = patch(p.reporter.clone(), json!({ "closed_days": 30 })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    for days in [0, 366] {
        let (status, refused) = patch(p.staff.clone(), json!({ "closed_days": days })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(
            refused["details"],
            json!([format!("closed_days {days} is not between 1 and 365")])
        );
    }
    let (status, set) = patch(p.staff.clone(), json!({ "closed_days": 30 })).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["closed_days"], 30);
    let (_, orgs) = app.get("/orgs", &p.reporter).await;
    assert_eq!(orgs[0]["closed_days"], 30);
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(detail["closed_days_own"], 30);
    let (status, _) = patch(p.staff.clone(), json!({ "closed_days": null })).await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(
        (&detail["closed_days"], &detail["closed_days_own"]),
        (&json!(10), &Value::Null)
    );

    // An open item has no closing time; closing it dates it, in the list and on the item.
    file(&app, &p, &p.reporter, "One").await;
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(list[0]["closed_at"], Value::Null);
    let (status, _) = app
        .post(
            "/items/AC-1/moves",
            &p.staff,
            json!({ "to": "close", "reason": "Duplicate" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    let closed: chrono::DateTime<chrono::Utc> =
        list[0]["closed_at"].as_str().unwrap().parse().unwrap();
    assert!((chrono::Utc::now() - closed).num_seconds() < 60, "{closed}");
}

/// how long the triage conversation waits for a person is the org's setting, the
/// host's `THRUM_CHAT_IDLE_SECONDS` when it sets none.
#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn an_org_sets_how_long_its_triage_waits(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let patch = |token: String, body: Value| {
        let app = &app;
        async move {
            app.call(reqwest::Method::PATCH, "/orgs/AC", &token, Some(body))
                .await
        }
    };
    let (_, detail) = app.get("/orgs/AC", &p.reporter).await;
    assert_eq!(detail["triage_idle_seconds"], Value::Null);
    assert_eq!(detail["triage_idle_default_seconds"], 600);

    // Staff only, within 60 s to a day; a refusal changes nothing, the name included.
    let (status, _) = patch(p.reporter.clone(), json!({ "triage_idle_seconds": 900 })).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, refused) = patch(
        p.staff.clone(),
        json!({ "name": "", "triage_idle_seconds": 59 }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(
        refused["details"],
        json!([
            "an org needs a name",
            "triage_idle_seconds 59 is not between 60 and 86400"
        ])
    );
    let (status, _) = patch(p.staff.clone(), json!({ "triage_idle_seconds": 86_401 })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, set) = patch(p.staff.clone(), json!({ "triage_idle_seconds": 900 })).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!(set["name"], "Sample books");
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(detail["triage_idle_seconds"], 900);

    // The item's conversation, its runner's job and a staff claim all read it.
    file(&app, &p, &p.reporter, "One").await;
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["idle_seconds"], 900);
    let job = lease(&app, &p.runner).await.unwrap();
    assert_eq!(job.job.conversation.as_ref().unwrap().idle_seconds, 900);

    // A rename keeps it; null returns to the board's default.
    let (status, _) = patch(p.staff.clone(), json!({ "name": "Books" })).await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(
        (&detail["name"], &detail["triage_idle_seconds"]),
        (&json!("Books"), &json!(900))
    );
    let (status, _) = patch(p.staff.clone(), json!({ "triage_idle_seconds": null })).await;
    assert_eq!(status, StatusCode::OK);
    let (_, detail) = app.get("/orgs/AC", &p.staff).await;
    assert_eq!(detail["triage_idle_seconds"], Value::Null);
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["idle_seconds"], 600);
    file(&app, &p, &p.staff, "Two").await;
    let (status, claimed) = app
        .post(
            "/items/AC-2/claim",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    assert_eq!(claimed["job"]["conversation"]["idle_seconds"], 600);
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_assistant_is_offline_without_a_runner(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    file(&app, &p, &p.reporter, "One").await;
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "offline");
    assert_eq!(view["assistant"]["idle_seconds"], 600);
    // The reporter can still write; the first runner up reads it.
    app.post(
        "/items/AC-1/messages",
        &p.reporter,
        json!({ "body": "Also on the April one." }),
    )
    .await;
    // A runner seen in the last minute counts as online.
    app.sql("UPDATE runners SET last_seen_at = now() WHERE name = 'laptop'")
        .await;
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "starting");
    let job = lease(&app, &p.runner).await.unwrap();
    let conversation = job.job.conversation.clone().unwrap();
    assert_eq!(conversation.messages[0].body, "Also on the April one.");

    // A run that broke says so, until staff run it again.
    let (status, _) = submit(
        &app,
        &job,
        &artifact(&job.job, Verdict::Error, "## Error\ngit clone failed"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "failed");
    app.post(
        "/items/AC-1/rerun",
        &p.staff,
        json!({ "station": "triage" }),
    )
    .await;
    let (_, view) = app.get("/items/AC-1/messages", &p.reporter).await;
    assert_eq!(view["assistant"]["status"], "starting");
}

#[sqlx::test(migrations = false)]
async fn migration_0002_moves_comments_into_the_conversation(pool: PgPool) {
    let mut migrations = thrum_server::MIGRATOR.iter();
    let first = migrations.next().unwrap();
    sqlx::raw_sql(first.sql.as_ref())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(
        "INSERT INTO users (id, email, name, is_admin) VALUES ('00000000-0000-0000-0000-000000000001', 'a@x', 'Ana', false);
         INSERT INTO projects (id, key, name, workflow, webhook_secret, handoff_secret)
           VALUES ('00000000-0000-0000-0000-000000000002', 'AC', 'S', '{}', 'w', 'h');
         INSERT INTO organizations (id, project_id, name) VALUES ('00000000-0000-0000-0000-000000000003', '00000000-0000-0000-0000-000000000002', 'Acme');
         INSERT INTO items (id, project_id, number, key, organization_id, kind, title, body, state)
           VALUES ('00000000-0000-0000-0000-000000000004', '00000000-0000-0000-0000-000000000002', 1, 'AC-1', '00000000-0000-0000-0000-000000000003', 'bug', 't', 'b', 'submitted');
         INSERT INTO events (item_id, kind, actor_kind, actor_user_id, data) VALUES
           ('00000000-0000-0000-0000-000000000004', 'filed', 'reporter', '00000000-0000-0000-0000-000000000001', '{}'),
           ('00000000-0000-0000-0000-000000000004', 'comment', 'agent', NULL, '{\"body\": \"Which statement?\"}'),
           ('00000000-0000-0000-0000-000000000004', 'comment', 'reporter', '00000000-0000-0000-0000-000000000001', '{\"body\": \"March.\"}');
         INSERT INTO jobs (id, project_id, item_id, station, mode, step_index, to_state, payload, status) VALUES
           ('00000000-0000-0000-0000-000000000005', '00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000004',
            'triage', 'advisory', 0, 'submitted', '{\"scopes\": [\"read_item\", \"write_artifact\", \"write_comment\"]}', 'queued'),
           ('00000000-0000-0000-0000-000000000006', '00000000-0000-0000-0000-000000000002', '00000000-0000-0000-0000-000000000004',
            'plan', 'advisory', 0, 'accepted', '{\"scopes\": [\"read_item\"]}', 'queued');",
    )
    .execute(&pool)
    .await
    .unwrap();
    let second = migrations.next().unwrap();
    assert_eq!(second.version, 2);
    sqlx::raw_sql(second.sql.as_ref())
        .execute(&pool)
        .await
        .unwrap();

    let messages: Vec<(String, Option<uuid::Uuid>, String)> =
        sqlx::query_as("SELECT author_kind, author_user_id, body FROM messages ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        messages,
        [
            ("agent".to_owned(), None, "Which statement?".to_owned()),
            (
                "reporter".to_owned(),
                Some(uuid::Uuid::from_u128(1)),
                "March.".to_owned()
            ),
        ]
    );
    // Stored jobs speak the new scope; a run for a state the item already left is cancelled.
    let jobs: Vec<(String, String, Value)> =
        sqlx::query_as("SELECT station, status, payload -> 'scopes' FROM jobs ORDER BY station")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        jobs,
        [
            (
                "plan".to_owned(),
                "cancelled".to_owned(),
                json!(["read_item"])
            ),
            (
                "triage".to_owned(),
                "queued".to_owned(),
                json!(["read_item", "write_artifact", "write_message"])
            ),
        ]
    );
    let left: Vec<String> = sqlx::query_scalar("SELECT kind FROM events ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(left, ["filed"]);
}

async fn upload(
    app: &TestApp,
    token: &str,
    name: &str,
    media_type: &str,
    bytes: &[u8],
) -> (StatusCode, Value) {
    app.post_raw(
        &format!("/orgs/AC/files?name={name}&media_type={media_type}"),
        &[("authorization", format!("Bearer {token}"))],
        bytes.to_vec(),
    )
    .await
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn screenshots_in_the_conversation(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;

    // Filed with a screenshot: it opens the conversation, before triage reads it.
    let (status, shot) = upload(&app, &p.reporter, "totals.png", "image/png", b"\x89PNG one").await;
    assert_eq!(status, StatusCode::OK, "{shot}");
    assert_eq!(shot["bytes"], 8);
    let (status, item) = app
        .post(
            "/orgs/AC/items",
            &p.reporter,
            json!({ "title": "Totals overflow", "body": "See the picture.", "kind": "bug",
                    "files": [shot] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    let (_, said) = app.get("/items/AC-1/messages", &p.reporter).await;
    let first = &said["messages"][0];
    assert_eq!(first["from"], "reporter");
    assert_eq!(first["body"], "");
    assert_eq!(first["files"][0]["name"], "totals.png");
    let job = lease(&app, &p.runner).await.expect("the conversation");
    let conversation = job.job.conversation.clone().unwrap();
    assert_eq!(conversation.messages[0].files[0].media_type, "image/png");

    // The runner fetches it for the agent; people fetch it with the item.
    let message_id = first["id"].as_i64().unwrap();
    let res = app
        .http
        .get(format!(
            "{}/api/v1/runner/jobs/{}/messages/{message_id}/files/0",
            app.url, job.job.id
        ))
        .bearer_auth(&job.token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.bytes().await.unwrap().as_ref(), b"\x89PNG one");
    let res = app
        .http
        .get(format!(
            "{}/api/v1/items/AC-1/messages/{message_id}/files/0",
            app.url
        ))
        .bearer_auth(&p.tester)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["x-content-type-options"], "nosniff");
    assert!(
        res.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("inline")
    );
    let res = app
        .http
        .get(format!(
            "{}/api/v1/items/AC-1/messages/{message_id}/files/0",
            app.url
        ))
        .bearer_auth(&p.other_reporter)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // A message may be only a file; a PDF downloads rather than opens.
    let (_, pdf) = upload(
        &app,
        &p.reporter,
        "statement.pdf",
        "application/pdf",
        b"%PDF-1",
    )
    .await;
    let (status, message) = app
        .post(
            "/items/AC-1/messages",
            &p.reporter,
            json!({ "files": [pdf] }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{message}");
    let id = message["id"].as_i64().unwrap();
    let res = app
        .http
        .get(format!(
            "{}/api/v1/items/AC-1/messages/{id}/files/0",
            app.url
        ))
        .bearer_auth(&p.reporter)
        .send()
        .await
        .unwrap();
    assert!(
        res.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );

    // Refused: what a browser would run, an empty message, and someone else's upload.
    let (status, body) = upload(&app, &p.reporter, "x.svg", "image/svg+xml", b"<svg/>").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = upload(&app, &p.reporter, "../x.png", "image/png", b"x").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = app
        .post(
            "/items/AC-1/messages",
            &p.reporter,
            json!({ "body": " ", "files": [] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, body) = app
        .post(
            "/items/AC-1/messages",
            &p.tester,
            json!({ "files": [shot] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(
        body["details"][0],
        "\"totals.png\" was not uploaded by you to this org"
    );
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn the_board_hears_a_card_start_and_stop_working(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    let (status, first) = app.get("/orgs/AC/changes", &p.staff).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let seen = first["version"].as_u64().unwrap();

    // A board waiting with what it saw hears the next change at once.
    let url = app.url.clone();
    let staff = p.staff.clone();
    let waiting = tokio::spawn(async move {
        let started = Instant::now();
        let body: Value = reqwest::Client::new()
            .get(format!("{url}/api/v1/orgs/AC/changes?seen={seen}&wait=20"))
            .bearer_auth(staff)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        (body, started.elapsed())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    file(&app, &p, &p.reporter, "One").await;
    let (body, took) = waiting.await.unwrap();
    assert!(took < Duration::from_secs(10), "took {took:?}");
    let after_filing = body["version"].as_u64().unwrap();
    assert!(after_filing > seen);

    // The card says a station waits, then that it runs, then nothing.
    let card = |list: &Value| list[0]["jobs"].clone();
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(card(&list)[0]["station"], "triage");
    assert_eq!(card(&list)[0]["status"], "queued");
    let job = lease(&app, &p.runner).await.unwrap();
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(card(&list)[0]["status"], "leased");
    submit(
        &app,
        &job,
        &artifact(&job.job, Verdict::NeedsHuman, "## Handover\nMoney."),
    )
    .await;
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(card(&list), json!([]));

    // A board that saw an older count does not wait.
    let started = Instant::now();
    let (_, now) = app
        .get(
            &format!("/orgs/AC/changes?seen={after_filing}&wait=20"),
            &p.staff,
        )
        .await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(now["version"].as_u64().unwrap() > after_filing);
    let (status, _) = app.get("/orgs/AC/changes", &p.other_reporter).await;
    assert_eq!(status, StatusCode::OK, "members of the org may listen");
}

#[sqlx::test(migrator = "thrum_server::MIGRATOR")]
async fn staff_take_the_build_into_their_own_session(pool: PgPool) {
    let app = spawn(pool).await;
    let p = org(&app).await;
    common::accepted(&app, &p).await;
    let (status, item) = app
        .post("/items/AC-1/moves", &p.staff, json!({ "to": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{item}");
    assert_eq!(item["jobs"][0]["station"], "build");

    let (status, _) = app
        .post(
            "/items/AC-1/claim",
            &p.reporter,
            json!({ "station": "build" }),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, claimed) = app
        .post("/items/AC-1/claim", &p.staff, json!({ "station": "build" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{claimed}");
    assert_eq!(claimed["lease_seconds"], 14_400);
    let job: thrum_protocol::Job = serde_json::from_value(claimed["job"].clone()).unwrap();
    assert_eq!(job.station.kind, StationKind::Build);
    assert!(
        job.conversation.is_some(),
        "the session reads the conversation too"
    );
    let token = claimed["job_token"].as_str().unwrap().to_owned();

    // The card says who has it; nobody else takes it meanwhile.
    let (_, list) = app.get("/orgs/AC/items", &p.staff).await;
    assert_eq!(list[0]["jobs"][0]["status"], "leased");
    assert_eq!(list[0]["jobs"][0]["claimed"], true);
    assert_eq!(list[0]["jobs"][0]["by"], "sam@board.example");
    let (status, _) = app
        .post("/items/AC-1/claim", &p.staff, json!({ "station": "build" }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let pusher = {
        let (_, r) = app
            .post(
                "/orgs/AC/runners",
                &p.staff,
                json!({ "name": "pusher", "kind": "device", "labels": ["build", "push"] }),
            )
            .await;
        r["token"].as_str().unwrap().to_owned()
    };
    assert!(lease(&app, &pusher).await.is_none());

    // A heartbeat keeps the session's hours; the artifact closes it as a runner's would.
    let (status, beat) = app
        .post_raw(
            &format!("/runner/jobs/{}/heartbeat", job.id),
            &[("authorization", format!("Bearer {token}"))],
            Vec::new(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{beat}");
    assert_eq!(beat["lease_seconds"], 14_400);
    let leased = common::Leased {
        job: job.clone(),
        token,
    };
    let mut built = artifact(
        &job,
        Verdict::Pass,
        "## Changes\nThe box.\n\n## Tests\n3 passed",
    );
    built.runner.kind = thrum_protocol::RunnerKind::Session;
    built.runner.id = "sam@board.example".to_owned();
    built.links.push(thrum_protocol::Link {
        kind: LinkKind::PullRequest,
        url: "https://github.com/example/app/pull/21".parse().unwrap(),
        title: None,
    });
    let (status, body) = submit(&app, &leased, &built).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let item = app.item("AC-1", &p.staff).await;
    assert_eq!(item["state"], "build");
    assert!(kinds(&item).contains(&"claimed".to_owned()));

    // The chat that waits is taken; so is a later station of the column; one that does not
    // run here is refused.
    file(&app, &p, &p.reporter, "Two").await;
    let (status, chat) = app
        .post(
            "/items/AC-2/claim",
            &p.staff,
            json!({ "station": "triage" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{chat}");
    let (status, plan) = app
        .post("/items/AC-2/claim", &p.staff, json!({ "station": "plan" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["job"]["station"]["kind"], "plan");
    let (status, _) = app
        .post("/items/AC-2/claim", &p.staff, json!({ "station": "spec" }))
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "spec does not run in plan"
    );
}
